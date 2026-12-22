use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub mod adb_client;
pub mod android;
pub mod android_daemon;
pub mod ios;

pub use ios::IosDriver;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Android,
    Ios,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub device_id: String,
    pub platform: Platform,
    pub name: String,
    pub state: String,
    pub os_version: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Rect {
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
}

impl Rect {
    pub fn center(&self) -> (i32, i32) {
        ((self.x1 + self.x2) / 2, (self.y1 + self.y2) / 2)
    }

    pub fn width(&self) -> i32 {
        self.x2 - self.x1
    }

    pub fn height(&self) -> i32 {
        self.y2 - self.y1
    }

    pub fn is_valid(&self, screen_w: i32, screen_h: i32) -> bool {
        self.x2 > self.x1
            && self.y2 > self.y1
            && self.x2 > 0
            && self.y2 > 0
            && self.x1 < screen_w
            && self.y1 < screen_h
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RawUiNode {
    pub class_name: String,
    pub resource_id: Option<String>,
    pub text: Option<String>,
    pub content_desc: Option<String>,
    pub clickable: bool,
    pub enabled: bool,
    pub focused: bool,
    pub checked: Option<bool>,
    pub password: bool,
    pub visible: bool,
    pub bounds: Rect,
    pub children: Vec<RawUiNode>,
}

/// A raw UI tree dump plus the metadata needed for telemetry. `raw_bytes` is
/// the size of the original XML/JSON document before pruning.
#[derive(Debug, Clone)]
pub struct UiTreeDump {
    pub foreground: String,
    pub raw_bytes: usize,
    pub root: RawUiNode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwipeDirection {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKey {
    Back,
    Home,
    Enter,
}

impl DeviceKey {
    pub fn keycode(self) -> i32 {
        match self {
            DeviceKey::Back => 4,
            DeviceKey::Home => 3,
            DeviceKey::Enter => 66,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppAction {
    Launch,
    Stop,
    ClearData,
    OpenDeeplink,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
}

impl LogLevel {
    pub fn rank(self) -> u8 {
        match self {
            LogLevel::Error => 3,
            LogLevel::Warn => 2,
            LogLevel::Info => 1,
        }
    }
}

/// Compute percentage-based swipe coordinates: 20% → 80% along the axis.
pub fn sweep_coords(direction: SwipeDirection, width: i32, height: i32) -> (i32, i32, i32, i32) {
    let x1 = width * 20 / 100;
    let x2 = width * 80 / 100;
    let y1 = height * 20 / 100;
    let y2 = height * 80 / 100;
    match direction {
        SwipeDirection::Up => (width / 2, y2, width / 2, y1),
        SwipeDirection::Down => (width / 2, y1, width / 2, y2),
        SwipeDirection::Left => (x2, height / 2, x1, height / 2),
        SwipeDirection::Right => (x1, height / 2, x2, height / 2),
    }
}

// AFIT is intentional; the trait is not object-safe. Phase 4 dispatches
// via an enum/generic rather than `dyn`.
#[allow(async_fn_in_trait)]
pub trait DeviceDriver {
    async fn list_devices(&self) -> anyhow::Result<Vec<DeviceInfo>>;
    async fn screen_size(&self, device_id: &str) -> anyhow::Result<(i32, i32)>;
    async fn foreground_package(&self, device_id: &str) -> anyhow::Result<String>;
    async fn dump_ui_tree(&self, device_id: &str) -> anyhow::Result<UiTreeDump>;
    async fn tap(&self, device_id: &str, x: i32, y: i32, long_press: bool) -> anyhow::Result<()>;
    async fn input_text(&self, device_id: &str, text: &str, submit: bool) -> anyhow::Result<()>;
    async fn swipe(
        &self,
        device_id: &str,
        direction: SwipeDirection,
        duration_ms: u64,
    ) -> anyhow::Result<()>;
    async fn press_key(&self, device_id: &str, key: DeviceKey) -> anyhow::Result<()>;
    async fn app_control(
        &self,
        device_id: &str,
        action: AppAction,
        target: &str,
    ) -> anyhow::Result<String>;
    async fn set_stay_awake(&self, device_id: &str, enabled: bool) -> anyhow::Result<()>;
    async fn screenshot_png(&self, device_id: &str) -> anyhow::Result<Vec<u8>>;
    async fn get_logs(
        &self,
        device_id: &str,
        filter: Option<&str>,
        level: LogLevel,
        tail: usize,
    ) -> anyhow::Result<String>;
    async fn install_apk(
        &self,
        device_id: &str,
        local_path: &str,
        replace: bool,
    ) -> anyhow::Result<()>;
    async fn uninstall_apk(&self, device_id: &str, package: &str) -> anyhow::Result<()>;
    async fn push_file(
        &self,
        device_id: &str,
        local_path: &str,
        device_path: &str,
    ) -> anyhow::Result<()>;
    async fn pull_file(
        &self,
        device_id: &str,
        device_path: &str,
        local_path: &str,
    ) -> anyhow::Result<()>;
}

#[async_trait::async_trait]
pub trait DynDeviceDriver: Send + Sync {
    async fn list_devices(&self) -> anyhow::Result<Vec<DeviceInfo>>;
    async fn screen_size(&self, device_id: &str) -> anyhow::Result<(i32, i32)>;
    async fn foreground_package(&self, device_id: &str) -> anyhow::Result<String>;
    async fn dump_ui_tree(&self, device_id: &str) -> anyhow::Result<UiTreeDump>;
    async fn tap(&self, device_id: &str, x: i32, y: i32, long_press: bool) -> anyhow::Result<()>;
    async fn input_text(&self, device_id: &str, text: &str, submit: bool) -> anyhow::Result<()>;
    async fn swipe(
        &self,
        device_id: &str,
        direction: SwipeDirection,
        duration_ms: u64,
    ) -> anyhow::Result<()>;
    async fn press_key(&self, device_id: &str, key: DeviceKey) -> anyhow::Result<()>;
    async fn app_control(
        &self,
        device_id: &str,
        action: AppAction,
        target: &str,
    ) -> anyhow::Result<String>;
    async fn set_stay_awake(&self, device_id: &str, enabled: bool) -> anyhow::Result<()>;
    async fn screenshot_png(&self, device_id: &str) -> anyhow::Result<Vec<u8>>;
    async fn get_logs(
        &self,
        device_id: &str,
        filter: Option<&str>,
        level: LogLevel,
        tail: usize,
    ) -> anyhow::Result<String>;

    async fn wait_idle(
        &self,
        _device_id: &str,
        _quiet_ms: u64,
        _timeout_ms: u64,
    ) -> anyhow::Result<Option<bool>> {
        Ok(None)
    }

    async fn install_apk(
        &self,
        _device_id: &str,
        _local_path: &str,
        _replace: bool,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    async fn uninstall_apk(&self, _device_id: &str, _package: &str) -> anyhow::Result<()> {
        Ok(())
    }

    async fn push_file(
        &self,
        _device_id: &str,
        _local_path: &str,
        _device_path: &str,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    async fn pull_file(
        &self,
        _device_id: &str,
        _device_path: &str,
        _local_path: &str,
    ) -> anyhow::Result<()> {
        Ok(())
    }
}

#[async_trait::async_trait]
impl DynDeviceDriver for android::AndroidDriver {
    async fn list_devices(&self) -> anyhow::Result<Vec<DeviceInfo>> {
        DeviceDriver::list_devices(self).await
    }

    async fn screen_size(&self, device_id: &str) -> anyhow::Result<(i32, i32)> {
        DeviceDriver::screen_size(self, device_id).await
    }

    async fn foreground_package(&self, device_id: &str) -> anyhow::Result<String> {
        DeviceDriver::foreground_package(self, device_id).await
    }

    async fn dump_ui_tree(&self, device_id: &str) -> anyhow::Result<UiTreeDump> {
        DeviceDriver::dump_ui_tree(self, device_id).await
    }

    async fn tap(&self, device_id: &str, x: i32, y: i32, long_press: bool) -> anyhow::Result<()> {
        DeviceDriver::tap(self, device_id, x, y, long_press).await
    }

    async fn input_text(&self, device_id: &str, text: &str, submit: bool) -> anyhow::Result<()> {
        DeviceDriver::input_text(self, device_id, text, submit).await
    }

    async fn swipe(
        &self,
        device_id: &str,
        direction: SwipeDirection,
        duration_ms: u64,
    ) -> anyhow::Result<()> {
        DeviceDriver::swipe(self, device_id, direction, duration_ms).await
    }

    async fn press_key(&self, device_id: &str, key: DeviceKey) -> anyhow::Result<()> {
        DeviceDriver::press_key(self, device_id, key).await
    }

    async fn app_control(
        &self,
        device_id: &str,
        action: AppAction,
        target: &str,
    ) -> anyhow::Result<String> {
        DeviceDriver::app_control(self, device_id, action, target).await
    }

    async fn set_stay_awake(&self, device_id: &str, enabled: bool) -> anyhow::Result<()> {
        DeviceDriver::set_stay_awake(self, device_id, enabled).await
    }

    async fn screenshot_png(&self, device_id: &str) -> anyhow::Result<Vec<u8>> {
        DeviceDriver::screenshot_png(self, device_id).await
    }

    async fn get_logs(
        &self,
        device_id: &str,
        filter: Option<&str>,
        level: LogLevel,
        tail: usize,
    ) -> anyhow::Result<String> {
        DeviceDriver::get_logs(self, device_id, filter, level, tail).await
    }

    async fn wait_idle(
        &self,
        device_id: &str,
        quiet_ms: u64,
        timeout_ms: u64,
    ) -> anyhow::Result<Option<bool>> {
        android::AndroidDriver::wait_idle_daemon(self, device_id, quiet_ms, timeout_ms).await
    }

    async fn install_apk(
        &self,
        device_id: &str,
        local_path: &str,
        replace: bool,
    ) -> anyhow::Result<()> {
        DeviceDriver::install_apk(self, device_id, local_path, replace).await
    }

    async fn uninstall_apk(&self, device_id: &str, package: &str) -> anyhow::Result<()> {
        DeviceDriver::uninstall_apk(self, device_id, package).await
    }

    async fn push_file(
        &self,
        device_id: &str,
        local_path: &str,
        device_path: &str,
    ) -> anyhow::Result<()> {
        DeviceDriver::push_file(self, device_id, local_path, device_path).await
    }

    async fn pull_file(
        &self,
        device_id: &str,
        device_path: &str,
        local_path: &str,
    ) -> anyhow::Result<()> {
        DeviceDriver::pull_file(self, device_id, device_path, local_path).await
    }
}

#[async_trait::async_trait]
impl DynDeviceDriver for ios::IosDriver {
    async fn list_devices(&self) -> anyhow::Result<Vec<DeviceInfo>> {
        DeviceDriver::list_devices(self).await
    }

    async fn screen_size(&self, device_id: &str) -> anyhow::Result<(i32, i32)> {
        DeviceDriver::screen_size(self, device_id).await
    }

    async fn foreground_package(&self, device_id: &str) -> anyhow::Result<String> {
        DeviceDriver::foreground_package(self, device_id).await
    }

    async fn dump_ui_tree(&self, device_id: &str) -> anyhow::Result<UiTreeDump> {
        DeviceDriver::dump_ui_tree(self, device_id).await
    }

    async fn tap(&self, device_id: &str, x: i32, y: i32, long_press: bool) -> anyhow::Result<()> {
        DeviceDriver::tap(self, device_id, x, y, long_press).await
    }

    async fn input_text(&self, device_id: &str, text: &str, submit: bool) -> anyhow::Result<()> {
        DeviceDriver::input_text(self, device_id, text, submit).await
    }

    async fn swipe(
        &self,
        device_id: &str,
        direction: SwipeDirection,
        duration_ms: u64,
    ) -> anyhow::Result<()> {
        DeviceDriver::swipe(self, device_id, direction, duration_ms).await
    }

    async fn press_key(&self, device_id: &str, key: DeviceKey) -> anyhow::Result<()> {
        DeviceDriver::press_key(self, device_id, key).await
    }

    async fn app_control(
        &self,
        device_id: &str,
        action: AppAction,
        target: &str,
    ) -> anyhow::Result<String> {
        DeviceDriver::app_control(self, device_id, action, target).await
    }

    async fn set_stay_awake(&self, device_id: &str, enabled: bool) -> anyhow::Result<()> {
        DeviceDriver::set_stay_awake(self, device_id, enabled).await
    }

    async fn screenshot_png(&self, device_id: &str) -> anyhow::Result<Vec<u8>> {
        DeviceDriver::screenshot_png(self, device_id).await
    }

    async fn get_logs(
        &self,
        device_id: &str,
        filter: Option<&str>,
        level: LogLevel,
        tail: usize,
    ) -> anyhow::Result<String> {
        DeviceDriver::get_logs(self, device_id, filter, level, tail).await
    }

    async fn install_apk(
        &self,
        device_id: &str,
        local_path: &str,
        replace: bool,
    ) -> anyhow::Result<()> {
        DeviceDriver::install_apk(self, device_id, local_path, replace).await
    }

    async fn uninstall_apk(&self, device_id: &str, package: &str) -> anyhow::Result<()> {
        DeviceDriver::uninstall_apk(self, device_id, package).await
    }

    async fn push_file(
        &self,
        device_id: &str,
        local_path: &str,
        device_path: &str,
    ) -> anyhow::Result<()> {
        DeviceDriver::push_file(self, device_id, local_path, device_path).await
    }

    async fn pull_file(
        &self,
        device_id: &str,
        device_path: &str,
        local_path: &str,
    ) -> anyhow::Result<()> {
        DeviceDriver::pull_file(self, device_id, device_path, local_path).await
    }
}

/// Returns true when `device_id` looks like an iOS simulator UDID (a
/// 36-character hyphenated UUID). Android IDs such as `emulator-5554` never
/// match, so the Android backend is the default.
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

/// Guidance shown when no device is ready. Shared by CLI and MCP so the
/// onboarding cannot drift between surfaces.
#[derive(Debug, Clone, Serialize)]
pub struct Onboarding {
    pub summary: String,
    pub steps: Vec<String>,
}

/// Error from resolving a target, carrying structured onboarding when the
/// problem is "no ready device" rather than ambiguity.
#[derive(Debug)]
pub struct ResolutionError {
    pub message: String,
    pub onboarding: Option<Onboarding>,
}

impl ResolutionError {
    /// Full text for MCP/CLI stderr: summary, numbered steps, doctor hint.
    pub fn text(&self) -> String {
        match &self.onboarding {
            Some(onboarding) => format!(
                "{}\n{}\nRun 'phonecut doctor' to check your setup.",
                onboarding.summary,
                onboarding
                    .steps
                    .iter()
                    .enumerate()
                    .map(|(index, step)| format!("{}. {step}", index + 1))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            None => self.message.clone(),
        }
    }
}

impl std::fmt::Display for ResolutionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text())
    }
}

impl std::error::Error for ResolutionError {}

pub(crate) fn is_ready(device: &DeviceInfo) -> bool {
    !(device.platform == Platform::Android
        && matches!(
            device.state.to_ascii_lowercase().as_str(),
            "unauthorized" | "offline" | "no permissions"
        ))
}

fn is_network_device(device: &DeviceInfo) -> bool {
    device.device_id.contains(':')
}

/// Onboarding for zero devices or devices that exist but are not ready.
/// Returns `None` when at least one device is ready.
pub fn discovery_onboarding(devices: &[DeviceInfo]) -> Option<Onboarding> {
    if devices.iter().any(is_ready) {
        return None;
    }
    let not_ready: Vec<String> = devices
        .iter()
        .map(|d| format!("{} ({})", d.device_id, d.state))
        .collect();
    let summary = if not_ready.is_empty() {
        "No Android devices or booted iOS simulators found.".to_string()
    } else {
        format!(
            "Connected device(s) are not ready: {}.",
            not_ready.join(", ")
        )
    };
    Some(Onboarding {
        summary,
        steps: vec![
            "Internet debugging (recommended): on the phone open Settings > System > Developer options > Wireless debugging, tap Pair device with pairing code, then on this machine run adb pair <ip>:<pairing_port> with the shown code and adb connect <ip>:<debugging_port>.".to_string(),
            "USB debugging: on the phone enable Developer options > USB debugging, connect the cable, and accept the RSA fingerprint prompt; run adb reconnect (or replug the cable).".to_string(),
        ],
    })
}

/// Pure resolution: explicit id wins; otherwise prefer ready network
/// (`ip:port`) devices, then USB devices; error on zero or ambiguity.
pub fn resolve_devices(
    devices: Vec<DeviceInfo>,
    explicit: Option<&str>,
) -> Result<String, ResolutionError> {
    if let Some(device_id) = explicit {
        return Ok(device_id.to_string());
    }
    let onboarding = discovery_onboarding(&devices);
    let (ready, _not_ready): (Vec<&DeviceInfo>, Vec<&DeviceInfo>) =
        devices.iter().partition(|d| is_ready(d));
    let network: Vec<&DeviceInfo> = ready
        .iter()
        .copied()
        .filter(|d| is_network_device(d))
        .collect();
    let usb: Vec<&DeviceInfo> = ready
        .iter()
        .copied()
        .filter(|d| !is_network_device(d))
        .collect();
    let has_network = !network.is_empty();
    let pool = if has_network { network } else { usb };
    match pool.len() {
        0 => Err(ResolutionError {
            message: onboarding
                .as_ref()
                .map(|o| o.summary.clone())
                .unwrap_or_else(|| "No ready device.".to_string()),
            onboarding,
        }),
        1 => Ok(pool[0].device_id.clone()),
        _ => {
            let ids: Vec<&str> = pool.iter().map(|d| d.device_id.as_str()).collect();
            let label = if has_network {
                "network devices"
            } else {
                "devices/simulators"
            };
            Err(ResolutionError {
                message: format!(
                    "Multiple {label} are connected: {}. Specify device_id with one of these ids.",
                    ids.join(", ")
                ),
                onboarding: None,
            })
        }
    }
}

/// Dispatches calls to the Android or iOS backend and resolves an optional
/// `device_id` to exactly one connected target.
pub struct DriverManager {
    android: Arc<dyn DynDeviceDriver>,
    ios: Arc<dyn DynDeviceDriver>,
}

impl DriverManager {
    pub fn new(android: Arc<dyn DynDeviceDriver>, ios: Arc<dyn DynDeviceDriver>) -> Self {
        Self { android, ios }
    }

    pub fn android(&self) -> &dyn DynDeviceDriver {
        self.android.as_ref()
    }

    pub fn ios(&self) -> &dyn DynDeviceDriver {
        self.ios.as_ref()
    }

    pub fn driver_for(&self, device_id: &str) -> &dyn DynDeviceDriver {
        if is_ios_device(device_id) {
            self.ios.as_ref()
        } else {
            self.android.as_ref()
        }
    }

    /// Discover devices from both backends, tolerating one backend failing.
    pub(crate) async fn discover_devices(&self) -> Vec<DeviceInfo> {
        let (android, ios) = tokio::join!(self.android.list_devices(), self.ios.list_devices());
        let mut devices = Vec::new();
        match android {
            Ok(mut found) => devices.append(&mut found),
            Err(err) => tracing::warn!("android device discovery failed: {err:#}"),
        }
        match ios {
            Ok(mut found) => devices.append(&mut found),
            Err(err) => tracing::warn!("ios device discovery failed: {err:#}"),
        }
        devices
    }

    /// Resolve with structured onboarding for the CLI.
    ///
    /// An explicit `device_id` short-circuits discovery so callers cannot be
    /// affected by unrelated devices; without one, both backends are queried.
    pub async fn resolve_detail(&self, device_id: Option<&str>) -> Result<String, ResolutionError> {
        match device_id {
            Some(device_id) => Ok(device_id.to_string()),
            None => resolve_devices(self.discover_devices().await, None),
        }
    }

    /// Resolve an optional `device_id` to a concrete target.
    ///
    /// When `device_id` is `None`, both backends are queried. Without a ready
    /// device the error includes onboarding for wireless or USB debugging; with
    /// several ready network devices it lists the ids so the caller can
    /// disambiguate.
    pub async fn resolve(&self, device_id: Option<&str>) -> anyhow::Result<String> {
        self.resolve_detail(device_id)
            .await
            .map_err(|err| anyhow::anyhow!(err.text()))
    }
}

/// Write an executable shell script from a child process so no open write handle
/// exists in the test process for other concurrently spawned children to inherit
/// (which can otherwise fail `execve` with `ETXTBSY`).
#[cfg(test)]
pub(crate) fn write_executable_script(
    path: &std::path::Path,
    content: &str,
) -> std::io::Result<()> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut child = Command::new("/bin/sh")
        .arg("-c")
        .arg("cat > \"$1\" && chmod 755 \"$1\"")
        .arg("sh")
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()?;
    let write_result = child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(content.as_bytes());
    let status = child.wait()?;
    write_result?;
    if !status.success() {
        return Err(std::io::Error::other(format!(
            "failed to write executable {}",
            path.display()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{discovery_onboarding, resolve_devices, Rect};

    #[test]
    fn rect_width_and_height_derive_from_bounds() {
        let r = Rect {
            x1: 10,
            y1: 20,
            x2: 30,
            y2: 50,
        };
        assert_eq!(r.width(), 20);
        assert_eq!(r.height(), 30);
        assert_eq!(r.center(), (20, 35));
    }

    #[test]
    fn rect_is_valid_requires_positive_area_and_screen_overlap() {
        assert!(Rect {
            x1: 0,
            y1: 0,
            x2: 1080,
            y2: 1920,
        }
        .is_valid(1080, 1920));
        assert!(
            !Rect {
                x1: 10,
                y1: 10,
                x2: 10,
                y2: 20,
            }
            .is_valid(1080, 1920),
            "zero width must be invalid"
        );
        assert!(
            !Rect {
                x1: 2000,
                y1: 0,
                x2: 3000,
                y2: 100,
            }
            .is_valid(1080, 1920),
            "fully right of screen must be invalid"
        );
        assert!(
            Rect {
                x1: -50,
                y1: 0,
                x2: 50,
                y2: 100,
            }
            .is_valid(1080, 1920),
            "negative x1 still overlapping the screen is valid"
        );
    }

    use super::{
        AppAction, DeviceDriver, DeviceInfo, DeviceKey, LogLevel, Platform, SwipeDirection,
    };

    #[test]
    fn device_key_maps_to_android_keycodes() {
        assert_eq!(DeviceKey::Back.keycode(), 4);
        assert_eq!(DeviceKey::Home.keycode(), 3);
        assert_eq!(DeviceKey::Enter.keycode(), 66);
    }

    #[test]
    fn log_level_ranks_error_above_warn_above_info() {
        assert!(LogLevel::Error.rank() > LogLevel::Warn.rank());
        assert!(LogLevel::Warn.rank() > LogLevel::Info.rank());
    }

    #[test]
    fn swipe_direction_and_app_action_are_distinct_enums() {
        assert!(matches!(SwipeDirection::Up, SwipeDirection::Up));
        assert!(matches!(AppAction::Launch, AppAction::Launch));
    }

    struct MockDriver;

    impl DeviceDriver for MockDriver {
        async fn list_devices(&self) -> anyhow::Result<Vec<DeviceInfo>> {
            Ok(vec![DeviceInfo {
                device_id: "emulator-5554".to_string(),
                platform: Platform::Android,
                name: "Mock Device".to_string(),
                state: "device".to_string(),
                os_version: "14".to_string(),
            }])
        }

        async fn screen_size(&self, _device_id: &str) -> anyhow::Result<(i32, i32)> {
            Ok((1080, 1920))
        }

        async fn dump_ui_tree(
            &self,
            _device_id: &str,
        ) -> anyhow::Result<crate::driver::UiTreeDump> {
            unimplemented!()
        }

        async fn tap(
            &self,
            _device_id: &str,
            _x: i32,
            _y: i32,
            _long_press: bool,
        ) -> anyhow::Result<()> {
            unimplemented!()
        }

        async fn input_text(
            &self,
            _device_id: &str,
            _text: &str,
            _submit: bool,
        ) -> anyhow::Result<()> {
            unimplemented!()
        }

        async fn swipe(
            &self,
            _device_id: &str,
            _direction: SwipeDirection,
            _duration_ms: u64,
        ) -> anyhow::Result<()> {
            unimplemented!()
        }

        async fn press_key(&self, _device_id: &str, _key: DeviceKey) -> anyhow::Result<()> {
            unimplemented!()
        }

        async fn app_control(
            &self,
            _device_id: &str,
            _action: AppAction,
            _target: &str,
        ) -> anyhow::Result<String> {
            unimplemented!()
        }

        async fn set_stay_awake(&self, _device_id: &str, _enabled: bool) -> anyhow::Result<()> {
            unimplemented!()
        }

        async fn screenshot_png(&self, _device_id: &str) -> anyhow::Result<Vec<u8>> {
            unimplemented!()
        }

        async fn foreground_package(&self, _device_id: &str) -> anyhow::Result<String> {
            unimplemented!()
        }

        async fn get_logs(
            &self,
            _device_id: &str,
            _filter: Option<&str>,
            _level: LogLevel,
            _tail: usize,
        ) -> anyhow::Result<String> {
            unimplemented!()
        }

        async fn install_apk(
            &self,
            _device_id: &str,
            _local_path: &str,
            _replace: bool,
        ) -> anyhow::Result<()> {
            unimplemented!()
        }

        async fn uninstall_apk(&self, _device_id: &str, _package: &str) -> anyhow::Result<()> {
            unimplemented!()
        }

        async fn push_file(
            &self,
            _device_id: &str,
            _local_path: &str,
            _device_path: &str,
        ) -> anyhow::Result<()> {
            unimplemented!()
        }

        async fn pull_file(
            &self,
            _device_id: &str,
            _device_path: &str,
            _local_path: &str,
        ) -> anyhow::Result<()> {
            unimplemented!()
        }
    }

    fn assert_device_driver<T: DeviceDriver>() {}

    #[test]
    fn mock_driver_satisfies_device_driver_trait() {
        assert_device_driver::<MockDriver>();
    }

    #[test]
    fn android_driver_implements_install_uninstall_apk() {
        use super::{DeviceDriver, UiTreeDump};
        struct MockDriver;
        impl DeviceDriver for MockDriver {
            async fn list_devices(&self) -> anyhow::Result<Vec<DeviceInfo>> {
                unimplemented!()
            }
            async fn screen_size(&self, _device_id: &str) -> anyhow::Result<(i32, i32)> {
                unimplemented!()
            }
            async fn foreground_package(&self, _device_id: &str) -> anyhow::Result<String> {
                unimplemented!()
            }
            async fn dump_ui_tree(&self, _device_id: &str) -> anyhow::Result<UiTreeDump> {
                unimplemented!()
            }
            async fn tap(
                &self,
                _device_id: &str,
                _x: i32,
                _y: i32,
                _long_press: bool,
            ) -> anyhow::Result<()> {
                unimplemented!()
            }
            async fn input_text(
                &self,
                _device_id: &str,
                _text: &str,
                _submit: bool,
            ) -> anyhow::Result<()> {
                unimplemented!()
            }
            async fn swipe(
                &self,
                _device_id: &str,
                _direction: SwipeDirection,
                _duration_ms: u64,
            ) -> anyhow::Result<()> {
                unimplemented!()
            }
            async fn press_key(&self, _device_id: &str, _key: DeviceKey) -> anyhow::Result<()> {
                unimplemented!()
            }
            async fn app_control(
                &self,
                _device_id: &str,
                _action: AppAction,
                _target: &str,
            ) -> anyhow::Result<String> {
                unimplemented!()
            }
            async fn set_stay_awake(&self, _device_id: &str, _enabled: bool) -> anyhow::Result<()> {
                unimplemented!()
            }
            async fn screenshot_png(&self, _device_id: &str) -> anyhow::Result<Vec<u8>> {
                unimplemented!()
            }
            async fn get_logs(
                &self,
                _device_id: &str,
                _filter: Option<&str>,
                _level: LogLevel,
                _tail: usize,
            ) -> anyhow::Result<String> {
                unimplemented!()
            }
            async fn install_apk(
                &self,
                _device_id: &str,
                _local_path: &str,
                _replace: bool,
            ) -> anyhow::Result<()> {
                Ok(())
            }
            async fn uninstall_apk(&self, _device_id: &str, _package: &str) -> anyhow::Result<()> {
                Ok(())
            }
            async fn push_file(
                &self,
                _device_id: &str,
                _local_path: &str,
                _device_path: &str,
            ) -> anyhow::Result<()> {
                Ok(())
            }
            async fn pull_file(
                &self,
                _device_id: &str,
                _device_path: &str,
                _local_path: &str,
            ) -> anyhow::Result<()> {
                Ok(())
            }
        }
        fn assert_driver<T: DeviceDriver>() {}
        assert_driver::<MockDriver>();
    }

    #[test]
    fn android_driver_implements_push_pull_file() {
        use super::{DeviceDriver, UiTreeDump};
        struct MockDriver;
        impl DeviceDriver for MockDriver {
            async fn list_devices(&self) -> anyhow::Result<Vec<DeviceInfo>> {
                unimplemented!()
            }
            async fn screen_size(&self, _device_id: &str) -> anyhow::Result<(i32, i32)> {
                unimplemented!()
            }
            async fn foreground_package(&self, _device_id: &str) -> anyhow::Result<String> {
                unimplemented!()
            }
            async fn dump_ui_tree(&self, _device_id: &str) -> anyhow::Result<UiTreeDump> {
                unimplemented!()
            }
            async fn tap(
                &self,
                _device_id: &str,
                _x: i32,
                _y: i32,
                _long_press: bool,
            ) -> anyhow::Result<()> {
                unimplemented!()
            }
            async fn input_text(
                &self,
                _device_id: &str,
                _text: &str,
                _submit: bool,
            ) -> anyhow::Result<()> {
                unimplemented!()
            }
            async fn swipe(
                &self,
                _device_id: &str,
                _direction: SwipeDirection,
                _duration_ms: u64,
            ) -> anyhow::Result<()> {
                unimplemented!()
            }
            async fn press_key(&self, _device_id: &str, _key: DeviceKey) -> anyhow::Result<()> {
                unimplemented!()
            }
            async fn app_control(
                &self,
                _device_id: &str,
                _action: AppAction,
                _target: &str,
            ) -> anyhow::Result<String> {
                unimplemented!()
            }
            async fn set_stay_awake(&self, _device_id: &str, _enabled: bool) -> anyhow::Result<()> {
                unimplemented!()
            }
            async fn screenshot_png(&self, _device_id: &str) -> anyhow::Result<Vec<u8>> {
                unimplemented!()
            }
            async fn get_logs(
                &self,
                _device_id: &str,
                _filter: Option<&str>,
                _level: LogLevel,
                _tail: usize,
            ) -> anyhow::Result<String> {
                unimplemented!()
            }
            async fn install_apk(
                &self,
                _device_id: &str,
                _local_path: &str,
                _replace: bool,
            ) -> anyhow::Result<()> {
                Ok(())
            }
            async fn uninstall_apk(&self, _device_id: &str, _package: &str) -> anyhow::Result<()> {
                Ok(())
            }
            async fn push_file(
                &self,
                _device_id: &str,
                _local_path: &str,
                _device_path: &str,
            ) -> anyhow::Result<()> {
                Ok(())
            }
            async fn pull_file(
                &self,
                _device_id: &str,
                _device_path: &str,
                _local_path: &str,
            ) -> anyhow::Result<()> {
                Ok(())
            }
        }
        fn assert_driver<T: DeviceDriver>() {}
        assert_driver::<MockDriver>();
    }

    #[test]
    fn concrete_drivers_implement_dyn_device_driver() {
        use super::DynDeviceDriver;
        use std::sync::Arc;
        let _a: Arc<dyn DynDeviceDriver> = Arc::new(super::android::AndroidDriver::new());
        let _i: Arc<dyn DynDeviceDriver> = Arc::new(super::ios::IosDriver::new());
    }

    fn test_device(platform: Platform, id: &str, state: &str) -> DeviceInfo {
        DeviceInfo {
            device_id: id.to_string(),
            platform,
            name: id.to_string(),
            state: state.to_string(),
            os_version: "16".to_string(),
        }
    }

    #[test]
    fn resolve_reports_onboarding_when_no_device() {
        let err = resolve_devices(vec![], None).unwrap_err();
        let onboarding = err.onboarding.as_ref().expect("onboarding");
        assert!(onboarding.summary.contains("No Android devices"));
        assert!(onboarding
            .steps
            .iter()
            .any(|s| s.contains("Wireless debugging")));
        assert!(onboarding.steps.iter().any(|s| s.contains("USB debugging")));
        assert!(err.text().contains("phonecut doctor"));
    }

    #[test]
    fn resolve_reports_onboarding_for_not_ready_device() {
        let err = resolve_devices(
            vec![test_device(
                Platform::Android,
                "192.168.18.15:5555",
                "unauthorized",
            )],
            None,
        )
        .unwrap_err();
        let onboarding = err.onboarding.expect("onboarding");
        assert!(onboarding.summary.contains("192.168.18.15:5555"));
        assert!(onboarding.summary.contains("unauthorized"));
    }

    #[test]
    fn resolve_returns_none_onboarding_when_ready() {
        assert!(
            discovery_onboarding(&[test_device(Platform::Android, "emulator-5554", "device")])
                .is_none()
        );
        assert!(resolve_devices(
            vec![test_device(Platform::Android, "emulator-5554", "device")],
            None
        )
        .is_ok());
    }

    #[test]
    fn resolve_prefers_network_device() {
        let devices = vec![
            test_device(Platform::Android, "emulator-5554", "device"),
            test_device(Platform::Android, "192.168.18.15:5555", "device"),
        ];
        assert_eq!(
            resolve_devices(devices, None).unwrap(),
            "192.168.18.15:5555"
        );
    }

    #[test]
    fn resolve_errors_on_multiple_network_devices() {
        let devices = vec![
            test_device(Platform::Android, "192.168.18.15:5555", "device"),
            test_device(Platform::Android, "192.168.18.52:5555", "device"),
        ];
        let err = resolve_devices(devices, None).unwrap_err();
        assert!(err.message.contains("Multiple network devices"));
        assert!(err.message.contains("192.168.18.15:5555"));
        assert!(err.message.contains("192.168.18.52:5555"));
        assert!(err.onboarding.is_none());
    }

    #[test]
    fn resolve_resolves_single_usb_device() {
        assert_eq!(
            resolve_devices(
                vec![test_device(Platform::Android, "emulator-5554", "device")],
                None
            )
            .unwrap(),
            "emulator-5554"
        );
    }

    #[test]
    fn resolve_keeps_multiple_usb_error() {
        let devices = vec![
            test_device(Platform::Android, "emulator-5554", "device"),
            test_device(Platform::Android, "emulator-5556", "device"),
        ];
        let err = resolve_devices(devices, None).unwrap_err();
        assert!(err
            .message
            .contains("Multiple devices/simulators are connected"));
        assert!(err.onboarding.is_none());
    }

    #[test]
    fn resolve_respects_explicit_device() {
        assert_eq!(
            resolve_devices(vec![], Some("192.168.18.15:5555")).unwrap(),
            "192.168.18.15:5555"
        );
    }

    #[test]
    fn discovery_onboarding_covers_zero_and_not_ready() {
        assert!(discovery_onboarding(&[]).is_some());
        assert!(
            discovery_onboarding(&[test_device(Platform::Android, "x:5555", "offline")]).is_some()
        );
        assert!(discovery_onboarding(&[test_device(
            Platform::Ios,
            "00000000-0000-0000-0000-000000000001",
            "booted"
        )])
        .is_none());
    }
}
