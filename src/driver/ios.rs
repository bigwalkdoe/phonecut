use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail, Context, Result};
use tokio::process::Command;

use crate::driver::android::filter_logs;
use crate::driver::sweep_coords;
use crate::driver::{
    AppAction, DeviceDriver, DeviceInfo, DeviceKey, LogLevel, RawUiNode, SwipeDirection, UiTreeDump,
};
use crate::pruner::ios_json::parse_idb_json;

use image::GenericImageView;

#[derive(Debug, Clone)]
pub struct IosDriver {
    simctl: PathBuf,
    simctl_prefix: Vec<String>,
    idb: PathBuf,
    screen_sizes: Arc<Mutex<HashMap<String, (i32, i32)>>>,
}

impl Default for IosDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl IosDriver {
    pub fn new() -> Self {
        Self {
            simctl: PathBuf::from("xcrun"),
            simctl_prefix: vec!["simctl".to_string()],
            idb: PathBuf::from("idb"),
            screen_sizes: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn with_tools(simctl: impl Into<PathBuf>, idb: impl Into<PathBuf>) -> Self {
        Self {
            simctl: simctl.into(),
            simctl_prefix: Vec::new(),
            idb: idb.into(),
            screen_sizes: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn cached_screen_size(&self, device_id: &str) -> Option<(i32, i32)> {
        self.screen_sizes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(device_id)
            .copied()
    }

    fn cache_screen_size(&self, device_id: &str, size: (i32, i32)) {
        self.screen_sizes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(device_id.to_string(), size);
    }

    async fn run(&self, tool: &PathBuf, args: &[&str]) -> Result<std::process::Output> {
        Command::new(tool)
            .args(args)
            .output()
            .await
            .with_context(|| format!("running {} {}", tool.display(), args.join(" ")))
    }

    async fn run_string(&self, tool: &PathBuf, args: &[&str]) -> Result<String> {
        let output = self.run(tool, args).await?;
        if !output.status.success() {
            bail!(
                "{} {} failed ({}): {}",
                tool.display(),
                args.join(" "),
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        }
        String::from_utf8(output.stdout).context("command stdout was not valid UTF-8")
    }

    async fn run_bytes(&self, tool: &PathBuf, args: &[&str]) -> Result<Vec<u8>> {
        let output = self.run(tool, args).await?;
        if !output.status.success() {
            bail!(
                "{} {} failed ({}): {}",
                tool.display(),
                args.join(" "),
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        }
        Ok(output.stdout)
    }

    async fn run_simctl_string(&self, args: &[&str]) -> Result<String> {
        let mut full: Vec<&str> = self.simctl_prefix.iter().map(String::as_str).collect();
        full.extend_from_slice(args);
        self.run_string(&self.simctl, &full).await
    }

    async fn run_simctl_bytes(&self, args: &[&str]) -> Result<Vec<u8>> {
        let mut full: Vec<&str> = self.simctl_prefix.iter().map(String::as_str).collect();
        full.extend_from_slice(args);
        self.run_bytes(&self.simctl, &full).await
    }
}

/// Parse `simctl list devices booted --json` output into `DeviceInfo` values.
///
/// The document is `{"devices": {"<runtime>": [ {...}, ... ]}}`; device entries
/// are read tolerantly from `identifier`/`udid`/`id`, `devicename`/`name`,
/// `state`/`availability`, and `ios`/`runtimeVersion`/`os_version`.
pub fn parse_simctl_devices(output: &str) -> Result<Vec<DeviceInfo>> {
    let value: serde_json::Value =
        serde_json::from_str(output).context("parsing simctl list devices JSON")?;
    let devices = value
        .get("devices")
        .ok_or_else(|| anyhow!("simctl output is missing the 'devices' object"))?;
    let devices = devices
        .as_object()
        .ok_or_else(|| anyhow!("simctl 'devices' must be a JSON object"))?;

    let mut parsed = Vec::new();
    for entries in devices.values() {
        let Some(entries) = entries.as_array() else {
            continue;
        };
        for entry in entries {
            let Some(entry) = entry.as_object() else {
                continue;
            };
            let Some(identifier) = first_string(entry, &["identifier", "udid", "id"]) else {
                continue;
            };
            if identifier.trim().is_empty() {
                continue;
            }
            let name =
                first_string(entry, &["devicename", "name"]).unwrap_or_else(|| identifier.clone());
            let state = first_string(entry, &["state", "availability"])
                .unwrap_or_else(|| "booted".to_string());
            let os_version =
                first_string(entry, &["ios", "runtimeVersion", "os_version"]).unwrap_or_default();
            parsed.push(DeviceInfo {
                device_id: identifier,
                platform: crate::driver::Platform::Ios,
                name,
                state,
                os_version,
            });
        }
    }
    Ok(parsed)
}

fn first_string(map: &serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|key| match map.get(*key) {
            Some(serde_json::Value::String(text)) => Some(text.clone()),
            Some(serde_json::Value::Number(number)) => Some(number.to_string()),
            Some(serde_json::Value::Bool(value)) => Some(value.to_string()),
            _ => None,
        })
        .find(|value| !value.trim().is_empty())
}

/// Derive the foreground app from the dump root when it carries an
/// identifiable bundle identifier; otherwise return an empty string.
pub(crate) fn ios_foreground(root: &RawUiNode) -> String {
    for value in [&root.resource_id, &root.text, &root.content_desc]
        .into_iter()
        .flatten()
    {
        let value = value.trim();
        if looks_like_bundle(value) {
            return value.to_string();
        }
    }
    String::new()
}

fn looks_like_bundle(value: &str) -> bool {
    !value.is_empty()
        && value != "null"
        && value != "unknown"
        && value.contains('.')
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' || ch == '_')
}

fn ios_key_name(key: DeviceKey) -> &'static str {
    match key {
        DeviceKey::Back => "back",
        DeviceKey::Home => "home",
        DeviceKey::Enter => "return",
    }
}

fn tail_lines(text: &str, tail: usize) -> String {
    if tail == 0 {
        return text.to_string();
    }
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= tail {
        return text.to_string();
    }
    lines[lines.len() - tail..].join("\n")
}

impl DeviceDriver for IosDriver {
    async fn list_devices(&self) -> Result<Vec<DeviceInfo>> {
        let output = self
            .run_simctl_string(&["list", "devices", "booted", "--json"])
            .await?;
        parse_simctl_devices(&output)
    }

    async fn screen_size(&self, device_id: &str) -> Result<(i32, i32)> {
        if let Some(size) = self.cached_screen_size(device_id) {
            return Ok(size);
        }
        let png = self
            .run_simctl_bytes(&["io", device_id, "screenshot", "--type=png", "-"])
            .await?;
        let image = image::load_from_memory(&png).context("decoding simctl screenshot PNG")?;
        let (width, height) = image.dimensions();
        let size = (width as i32, height as i32);
        self.cache_screen_size(device_id, size);
        Ok(size)
    }

    async fn foreground_package(&self, device_id: &str) -> Result<String> {
        let dump = self.dump_ui_tree(device_id).await?;
        Ok(ios_foreground(&dump.root))
    }

    async fn dump_ui_tree(&self, device_id: &str) -> Result<UiTreeDump> {
        let json = self
            .run_string(&self.idb, &["ui", "describe-all"])
            .await
            .with_context(|| format!("dumping idb ui tree for {device_id}"))?;
        let root = parse_idb_json(&json)
            .with_context(|| format!("parsing idb ui describe-all for {device_id}"))?;
        Ok(UiTreeDump {
            foreground: ios_foreground(&root),
            raw_bytes: json.len(),
            root,
        })
    }

    async fn tap(&self, device_id: &str, x: i32, y: i32, long_press: bool) -> Result<()> {
        let x = x.to_string();
        let y = y.to_string();
        if long_press {
            self.run_string(
                &self.idb,
                &[
                    "ui",
                    "swipe",
                    "--udid",
                    device_id,
                    x.as_str(),
                    y.as_str(),
                    x.as_str(),
                    y.as_str(),
                    "800",
                ],
            )
            .await?;
        } else {
            self.run_string(
                &self.idb,
                &["ui", "tap", "--udid", device_id, x.as_str(), y.as_str()],
            )
            .await?;
        }
        Ok(())
    }

    async fn input_text(&self, device_id: &str, text: &str, submit: bool) -> Result<()> {
        self.run_string(&self.idb, &["ui", "text", "--udid", device_id, text])
            .await?;
        if submit {
            self.press_key(device_id, DeviceKey::Enter).await?;
        }
        Ok(())
    }

    async fn swipe(
        &self,
        device_id: &str,
        direction: SwipeDirection,
        duration_ms: u64,
    ) -> Result<()> {
        let (width, height) = self.screen_size(device_id).await?;
        let (x1, y1, x2, y2) = sweep_coords(direction, width, height);
        let x1 = x1.to_string();
        let y1 = y1.to_string();
        let x2 = x2.to_string();
        let y2 = y2.to_string();
        let duration_ms = duration_ms.to_string();
        self.run_string(
            &self.idb,
            &[
                "ui",
                "swipe",
                "--udid",
                device_id,
                x1.as_str(),
                y1.as_str(),
                x2.as_str(),
                y2.as_str(),
                duration_ms.as_str(),
            ],
        )
        .await?;
        Ok(())
    }

    async fn press_key(&self, device_id: &str, key: DeviceKey) -> Result<()> {
        self.run_string(
            &self.idb,
            &["ui", "key", "--udid", device_id, ios_key_name(key)],
        )
        .await?;
        Ok(())
    }

    async fn app_control(
        &self,
        device_id: &str,
        action: AppAction,
        target: &str,
    ) -> Result<String> {
        match action {
            AppAction::Launch => self.run_simctl_string(&["launch", device_id, target]).await,
            AppAction::Stop => {
                self.run_simctl_string(&["terminate", device_id, target])
                    .await
            }
            AppAction::ClearData => {
                let bundle = self
                    .run_simctl_string(&["get_app_container", device_id, target, "app"])
                    .await
                    .context("getting app container for clear_data")?;
                let bundle = bundle.trim();
                if bundle.is_empty() {
                    bail!("simctl get_app_container returned an empty path for {target}");
                }
                self.run_simctl_string(&["uninstall", device_id, target])
                    .await?;
                self.run_simctl_string(&["install", device_id, bundle])
                    .await
            }
            AppAction::OpenDeeplink => {
                self.run_simctl_string(&["openurl", device_id, target])
                    .await
            }
        }
    }

    async fn set_stay_awake(&self, _device_id: &str, _enabled: bool) -> Result<()> {
        bail!("stay-awake is not supported on iOS simulators")
    }

    async fn screenshot_png(&self, device_id: &str) -> Result<Vec<u8>> {
        self.run_simctl_bytes(&["io", device_id, "screenshot", "--type=png", "-"])
            .await
    }

    async fn get_logs(
        &self,
        device_id: &str,
        filter: Option<&str>,
        level: LogLevel,
        tail: usize,
    ) -> Result<String> {
        let raw = self
            .run_simctl_string(&["spawn", device_id, "log", "show", "--last", "30s"])
            .await?;
        let filtered = filter_logs(&raw, level, filter);
        Ok(tail_lines(&filtered, tail))
    }

    async fn install_apk(&self, _device_id: &str, _local_path: &str, _replace: bool) -> Result<()> {
        unimplemented!()
    }

    async fn uninstall_apk(&self, _device_id: &str, _package: &str) -> Result<()> {
        unimplemented!()
    }

    async fn push_file(
        &self,
        _device_id: &str,
        _local_path: &str,
        _device_path: &str,
    ) -> Result<()> {
        unimplemented!()
    }

    async fn pull_file(
        &self,
        _device_id: &str,
        _device_path: &str,
        _local_path: &str,
    ) -> Result<()> {
        unimplemented!()
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::driver::{AppAction, DeviceKey, LogLevel, Rect, SwipeDirection};
    use crate::pruner::ios_json::parse_idb_json;

    const DEVICES_JSON: &str = r#"{
        "devices": {
            "iPhone-14": [
                {
                    "state": "booted",
                    "availability": "available",
                    "devicename": "iPhone 14",
                    "identifier": "AAAAAAA0-0000-0000-0000-000000000001",
                    "ios": "17.2"
                }
            ],
            "Apple-TV": [
                {
                    "state": "booted",
                    "devicename": "Apple TV",
                    "identifier": "AAAAAAAA-0000-0000-0000-000000000002",
                    "os_version": "16.0"
                }
            ]
        },
        "runtimes": []
    }"#;

    const TREE_JSON: &str = r#"[
        {
            "type": "window",
            "identifier": "com.example.app",
            "frame": {"x": 0, "y": 0, "width": 390, "height": 844},
            "children": [
                {
                    "type": "button",
                    "frame": {"x": 20, "y": 100, "width": 100, "height": 40},
                    "title": "Save",
                    "isHittable": true,
                    "isEnabled": true
                }
            ]
        }
    ]"#;

    const LOGS: &str = "I/ActivityManager: Started com.example.app/.MainActivity\nD/ActivityManager: package com.example.app\nW/NotificationService: high priority\nE/AndroidRuntime: Fatal error in com.example.app";

    const APP_CONTAINER: &str = "/path/to/App.app\n";

    struct FakeTools {
        dir: PathBuf,
        simctl: PathBuf,
        idb: PathBuf,
        simctl_log: PathBuf,
        idb_log: PathBuf,
    }

    impl Drop for FakeTools {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    impl FakeTools {
        fn new(screenshot: &[u8]) -> Self {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("phonecut-fake-ios-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();

            let devices_path = dir.join("devices.json");
            let tree_path = dir.join("tree.json");
            let screenshot_path = dir.join("screenshot.png");
            let logs_path = dir.join("logs.txt");
            let app_container_path = dir.join("app_container.txt");
            let simctl_log = dir.join("simctl.log");
            let idb_log = dir.join("idb.log");
            std::fs::write(&devices_path, DEVICES_JSON).unwrap();
            std::fs::write(&tree_path, TREE_JSON).unwrap();
            std::fs::write(&screenshot_path, screenshot).unwrap();
            std::fs::write(&logs_path, LOGS).unwrap();
            std::fs::write(&app_container_path, APP_CONTAINER).unwrap();

            let simctl = dir.join("simctl");
            let simctl_script = r#"#!/bin/sh
printf '%s\n' "$*" >> __SIMCTL_LOG__
case "$*" in
  "list devices booted --json")
    cat __DEVICES__
    ;;
  "io "*" screenshot --type=png -")
    cat __SCREENSHOT__
    ;;
  "get_app_container "*" app")
    cat __APP_CONTAINER__
    ;;
  "launch "*" "*)
    printf 'Launched\n'
    ;;
  "terminate "*" "*)
    printf 'Terminated\n'
    ;;
  "uninstall "*" "*)
    printf 'Uninstalled\n'
    ;;
  "install "*" "*)
    printf 'Installed\n'
    ;;
  "openurl "*" "*)
    printf 'Opened\n'
    ;;
  "spawn "*" log show --last 30s")
    cat __LOGS__
    ;;
  *)
    printf 'fake simctl: unimplemented: %s\n' "$*" >&2
    exit 1
    ;;
esac
"#;
            write_executable(
                &simctl,
                simctl_script,
                &[
                    ("__SIMCTL_LOG__", &simctl_log),
                    ("__DEVICES__", &devices_path),
                    ("__SCREENSHOT__", &screenshot_path),
                    ("__APP_CONTAINER__", &app_container_path),
                    ("__LOGS__", &logs_path),
                ],
            )
            .unwrap();

            let idb = dir.join("idb");
            let idb_script = r#"#!/bin/sh
printf '%s\n' "$*" >> __IDB_LOG__
case "$*" in
  "ui describe-all")
    cat __TREE__
    ;;
  "ui tap "*)
    printf 'tapped\n'
    ;;
  "ui swipe "*)
    printf 'swiped\n'
    ;;
  "ui text "*)
    printf 'typed\n'
    ;;
  "ui key "*)
    printf 'keyed\n'
    ;;
  *)
    printf 'fake idb: unimplemented: %s\n' "$*" >&2
    exit 1
    ;;
esac
"#;
            write_executable(
                &idb,
                idb_script,
                &[("__IDB_LOG__", &idb_log), ("__TREE__", &tree_path)],
            )
            .unwrap();

            Self {
                dir,
                simctl,
                idb,
                simctl_log,
                idb_log,
            }
        }

        fn logged(&self, tool: &str) -> String {
            let path = if tool == "simctl" {
                &self.simctl_log
            } else {
                &self.idb_log
            };
            std::fs::read_to_string(path).unwrap_or_default()
        }
    }

    fn write_executable(
        path: &Path,
        template: &str,
        replacements: &[(&str, &PathBuf)],
    ) -> std::io::Result<()> {
        let mut content = template.to_string();
        for (placeholder, path) in replacements {
            content = content.replace(placeholder, &path.to_string_lossy());
        }
        crate::driver::write_executable_script(path, &content)
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let buffer = image::RgbaImage::from_pixel(width, height, image::Rgba([0, 0, 0, 255]));
        let mut cursor = std::io::Cursor::new(Vec::new());
        buffer
            .write_to(&mut cursor, image::ImageFormat::Png)
            .unwrap();
        cursor.into_inner()
    }

    #[test]
    fn parse_simctl_devices_reads_booted_devices() {
        let devices = parse_simctl_devices(DEVICES_JSON).unwrap();

        assert_eq!(devices.len(), 2);
        let iphone = devices
            .iter()
            .find(|device| device.device_id == "AAAAAAA0-0000-0000-0000-000000000001")
            .expect("iPhone 14 present");
        assert_eq!(iphone.name, "iPhone 14");
        assert_eq!(iphone.state, "booted");
        assert_eq!(iphone.os_version, "17.2");
        assert_eq!(iphone.platform, crate::driver::Platform::Ios);
        let tv = devices
            .iter()
            .find(|device| device.device_id == "AAAAAAAA-0000-0000-0000-000000000002")
            .expect("Apple TV present");
        assert_eq!(tv.name, "Apple TV");
        assert_eq!(tv.os_version, "16.0");
    }

    #[test]
    fn parse_simctl_devices_rejects_missing_devices_key() {
        assert!(parse_simctl_devices(r#"{"runtimes": []}"#).is_err());
    }

    #[tokio::test]
    async fn list_devices_enriches_fields() {
        let fake = FakeTools::new(&png(320, 200));
        let driver = IosDriver::with_tools(fake.simctl.clone(), fake.idb.clone());
        let devices = driver.list_devices().await.unwrap();

        assert_eq!(devices.len(), 2);
        let iphone = devices
            .iter()
            .find(|device| device.device_id == "AAAAAAA0-0000-0000-0000-000000000001")
            .expect("iPhone 14 present");
        assert_eq!(iphone.name, "iPhone 14");
        assert_eq!(iphone.os_version, "17.2");
        assert!(fake.logged("simctl").contains("list devices booted --json"));
    }

    #[tokio::test]
    async fn screen_size_decodes_png() {
        let fake = FakeTools::new(&png(320, 200));
        let driver = IosDriver::with_tools(fake.simctl.clone(), fake.idb.clone());

        assert_eq!(driver.screen_size("SIMULATOR").await.unwrap(), (320, 200));
        assert!(fake
            .logged("simctl")
            .contains("io SIMULATOR screenshot --type=png -"));
    }

    #[tokio::test]
    async fn screen_size_is_cached_per_device_and_shared_across_clones() {
        let fake = FakeTools::new(&png(320, 200));
        let driver = IosDriver::with_tools(fake.simctl.clone(), fake.idb.clone());
        let clone = driver.clone();

        assert_eq!(driver.screen_size("SIMULATOR").await.unwrap(), (320, 200));
        assert_eq!(clone.screen_size("SIMULATOR").await.unwrap(), (320, 200));
        assert_eq!(driver.screen_size("OTHER").await.unwrap(), (320, 200));

        let log = fake.logged("simctl");
        assert_eq!(
            log.lines()
                .filter(|line| line.contains("screenshot --type=png"))
                .count(),
            2,
            "screen size capture should run once per device:\n{log}"
        );
    }

    #[tokio::test]
    async fn dump_ui_tree_parses_json_and_foreground() {
        let fake = FakeTools::new(&png(320, 200));
        let driver = IosDriver::with_tools(fake.simctl.clone(), fake.idb.clone());
        let dump = driver.dump_ui_tree("SIMULATOR").await.unwrap();

        assert_eq!(dump.foreground, "com.example.app");
        let root = dump.root;
        assert_eq!(root.class_name, "window");
        assert_eq!(
            root.bounds,
            Rect {
                x1: 0,
                y1: 0,
                x2: 390,
                y2: 844,
            }
        );
        assert_eq!(root.children.len(), 1);
        let child = &root.children[0];
        assert_eq!(child.class_name, "button");
        assert_eq!(child.text.as_deref(), Some("Save"));
        assert!(child.clickable);
        assert!(fake.logged("idb").contains("ui describe-all"));
    }

    #[test]
    fn ios_foreground_returns_bundle_only_when_identifiable() {
        let root = parse_idb_json(
            r#"{"identifier": "com.example.app", "frame": {"x": 0, "y": 0, "width": 10, "height": 10}}"#,
        )
        .unwrap();
        assert_eq!(ios_foreground(&root), "com.example.app");

        let root = parse_idb_json(
            r#"{"title": "Settings", "frame": {"x": 0, "y": 0, "width": 10, "height": 10}}"#,
        )
        .unwrap();
        assert_eq!(ios_foreground(&root), "");
    }

    #[tokio::test]
    async fn tap_and_long_press_use_expected_commands() {
        let fake = FakeTools::new(&png(320, 200));
        let driver = IosDriver::with_tools(fake.simctl.clone(), fake.idb.clone());
        driver.tap("SIMULATOR", 10, 20, false).await.unwrap();
        driver.tap("SIMULATOR", 10, 20, true).await.unwrap();
        let log = fake.logged("idb");
        assert!(log.contains("ui tap --udid SIMULATOR 10 20"));
        assert!(log.contains("ui swipe --udid SIMULATOR 10 20 10 20 800"));
    }

    #[tokio::test]
    async fn input_text_submits_with_return() {
        let fake = FakeTools::new(&png(320, 200));
        let driver = IosDriver::with_tools(fake.simctl.clone(), fake.idb.clone());
        driver
            .input_text("SIMULATOR", "hello world", false)
            .await
            .unwrap();
        driver.input_text("SIMULATOR", "x", true).await.unwrap();
        let log = fake.logged("idb");
        assert!(log.contains("ui text --udid SIMULATOR hello world"));
        assert!(log.contains("ui key --udid SIMULATOR return"));
    }

    #[tokio::test]
    async fn swipe_uses_screen_size_and_configured_duration() {
        let fake = FakeTools::new(&png(200, 100));
        let driver = IosDriver::with_tools(fake.simctl.clone(), fake.idb.clone());
        driver
            .swipe("SIMULATOR", SwipeDirection::Up, 200)
            .await
            .unwrap();
        assert!(fake
            .logged("idb")
            .contains("ui swipe --udid SIMULATOR 100 80 100 20 200"));
        driver
            .swipe("SIMULATOR", SwipeDirection::Down, 350)
            .await
            .unwrap();
        assert!(fake
            .logged("idb")
            .contains("ui swipe --udid SIMULATOR 100 20 100 80 350"));
    }

    #[tokio::test]
    async fn press_key_maps_key_names() {
        let fake = FakeTools::new(&png(320, 200));
        let driver = IosDriver::with_tools(fake.simctl.clone(), fake.idb.clone());
        driver
            .press_key("SIMULATOR", DeviceKey::Back)
            .await
            .unwrap();
        driver
            .press_key("SIMULATOR", DeviceKey::Home)
            .await
            .unwrap();
        driver
            .press_key("SIMULATOR", DeviceKey::Enter)
            .await
            .unwrap();
        let log = fake.logged("idb");
        assert!(log.contains("ui key --udid SIMULATOR back"));
        assert!(log.contains("ui key --udid SIMULATOR home"));
        assert!(log.contains("ui key --udid SIMULATOR return"));
    }

    #[tokio::test]
    async fn app_control_uses_spec_mappings() {
        let fake = FakeTools::new(&png(320, 200));
        let driver = IosDriver::with_tools(fake.simctl.clone(), fake.idb.clone());
        assert_eq!(
            driver
                .app_control("SIMULATOR", AppAction::Launch, "com.example")
                .await
                .unwrap(),
            "Launched\n"
        );
        assert_eq!(
            driver
                .app_control("SIMULATOR", AppAction::Stop, "com.example")
                .await
                .unwrap(),
            "Terminated\n"
        );
        assert_eq!(
            driver
                .app_control("SIMULATOR", AppAction::OpenDeeplink, "https://example.com")
                .await
                .unwrap(),
            "Opened\n"
        );
        assert_eq!(
            driver
                .app_control("SIMULATOR", AppAction::ClearData, "com.example")
                .await
                .unwrap(),
            "Installed\n"
        );
        let log = fake.logged("simctl");
        assert!(log.contains("launch SIMULATOR com.example"));
        assert!(log.contains("terminate SIMULATOR com.example"));
        assert!(log.contains("openurl SIMULATOR https://example.com"));
        assert!(log.contains("get_app_container SIMULATOR com.example app"));
        assert!(log.contains("uninstall SIMULATOR com.example"));
        assert!(log.contains("install SIMULATOR /path/to/App.app"));
    }

    #[tokio::test]
    async fn screenshot_png_returns_bytes() {
        let screenshot = png(64, 48);
        let fake = FakeTools::new(&screenshot);
        let driver = IosDriver::with_tools(fake.simctl.clone(), fake.idb.clone());
        assert_eq!(
            driver.screenshot_png("SIMULATOR").await.unwrap(),
            screenshot
        );
        assert!(fake
            .logged("simctl")
            .contains("io SIMULATOR screenshot --type=png -"));
    }

    #[tokio::test]
    async fn get_logs_filters_by_level_and_process() {
        let fake = FakeTools::new(&png(320, 200));
        let driver = IosDriver::with_tools(fake.simctl.clone(), fake.idb.clone());

        let error = driver
            .get_logs("SIMULATOR", None, LogLevel::Error, 50)
            .await
            .unwrap();
        assert!(error.contains("E/AndroidRuntime"));
        assert!(!error.contains("W/NotificationService"));
        assert!(!error.contains("I/ActivityManager"));

        let warn = driver
            .get_logs("SIMULATOR", None, LogLevel::Warn, 50)
            .await
            .unwrap();
        assert!(warn.contains("W/NotificationService"));
        assert!(warn.contains("E/AndroidRuntime"));
        assert!(!warn.contains("I/ActivityManager"));

        let info = driver
            .get_logs("SIMULATOR", None, LogLevel::Info, 50)
            .await
            .unwrap();
        assert!(info.contains("I/ActivityManager"));
        assert!(info.contains("D/ActivityManager"));
        assert!(info.contains("W/NotificationService"));
        assert!(info.contains("E/AndroidRuntime"));

        let filtered = driver
            .get_logs("SIMULATOR", Some("com.example.app"), LogLevel::Info, 50)
            .await
            .unwrap();
        assert!(filtered.contains("Started com.example.app"));
        assert!(filtered.contains("Fatal error in com.example.app"));
        assert!(!filtered.contains("W/NotificationService"));

        let tail = driver
            .get_logs("SIMULATOR", None, LogLevel::Info, 2)
            .await
            .unwrap();
        assert!(!tail.contains("I/ActivityManager"));
        assert!(!tail.contains("D/ActivityManager"));
        assert!(tail.contains("W/NotificationService"));
        assert!(tail.contains("E/AndroidRuntime"));
    }

    #[tokio::test]
    async fn new_uses_xcrun_with_simctl_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("xcrun.log");
        let devices_path = dir.path().join("devices.json");
        std::fs::write(&devices_path, DEVICES_JSON).unwrap();
        let fake_xcrun = dir.path().join("xcrun");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"{}\"\ncase \"$*\" in\n  \"simctl list devices booted --json\")\n    cat \"{}\"\n    ;;\n  *)\n    printf 'fake xcrun: unimplemented: %s\\n' \"$*\" >&2\n    exit 1\n    ;;\nesac\n",
            log_path.display(),
            devices_path.display()
        );
        crate::driver::write_executable_script(&fake_xcrun, &script).unwrap();

        let mut driver = IosDriver::new();
        assert_eq!(driver.simctl, PathBuf::from("xcrun"));
        assert_eq!(driver.simctl_prefix, vec!["simctl".to_string()]);
        driver.simctl = fake_xcrun;
        driver.list_devices().await.unwrap();

        let log = std::fs::read_to_string(&log_path).unwrap();
        let first_line = log.lines().next().unwrap_or_default();
        assert_eq!(first_line, "simctl list devices booted --json");

        assert!(IosDriver::with_tools("a", "b").simctl_prefix.is_empty());
    }
}
