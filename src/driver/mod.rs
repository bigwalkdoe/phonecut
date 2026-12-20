use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub mod android;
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

    /// Resolve an optional `device_id` to a concrete target.
    ///
    /// When `device_id` is `None`, both backends are queried: zero connected
    /// devices returns a "run phonecut doctor" error, and more than one returns
    /// an error listing the available ids so the caller can disambiguate.
    pub async fn resolve(&self, device_id: Option<&str>) -> anyhow::Result<String> {
        let Some(device_id) = device_id else {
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
            // adb lists devices it cannot drive yet (e.g. USB debugging off or
            // the RSA prompt not accepted); report them with a useful hint
            // instead of handing their ids to later adb calls.
            let (not_ready, mut ready): (Vec<_>, Vec<_>) = devices.into_iter().partition(|d| {
                d.platform == Platform::Android
                    && matches!(
                        d.state.to_ascii_lowercase().as_str(),
                        "unauthorized" | "offline" | "no permissions"
                    )
            });
            if ready.is_empty() && !not_ready.is_empty() {
                let described: Vec<String> = not_ready
                    .iter()
                    .map(|d| format!("{} ({})", d.device_id, d.state))
                    .collect();
                anyhow::bail!(
                    "Android device(s) connected but not ready: {}. Enable USB debugging in developer options and accept the RSA prompt on the phone (or run 'phonecut doctor').",
                    described.join(", ")
                );
            }
            return match ready.len() {
                0 => anyhow::bail!(
                    "No active Android devices or booted iOS Simulators found. If your phone is connected via USB, enable USB debugging in developer options and accept the RSA prompt. Run 'phonecut doctor' to check your setup."
                ),
                1 => Ok(ready.remove(0).device_id),
                _ => {
                    let ids: Vec<&str> = ready.iter().map(|d| d.device_id.as_str()).collect();
                    anyhow::bail!(
                        "Multiple devices/simulators are connected: {}. Specify device_id with one of these ids.",
                        ids.join(", ")
                    );
                }
            };
        };
        Ok(device_id.to_string())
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
    use super::Rect;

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
    }

    fn assert_device_driver<T: DeviceDriver>() {}

    #[test]
    fn mock_driver_satisfies_device_driver_trait() {
        assert_device_driver::<MockDriver>();
    }

    #[test]
    fn concrete_drivers_implement_dyn_device_driver() {
        use super::DynDeviceDriver;
        use std::sync::Arc;
        let _a: Arc<dyn DynDeviceDriver> = Arc::new(super::android::AndroidDriver::new());
        let _i: Arc<dyn DynDeviceDriver> = Arc::new(super::ios::IosDriver::new());
    }
}
