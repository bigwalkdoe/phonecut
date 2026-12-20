use anyhow::{bail, Context, Result};
use base64::Engine as _;
use schemars::JsonSchema;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

use crate::config::Config;
use crate::driver::{
    AppAction, DeviceKey, DriverManager, DynDeviceDriver, LogLevel, SwipeDirection,
};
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

impl ToolContent {}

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
            content: vec![ToolContent::Image {
                data,
                mime_type: "image/png".to_string(),
            }],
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

pub struct ToolExecutor {
    config: Config,
    manager: DriverManager,
    ref_cache: RefCache,
}

impl ToolExecutor {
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
            manager: DriverManager::new(android, ios),
            ref_cache: RefCache::new(),
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn ref_cache(&self) -> &RefCache {
        &self.ref_cache
    }

    pub fn load_refs(&self, device_id: &str, refs: &[(u32, crate::driver::Rect)]) {
        self.ref_cache.insert(device_id, refs);
    }

    pub fn list_tools() -> Value {
        json!({ "tools": tool_definitions() })
    }

    pub async fn call(&self, name: &str, args: Value) -> Option<ToolResult> {
        let result = match name {
            "mobile_list_devices" => Some(self.handle_list_devices(args).await),
            "mobile_app_control" => Some(self.handle_app_control(args).await),
            "mobile_get_ui_tree" => Some(self.handle_get_ui_tree(args).await),
            "mobile_screenshot" => Some(self.handle_screenshot(args).await),
            "mobile_get_logs" => Some(self.handle_get_logs(args).await),
            "mobile_tap" => Some(self.handle_tap(args).await),
            "mobile_input_text" => Some(self.handle_input_text(args).await),
            "mobile_swipe_or_key" => Some(self.handle_swipe_or_key(args).await),
            "mobile_stay_awake" => Some(self.handle_stay_awake(args).await),
            "mobile_capture_frames" => Some(self.handle_capture_frames(args).await),
            _ => None,
        };
        result.map(|r| match r {
            Ok(v) => v,
            Err(e) => ToolResult::error(format!("{e:#}")),
        })
    }

    fn driver_for(&self, device_id: &str) -> &dyn DynDeviceDriver {
        self.manager.driver_for(device_id)
    }

    async fn resolve_device(&self, device_id: Option<&str>) -> Result<String> {
        self.manager.resolve(device_id).await
    }

    async fn settle(&self) {
        if self.config.settle_ms > 0 {
            tokio::time::sleep(Duration::from_millis(self.config.settle_ms)).await;
        }
    }

    async fn handle_list_devices(&self, args: Value) -> Result<ToolResult> {
        let _args: ListDevicesArgs = parse_args(args)?;
        let (android, ios) = tokio::join!(
            self.manager.android().list_devices(),
            self.manager.ios().list_devices()
        );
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
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        let driver = self.driver_for(&device_id);
        let (foreground, root) = driver.dump_ui_tree(&device_id).await?;
        let (w, h) = driver.screen_size(&device_id).await?;
        let pruned = prune_tree_opts(root, w, h, args.include_non_interactive);
        self.ref_cache.insert(&device_id, &pruned.refs);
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
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        let driver = self.driver_for(&device_id);
        let screen_size = driver.screen_size(&device_id).await?;
        let png = driver.screenshot_png(&device_id).await?;
        let refs = self.ref_cache.refs(&device_id);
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
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        let driver = self.driver_for(&device_id);
        let logs = driver
            .get_logs(
                &device_id,
                args.package_filter.as_deref(),
                args.level.into(),
                args.tail_lines,
            )
            .await?;
        Ok(ToolResult::text(logs))
    }

    async fn handle_app_control(&self, args: Value) -> Result<ToolResult> {
        let args: AppControlArgs = parse_args(args)?;
        let action: AppAction = args.action.into();
        self.config.check_package(&args.target)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        let driver = self.driver_for(&device_id);
        let output = driver.app_control(&device_id, action, &args.target).await?;
        self.settle().await;
        let text = output.trim();
        if text.is_empty() {
            Ok(ToolResult::text("ok"))
        } else {
            Ok(ToolResult::text(text.to_string()))
        }
    }

    async fn handle_stay_awake(&self, args: Value) -> Result<ToolResult> {
        let args: StayAwakeArgs = parse_args(args)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        self.driver_for(&device_id)
            .set_stay_awake(&device_id, args.enabled)
            .await?;
        let text = if args.enabled {
            "Screen will stay awake while powered"
        } else {
            "Screen sleep behavior restored"
        };
        Ok(ToolResult::text(text))
    }

    async fn handle_capture_frames(&self, args: Value) -> Result<ToolResult> {
        let args: CaptureFramesArgs = parse_args(args)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        let driver = self.driver_for(&device_id);
        let screen_size = driver.screen_size(&device_id).await?;
        let fps = args.fps.clamp(1, 10);
        let count = (args.duration_seconds.max(1) * fps).min(60) as usize;
        let interval = Duration::from_millis(u64::from(1000 / fps));

        // Frame k starts at k*interval, sleeping only the remainder after the
        // previous capture, and each frame's host-side encode runs off the
        // capture loop so it overlaps with the next screenshot instead of
        // stacking a full interval on top of capture+encode time.
        let start = tokio::time::Instant::now();
        let mut encoders: Vec<tokio::task::JoinHandle<Result<String>>> = Vec::with_capacity(count);
        for index in 0..count {
            tokio::time::sleep_until(start + interval * index as u32).await;
            let png = driver.screenshot_png(&device_id).await?;
            let max_dimension = args.max_dimension;
            encoders.push(tokio::task::spawn_blocking(move || {
                let frame = vision::annotate(&png, &[], screen_size, max_dimension, false)?;
                Ok(base64::engine::general_purpose::STANDARD.encode(frame))
            }));
        }

        let mut content = Vec::with_capacity(count);
        for handle in encoders {
            let data = handle.await.context("encoding captured frame")??;
            content.push(ToolContent::Image {
                data,
                mime_type: "image/png".to_string(),
            });
        }
        Ok(ToolResult {
            content,
            is_error: false,
        })
    }

    async fn handle_tap(&self, args: Value) -> Result<ToolResult> {
        let args: TapArgs = parse_args(args)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        let (x, y) = if let Some(ref_id) = args.ref_id {
            let rect = self.ref_cache.get(&device_id, ref_id).ok_or_else(|| {
                anyhow::anyhow!(
                    "unknown ref_id {ref_id} for device {device_id}; call mobile_get_ui_tree first"
                )
            })?;
            rect.center()
        } else {
            match (args.x, args.y) {
                (Some(x), Some(y)) => (x, y),
                _ => bail!("provide ref_id or both x and y"),
            }
        };
        let driver = self.driver_for(&device_id);
        driver.tap(&device_id, x, y, args.long_press).await?;
        self.settle().await;
        let text = if args.long_press {
            format!("Long-pressed at ({x}, {y})")
        } else {
            format!("Tapped at ({x}, {y})")
        };
        Ok(ToolResult::text(text))
    }

    async fn handle_input_text(&self, args: Value) -> Result<ToolResult> {
        let args: InputTextArgs = parse_args(args)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        if let Some(ref_id) = args.ref_id {
            let rect = self.ref_cache.get(&device_id, ref_id).ok_or_else(|| {
                anyhow::anyhow!(
                    "unknown ref_id {ref_id} for device {device_id}; call mobile_get_ui_tree first"
                )
            })?;
            let (x, y) = rect.center();
            let driver = self.driver_for(&device_id);
            driver.tap(&device_id, x, y, false).await?;
            if self.config.focus_ms > 0 {
                tokio::time::sleep(Duration::from_millis(self.config.focus_ms)).await;
            }
        }
        let driver = self.driver_for(&device_id);
        driver
            .input_text(&device_id, &args.text, args.submit)
            .await?;
        self.settle().await;
        Ok(ToolResult::text("Text entered"))
    }

    async fn handle_swipe_or_key(&self, args: Value) -> Result<ToolResult> {
        let args: SwipeOrKeyArgs = parse_args(args)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        let driver = self.driver_for(&device_id);
        let text = match (args.direction, args.key) {
            (Some(direction), None) => {
                let name = direction.as_name();
                driver
                    .swipe(&device_id, direction.into(), self.config.swipe_ms)
                    .await?;
                format!("Swiped {name}")
            }
            (None, Some(key)) => {
                let name = key.as_name();
                driver.press_key(&device_id, key.into()).await?;
                format!("Pressed {name}")
            }
            _ => bail!("provide exactly one of direction or key"),
        };
        self.settle().await;
        Ok(ToolResult::text(text))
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
            name: "mobile_app_control",
            description: "Launch, stop, clear data, or open a deeplink on a device.",
            input_schema: schema_for::<AppControlArgs>(),
        },
        ToolDefinition {
            name: "mobile_get_ui_tree",
            description: "Dump the current UI tree for a device and refresh ref IDs.",
            input_schema: schema_for::<GetUiTreeArgs>(),
        },
        ToolDefinition {
            name: "mobile_screenshot",
            description:
                "Capture a device screenshot as PNG, optionally annotated with ref labels.",
            input_schema: schema_for::<ScreenshotArgs>(),
        },
        ToolDefinition {
            name: "mobile_get_logs",
            description: "Read recent device logs, optionally filtered by package and level.",
            input_schema: schema_for::<LogsArgs>(),
        },
        ToolDefinition {
            name: "mobile_tap",
            description: "Tap a UI element by ref_id or screen coordinates.",
            input_schema: schema_for::<TapArgs>(),
        },
        ToolDefinition {
            name: "mobile_input_text",
            description: "Type text into a device, optionally focusing a ref first.",
            input_schema: schema_for::<InputTextArgs>(),
        },
        ToolDefinition {
            name: "mobile_swipe_or_key",
            description: "Swipe in a direction or press a device key.",
            input_schema: schema_for::<SwipeOrKeyArgs>(),
        },
        ToolDefinition {
            name: "mobile_stay_awake",
            description:
                "Keep the device screen awake while it is powered, or restore normal sleep.",
            input_schema: schema_for::<StayAwakeArgs>(),
        },
        ToolDefinition {
            name: "mobile_capture_frames",
            description:
                "Capture a short burst of screenshots as a frame sequence (poor man's video for display-only content).",
            input_schema: schema_for::<CaptureFramesArgs>(),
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
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub include_non_interactive: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScreenshotArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default = "default_max_dimension")]
    pub max_dimension: u32,
    #[serde(default = "default_true")]
    pub annotate_refs: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LogsArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub package_filter: Option<String>,
    #[serde(default = "default_level")]
    pub level: LogLevelArg,
    #[serde(default = "default_tail_lines")]
    pub tail_lines: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AppActionArg {
    Launch,
    Stop,
    ClearData,
    OpenDeeplink,
}

impl From<AppActionArg> for AppAction {
    fn from(value: AppActionArg) -> Self {
        match value {
            AppActionArg::Launch => AppAction::Launch,
            AppActionArg::Stop => AppAction::Stop,
            AppActionArg::ClearData => AppAction::ClearData,
            AppActionArg::OpenDeeplink => AppAction::OpenDeeplink,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AppControlArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    pub action: AppActionArg,
    pub target: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct StayAwakeArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CaptureFramesArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    /// How many seconds to capture for.
    #[serde(default = "default_frame_seconds")]
    pub duration_seconds: u32,
    /// Frames per second, clamped to 1..=10.
    #[serde(default = "default_frame_fps")]
    pub fps: u32,
    #[serde(default = "default_max_dimension")]
    pub max_dimension: u32,
}

fn default_frame_seconds() -> u32 {
    3
}

fn default_frame_fps() -> u32 {
    2
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TapArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    #[schemars(default)]
    pub ref_id: Option<u32>,
    #[serde(default)]
    #[schemars(default)]
    pub x: Option<i32>,
    #[serde(default)]
    #[schemars(default)]
    pub y: Option<i32>,
    #[serde(default)]
    #[schemars(default)]
    pub long_press: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct InputTextArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    #[schemars(default)]
    pub ref_id: Option<u32>,
    pub text: String,
    #[serde(default)]
    #[schemars(default)]
    pub submit: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SwipeDirectionArg {
    Up,
    Down,
    Left,
    Right,
}

impl From<SwipeDirectionArg> for SwipeDirection {
    fn from(value: SwipeDirectionArg) -> Self {
        match value {
            SwipeDirectionArg::Up => SwipeDirection::Up,
            SwipeDirectionArg::Down => SwipeDirection::Down,
            SwipeDirectionArg::Left => SwipeDirection::Left,
            SwipeDirectionArg::Right => SwipeDirection::Right,
        }
    }
}

impl SwipeDirectionArg {
    fn as_name(self) -> &'static str {
        match self {
            SwipeDirectionArg::Up => "up",
            SwipeDirectionArg::Down => "down",
            SwipeDirectionArg::Left => "left",
            SwipeDirectionArg::Right => "right",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DeviceKeyArg {
    Back,
    Home,
    Enter,
}

impl From<DeviceKeyArg> for DeviceKey {
    fn from(value: DeviceKeyArg) -> Self {
        match value {
            DeviceKeyArg::Back => DeviceKey::Back,
            DeviceKeyArg::Home => DeviceKey::Home,
            DeviceKeyArg::Enter => DeviceKey::Enter,
        }
    }
}

impl DeviceKeyArg {
    fn as_name(self) -> &'static str {
        match self {
            DeviceKeyArg::Back => "back",
            DeviceKeyArg::Home => "home",
            DeviceKeyArg::Enter => "enter",
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SwipeOrKeyArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    #[schemars(default)]
    pub direction: Option<SwipeDirectionArg>,
    #[serde(default)]
    #[schemars(default)]
    pub key: Option<DeviceKeyArg>,
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::driver::{AppAction, DeviceInfo, DeviceKey, Platform, Rect, SwipeDirection};
    use std::sync::atomic::{AtomicU32, Ordering};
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
            password: false,
            visible: true,
            bounds: Rect {
                x1: 0,
                y1: 0,
                x2: 400,
                y2: 300,
            },
            children: vec![crate::driver::RawUiNode {
                class_name: "android.widget.Button".to_string(),
                resource_id: None,
                text: Some("Save".to_string()),
                content_desc: None,
                clickable: true,
                enabled: true,
                focused: false,
                checked: None,
                password: false,
                visible: true,
                bounds: Rect {
                    x1: 100,
                    y1: 100,
                    x2: 300,
                    y2: 200,
                },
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

    /// A 4x4 solid PNG whose red channel encodes `value`, for ordering checks.
    pub fn sample_png_with_pixel(value: u8) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([value, 0, 0, 255]));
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
        pub png_delay_ms: u64,
        pub vary_png: bool,
        pub png_counter: AtomicU32,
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
                png_delay_ms: 0,
                vary_png: false,
                png_counter: AtomicU32::new(0),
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
            duration_ms: u64,
        ) -> anyhow::Result<()> {
            self.record(format!("swipe:{device_id}:{direction:?}:{duration_ms}"));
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

        async fn set_stay_awake(&self, device_id: &str, enabled: bool) -> anyhow::Result<()> {
            self.record(format!("set_stay_awake:{device_id}:{enabled}"));
            Ok(())
        }

        async fn screenshot_png(&self, device_id: &str) -> anyhow::Result<Vec<u8>> {
            if self.png_delay_ms > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(self.png_delay_ms)).await;
            }
            self.record(format!("screenshot_png:{device_id}"));
            if self.vary_png {
                let value = self.png_counter.fetch_add(1, Ordering::Relaxed) as u8;
                Ok(sample_png_with_pixel(value))
            } else {
                Ok(self.png.clone())
            }
        }

        async fn foreground_package(&self, device_id: &str) -> anyhow::Result<String> {
            self.record(format!("foreground_package:{device_id}"));
            Ok(self.foreground.clone())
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
    use crate::driver::{is_ios_device, DeviceInfo, Platform, Rect};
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
    ) -> (ToolExecutor, Arc<MockDriver>, Arc<MockDriver>) {
        let tools = ToolExecutor::with_drivers(
            Config::default(),
            android.clone() as Arc<dyn DynDeviceDriver>,
            ios.clone() as Arc<dyn DynDeviceDriver>,
        );
        (tools, android, ios)
    }

    fn tools_with_devices(
        android_devices: Vec<DeviceInfo>,
        ios_devices: Vec<DeviceInfo>,
    ) -> (ToolExecutor, Arc<MockDriver>, Arc<MockDriver>) {
        let android = Arc::new(MockDriver {
            devices: android_devices,
            ..Default::default()
        });
        let ios = Arc::new(MockDriver {
            devices: ios_devices,
            ..Default::default()
        });
        let tools = ToolExecutor::with_drivers(
            Config::default(),
            android.clone() as Arc<dyn DynDeviceDriver>,
            ios.clone() as Arc<dyn DynDeviceDriver>,
        );
        (tools, android, ios)
    }

    #[tokio::test]
    async fn omitted_device_id_resolves_single_android_device() {
        let (tools, android, _) =
            tools_with_devices(vec![device(Platform::Android, "emulator-5554")], vec![]);
        let result = tools
            .call("mobile_tap", json!({"x": 5, "y": 6}))
            .await
            .expect("result");
        assert!(!result.is_error);
        assert_eq!(
            android.calls(),
            vec![
                "list_devices".to_string(),
                "tap:emulator-5554:5:6:false".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn omitted_device_id_resolves_single_ios_simulator() {
        let udid = "00000000-0000-0000-0000-000000000001";
        let (tools, _, ios) = tools_with_devices(vec![], vec![device(Platform::Ios, udid)]);
        let result = tools
            .call("mobile_swipe_or_key", json!({"key": "home"}))
            .await
            .expect("result");
        assert!(!result.is_error);
        assert_eq!(
            ios.calls(),
            vec!["list_devices".to_string(), format!("press_key:{udid}:Home")]
        );
    }

    #[tokio::test]
    async fn omitted_device_id_errors_when_no_devices() {
        let (tools, _, _) = tools_with_devices(vec![], vec![]);
        let result = tools
            .call("mobile_tap", json!({"x": 1, "y": 2}))
            .await
            .expect("result");
        assert!(result.is_error);
        let text = result.content[0].text();
        assert!(text.contains("No active Android devices or booted iOS Simulators found"));
        assert!(text.contains("phonecut doctor"));
        assert!(
            text.contains("USB debugging"),
            "should hint at USB debugging: {text}"
        );
    }

    #[tokio::test]
    async fn omitted_device_id_errors_when_android_device_is_unauthorized() {
        let mut unauthorized = device(Platform::Android, "5H75BEQCNRTKLV5L");
        unauthorized.state = "unauthorized".to_string();
        let (tools, _, _) = tools_with_devices(vec![unauthorized], vec![]);
        let result = tools
            .call("mobile_tap", json!({"x": 1, "y": 2}))
            .await
            .expect("result");
        assert!(result.is_error);
        let text = result.content[0].text();
        assert!(text.contains("unauthorized"), "got: {text}");
        assert!(text.contains("5H75BEQCNRTKLV5L"), "got: {text}");
        assert!(text.contains("USB debugging"), "got: {text}");
    }

    #[tokio::test]
    async fn omitted_device_id_errors_when_multiple_devices() {
        let (tools, _, _) = tools_with_devices(
            vec![device(Platform::Android, "emulator-5554")],
            vec![device(
                Platform::Ios,
                "00000000-0000-0000-0000-000000000001",
            )],
        );
        let result = tools
            .call("mobile_tap", json!({"x": 1, "y": 2}))
            .await
            .expect("result");
        assert!(result.is_error);
        let text = result.content[0].text();
        assert!(text.contains("Multiple devices/simulators are connected"));
        assert!(text.contains("emulator-5554"));
        assert!(text.contains("00000000-0000-0000-0000-000000000001"));
    }

    #[tokio::test]
    async fn capture_frames_returns_multiple_images() {
        let android = Arc::new(MockDriver {
            devices: vec![device(Platform::Android, "emulator-5554")],
            png: sample_png(4, 4),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_capture_frames",
                json!({"duration_seconds": 1, "fps": 3}),
            )
            .await
            .expect("result");

        assert!(!result.is_error, "unexpected error: {result:?}");
        assert_eq!(result.content.len(), 3);
        assert!(result
            .content
            .iter()
            .all(|c| matches!(c, ToolContent::Image { .. })));
        let calls = android.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|c| *c == "screenshot_png:emulator-5554")
                .count(),
            3
        );
    }

    #[tokio::test]
    async fn capture_frames_pace_against_the_schedule_not_capture_time() {
        let android = Arc::new(MockDriver {
            devices: vec![device(Platform::Android, "emulator-5554")],
            png: sample_png(4, 4),
            png_delay_ms: 150,
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let start = std::time::Instant::now();
        let result = tools
            .call(
                "mobile_capture_frames",
                json!({"device_id": "emulator-5554", "duration_seconds": 1, "fps": 2}),
            )
            .await
            .expect("result");
        let elapsed = start.elapsed();

        assert!(!result.is_error, "unexpected error: {result:?}");
        assert_eq!(result.content.len(), 2);
        // Two frames at 2fps sit on a 500ms schedule; each capture costs
        // 150ms, so the burst should finish near 650ms. The old
        // capture-then-sleep(full interval) loop took 150+500+150 = 800ms.
        assert!(
            elapsed >= std::time::Duration::from_millis(645),
            "frames must not run faster than the schedule: {elapsed:?}"
        );
        assert!(
            elapsed < std::time::Duration::from_millis(790),
            "inter-frame sleep must be deadline-based, not on top of capture time: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn capture_frames_encode_off_thread_and_preserve_order() {
        let android = Arc::new(MockDriver {
            devices: vec![device(Platform::Android, "emulator-5554")],
            vary_png: true,
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_capture_frames",
                json!({"device_id": "emulator-5554", "duration_seconds": 1, "fps": 5}),
            )
            .await
            .expect("result");

        assert!(!result.is_error, "unexpected error: {result:?}");
        assert_eq!(result.content.len(), 5);
        for (index, content) in result.content.iter().enumerate() {
            let ToolContent::Image { data, .. } = content else {
                panic!("expected image content at index {index}, got {content:?}");
            };
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data)
                .expect("valid base64");
            let frame = image::load_from_memory(&bytes)
                .expect("valid png")
                .to_rgba8();
            assert_eq!(
                frame.get_pixel(0, 0).0[0],
                index as u8,
                "frame {index} arrived out of order"
            );
        }
    }

    #[tokio::test]
    async fn stay_awake_tool_calls_driver() {
        let (tools, android, _) =
            tools_with_devices(vec![device(Platform::Android, "emulator-5554")], vec![]);
        let result = tools
            .call("mobile_stay_awake", json!({"enabled": true}))
            .await
            .expect("result");
        assert!(!result.is_error, "unexpected error: {result:?}");
        assert_eq!(
            android.calls(),
            vec![
                "list_devices".to_string(),
                "set_stay_awake:emulator-5554:true".to_string()
            ]
        );
    }

    #[test]
    fn tools_list_contains_read_tools_with_object_schemas() {
        let value = ToolExecutor::list_tools();
        let tools = value["tools"].as_array().expect("tools array");
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            vec![
                "mobile_list_devices",
                "mobile_app_control",
                "mobile_get_ui_tree",
                "mobile_screenshot",
                "mobile_get_logs",
                "mobile_tap",
                "mobile_input_text",
                "mobile_swipe_or_key",
                "mobile_stay_awake",
                "mobile_capture_frames",
            ]
        );
        for t in tools {
            let desc = t["description"].as_str().unwrap();
            assert!(!desc.is_empty(), "description must be non-empty");
            assert_eq!(t["inputSchema"]["type"].as_str().unwrap(), "object");
        }
        let screenshot = tools
            .iter()
            .find(|t| t["name"] == "mobile_screenshot")
            .unwrap();
        assert!(screenshot["inputSchema"]["properties"]["max_dimension"].is_object());
        assert!(screenshot["inputSchema"]["properties"]["annotate_refs"].is_object());
        let tree = tools
            .iter()
            .find(|t| t["name"] == "mobile_get_ui_tree")
            .unwrap();
        let required = tree["inputSchema"]["required"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        assert!(
            !required.iter().any(|v| v == "device_id"),
            "device_id must be optional so it can be auto-resolved"
        );
        assert!(tree["inputSchema"]["properties"]["device_id"].is_object());
        let tap = tools.iter().find(|t| t["name"] == "mobile_tap").unwrap();
        assert!(tap["inputSchema"]["properties"]["ref_id"].is_object());
        assert!(tap["inputSchema"]["properties"]["x"].is_object());
        assert!(tap["inputSchema"]["properties"]["y"].is_object());
        assert!(tap["inputSchema"]["properties"]["long_press"].is_object());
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
        assert!(
            text.starts_with("Foreground: com.example.app/.MainActivity\n"),
            "{text}"
        );
        assert!(text.contains("- [1] android.widget.Button"), "{text}");
        assert_eq!(
            tools.ref_cache().refs("emulator-5554"),
            vec![(
                1,
                Rect {
                    x1: 100,
                    y1: 100,
                    x2: 300,
                    y2: 200
                }
            )]
        );
        let calls = android.calls();
        assert!(
            calls.iter().any(|c| c == "dump_ui_tree:emulator-5554"),
            "{calls:?}"
        );
        assert!(
            calls.iter().any(|c| c == "screen_size:emulator-5554"),
            "{calls:?}"
        );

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
            &[(
                1,
                Rect {
                    x1: 100,
                    y1: 100,
                    x2: 300,
                    y2: 200,
                },
            )],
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
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .unwrap();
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
        assert!(
            bad.content[0].text().contains("max_dimension"),
            "{}",
            bad.content[0].text()
        );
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
            calls
                .iter()
                .any(|c| c == "get_logs:emulator-5554:Some(\"com.example.app\"):Warn:7"),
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
        assert!(ios
            .calls()
            .iter()
            .any(|c| c.starts_with("get_logs:AAAAAAA0")));
        assert!(android.calls().is_empty());

        let r2 = tools
            .call("mobile_get_logs", json!({"device_id": "emulator-5554"}))
            .await
            .unwrap();
        assert_eq!(r2.content[0].text(), "android logs");
        assert!(android
            .calls()
            .iter()
            .any(|c| c.starts_with("get_logs:emulator-5554")));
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
    async fn app_control_enforces_guardrails_before_calling_driver() {
        let android = Arc::new(MockDriver {
            app_output: "Events: 1".to_string(),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let config = Config {
            settle_ms: 0,
            allow_packages: vec!["com.example.*".to_string()],
            deny_packages: vec!["com.evil.*".to_string()],
            ..Config::default()
        };
        let tools = ToolExecutor::with_drivers(config, android.clone(), ios);

        let denied = tools
            .call(
                "mobile_app_control",
                json!({"device_id":"emulator-5554","action":"launch","target":"com.evil.app"}),
            )
            .await
            .unwrap();
        assert!(denied.is_error);
        assert!(
            denied.content[0]
                .text()
                .contains("blocked by deny_packages"),
            "{}",
            denied.content[0].text()
        );
        assert!(android.calls().is_empty(), "{:?}", android.calls());

        let not_allowed = tools
            .call(
                "mobile_app_control",
                json!({"device_id":"emulator-5554","action":"launch","target":"com.other.app"}),
            )
            .await
            .unwrap();
        assert!(not_allowed.is_error);
        assert!(
            not_allowed.content[0]
                .text()
                .contains("not in allow_packages"),
            "{}",
            not_allowed.content[0].text()
        );
        assert!(android.calls().is_empty(), "{:?}", android.calls());

        let ok = tools
            .call(
                "mobile_app_control",
                json!({"device_id":"emulator-5554","action":"launch","target":"com.example.app"}),
            )
            .await
            .unwrap();
        assert!(!ok.is_error, "{}", ok.content[0].text());
        assert_eq!(ok.content[0].text(), "Events: 1");
        assert_eq!(
            android.calls(),
            vec!["app_control:emulator-5554:Launch:com.example.app".to_string()]
        );

        let deeplink = tools
            .call(
                "mobile_app_control",
                json!({"device_id":"emulator-5554","action":"open_deeplink","target":"https://good.example/page"}),
            )
            .await
            .unwrap();
        assert!(deeplink.is_error, "{}", deeplink.content[0].text());
        assert!(
            deeplink.content[0].text().contains("not in allow_packages"),
            "{}",
            deeplink.content[0].text()
        );
        assert!(
            !android.calls().iter().any(|c| c.contains("OpenDeeplink")),
            "{:?}",
            android.calls()
        );
    }

    #[tokio::test]
    async fn app_control_open_deeplink_works_when_allow_is_empty() {
        let android = Arc::new(MockDriver::default());
        let ios = Arc::new(MockDriver::default());
        let tools = ToolExecutor::with_drivers(Config::default(), android.clone(), ios);

        let deeplink = tools
            .call(
                "mobile_app_control",
                json!({"device_id":"emulator-5554","action":"open_deeplink","target":"https://good.example/page"}),
            )
            .await
            .unwrap();
        assert!(!deeplink.is_error, "{}", deeplink.content[0].text());
        assert!(android.calls().iter().any(|c| c.contains("OpenDeeplink")));
    }

    #[tokio::test]
    async fn tap_resolves_cached_ref_center_and_explicit_coords() {
        let android = Arc::new(MockDriver::default());
        let ios = Arc::new(MockDriver::default());
        let config = Config {
            settle_ms: 0,
            ..Config::default()
        };
        let tools = ToolExecutor::with_drivers(config, android.clone(), ios);
        tools.ref_cache().insert(
            "emulator-5554",
            &[(
                1,
                Rect {
                    x1: 100,
                    y1: 100,
                    x2: 300,
                    y2: 200,
                },
            )],
        );

        let by_ref = tools
            .call(
                "mobile_tap",
                json!({"device_id":"emulator-5554","ref_id":1}),
            )
            .await
            .unwrap();
        assert!(!by_ref.is_error, "{}", by_ref.content[0].text());
        assert!(
            by_ref.content[0].text().contains("Tapped at (200, 150)"),
            "{}",
            by_ref.content[0].text()
        );
        assert_eq!(
            android.calls(),
            vec!["tap:emulator-5554:200:150:false".to_string()]
        );

        let explicit = tools
            .call(
                "mobile_tap",
                json!({"device_id":"emulator-5554","x":5,"y":6,"long_press":true}),
            )
            .await
            .unwrap();
        assert!(!explicit.is_error, "{}", explicit.content[0].text());
        assert_eq!(explicit.content[0].text(), "Long-pressed at (5, 6)");
        let calls = android.calls();
        assert_eq!(calls.last().unwrap(), "tap:emulator-5554:5:6:true");
    }

    #[tokio::test]
    async fn tap_unknown_ref_and_missing_coordinates_error() {
        let android = Arc::new(MockDriver::default());
        let ios = Arc::new(MockDriver::default());
        let config = Config {
            settle_ms: 0,
            ..Config::default()
        };
        let tools = ToolExecutor::with_drivers(config, android.clone(), ios);

        let unknown = tools
            .call(
                "mobile_tap",
                json!({"device_id":"emulator-5554","ref_id":99}),
            )
            .await
            .unwrap();
        assert!(unknown.is_error);
        assert!(
            unknown.content[0].text().contains("unknown ref_id 99"),
            "{}",
            unknown.content[0].text()
        );
        assert!(android.calls().is_empty(), "{:?}", android.calls());

        let x_only = tools
            .call("mobile_tap", json!({"device_id":"emulator-5554","x":1}))
            .await
            .unwrap();
        assert!(x_only.is_error);
        assert!(
            x_only.content[0]
                .text()
                .contains("provide ref_id or both x and y"),
            "{}",
            x_only.content[0].text()
        );
        assert!(android.calls().is_empty(), "{:?}", android.calls());

        let neither = tools
            .call("mobile_tap", json!({"device_id":"emulator-5554"}))
            .await
            .unwrap();
        assert!(neither.is_error);
        assert!(
            neither.content[0]
                .text()
                .contains("provide ref_id or both x and y"),
            "{}",
            neither.content[0].text()
        );
        assert!(android.calls().is_empty(), "{:?}", android.calls());
    }

    #[tokio::test]
    async fn input_text_taps_ref_then_types_with_focus_delay() {
        let android = Arc::new(MockDriver::default());
        let ios = Arc::new(MockDriver::default());
        let config = Config {
            settle_ms: 0,
            focus_ms: 25,
            ..Config::default()
        };
        let tools = ToolExecutor::with_drivers(config, android.clone(), ios);
        tools.ref_cache().insert(
            "emulator-5554",
            &[(
                1,
                Rect {
                    x1: 100,
                    y1: 100,
                    x2: 300,
                    y2: 200,
                },
            )],
        );

        let start = std::time::Instant::now();
        let result = tools
            .call(
                "mobile_input_text",
                json!({"device_id":"emulator-5554","ref_id":1,"text":"hi","submit":true}),
            )
            .await
            .unwrap();
        let elapsed = start.elapsed();
        assert!(!result.is_error, "{}", result.content[0].text());
        assert!(
            elapsed >= std::time::Duration::from_millis(25),
            "expected >=25ms configured focus delay, got {elapsed:?}"
        );
        assert_eq!(
            android.calls(),
            vec![
                "tap:emulator-5554:200:150:false".to_string(),
                "input_text:emulator-5554:hi:true".to_string(),
            ]
        );

        let no_ref = tools
            .call(
                "mobile_input_text",
                json!({"device_id":"emulator-5554","text":"hi","submit":true}),
            )
            .await
            .unwrap();
        assert!(!no_ref.is_error, "{}", no_ref.content[0].text());
        let calls = android.calls();
        assert_eq!(calls.last().unwrap(), "input_text:emulator-5554:hi:true");
        // no extra tap for the no-ref call
        assert_eq!(calls.len(), 3);

        let unknown = tools
            .call(
                "mobile_input_text",
                json!({"device_id":"emulator-5554","ref_id":99,"text":"hi"}),
            )
            .await
            .unwrap();
        assert!(unknown.is_error);
        assert!(
            unknown.content[0].text().contains("unknown ref_id 99"),
            "{}",
            unknown.content[0].text()
        );
        assert_eq!(android.calls().len(), 3, "no calls on unknown ref");
    }

    #[tokio::test]
    async fn swipe_or_key_dispatches_exclusively() {
        let android = Arc::new(MockDriver::default());
        let ios = Arc::new(MockDriver::default());
        let config = Config {
            settle_ms: 0,
            swipe_ms: 350,
            ..Config::default()
        };
        let tools = ToolExecutor::with_drivers(config, android.clone(), ios);

        let up = tools
            .call(
                "mobile_swipe_or_key",
                json!({"device_id":"emulator-5554","direction":"up"}),
            )
            .await
            .unwrap();
        assert!(!up.is_error, "{}", up.content[0].text());
        assert_eq!(up.content[0].text(), "Swiped up");
        assert_eq!(
            android.calls(),
            vec!["swipe:emulator-5554:Up:350".to_string()]
        );

        let back = tools
            .call(
                "mobile_swipe_or_key",
                json!({"device_id":"emulator-5554","key":"back"}),
            )
            .await
            .unwrap();
        assert!(!back.is_error, "{}", back.content[0].text());
        assert_eq!(back.content[0].text(), "Pressed back");
        let calls = android.calls();
        assert_eq!(calls.last().unwrap(), "press_key:emulator-5554:Back");

        // mapping coverage
        for (dir, expected) in [("down", "Down"), ("left", "Left"), ("right", "Right")] {
            let r = tools
                .call(
                    "mobile_swipe_or_key",
                    json!({"device_id":"emulator-5554","direction":dir}),
                )
                .await
                .unwrap();
            assert_eq!(r.content[0].text(), format!("Swiped {dir}"));
            assert!(android
                .calls()
                .last()
                .unwrap()
                .ends_with(&format!("{expected}:350")));
        }
        for (key, expected) in [("home", "Home"), ("enter", "Enter")] {
            let r = tools
                .call(
                    "mobile_swipe_or_key",
                    json!({"device_id":"emulator-5554","key":key}),
                )
                .await
                .unwrap();
            assert_eq!(r.content[0].text(), format!("Pressed {key}"));
            assert!(android.calls().last().unwrap().ends_with(expected));
        }

        let calls_before = android.calls().len();
        let both = tools
            .call(
                "mobile_swipe_or_key",
                json!({"device_id":"emulator-5554","direction":"up","key":"back"}),
            )
            .await
            .unwrap();
        assert!(both.is_error);
        assert!(
            both.content[0].text().contains("exactly one"),
            "{}",
            both.content[0].text()
        );
        assert_eq!(android.calls().len(), calls_before);

        let neither = tools
            .call("mobile_swipe_or_key", json!({"device_id":"emulator-5554"}))
            .await
            .unwrap();
        assert!(neither.is_error);
        assert!(
            neither.content[0].text().contains("exactly one"),
            "{}",
            neither.content[0].text()
        );
        assert_eq!(android.calls().len(), calls_before);
    }

    #[tokio::test]
    async fn action_tools_wait_configured_settle_ms() {
        let android = Arc::new(MockDriver {
            app_output: "ok".to_string(),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let config = Config {
            settle_ms: 20,
            ..Config::default()
        };
        let tools = ToolExecutor::with_drivers(config, android.clone(), ios);

        let start = std::time::Instant::now();
        let r = tools
            .call(
                "mobile_app_control",
                json!({"device_id":"emulator-5554","action":"launch","target":"com.example.app"}),
            )
            .await
            .unwrap();
        assert!(!r.is_error, "{}", r.content[0].text());
        assert!(start.elapsed() >= std::time::Duration::from_millis(20));

        let start = std::time::Instant::now();
        let r = tools
            .call(
                "mobile_tap",
                json!({"device_id":"emulator-5554","x":1,"y":2}),
            )
            .await
            .unwrap();
        assert!(!r.is_error, "{}", r.content[0].text());
        assert!(start.elapsed() >= std::time::Duration::from_millis(20));

        let start = std::time::Instant::now();
        let r = tools
            .call(
                "mobile_input_text",
                json!({"device_id":"emulator-5554","text":"hi"}),
            )
            .await
            .unwrap();
        assert!(!r.is_error, "{}", r.content[0].text());
        assert!(start.elapsed() >= std::time::Duration::from_millis(20));

        let start = std::time::Instant::now();
        let r = tools
            .call(
                "mobile_swipe_or_key",
                json!({"device_id":"emulator-5554","direction":"up"}),
            )
            .await
            .unwrap();
        assert!(!r.is_error, "{}", r.content[0].text());
        assert!(start.elapsed() >= std::time::Duration::from_millis(20));
    }

    #[tokio::test]
    async fn unknown_tool_returns_none_and_bad_args_return_tool_error() {
        let android = Arc::new(MockDriver::default());
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let none = tools.call("nope", json!({})).await;
        assert!(none.is_none());

        let bad = tools
            .call("mobile_get_ui_tree", json!({"device_id": 5}))
            .await
            .unwrap();
        assert!(bad.is_error);
        assert!(
            bad.content[0].text().contains("invalid arguments"),
            "{}",
            bad.content[0].text()
        );
    }
}
