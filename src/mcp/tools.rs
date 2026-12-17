use anyhow::{bail, Context, Result};
use base64::Engine as _;
use schemars::JsonSchema;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

use crate::config::Config;
use crate::driver::{DeviceInfo, DynDeviceDriver, LogLevel, Platform};
use crate::pruner::prune_tree_opts;
use crate::state::ref_cache::RefCache;
use crate::vision;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ToolContent {
    Text {
        text: String,
    },
    Image {
        data: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
}

impl ToolContent {
    pub fn image_png_base64(data: String) -> Self {
        Self::Image {
            data,
            mime_type: "image/png".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolResult {
    pub content: Vec<ToolContent>,
    #[serde(rename = "isError")]
    pub is_error: bool,
}

impl ToolResult {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![ToolContent::Text { text: text.into() }],
            is_error: false,
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            content: vec![ToolContent::Text { text: text.into() }],
            is_error: true,
        }
    }

    pub fn image_png_base64(data: String) -> Self {
        Self {
            content: vec![ToolContent::image_png_base64(data)],
            is_error: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolDefinition {
    pub name: &'static str,
    pub description: &'static str,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

pub struct Tools {
    #[allow(dead_code)]
    config: Config,
    android: Arc<dyn DynDeviceDriver>,
    ios: Arc<dyn DynDeviceDriver>,
    ref_cache: RefCache,
}

impl Tools {
    pub fn new(config: Config) -> Self {
        Self::with_drivers(
            config,
            Arc::new(crate::driver::android::AndroidDriver::new()),
            Arc::new(crate::driver::ios::IosDriver::new()),
        )
    }

    pub fn with_drivers(
        config: Config,
        android: Arc<dyn DynDeviceDriver>,
        ios: Arc<dyn DynDeviceDriver>,
    ) -> Self {
        Self {
            config,
            android,
            ios,
            ref_cache: RefCache::new(),
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn ref_cache(&self) -> &RefCache {
        &self.ref_cache
    }

    pub fn list_tools() -> Value {
        json!({ "tools": tool_definitions() })
    }

    pub async fn call(&self, name: &str, args: Value) -> Option<ToolResult> {
        let result = match name {
            "mobile_list_devices" => Some(self.handle_list_devices(args).await),
            "mobile_get_ui_tree" => Some(self.handle_get_ui_tree(args).await),
            "mobile_screenshot" => Some(self.handle_screenshot(args).await),
            "mobile_get_logs" => Some(self.handle_get_logs(args).await),
            _ => None,
        };
        result.map(|r| match r {
            Ok(v) => v,
            Err(e) => ToolResult::error(format!("{e:#}")),
        })
    }

    fn driver_for(&self, device_id: &str) -> &dyn DynDeviceDriver {
        if is_ios_device(device_id) {
            self.ios.as_ref()
        } else {
            self.android.as_ref()
        }
    }

    #[allow(dead_code)]
    async fn settle(&self) {
        if self.config.settle_ms > 0 {
            tokio::time::sleep(Duration::from_millis(self.config.settle_ms)).await;
        }
    }

    async fn handle_list_devices(&self, args: Value) -> Result<ToolResult> {
        let _args: ListDevicesArgs = parse_args(args)?;
        let (android, ios) = tokio::join!(self.android.list_devices(), self.ios.list_devices());
        match (android, ios) {
            (Ok(mut a), Ok(i)) => {
                a.extend(i);
                Ok(ToolResult::text(serde_json::to_string_pretty(&a)?))
            }
            (Ok(a), Err(e)) => {
                tracing::warn!("ios device discovery failed: {e:#}");
                Ok(ToolResult::text(serde_json::to_string_pretty(&a)?))
            }
            (Err(e), Ok(i)) => {
                tracing::warn!("android device discovery failed: {e:#}");
                Ok(ToolResult::text(serde_json::to_string_pretty(&i)?))
            }
            (Err(ae), Err(ie)) => {
                bail!("device discovery failed: adb: {ae:#}; simctl: {ie:#}")
            }
        }
    }

    async fn handle_get_ui_tree(&self, args: Value) -> Result<ToolResult> {
        let args: GetUiTreeArgs = parse_args(args)?;
        let driver = self.driver_for(&args.device_id);
        let (foreground, root) = driver.dump_ui_tree(&args.device_id).await?;
        let (w, h) = driver.screen_size(&args.device_id).await?;
        let pruned = prune_tree_opts(root, w, h, args.include_non_interactive);
        self.ref_cache.insert(&args.device_id, &pruned.refs);
        let mut text = pruned.markdown.trim_end_matches('\n').to_string();
        let fg = foreground.trim();
        if !fg.is_empty() {
            text = format!("Foreground: {fg}\n{text}");
        }
        Ok(ToolResult::text(text))
    }

    async fn handle_screenshot(&self, args: Value) -> Result<ToolResult> {
        let args: ScreenshotArgs = parse_args(args)?;
        if args.max_dimension == 0 {
            bail!("max_dimension must be greater than 0");
        }
        let driver = self.driver_for(&args.device_id);
        let screen_size = driver.screen_size(&args.device_id).await?;
        let png = driver.screenshot_png(&args.device_id).await?;
        let refs = self.ref_cache.refs(&args.device_id);
        let annotated = vision::annotate(
            &png,
            &refs,
            screen_size,
            args.max_dimension,
            args.annotate_refs,
        )?;
        let data = base64::engine::general_purpose::STANDARD.encode(annotated);
        Ok(ToolResult::image_png_base64(data))
    }

    async fn handle_get_logs(&self, args: Value) -> Result<ToolResult> {
        let args: LogsArgs = parse_args(args)?;
        let driver = self.driver_for(&args.device_id);
        let logs = driver
            .get_logs(
                &args.device_id,
                args.package_filter.as_deref(),
                args.level.into(),
                args.tail_lines,
            )
            .await?;
        Ok(ToolResult::text(logs))
    }
}

fn schema_for<T: JsonSchema>() -> Value {
    serde_json::to_value(schemars::schema_for!(T)).expect("schema serialization")
}

fn tool_definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "mobile_list_devices",
            description: "List connected Android devices/emulators and booted iOS simulators.",
            input_schema: schema_for::<ListDevicesArgs>(),
        },
        ToolDefinition {
            name: "mobile_get_ui_tree",
            description: "Dump the current UI tree for a device and refresh ref IDs.",
            input_schema: schema_for::<GetUiTreeArgs>(),
        },
        ToolDefinition {
            name: "mobile_screenshot",
            description: "Capture a device screenshot as PNG, optionally annotated with ref labels.",
            input_schema: schema_for::<ScreenshotArgs>(),
        },
        ToolDefinition {
            name: "mobile_get_logs",
            description: "Read recent device logs, optionally filtered by package and level.",
            input_schema: schema_for::<LogsArgs>(),
        },
    ]
}

fn parse_args<T: DeserializeOwned>(args: Value) -> Result<T> {
    serde_json::from_value(args).with_context(|| "invalid arguments")
}

fn default_max_dimension() -> u32 {
    1024
}

fn default_true() -> bool {
    true
}

fn default_level() -> LogLevelArg {
    LogLevelArg::Error
}

fn default_tail_lines() -> usize {
    50
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum LogLevelArg {
    #[default]
    Error,
    Warn,
    Info,
}

impl From<LogLevelArg> for LogLevel {
    fn from(value: LogLevelArg) -> Self {
        match value {
            LogLevelArg::Error => LogLevel::Error,
            LogLevelArg::Warn => LogLevel::Warn,
            LogLevelArg::Info => LogLevel::Info,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListDevicesArgs {}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetUiTreeArgs {
    pub device_id: String,
    #[serde(default)]
    pub include_non_interactive: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScreenshotArgs {
    pub device_id: String,
    #[serde(default = "default_max_dimension")]
    pub max_dimension: u32,
    #[serde(default = "default_true")]
    pub annotate_refs: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LogsArgs {
    pub device_id: String,
    #[serde(default)]
    pub package_filter: Option<String>,
    #[serde(default = "default_level")]
    pub level: LogLevelArg,
    #[serde(default = "default_tail_lines")]
    pub tail_lines: usize,
}

pub fn is_ios_device(device_id: &str) -> bool {
    let bytes = device_id.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (i, b) in bytes.iter().enumerate() {
        let ok = match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        };
        if !ok {
            return false;
        }
    }
    true
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::driver::{AppAction, DeviceKey, Rect, SwipeDirection};
    use std::sync::Mutex;

    pub fn device(platform: Platform, id: &str) -> DeviceInfo {
        DeviceInfo {
            device_id: id.to_string(),
            platform,
            name: id.to_string(),
            state: "booted".to_string(),
            os_version: "1.0".to_string(),
        }
    }

    pub fn sample_tree() -> crate::driver::RawUiNode {
        crate::driver::RawUiNode {
            class_name: "android.widget.FrameLayout".to_string(),
            resource_id: None,
            text: None,
            content_desc: None,
            clickable: false,
            enabled: true,
            focused: false,
            checked: None,
            visible: true,
            bounds: Rect { x1: 0, y1: 0, x2: 400, y2: 300 },
            children: vec![crate::driver::RawUiNode {
                class_name: "android.widget.Button".to_string(),
                resource_id: None,
                text: Some("Save".to_string()),
                content_desc: None,
                clickable: true,
                enabled: true,
                focused: false,
                checked: None,
                visible: true,
                bounds: Rect { x1: 100, y1: 100, x2: 300, y2: 200 },
                children: vec![],
            }],
        }
    }

    pub fn sample_png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([0, 0, 0, 255]));
        let mut cursor = std::io::Cursor::new(Vec::new());
        img.write_to(&mut cursor, image::ImageFormat::Png).unwrap();
        cursor.into_inner()
    }

    pub struct MockDriver {
        pub calls: Mutex<Vec<String>>,
        pub devices: Vec<DeviceInfo>,
        pub list_error: Option<String>,
        pub screen_size: Option<(i32, i32)>,
        pub foreground: String,
        pub tree: Option<crate::driver::RawUiNode>,
        pub png: Vec<u8>,
        pub logs: String,
        pub app_output: String,
    }

    impl Default for MockDriver {
        fn default() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                devices: Vec::new(),
                list_error: None,
                screen_size: Some((400, 300)),
                foreground: String::new(),
                tree: None,
                png: Vec::new(),
                logs: String::new(),
                app_output: "Ok".to_string(),
            }
        }
    }

    impl MockDriver {
        pub fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        fn record(&self, entry: String) {
            self.calls.lock().unwrap().push(entry);
        }
    }

    #[async_trait::async_trait]
    impl DynDeviceDriver for MockDriver {
        async fn list_devices(&self) -> anyhow::Result<Vec<DeviceInfo>> {
            self.record("list_devices".to_string());
            if let Some(msg) = &self.list_error {
                return Err(anyhow::anyhow!(msg.clone()));
            }
            Ok(self.devices.clone())
        }

        async fn screen_size(&self, device_id: &str) -> anyhow::Result<(i32, i32)> {
            self.record(format!("screen_size:{device_id}"));
            self.screen_size
                .ok_or_else(|| anyhow::anyhow!("no screen size"))
        }

        async fn dump_ui_tree(
            &self,
            device_id: &str,
        ) -> anyhow::Result<(String, crate::driver::RawUiNode)> {
            self.record(format!("dump_ui_tree:{device_id}"));
            let tree = self
                .tree
                .clone()
                .ok_or_else(|| anyhow::anyhow!("no tree"))?;
            Ok((self.foreground.clone(), tree))
        }

        async fn tap(
            &self,
            device_id: &str,
            x: i32,
            y: i32,
            long_press: bool,
        ) -> anyhow::Result<()> {
            self.record(format!("tap:{device_id}:{x}:{y}:{long_press}"));
            Ok(())
        }

        async fn input_text(
            &self,
            device_id: &str,
            text: &str,
            submit: bool,
        ) -> anyhow::Result<()> {
            self.record(format!("input_text:{device_id}:{text}:{submit}"));
            Ok(())
        }

        async fn swipe(
            &self,
            device_id: &str,
            direction: SwipeDirection,
        ) -> anyhow::Result<()> {
            self.record(format!("swipe:{device_id}:{direction:?}"));
            Ok(())
        }

        async fn press_key(&self, device_id: &str, key: DeviceKey) -> anyhow::Result<()> {
            self.record(format!("press_key:{device_id}:{key:?}"));
            Ok(())
        }

        async fn app_control(
            &self,
            device_id: &str,
            action: AppAction,
            target: &str,
        ) -> anyhow::Result<String> {
            self.record(format!("app_control:{device_id}:{action:?}:{target}"));
            Ok(self.app_output.clone())
        }

        async fn screenshot_png(&self, device_id: &str) -> anyhow::Result<Vec<u8>> {
            self.record(format!("screenshot_png:{device_id}"));
            Ok(self.png.clone())
        }

        async fn get_logs(
            &self,
            device_id: &str,
            filter: Option<&str>,
            level: LogLevel,
            tail: usize,
        ) -> anyhow::Result<String> {
            self.record(format!("get_logs:{device_id}:{filter:?}:{level:?}:{tail}"));
            Ok(self.logs.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{device, sample_png, sample_tree, MockDriver};
    use super::*;
    use crate::config::Config;
    use crate::driver::{Platform, Rect};
    use serde_json::json;

    impl ToolContent {
        pub fn text(&self) -> &str {
            match self {
                ToolContent::Text { text } => text,
                ToolContent::Image { .. } => panic!("expected text content"),
            }
        }
    }

    fn tools_with(
        android: Arc<MockDriver>,
        ios: Arc<MockDriver>,
    ) -> (Tools, Arc<MockDriver>, Arc<MockDriver>) {
        let tools = Tools::with_drivers(
            Config::default(),
            android.clone() as Arc<dyn DynDeviceDriver>,
            ios.clone() as Arc<dyn DynDeviceDriver>,
        );
        (tools, android, ios)
    }

    #[test]
    fn tools_list_contains_read_tools_with_object_schemas() {
        let value = Tools::list_tools();
        let tools = value["tools"].as_array().expect("tools array");
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            vec![
                "mobile_list_devices",
                "mobile_get_ui_tree",
                "mobile_screenshot",
                "mobile_get_logs"
            ]
        );
        for t in tools {
            let desc = t["description"].as_str().unwrap();
            assert!(!desc.is_empty(), "description must be non-empty");
            assert_eq!(t["inputSchema"]["type"].as_str().unwrap(), "object");
        }
        let screenshot = tools.iter().find(|t| t["name"] == "mobile_screenshot").unwrap();
        assert!(screenshot["inputSchema"]["properties"]["max_dimension"].is_object());
        assert!(screenshot["inputSchema"]["properties"]["annotate_refs"].is_object());
        let tree = tools.iter().find(|t| t["name"] == "mobile_get_ui_tree").unwrap();
        let required = tree["inputSchema"]["required"].as_array().unwrap();
        assert!(required.iter().any(|v| v.as_str() == Some("device_id")));
    }

    #[tokio::test]
    async fn list_devices_combines_platforms_and_tolerates_one_failure() {
        let android = Arc::new(MockDriver {
            devices: vec![device(Platform::Android, "emulator-5554")],
            ..Default::default()
        });
        let ios = Arc::new(MockDriver {
            list_error: Some("simctl missing".to_string()),
            ..Default::default()
        });
        let (tools, _, _) = tools_with(android, ios);
        let result = tools.call("mobile_list_devices", json!({})).await.unwrap();
        assert!(!result.is_error);
        let parsed: serde_json::Value = serde_json::from_str(result.content[0].text()).unwrap();
        let arr = parsed.as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["device_id"].as_str().unwrap(), "emulator-5554");

        let android_err = Arc::new(MockDriver {
            list_error: Some("adb missing".to_string()),
            ..Default::default()
        });
        let ios_err = Arc::new(MockDriver {
            list_error: Some("simctl missing".to_string()),
            ..Default::default()
        });
        let (tools, _, _) = tools_with(android_err, ios_err);
        let result = tools.call("mobile_list_devices", json!({})).await.unwrap();
        assert!(result.is_error);
        let text = result.content[0].text();
        assert!(text.contains("adb missing"), "{text}");
        assert!(text.contains("simctl missing"), "{text}");
    }

    #[tokio::test]
    async fn get_ui_tree_prunes_populates_cache_and_prepends_foreground() {
        let android = Arc::new(MockDriver {
            tree: Some(sample_tree()),
            foreground: "com.example.app/.MainActivity".to_string(),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);
        let result = tools
            .call("mobile_get_ui_tree", json!({"device_id": "emulator-5554"}))
            .await
            .unwrap();
        assert!(!result.is_error, "{}", result.content[0].text());
        let text = result.content[0].text();
        assert!(text.starts_with("Foreground: com.example.app/.MainActivity\n"), "{text}");
        assert!(text.contains("- [1] android.widget.Button"), "{text}");
        assert_eq!(
            tools.ref_cache().refs("emulator-5554"),
            vec![(1, Rect { x1: 100, y1: 100, x2: 300, y2: 200 })]
        );
        let calls = android.calls();
        assert!(calls.iter().any(|c| c == "dump_ui_tree:emulator-5554"), "{calls:?}");
        assert!(calls.iter().any(|c| c == "screen_size:emulator-5554"), "{calls:?}");

        let result_default = tools
            .call("mobile_get_ui_tree", json!({"device_id": "emulator-5554"}))
            .await
            .unwrap();
        assert!(!result_default.content[0].text().contains("FrameLayout"));

        let result_non_interactive = tools
            .call(
                "mobile_get_ui_tree",
                json!({"device_id": "emulator-5554", "include_non_interactive": true}),
            )
            .await
            .unwrap();
        let text_ni = result_non_interactive.content[0].text();
        assert!(text_ni.contains("FrameLayout"), "{text_ni}");
        assert_eq!(tools.ref_cache().refs("emulator-5554").len(), 1);
    }

    #[tokio::test]
    async fn screenshot_returns_base64_image_and_rejects_zero_max_dimension() {
        let android = Arc::new(MockDriver {
            png: sample_png(400, 300),
            screen_size: Some((400, 300)),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);
        tools.ref_cache().insert(
            "emulator-5554",
            &[(1, Rect { x1: 100, y1: 100, x2: 300, y2: 200 })],
        );
        let result = tools
            .call(
                "mobile_screenshot",
                json!({"device_id": "emulator-5554", "max_dimension": 200}),
            )
            .await
            .unwrap();
        assert!(!result.is_error, "{:?}", result.content[0]);
        match &result.content[0] {
            ToolContent::Image { data, mime_type } => {
                assert_eq!(mime_type, "image/png");
                let bytes = base64::engine::general_purpose::STANDARD.decode(data).unwrap();
                let img = image::load_from_memory(&bytes).unwrap();
                assert_eq!(img.width(), 200);
                assert_eq!(img.height(), 150);
            }
            other => panic!("expected image content, got {other:?}"),
        }

        let bad = tools
            .call(
                "mobile_screenshot",
                json!({"device_id": "emulator-5554", "max_dimension": 0}),
            )
            .await
            .unwrap();
        assert!(bad.is_error);
        assert!(bad.content[0].text().contains("max_dimension"), "{}", bad.content[0].text());
    }

    #[tokio::test]
    async fn get_logs_forwards_filter_level_and_tail() {
        let android = Arc::new(MockDriver {
            logs: "W/foo: warn".to_string(),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);
        let result = tools
            .call(
                "mobile_get_logs",
                json!({
                    "device_id": "emulator-5554",
                    "package_filter": "com.example.app",
                    "level": "warn",
                    "tail_lines": 7
                }),
            )
            .await
            .unwrap();
        assert!(!result.is_error);
        assert_eq!(result.content[0].text(), "W/foo: warn");
        let calls = android.calls();
        assert!(
            calls.iter().any(|c| c == "get_logs:emulator-5554:Some(\"com.example.app\"):Warn:7"),
            "{calls:?}"
        );
    }

    #[tokio::test]
    async fn ios_uuid_routes_to_ios_driver_and_android_serial_to_android() {
        let android = Arc::new(MockDriver {
            logs: "android logs".to_string(),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver {
            logs: "ios logs".to_string(),
            ..Default::default()
        });
        let (tools, android, ios) = tools_with(android, ios);

        let r1 = tools
            .call(
                "mobile_get_logs",
                json!({"device_id": "AAAAAAA0-0000-0000-0000-000000000001"}),
            )
            .await
            .unwrap();
        assert_eq!(r1.content[0].text(), "ios logs");
        assert!(ios.calls().iter().any(|c| c.starts_with("get_logs:AAAAAAA0")));
        assert!(android.calls().is_empty());

        let r2 = tools
            .call(
                "mobile_get_logs",
                json!({"device_id": "emulator-5554"}),
            )
            .await
            .unwrap();
        assert_eq!(r2.content[0].text(), "android logs");
        assert!(android.calls().iter().any(|c| c.starts_with("get_logs:emulator-5554")));
    }

    #[test]
    fn is_ios_device_matches_only_uuid_shapes() {
        assert!(is_ios_device("AAAAAAA0-0000-0000-0000-000000000001"));
        assert!(is_ios_device("aaaaaaaa-0000-0000-0000-000000000001"));
        assert!(!is_ios_device("emulator-5554"));
        assert!(!is_ios_device("192.168.1.5:5555"));
        assert!(!is_ios_device("AAAAAAA0-0000-0000-0000-00000000000")); // too short
        assert!(!is_ios_device("ZZZZZZZZ-0000-0000-0000-000000000001")); // non-hex
    }

    #[tokio::test]
    async fn unknown_tool_returns_none_and_bad_args_return_tool_error() {
        let android = Arc::new(MockDriver::default());
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let none = tools.call("nope", json!({})).await;
        assert!(none.is_none());

        let bad = tools.call("mobile_get_ui_tree", json!({})).await.unwrap();
        assert!(bad.is_error);
        assert!(bad.content[0].text().contains("invalid arguments"), "{}", bad.content[0].text());
    }
}
