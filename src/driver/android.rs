use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail, Context, Result};
use tokio::process::Command;

use crate::driver::adb_client::AdbClient;
use crate::driver::android_daemon::{DaemonConfig, DaemonManager};
use crate::driver::{
    sweep_coords, AppAction, DeviceDriver, DeviceInfo, DeviceKey, LogLevel, SwipeDirection,
    UiTreeDump,
};
use crate::pruner::android_xml::parse_android_xml;

#[derive(Debug, Clone)]
pub struct AndroidDriver {
    adb: PathBuf,
    screen_sizes: Arc<Mutex<HashMap<String, (i32, i32)>>>,
    adb_client: Option<Arc<AdbClient>>,
    daemon: Option<Arc<DaemonManager>>,
    fast_path: bool,
}

impl Default for AndroidDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl AndroidDriver {
    pub fn new() -> Self {
        Self::from_config(&crate::config::Config::default())
    }

    pub fn from_config(config: &crate::config::Config) -> Self {
        let adb_client = if config.android_fast_path {
            AdbClient::from_host_port(&config.adb_host, config.adb_port)
                .ok()
                .map(Arc::new)
        } else {
            None
        };
        let daemon = adb_client.as_ref().and_then(|client| {
            if config.android_daemon {
                Some(Arc::new(DaemonManager::new(
                    Arc::clone(client),
                    DaemonConfig {
                        enabled: true,
                        device_port: config.android_daemon_port,
                        quiet_ms: config.android_daemon_quiet_ms,
                        startup_timeout_ms: 1500,
                    },
                )))
            } else {
                None
            }
        });
        Self {
            adb: PathBuf::from("adb"),
            screen_sizes: Arc::new(Mutex::new(HashMap::new())),
            adb_client,
            daemon,
            fast_path: config.android_fast_path,
        }
    }

    /// Legacy/testing constructor: uses the given adb binary only (no socket/daemon).
    pub fn with_adb(path: impl Into<PathBuf>) -> Self {
        Self {
            adb: path.into(),
            screen_sizes: Arc::new(Mutex::new(HashMap::new())),
            adb_client: None,
            daemon: None,
            fast_path: false,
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

    async fn run(&self, args: &[&str]) -> Result<std::process::Output> {
        Command::new(&self.adb)
            .args(args)
            .output()
            .await
            .with_context(|| format!("running adb {}", args.join(" ")))
    }

    async fn run_string(&self, args: &[&str]) -> Result<String> {
        let output = self.run(args).await?;
        if !output.status.success() {
            bail!(
                "adb {} failed ({}): {}",
                args.join(" "),
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        }
        String::from_utf8(output.stdout).context("adb stdout was not valid UTF-8")
    }

    async fn run_bytes(&self, args: &[&str]) -> Result<Vec<u8>> {
        let output = self.run(args).await?;
        if !output.status.success() {
            bail!(
                "adb {} failed ({}): {}",
                args.join(" "),
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        }
        Ok(output.stdout)
    }

    fn adb_client(&self) -> Option<&AdbClient> {
        self.adb_client.as_deref()
    }

    fn daemon(&self) -> Option<&DaemonManager> {
        self.daemon.as_deref()
    }

    pub async fn wait_idle_daemon(
        &self,
        device_id: &str,
        quiet_ms: u64,
        timeout_ms: u64,
    ) -> anyhow::Result<Option<bool>> {
        if let Some(daemon) = self.daemon() {
            match daemon.wait_idle(device_id, quiet_ms, timeout_ms).await {
                Ok(v) => return Ok(Some(v)),
                Err(_) => {
                    // fall back to polling
                }
            }
        }
        Ok(None)
    }

    /// Fast path: run an adb subcommand via socket when possible, else legacy process.
    /// `args` is the full adb argv (e.g. ["-s","ser","shell","wm","size"]).
    async fn run_string_fast(&self, args: &[&str]) -> Result<String> {
        if self.fast_path {
            if let Some(out) = self.try_socket_string(args).await {
                return out;
            }
        }
        self.run_string(args).await
    }

    async fn run_bytes_fast(&self, args: &[&str]) -> Result<Vec<u8>> {
        if self.fast_path {
            if let Some(out) = self.try_socket_bytes(args).await {
                return out;
            }
        }
        self.run_bytes(args).await
    }

    async fn try_socket_string(&self, args: &[&str]) -> Option<Result<String>> {
        let client = self.adb_client()?;
        self.try_socket_bytes_with(client, args).await.map(|r| {
            r.and_then(|b| String::from_utf8(b).context("adb socket output was not UTF-8"))
        })
    }

    async fn try_socket_bytes(&self, args: &[&str]) -> Option<Result<Vec<u8>>> {
        let client = self.adb_client()?;
        self.try_socket_bytes_with(client, args).await
    }

    async fn try_socket_bytes_with(
        &self,
        client: &AdbClient,
        args: &[&str],
    ) -> Option<Result<Vec<u8>>> {
        // Supported shapes:
        // host:devices-l => ["devices","-l"]
        // serial exec-out ... => ["-s", serial, "exec-out", ...]
        // serial shell ...    => ["-s", serial, "shell", ...]
        if args == ["devices", "-l"] {
            return Some(client.devices_l().await.map(|s| s.into_bytes()));
        }
        if args.len() >= 4 && args[0] == "-s" {
            let serial = args[1];
            let mode = args[2];
            let cmd = shell_join(&args[3..]);
            return Some(match mode {
                "exec-out" => client.exec_bytes(serial, &cmd).await,
                "shell" => client.shell_bytes(serial, &cmd).await,
                _ => return None,
            });
        }
        None
    }
}

pub fn parse_adb_devices(output: &str) -> Vec<DeviceInfo> {
    let mut devices = Vec::new();
    for line in output.lines() {
        if line.trim_start().starts_with("List of devices attached") {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(serial) = parts.next() else { continue };
        let Some(state) = parts.next() else { continue };
        let mut name = None;
        let mut os_version = String::new();
        for field in parts {
            if let Some(value) = field.strip_prefix("model:") {
                if name.is_none() {
                    name = Some(value.to_string());
                }
            } else if let Some(value) = field.strip_prefix("device:") {
                if name.is_none() {
                    name = Some(value.to_string());
                }
            } else if let Some(value) = field.strip_prefix("ro.build.version.release:") {
                os_version = value.to_string();
            }
        }
        devices.push(DeviceInfo {
            device_id: serial.to_string(),
            platform: crate::driver::Platform::Android,
            name: name.unwrap_or_else(|| serial.to_string()),
            state: state.to_string(),
            os_version,
        });
    }
    devices
}

pub fn parse_wm_size(output: &str) -> Option<(i32, i32)> {
    for line in output.lines() {
        let Some((_, dims)) = line.split_once(':') else {
            continue;
        };
        let Some((width, height)) = dims.trim().split_once('x') else {
            continue;
        };
        let Ok(width) = width.trim().parse::<i32>() else {
            continue;
        };
        let Ok(height) = height.trim().parse::<i32>() else {
            continue;
        };
        if width > 0 && height > 0 {
            return Some((width, height));
        }
    }
    None
}

fn strip_uid_prefix(token: &str) -> String {
    if let Some(idx) = token.find('/') {
        let prefix = &token[..idx];
        if prefix.len() > 1
            && prefix.starts_with('u')
            && prefix.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return token[idx + 1..].to_string();
        }
    }
    token.to_string()
}

pub fn parse_android_foreground(output: &str) -> String {
    for line in output.lines() {
        let line = line.trim();
        let Some(rest) = line
            .strip_prefix("mCurrentFocus=")
            .or_else(|| line.strip_prefix("mFocusedApp="))
        else {
            continue;
        };
        let inner = if let Some(start) = rest.find('{') {
            rest[start + 1..].split('}').next().unwrap_or(rest)
        } else {
            rest
        };
        let token = inner
            .split_whitespace()
            .find(|token| token.contains('/') && token.contains('.'))
            .or_else(|| inner.split_whitespace().find(|token| token.contains('/')))
            .unwrap_or(inner);
        let component = strip_uid_prefix(token);
        if !component.is_empty() && component != "null" {
            return component;
        }
    }
    String::new()
}

pub fn escape_android_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '%' => out.push_str("%%"),
            ' ' => out.push_str("%s"),
            _ => out.push(ch),
        }
    }
    out
}

fn shell_join(args: &[&str]) -> String {
    // Minimal quoting for adb shell service. Our internal callers pass simple tokens.
    args.iter()
        .map(|a| {
            if a.is_empty() {
                "''".to_string()
            } else if a.bytes().all(|b| {
                b.is_ascii_alphanumeric()
                    || matches!(
                        b,
                        b'.' | b'_' | b':' | b'/' | b'@' | b'=' | b'+' | b'-' | b',' | b'%' | b'\\'
                    )
            }) {
                (*a).to_string()
            } else {
                let mut out = String::from("'");
                for ch in a.chars() {
                    if ch == '\'' {
                        out.push_str("'\"'\"'");
                    } else {
                        out.push(ch);
                    }
                }
                out.push('\'');
                out
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
fn log_priority(line: &str) -> u8 {
    let mut fields = line.split_whitespace();
    let first = fields.next().unwrap_or("");
    // Threadtime format ("MM-DD HH:MM:SS.mmm PID TID P TAG: msg") carries the
    // priority after date, time, pid and tid; brief format starts with it.
    let priority = if first.len() == 5 && first.as_bytes().get(2) == Some(&b'-') {
        fields.nth(3).and_then(|field| field.chars().next())
    } else {
        first.chars().next()
    };
    match priority {
        Some('E') | Some('F') => 3,
        Some('W') => 2,
        Some('I') | Some('D') => 1,
        _ => 0,
    }
}

pub(crate) fn filter_logs(logcat: &str, level: LogLevel, filter: Option<&str>) -> String {
    logcat
        .lines()
        .filter(|line| {
            if log_priority(line) < level.rank() {
                return false;
            }
            match filter {
                Some(filter) if !filter.is_empty() => line.contains(filter),
                _ => true,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

impl DeviceDriver for AndroidDriver {
    async fn list_devices(&self) -> Result<Vec<DeviceInfo>> {
        let output = self.run_string_fast(&["devices", "-l"]).await?;
        let mut devices = parse_adb_devices(&output);
        let mut pending = tokio::task::JoinSet::new();
        for (index, device) in devices.iter().enumerate() {
            if device.state == "device" {
                let serial = device.device_id.clone();
                let driver = self.clone();
                pending.spawn(async move {
                    let version = driver
                        .run_string_fast(&[
                            "-s",
                            &serial,
                            "shell",
                            "getprop",
                            "ro.build.version.release",
                        ])
                        .await;
                    (index, version)
                });
            }
        }
        while let Some(joined) = pending.join_next().await {
            if let Ok((index, Ok(version))) = joined {
                let version = version.trim();
                if !version.is_empty() {
                    devices[index].os_version = version.to_string();
                }
            }
        }
        Ok(devices)
    }

    async fn screen_size(&self, device_id: &str) -> Result<(i32, i32)> {
        if let Some(size) = self.cached_screen_size(device_id) {
            return Ok(size);
        }
        let output = self
            .run_string_fast(&["-s", device_id, "shell", "wm", "size"])
            .await?;
        let size = parse_wm_size(&output)
            .ok_or_else(|| anyhow!("could not parse screen size from: {output}"))?;
        self.cache_screen_size(device_id, size);
        Ok(size)
    }

    async fn foreground_package(&self, device_id: &str) -> Result<String> {
        let output = self
            .run_string_fast(&["-s", device_id, "shell", "dumpsys", "window", "windows"])
            .await?;
        Ok(parse_android_foreground(&output))
    }

    async fn dump_ui_tree(&self, device_id: &str) -> Result<UiTreeDump> {
        let foreground_args = ["-s", device_id, "shell", "dumpsys", "window", "windows"];

        // Fast path: persistent on-device daemon (no /sdcard I/O, no cold JVM).
        if let Some(daemon) = self.daemon() {
            let fg = self.run_string_fast(&foreground_args);
            let dump = daemon.dump_xml(device_id);
            match tokio::join!(dump, fg) {
                (Ok(xml), fg_res) => {
                    if let Ok(root) = parse_android_xml(&xml) {
                        let foreground_output = fg_res.unwrap_or_default();
                        return Ok(UiTreeDump {
                            foreground: parse_android_foreground(&foreground_output),
                            raw_bytes: xml.len(),
                            root,
                        });
                    }
                    // Parse error => fall back to legacy dump.
                    daemon.mark_unavailable(device_id).await;
                }
                (Err(_), _) => {
                    // Daemon unavailable; fall through to legacy/fast adb path.
                }
            }
        }

        // Prefer compressed dump streamed to stdout (no /sdcard I/O). Fallback to /dev/tty.
        let dump_args_compressed = [
            "-s",
            device_id,
            "exec-out",
            "uiautomator",
            "dump",
            "--compressed",
            "/proc/self/fd/1",
        ];
        let dump_args_tty = [
            "-s",
            device_id,
            "exec-out",
            "uiautomator",
            "dump",
            "/dev/tty",
        ];
        let dump_fut = async {
            match self.run_string_fast(&dump_args_compressed).await {
                Ok(xml) if xml.contains("<hierarchy") => Ok(xml),
                _ => self.run_string_fast(&dump_args_tty).await,
            }
        };
        let (xml_result, foreground_result) =
            tokio::join!(dump_fut, self.run_string_fast(&foreground_args));
        let xml =
            xml_result.with_context(|| format!("dumping uiautomator hierarchy for {device_id}"))?;
        let root = parse_android_xml(&xml)
            .with_context(|| format!("parsing uiautomator dump for {device_id}"))?;
        let foreground_output = foreground_result.unwrap_or_default();
        Ok(UiTreeDump {
            foreground: parse_android_foreground(&foreground_output),
            raw_bytes: xml.len(),
            root,
        })
    }

    async fn tap(&self, device_id: &str, x: i32, y: i32, long_press: bool) -> Result<()> {
        if let Some(daemon) = self.daemon() {
            if daemon.tap(device_id, x, y, long_press).await.is_ok() {
                return Ok(());
            }
        }
        let xs = x.to_string();
        let ys = y.to_string();
        if long_press {
            self.run_string_fast(&[
                "-s",
                device_id,
                "shell",
                "input",
                "swipe",
                xs.as_str(),
                ys.as_str(),
                xs.as_str(),
                ys.as_str(),
                "800",
            ])
            .await?;
        } else {
            self.run_string_fast(&[
                "-s",
                device_id,
                "shell",
                "input",
                "tap",
                xs.as_str(),
                ys.as_str(),
            ])
            .await?;
        }
        Ok(())
    }

    async fn input_text(&self, device_id: &str, text: &str, submit: bool) -> Result<()> {
        if let Some(daemon) = self.daemon() {
            if daemon.input_text(device_id, text, submit).await.is_ok() {
                return Ok(());
            }
        }
        let escaped = escape_android_text(text);
        self.run_string_fast(&["-s", device_id, "shell", "input", "text", escaped.as_str()])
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
        if let Some(daemon) = self.daemon() {
            if daemon
                .swipe(device_id, x1, y1, x2, y2, duration_ms)
                .await
                .is_ok()
            {
                return Ok(());
            }
        }
        let x1s = x1.to_string();
        let y1s = y1.to_string();
        let x2s = x2.to_string();
        let y2s = y2.to_string();
        let dms = duration_ms.to_string();
        self.run_string_fast(&[
            "-s",
            device_id,
            "shell",
            "input",
            "swipe",
            x1s.as_str(),
            y1s.as_str(),
            x2s.as_str(),
            y2s.as_str(),
            dms.as_str(),
        ])
        .await?;
        Ok(())
    }

    async fn press_key(&self, device_id: &str, key: DeviceKey) -> Result<()> {
        if let Some(daemon) = self.daemon() {
            if daemon.key(device_id, key.keycode()).await.is_ok() {
                return Ok(());
            }
        }
        let keycode = key.keycode().to_string();
        self.run_string_fast(&[
            "-s",
            device_id,
            "shell",
            "input",
            "keyevent",
            keycode.as_str(),
        ])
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
            AppAction::Launch => {
                self.run_string_fast(&[
                    "-s",
                    device_id,
                    "shell",
                    "monkey",
                    "-p",
                    target,
                    "-c",
                    "android.intent.category.LAUNCHER",
                    "1",
                ])
                .await
            }
            AppAction::Stop => {
                self.run_string_fast(&["-s", device_id, "shell", "am", "force-stop", target])
                    .await
            }
            AppAction::ClearData => {
                self.run_string_fast(&["-s", device_id, "shell", "pm", "clear", target])
                    .await
            }
            AppAction::OpenDeeplink => {
                self.run_string_fast(&[
                    "-s",
                    device_id,
                    "shell",
                    "am",
                    "start",
                    "-W",
                    "-a",
                    "android.intent.action.VIEW",
                    "-d",
                    target,
                ])
                .await
            }
        }
    }

    async fn set_stay_awake(&self, device_id: &str, enabled: bool) -> Result<()> {
        let value = if enabled { "true" } else { "false" };
        self.run_string_fast(&["-s", device_id, "shell", "svc", "power", "stayon", value])
            .await?;
        Ok(())
    }

    async fn screenshot_png(&self, device_id: &str) -> Result<Vec<u8>> {
        self.run_bytes_fast(&["-s", device_id, "exec-out", "screencap", "-p"])
            .await
    }

    async fn get_logs(
        &self,
        device_id: &str,
        filter: Option<&str>,
        level: LogLevel,
        tail: usize,
    ) -> Result<String> {
        let tail = tail.to_string();
        let raw = self
            .run_string(&[
                "-s",
                device_id,
                "shell",
                "logcat",
                "-d",
                "-t",
                tail.as_str(),
            ])
            .await?;
        Ok(filter_logs(&raw, level, filter))
    }

    async fn install_apk(&self, device_id: &str, local_path: &str, replace: bool) -> Result<()> {
        // Use host-side `adb install` (not `shell pm install`) so the host
        // path is read by adb and pushed to the device. Process-based runner
        // so non-zero exit codes surface as errors.
        if replace {
            self.run_string(&["-s", device_id, "install", "-r", "-t", local_path])
                .await?;
        } else {
            self.run_string(&["-s", device_id, "install", local_path])
                .await?;
        }
        Ok(())
    }

    async fn uninstall_apk(&self, device_id: &str, package: &str) -> Result<()> {
        self.run_string(&["-s", device_id, "uninstall", package])
            .await?;
        Ok(())
    }

    async fn push_file(&self, device_id: &str, local_path: &str, device_path: &str) -> Result<()> {
        self.run_string(&["-s", device_id, "push", local_path, device_path])
            .await?;
        Ok(())
    }

    async fn pull_file(&self, device_id: &str, device_path: &str, local_path: &str) -> Result<()> {
        self.run_string(&["-s", device_id, "pull", device_path, local_path])
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::{
        escape_android_text, filter_logs, parse_adb_devices, parse_android_foreground,
        parse_wm_size, sweep_coords, AndroidDriver,
    };
    use crate::driver::{AppAction, DeviceDriver, DeviceKey, LogLevel, Rect, SwipeDirection};

    const XML: &str = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<hierarchy><node index="0" text="" resource-id="" class="android.widget.FrameLayout" package="com.example.app" content-desc="" clickable="false" enabled="true" focused="false" checked="false" bounds="[0,0][1080,1920]"><node index="1" text="Save" resource-id="com.example:id/save" class="android.widget.Button" package="com.example.app" content-desc="" clickable="true" enabled="true" focused="false" checked="false" bounds="[100,100][400,200]" /></node></hierarchy>"#;

    const LOGCAT: &str = r#"I/ActivityManager: Started com.example.app/.MainActivity
D/ActivityManager: package com.example.app
W/NotificationService: high priority
E/AndroidRuntime: Fatal error in com.example.app"#;

    const SCREENSHOT: &[u8] = b"\x89PNG\r\n\x1a\nfake-screenshot";

    struct FakeAdb {
        dir: PathBuf,
        script: PathBuf,
        log: PathBuf,
    }

    impl Drop for FakeAdb {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    impl FakeAdb {
        fn new(xml: &str, logcat: &str, screenshot: &[u8]) -> Self {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("phonecut-fake-adb-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();

            let xml_path = dir.join("ui.xml");
            let logcat_path = dir.join("logcat.txt");
            let screenshot_path = dir.join("screenshot.bin");
            let log = dir.join("adb.log");
            std::fs::write(&xml_path, xml).unwrap();
            std::fs::write(&logcat_path, logcat).unwrap();
            std::fs::write(&screenshot_path, screenshot).unwrap();

            let script = dir.join("adb");
            let template = r#"#!/bin/sh
printf '%s\n' "$*" >> __LOG__
case "$*" in
  "devices -l")
    printf 'List of devices attached\nemulator-5554\tdevice\tmodel:MockDevice\tdevice:mock\ttransport_id:1\n'
    ;;
  *"getprop ro.build.version.release"*)
    printf '14\n'
    ;;
  *"wm size"*)
    printf 'Physical size: 1080x1920\n'
    ;;
  *"uiautomator dump /dev/tty"*)
    cat __XML__
    ;;
  *"dumpsys window windows"*)
    printf 'mCurrentFocus=Window{u0a123/com.example.app/.MainActivity l 1 2}\n'
    ;;
  *"input tap"*|*"input swipe"*|*"input text"*|*"input keyevent"*)
    exit 0
    ;;
  *"svc power stayon"*)
    exit 0
    ;;
  *"monkey -p"*)
    printf 'Events: 1\n'
    ;;
  *"am force-stop"*|*"pm clear"*)
    printf 'Success\n'
    ;;
  *"am start -W"*)
    printf 'Starting: Intent\nStatus: ok\n'
    ;;
  *"install /tmp/dup.apk"*)
    printf 'Failure [INSTALL_FAILED]\n' >&2
    exit 1
    ;;
  *"uninstall com.example.missing"*)
    printf 'Failure [DELETE_FAILED_INTERNAL_ERROR]\n' >&2
    exit 1
    ;;
  *"install "*)
    printf 'Success\n'
    ;;
  *"uninstall "*)
    printf 'Success\n'
    ;;
  *"push "*)
    printf '1 file pushed\n'
    ;;
  *"pull "*)
    printf '1 file pulled\n'
    ;;
  *"exec-out screencap -p"*)
    cat __SCREENSHOT__
    ;;
  *"logcat -d"*)
    cat __LOGCAT__
    ;;
  *)
    printf 'fake adb: unimplemented: %s\n' "$*" >&2
    exit 1
    ;;
esac
"#;
            let script_content = template
                .replace("__LOG__", &log.to_string_lossy())
                .replace("__XML__", &xml_path.to_string_lossy())
                .replace("__SCREENSHOT__", &screenshot_path.to_string_lossy())
                .replace("__LOGCAT__", &logcat_path.to_string_lossy());
            crate::driver::write_executable_script(&script, &script_content).unwrap();
            Self { dir, script, log }
        }

        fn logged(&self) -> String {
            std::fs::read_to_string(&self.log).unwrap_or_default()
        }
    }

    #[test]
    fn parse_adb_devices_handles_header_crlf_and_fields() {
        let output = "List of devices attached\r\n\
                      emulator-5554\tdevice\tproduct:sdk\tmodel:MockDevice\tdevice:mock\ttransport_id:1\r\n\
                      offline-device\toffline\tmodel:Other\r\n";
        let devices = parse_adb_devices(output);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].device_id, "emulator-5554");
        assert_eq!(devices[0].platform, crate::driver::Platform::Android);
        assert_eq!(devices[0].state, "device");
        assert_eq!(devices[0].name, "MockDevice");
        assert_eq!(devices[1].device_id, "offline-device");
        assert_eq!(devices[1].state, "offline");
        assert_eq!(devices[1].name, "Other");
    }

    #[test]
    fn parse_wm_size_reads_physical_and_override() {
        assert_eq!(
            parse_wm_size("Physical size: 1080x1920\n"),
            Some((1080, 1920))
        );
        assert_eq!(
            parse_wm_size("Override size: 720x1280\n"),
            Some((720, 1280))
        );
        assert_eq!(parse_wm_size("garbage\n"), None);
    }

    #[test]
    fn parse_android_foreground_extracts_components() {
        assert_eq!(
            parse_android_foreground(
                "mCurrentFocus=Window{u0a123/com.example.app/.MainActivity l 1 2}\n"
            ),
            "com.example.app/.MainActivity"
        );
        assert_eq!(
            parse_android_foreground(
                "mFocusedApp=ProcessRecord{a/b/c u0a123 com.example.app/.Settings}\n"
            ),
            "com.example.app/.Settings"
        );
        assert_eq!(parse_android_foreground("nothing here\n"), "");
    }

    #[test]
    fn escape_android_text_handles_spaces_percent_and_backslash() {
        assert_eq!(escape_android_text("hello world"), "hello%sworld");
        assert_eq!(escape_android_text("100%"), "100%%");
        assert_eq!(escape_android_text("a\\b"), "a\\\\b");
        assert_eq!(escape_android_text("a b%c\\d"), "a%sb%%c\\\\d");
    }

    #[test]
    fn sweep_coords_uses_20_to_80_percent() {
        assert_eq!(
            sweep_coords(SwipeDirection::Up, 1080, 1920),
            (540, 1536, 540, 384)
        );
        assert_eq!(
            sweep_coords(SwipeDirection::Down, 1080, 1920),
            (540, 384, 540, 1536)
        );
        assert_eq!(
            sweep_coords(SwipeDirection::Left, 1080, 1920),
            (864, 960, 216, 960)
        );
        assert_eq!(
            sweep_coords(SwipeDirection::Right, 1080, 1920),
            (216, 960, 864, 960)
        );
    }

    #[tokio::test]
    async fn list_devices_enriches_os_version() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        let devices = driver.list_devices().await.unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].device_id, "emulator-5554");
        assert_eq!(devices[0].name, "MockDevice");
        assert_eq!(devices[0].state, "device");
        assert_eq!(devices[0].os_version, "14");
        assert!(fake.logged().contains("devices -l"));
        assert!(fake.logged().contains("getprop ro.build.version.release"));
    }

    #[tokio::test]
    async fn list_devices_enriches_os_versions_in_parallel() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("adb.log");
        let script = dir.path().join("adb");
        let body = format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> {log}
case "$*" in
  "devices -l")
    printf 'List of devices attached\nslow-1\tdevice\tmodel:One\nslow-2\tdevice\tmodel:Two\n'
    ;;
  *"-s slow-1 shell getprop ro.build.version.release"*)
    sleep 0.25
    printf '14\n'
    ;;
  *"-s slow-2 shell getprop ro.build.version.release"*)
    sleep 0.25
    printf '15\n'
    ;;
  *)
    printf 'unexpected: %s\n' "$*" >&2
    exit 1
    ;;
esac
"#,
            log = log.display()
        );
        crate::driver::write_executable_script(&script, &body).unwrap();
        let driver = AndroidDriver::with_adb(script);

        let start = std::time::Instant::now();
        let devices = driver.list_devices().await.unwrap();
        let elapsed = start.elapsed();

        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].device_id, "slow-1");
        assert_eq!(devices[0].os_version, "14");
        assert_eq!(devices[1].device_id, "slow-2");
        assert_eq!(devices[1].os_version, "15");
        assert!(
            elapsed < std::time::Duration::from_millis(450),
            "getprop calls should overlap; elapsed {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn screen_size_parses_wm_size() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        assert_eq!(
            driver.screen_size("emulator-5554").await.unwrap(),
            (1080, 1920)
        );
        assert!(fake.logged().contains("wm size"));
    }

    #[tokio::test]
    async fn screen_size_is_cached_per_device_and_shared_across_clones() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        let clone = driver.clone();

        assert_eq!(
            driver.screen_size("emulator-5554").await.unwrap(),
            (1080, 1920)
        );
        assert_eq!(
            clone.screen_size("emulator-5554").await.unwrap(),
            (1080, 1920)
        );
        assert_eq!(
            driver.screen_size("other-device").await.unwrap(),
            (1080, 1920)
        );

        let log = fake.logged();
        assert_eq!(
            log.lines().filter(|line| line.contains("wm size")).count(),
            2,
            "wm size should run once per device:\n{log}"
        );
    }

    #[tokio::test]
    async fn dump_ui_tree_parses_xml_and_foreground() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        let dump = driver.dump_ui_tree("emulator-5554").await.unwrap();
        assert_eq!(dump.foreground, "com.example.app/.MainActivity");
        let root = dump.root;
        assert_eq!(root.class_name, "android.widget.FrameLayout");
        assert_eq!(root.children.len(), 1);
        assert_eq!(root.children[0].class_name, "android.widget.Button");
        assert_eq!(root.children[0].text.as_deref(), Some("Save"));
        assert_eq!(
            root.children[0].bounds,
            Rect {
                x1: 100,
                y1: 100,
                x2: 400,
                y2: 200,
            }
        );
    }

    #[tokio::test]
    async fn dump_ui_tree_uses_exec_out_for_uiautomator() {
        // adb shell runs the dump inside a shell whose /dev/tty is not wired to
        // adb's stdout, so the XML is lost; exec-out attaches stdout directly.
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        driver.dump_ui_tree("emulator-5554").await.unwrap();
        let log = fake.logged();
        assert!(
            log.contains("exec-out uiautomator dump /dev/tty"),
            "expected exec-out uiautomator dump, got: {log}"
        );
        assert!(
            !log.contains("shell uiautomator dump"),
            "uiautomator dump must not run through adb shell: {log}"
        );
    }

    #[tokio::test]
    async fn dump_ui_tree_fetches_xml_and_foreground_in_parallel() {
        let dir = tempfile::tempdir().unwrap();
        let xml_path = dir.path().join("ui.xml");
        let log = dir.path().join("adb.log");
        std::fs::write(&xml_path, XML).unwrap();
        let script = dir.path().join("adb");
        let body = format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> {log}
case "$*" in
  *"exec-out uiautomator dump /dev/tty"*)
    sleep 0.25
    cat {xml}
    ;;
  *"shell dumpsys window windows"*)
    sleep 0.25
    printf 'mCurrentFocus=Window{{u0a123/com.example.app/.MainActivity l 1 2}}\n'
    ;;
  *)
    printf 'unexpected: %s\n' "$*" >&2
    exit 1
    ;;
esac
"#,
            log = log.display(),
            xml = xml_path.display()
        );
        crate::driver::write_executable_script(&script, &body).unwrap();
        let driver = AndroidDriver::with_adb(script);

        let start = std::time::Instant::now();
        let dump = driver.dump_ui_tree("emulator-5554").await.unwrap();
        let elapsed = start.elapsed();

        assert_eq!(dump.foreground, "com.example.app/.MainActivity");
        assert_eq!(dump.root.class_name, "android.widget.FrameLayout");
        assert!(
            elapsed < std::time::Duration::from_millis(450),
            "uiautomator and dumpsys should overlap; elapsed {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn tap_and_long_press_use_expected_commands() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        driver.tap("emulator-5554", 10, 20, false).await.unwrap();
        driver.tap("emulator-5554", 10, 20, true).await.unwrap();
        let log = fake.logged();
        assert!(log.contains("input tap 10 20"));
        assert!(log.contains("input swipe 10 20 10 20 800"));
    }

    #[tokio::test]
    async fn input_text_escapes_arguments() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        driver
            .input_text("emulator-5554", "hello world", false)
            .await
            .unwrap();
        assert!(fake.logged().contains("input text hello%sworld"));
    }

    #[tokio::test]
    async fn swipe_uses_screen_size_and_configured_duration() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        driver
            .swipe("emulator-5554", SwipeDirection::Up, 200)
            .await
            .unwrap();
        assert!(fake.logged().contains("input swipe 540 1536 540 384 200"));
        driver
            .swipe("emulator-5554", SwipeDirection::Down, 350)
            .await
            .unwrap();
        assert!(fake.logged().contains("input swipe 540 384 540 1536 350"));
    }

    #[tokio::test]
    async fn press_key_maps_keycodes() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        driver
            .press_key("emulator-5554", DeviceKey::Back)
            .await
            .unwrap();
        driver
            .press_key("emulator-5554", DeviceKey::Home)
            .await
            .unwrap();
        driver
            .press_key("emulator-5554", DeviceKey::Enter)
            .await
            .unwrap();
        let log = fake.logged();
        assert!(log.contains("input keyevent 4"));
        assert!(log.contains("input keyevent 3"));
        assert!(log.contains("input keyevent 66"));
    }

    #[tokio::test]
    async fn app_control_uses_spec_mappings() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        assert_eq!(
            driver
                .app_control("emulator-5554", AppAction::Launch, "com.example")
                .await
                .unwrap(),
            "Events: 1\n"
        );
        assert_eq!(
            driver
                .app_control("emulator-5554", AppAction::Stop, "com.example")
                .await
                .unwrap(),
            "Success\n"
        );
        assert_eq!(
            driver
                .app_control("emulator-5554", AppAction::ClearData, "com.example")
                .await
                .unwrap(),
            "Success\n"
        );
        assert_eq!(
            driver
                .app_control(
                    "emulator-5554",
                    AppAction::OpenDeeplink,
                    "https://example.com"
                )
                .await
                .unwrap(),
            "Starting: Intent\nStatus: ok\n"
        );
        let log = fake.logged();
        assert!(log.contains("monkey -p com.example -c android.intent.category.LAUNCHER 1"));
        assert!(log.contains("am force-stop com.example"));
        assert!(log.contains("pm clear com.example"));
        assert!(log.contains("am start -W -a android.intent.action.VIEW -d https://example.com"));
    }

    #[tokio::test]
    async fn stay_awake_uses_svc_power_stayon() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        driver.set_stay_awake("emulator-5554", true).await.unwrap();
        driver.set_stay_awake("emulator-5554", false).await.unwrap();
        let log = fake.logged();
        assert!(log.contains("shell svc power stayon true"));
        assert!(log.contains("shell svc power stayon false"));
    }

    #[tokio::test]
    async fn install_apk_uses_pm_install_with_replace_flag() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        driver
            .install_apk("emulator-5554", "/tmp/app.apk", true)
            .await
            .unwrap();
        let log = fake.logged();
        assert!(log.contains("install -r -t /tmp/app.apk"));
        assert!(!log.contains("shell pm"));
    }

    #[tokio::test]
    async fn install_apk_uses_pm_install_without_replace_flag() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        driver
            .install_apk("emulator-5554", "/tmp/app.apk", false)
            .await
            .unwrap();
        let log = fake.logged();
        assert!(log.contains("install /tmp/app.apk"));
        assert!(!log.contains("-r"));
    }

    #[tokio::test]
    async fn uninstall_apk_uses_pm_uninstall() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        driver
            .uninstall_apk("emulator-5554", "com.example.app")
            .await
            .unwrap();
        let log = fake.logged();
        assert!(log.contains("uninstall com.example.app"));
    }

    #[tokio::test]
    async fn install_apk_without_replace_fails_cleanly_on_already_installed() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        let result = driver
            .install_apk("emulator-5554", "/tmp/dup.apk", false)
            .await;
        assert!(
            result.is_err(),
            "expected install of duplicate without -r to fail"
        );
    }

    #[tokio::test]
    async fn uninstall_apk_fails_on_missing_package() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        let result = driver
            .uninstall_apk("emulator-5554", "com.example.missing")
            .await;
        assert!(
            result.is_err(),
            "expected uninstall of missing package to fail"
        );
    }

    #[tokio::test]
    async fn push_file_uses_adb_push() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        driver
            .push_file("emulator-5554", "/tmp/local.cfg", "/data/local/tmp/cfg")
            .await
            .unwrap();
        let log = fake.logged();
        assert!(log.contains("push /tmp/local.cfg /data/local/tmp/cfg"));
    }

    #[tokio::test]
    async fn pull_file_uses_adb_pull() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        driver
            .pull_file("emulator-5554", "/data/local/tmp/log.txt", "/tmp/log.txt")
            .await
            .unwrap();
        let log = fake.logged();
        assert!(log.contains("pull /data/local/tmp/log.txt /tmp/log.txt"));
    }

    #[tokio::test]
    async fn screenshot_png_returns_bytes() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        assert_eq!(
            driver.screenshot_png("emulator-5554").await.unwrap(),
            SCREENSHOT
        );
        assert!(fake.logged().contains("exec-out screencap -p"));
    }

    #[test]
    fn log_priority_reads_threadtime_priority_field() {
        // Default adb logcat output is "MM-DD HH:MM:SS.mmm PID TID P TAG: msg";
        // the priority is a field, not the first character of the line.
        let threadtime = concat!(
            "--------- beginning of main\n",
            "12-19 00:40:57.394  1020  1080 D charger: debug\n",
            "12-19 00:40:57.431   558   558 E lowmemorykiller: error\n",
            "12-19 00:40:57.449  3665  3838 W Tag: warn\n",
        );
        assert_eq!(
            filter_logs(threadtime, LogLevel::Error, None),
            "12-19 00:40:57.431   558   558 E lowmemorykiller: error"
        );
        let info = filter_logs(threadtime, LogLevel::Info, None);
        assert!(info.contains("D charger: debug"));
        assert!(info.contains("E lowmemorykiller: error"));
        assert!(!info.contains("beginning of main"));
    }

    #[tokio::test]
    async fn get_logs_filters_by_level_and_package() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());

        let error = driver
            .get_logs("emulator-5554", None, LogLevel::Error, 50)
            .await
            .unwrap();
        assert!(error.contains("E/AndroidRuntime"));
        assert!(!error.contains("W/NotificationService"));
        assert!(!error.contains("I/ActivityManager"));

        let warn = driver
            .get_logs("emulator-5554", None, LogLevel::Warn, 50)
            .await
            .unwrap();
        assert!(warn.contains("W/NotificationService"));
        assert!(warn.contains("E/AndroidRuntime"));
        assert!(!warn.contains("I/ActivityManager"));

        let info = driver
            .get_logs("emulator-5554", None, LogLevel::Info, 50)
            .await
            .unwrap();
        assert!(info.contains("I/ActivityManager"));
        assert!(info.contains("D/ActivityManager"));
        assert!(info.contains("W/NotificationService"));
        assert!(info.contains("E/AndroidRuntime"));

        let filtered = driver
            .get_logs("emulator-5554", Some("com.example.app"), LogLevel::Info, 50)
            .await
            .unwrap();
        assert!(filtered.contains("Started com.example.app"));
        assert!(filtered.contains("Fatal error in com.example.app"));
        assert!(!filtered.contains("W/NotificationService"));
    }

    #[tokio::test]
    async fn foreground_package_reads_dumpsys_window() {
        let fake = FakeAdb::new(XML, LOGCAT, SCREENSHOT);
        let driver = AndroidDriver::with_adb(fake.script.clone());
        assert_eq!(
            driver.foreground_package("emulator-5554").await.unwrap(),
            "com.example.app/.MainActivity"
        );
        assert!(fake.logged().contains("dumpsys window windows"));
    }
}
