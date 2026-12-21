use std::path::{Path, PathBuf};

use anyhow::{bail, Context};
use globset::Glob;

use crate::driver::AppAction;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Config {
    pub settle_ms: u64,
    pub swipe_ms: u64,
    pub focus_ms: u64,
    pub allow_packages: Vec<String>,
    pub deny_packages: Vec<String>,
    /// Substrings (case-insensitive) that mark a tap as destructive and
    /// require explicit confirmation in batches.
    #[serde(default = "default_confirm_keywords")]
    pub confirm_keywords: Vec<String>,
    /// Resource-id globs that mark a tap as destructive. Empty by default so
    /// resource ids are not inspected unless a user opts in.
    #[serde(default)]
    pub confirm_resource_ids: Vec<String>,
    /// Preview batches without executing them when true.
    #[serde(default)]
    pub dry_run: bool,
    /// Named settle profile override: `ios_simulator`, `android_usb`,
    /// `android_emulator`, `android_wireless`. When unset the profile is
    /// detected from the device id string.
    #[serde(default)]
    pub settle_profile: Option<String>,
    /// After the profile floor, poll pruned-tree hashes every 100ms until two
    /// consecutive hashes match, capped by `max_settle_ms`. Default on in 1.0.
    #[serde(default = "default_true")]
    pub idle_detection: bool,
    /// Ceiling for the idle-detection polling window in milliseconds.
    #[serde(default = "default_max_settle_ms")]
    pub max_settle_ms: u64,
    /// Use direct ADB server socket (127.0.0.1:5037) instead of spawning adb.
    #[serde(default = "default_true")]
    pub android_fast_path: bool,
    /// Try the persistent on-device daemon for Android (falls back automatically).
    #[serde(default = "default_true")]
    pub android_daemon: bool,
    /// ADB server host for direct socket mode.
    #[serde(default = "default_adb_host")]
    pub adb_host: String,
    /// ADB server port for direct socket mode.
    #[serde(default = "default_adb_port")]
    pub adb_port: u16,
    /// On-device daemon TCP port (forward target).
    #[serde(default = "default_daemon_port")]
    pub android_daemon_port: u16,
    /// Quiet window (ms) for daemon event-driven idle wait.
    #[serde(default = "default_daemon_quiet_ms")]
    pub android_daemon_quiet_ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            settle_ms: 200,
            swipe_ms: 200,
            focus_ms: 100,
            allow_packages: Vec::new(),
            deny_packages: Vec::new(),
            confirm_keywords: default_confirm_keywords(),
            confirm_resource_ids: Vec::new(),
            dry_run: false,
            settle_profile: None,
            idle_detection: true,
            max_settle_ms: 3_000,
            android_fast_path: true,
            android_daemon: true,
            adb_host: default_adb_host(),
            adb_port: default_adb_port(),
            android_daemon_port: default_daemon_port(),
            android_daemon_quiet_ms: default_daemon_quiet_ms(),
        }
    }
}

/// Default substrings that flag a tap as destructive in batches.
pub const DEFAULT_CONFIRM_KEYWORDS: &[&str] = &["pay", "purchase", "delete", "transfer", "send"];

fn default_confirm_keywords() -> Vec<String> {
    DEFAULT_CONFIRM_KEYWORDS
        .iter()
        .map(|keyword| (*keyword).to_string())
        .collect()
}

fn default_true() -> bool {
    true
}

fn default_max_settle_ms() -> u64 {
    3_000
}

fn default_adb_host() -> String {
    "127.0.0.1".to_string()
}

fn default_adb_port() -> u16 {
    5037
}

fn default_daemon_port() -> u16 {
    9008
}

fn default_daemon_quiet_ms() -> u64 {
    50
}

/// Platform settle profiles (milliseconds). Explicit per-call `settle_ms`
/// always wins over the detected profile and over `config.settle_ms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettleProfile {
    #[default]
    AndroidUsb,
    AndroidEmulator,
    AndroidWireless,
    IosSimulator,
}

impl SettleProfile {
    pub fn default_ms(self) -> u64 {
        match self {
            SettleProfile::IosSimulator => 150,
            SettleProfile::AndroidUsb => 300,
            SettleProfile::AndroidEmulator => 300,
            SettleProfile::AndroidWireless => 450,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SettleProfile::IosSimulator => "ios_simulator",
            SettleProfile::AndroidUsb => "android_usb",
            SettleProfile::AndroidEmulator => "android_emulator",
            SettleProfile::AndroidWireless => "android_wireless",
        }
    }

    /// Detect a profile from a device id string. iOS cannot be told apart
    /// from the id alone, so callers that know the platform should prefer
    /// [`SettleProfile::for_platform`].
    pub fn detect(device_id: &str) -> Self {
        let id = device_id.trim();
        if id.starts_with("emulator-") || id.contains("emulator") {
            return SettleProfile::AndroidEmulator;
        }
        // Wireless adb connections appear as `host:port`.
        if id.split(':').count() == 2 {
            let parts: Vec<&str> = id.split(':').collect();
            let host_is_ip = parts[0].bytes().all(|b| b.is_ascii_digit() || b == b'.');
            if (host_is_ip || parts[0] == "localhost")
                && !parts[1].is_empty()
                && parts[1].bytes().all(|b| b.is_ascii_digit())
            {
                return SettleProfile::AndroidWireless;
            }
        }
        SettleProfile::AndroidUsb
    }

    /// Detect a profile knowing both platform and device id.
    pub fn for_platform(platform: &crate::driver::Platform, device_id: &str) -> Self {
        match platform {
            crate::driver::Platform::Ios => SettleProfile::IosSimulator,
            crate::driver::Platform::Android => SettleProfile::detect(device_id),
        }
    }
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let cwd = std::env::current_dir().context("failed to determine current directory")?;
        let config_dir = dirs::config_dir();
        Self::load_from(&cwd, config_dir.as_deref(), |key| std::env::var(key).ok())
    }

    pub fn load() -> anyhow::Result<Self> {
        Self::from_env()
    }

    /// Load the effective config and the path it came from (`None` for
    /// built-in defaults).
    pub fn load_with_source() -> anyhow::Result<(Self, Option<PathBuf>)> {
        let cwd = std::env::current_dir().context("failed to determine current directory")?;
        let config_dir = dirs::config_dir();
        Self::load_from_with_source(&cwd, config_dir.as_deref(), |key| std::env::var(key).ok())
    }

    pub(crate) fn load_from_with_source(
        cwd: &Path,
        config_dir: Option<&Path>,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> anyhow::Result<(Self, Option<PathBuf>)> {
        let path = resolve_config_path(cwd, config_dir, &lookup);
        let source = path.clone().filter(|path| path.exists());
        let mut config = match path {
            Some(path) if path.exists() => Self::load_from_path(&path)?,
            _ => Self::default(),
        };
        apply_env_overrides(&mut config, &lookup)?;
        Ok((config, source))
    }

    pub(crate) fn load_from(
        cwd: &Path,
        config_dir: Option<&Path>,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> anyhow::Result<Self> {
        Ok(Self::load_from_with_source(cwd, config_dir, lookup)?.0)
    }

    pub fn load_from_path(path: &Path) -> anyhow::Result<Self> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        let config: Self = serde_json::from_str(&content)
            .with_context(|| format!("failed to parse config {}", path.display()))?;
        Ok(config)
    }

    pub fn is_allowed(&self, _action: AppAction, target: &str) -> anyhow::Result<bool> {
        if matches_any(&self.deny_packages, target)? {
            return Ok(false);
        }
        if !self.allow_packages.is_empty() && !matches_any(&self.allow_packages, target)? {
            return Ok(false);
        }
        Ok(true)
    }

    pub fn check_package(&self, target: &str) -> anyhow::Result<()> {
        if matches_any(&self.deny_packages, target)? {
            bail!("target {target:?} is blocked by deny_packages");
        }
        if !self.allow_packages.is_empty() && !matches_any(&self.allow_packages, target)? {
            bail!("target {target:?} is not in allow_packages");
        }
        Ok(())
    }

    pub fn check_target(&self, _action: AppAction, target: &str) -> anyhow::Result<()> {
        self.check_package(target)
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        for pattern in self.allow_packages.iter().chain(self.deny_packages.iter()) {
            Glob::new(pattern).with_context(|| format!("invalid glob pattern {pattern:?}"))?;
        }
        Ok(())
    }
}

fn matches_any(patterns: &[String], target: &str) -> anyhow::Result<bool> {
    for pattern in patterns {
        let matcher = Glob::new(pattern)
            .with_context(|| format!("invalid glob pattern {pattern:?}"))?
            .compile_matcher();
        if matcher.is_match(target) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn find_project_config(cwd: &Path) -> Option<PathBuf> {
    cwd.ancestors()
        .map(|dir| dir.join(".phonecut.json"))
        .find(|path| path.is_file())
}

fn resolve_config_path(
    cwd: &Path,
    config_dir: Option<&Path>,
    lookup: &impl Fn(&str) -> Option<String>,
) -> Option<PathBuf> {
    if let Some(value) = lookup("PHONECUT_CONFIG") {
        let value = value.trim();
        if !value.is_empty() {
            return Some(PathBuf::from(value));
        }
    }
    find_project_config(cwd)
        .or_else(|| config_dir.map(|dir| dir.join("phonecut").join("config.json")))
}

fn apply_env_overrides(
    config: &mut Config,
    lookup: &impl Fn(&str) -> Option<String>,
) -> anyhow::Result<()> {
    if let Some(value) = lookup("PHONECUT_SETTLE_MS") {
        config.settle_ms = parse_ms("PHONECUT_SETTLE_MS", &value)?;
    }
    if let Some(value) = lookup("PHONECUT_SWIPE_MS") {
        config.swipe_ms = parse_ms("PHONECUT_SWIPE_MS", &value)?;
    }
    if let Some(value) = lookup("PHONECUT_FOCUS_MS") {
        config.focus_ms = parse_ms("PHONECUT_FOCUS_MS", &value)?;
    }
    if let Some(value) = lookup("PHONECUT_ALLOW_PACKAGES") {
        config.allow_packages = parse_package_list(Some(&value));
    }
    if let Some(value) = lookup("PHONECUT_DENY_PACKAGES") {
        config.deny_packages = parse_package_list(Some(&value));
    }
    if let Some(value) = lookup("PHONECUT_SETTLE_PROFILE") {
        config.settle_profile = Some(value.trim().to_string());
    }
    if let Some(value) = lookup("PHONECUT_IDLE_DETECTION") {
        config.idle_detection = parse_bool(Some(&value)).unwrap_or(true);
    }
    if let Some(value) = lookup("PHONECUT_MAX_SETTLE_MS") {
        config.max_settle_ms = parse_settle_ms(Some(&value))?;
    }
    if let Some(value) = lookup("PHONECUT_ANDROID_FAST_PATH") {
        config.android_fast_path = parse_bool(Some(&value)).unwrap_or(config.android_fast_path);
    }
    if let Some(value) = lookup("PHONECUT_ANDROID_DAEMON") {
        config.android_daemon = parse_bool(Some(&value)).unwrap_or(config.android_daemon);
    }
    if let Some(value) = lookup("PHONECUT_ADB_HOST") {
        let v = value.trim();
        if !v.is_empty() {
            config.adb_host = v.to_string();
        }
    }
    if let Some(value) = lookup("PHONECUT_ADB_PORT") {
        config.adb_port = value
            .trim()
            .parse::<u16>()
            .with_context(|| format!("invalid PHONECUT_ADB_PORT value {value:?}"))?;
    }
    if let Some(value) = lookup("PHONECUT_ANDROID_DAEMON_PORT") {
        config.android_daemon_port = value
            .trim()
            .parse::<u16>()
            .with_context(|| format!("invalid PHONECUT_ANDROID_DAEMON_PORT value {value:?}"))?;
    }
    if let Some(value) = lookup("PHONECUT_ANDROID_DAEMON_QUIET_MS") {
        config.android_daemon_quiet_ms = parse_ms("PHONECUT_ANDROID_DAEMON_QUIET_MS", &value)?;
    }
    Ok(())
}

fn parse_bool(value: Option<&str>) -> anyhow::Result<bool> {
    match value.map(|raw| raw.trim()) {
        Some("1") | Some("true") | Some("yes") | Some("on") => Ok(true),
        Some("0") | Some("false") | Some("no") | Some("off") => Ok(false),
        Some(other) => bail!("invalid boolean value {other:?}"),
        None => Ok(false),
    }
}

fn parse_package_list(value: Option<&str>) -> Vec<String> {
    value
        .map(|raw| {
            raw.split(',')
                .map(|part| part.trim().to_string())
                .filter(|part| !part.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn parse_ms(name: &str, raw: &str) -> anyhow::Result<u64> {
    raw.trim()
        .parse::<u64>()
        .with_context(|| format!("invalid {name} value {raw:?}"))
}

fn parse_settle_ms(value: Option<&str>) -> anyhow::Result<u64> {
    match value {
        Some(raw) => raw
            .trim()
            .parse::<u64>()
            .with_context(|| format!("invalid PHONECUT_SETTLE_MS value {raw:?}")),
        None => Ok(200),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{parse_package_list, parse_settle_ms, resolve_config_path, Config, SettleProfile};
    use crate::driver::AppAction;

    #[test]
    fn default_config_uses_fast_timings_and_no_package_filters() {
        let c = Config::default();
        assert_eq!(c.settle_ms, 200);
        assert_eq!(c.swipe_ms, 200);
        assert_eq!(c.focus_ms, 100);
        assert!(c.allow_packages.is_empty());
        assert!(c.deny_packages.is_empty());
        assert_eq!(
            c.confirm_keywords,
            vec!["pay", "purchase", "delete", "transfer", "send"]
        );
        assert!(c.confirm_resource_ids.is_empty());
        assert!(!c.dry_run);
        assert!(c.is_allowed(AppAction::Launch, "com.any.app").unwrap());
    }

    #[test]
    fn config_missing_guardrail_fields_use_defaults() {
        let c: Config = serde_json::from_str(r#"{"settle_ms": 100}"#).unwrap();
        assert_eq!(c.settle_ms, 100);
        assert_eq!(
            c.confirm_keywords,
            vec!["pay", "purchase", "delete", "transfer", "send"]
        );
        assert!(!c.dry_run);
    }

    #[test]
    fn deny_packages_matches_exact_and_glob_targets() {
        let c = Config {
            deny_packages: vec!["com.evil.app".into(), "com.example.ads*".into()],
            ..Config::default()
        };
        assert!(!c.is_allowed(AppAction::Launch, "com.evil.app").unwrap());
        assert!(!c
            .is_allowed(AppAction::Launch, "com.example.ads-sdk")
            .unwrap());
        assert!(c.is_allowed(AppAction::Launch, "com.other.app").unwrap());
        let err = c
            .check_target(AppAction::Launch, "com.evil.app")
            .unwrap_err();
        assert!(format!("{err}").contains("blocked by deny_packages"));
    }

    #[test]
    fn allow_packages_restricts_actions_when_non_empty() {
        let c = Config {
            allow_packages: vec!["com.example.*".into()],
            ..Config::default()
        };
        assert!(c.is_allowed(AppAction::Launch, "com.example.app").unwrap());
        assert!(!c.is_allowed(AppAction::Stop, "com.other.app").unwrap());
        assert!(!c.is_allowed(AppAction::ClearData, "com.other.app").unwrap());
        let err = c
            .check_target(AppAction::Launch, "com.other.app")
            .unwrap_err();
        assert!(format!("{err}").contains("not in allow_packages"));
    }

    #[test]
    fn deny_takes_precedence_over_allow() {
        let c = Config {
            allow_packages: vec!["com.example.*".into()],
            deny_packages: vec!["com.example.evil".into()],
            ..Config::default()
        };
        assert!(!c.is_allowed(AppAction::Launch, "com.example.evil").unwrap());
        let err = c
            .check_target(AppAction::Launch, "com.example.evil")
            .unwrap_err();
        assert!(format!("{err}").contains("blocked by deny_packages"));
    }

    #[test]
    fn allow_packages_applies_to_deeplinks_too() {
        let c = Config {
            allow_packages: vec!["com.example.*".into()],
            ..Config::default()
        };
        assert!(!c
            .is_allowed(AppAction::OpenDeeplink, "https://good.example/page")
            .unwrap());
        let err = c.check_package("https://good.example/page").unwrap_err();
        assert!(format!("{err}").contains("not in allow_packages"));
    }

    #[test]
    fn deny_packages_still_honored_for_deeplinks() {
        let c = Config {
            deny_packages: vec!["https://evil.example/*".into()],
            ..Config::default()
        };
        assert!(!c
            .is_allowed(AppAction::OpenDeeplink, "https://evil.example/x")
            .unwrap());
    }

    #[test]
    fn question_mark_matches_single_character() {
        let c = Config {
            deny_packages: vec!["com.app?".into()],
            ..Config::default()
        };
        assert!(!c.is_allowed(AppAction::Launch, "com.app1").unwrap());
        assert!(c.is_allowed(AppAction::Launch, "com.app12").unwrap());
    }

    #[test]
    fn load_from_path_fills_defaults_and_rejects_malformed_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, r#"{"settle_ms": 0, "deny_packages": ["com.bad"]}"#).unwrap();
        let c = Config::load_from_path(&path).unwrap();
        assert_eq!(c.settle_ms, 0);
        assert_eq!(c.swipe_ms, 200);
        assert_eq!(c.focus_ms, 100);
        assert_eq!(c.deny_packages, vec!["com.bad".to_string()]);
        assert!(c.allow_packages.is_empty());

        std::fs::write(&path, "{ not json").unwrap();
        let err = Config::load_from_path(&path).unwrap_err();
        assert!(format!("{err:#}").contains(&path.display().to_string()));
    }

    #[test]
    fn resolve_config_path_prefers_explicit_env_then_project_then_user() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(".phonecut.json"), "{}").unwrap();
        let user_config = root.path().join("home/.config");

        assert_eq!(
            resolve_config_path(&project, Some(user_config.as_path()), &|key| (key
                == "PHONECUT_CONFIG")
                .then_some("/custom.json".to_string())),
            Some(PathBuf::from("/custom.json"))
        );
        assert_eq!(
            resolve_config_path(&project, Some(user_config.as_path()), &|_| None),
            Some(project.join(".phonecut.json"))
        );
        assert_eq!(
            resolve_config_path(root.path(), Some(user_config.as_path()), &|_| None),
            Some(user_config.join("phonecut/config.json"))
        );
        assert_eq!(resolve_config_path(root.path(), None, &|_| None), None);
    }

    #[test]
    fn loads_nearest_project_config_before_user_config() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        let nested = project.join("sub");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(
            project.join(".phonecut.json"),
            r#"{"settle_ms":111,"deny_packages":["com.project.*"]}"#,
        )
        .unwrap();
        let user_config = root.path().join("home/.config/phonecut");
        std::fs::create_dir_all(&user_config).unwrap();
        std::fs::write(
            user_config.join("config.json"),
            r#"{"settle_ms":222,"allow_packages":["com.user.*"]}"#,
        )
        .unwrap();

        let config =
            Config::load_from(&nested, Some(user_config.parent().unwrap()), |_| None).unwrap();
        assert_eq!(config.settle_ms, 111);
        assert_eq!(config.deny_packages, vec!["com.project.*".to_string()]);
        assert!(config.allow_packages.is_empty());
    }

    #[test]
    fn falls_back_to_user_config_without_project_config() {
        let root = tempfile::tempdir().unwrap();
        let empty = root.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let user_config = root.path().join("home/.config/phonecut");
        std::fs::create_dir_all(&user_config).unwrap();
        std::fs::write(
            user_config.join("config.json"),
            r#"{"settle_ms":222,"allow_packages":["com.user.*"]}"#,
        )
        .unwrap();

        let config =
            Config::load_from(&empty, Some(user_config.parent().unwrap()), |_| None).unwrap();
        assert_eq!(config.settle_ms, 222);
        assert_eq!(config.allow_packages, vec!["com.user.*".to_string()]);
    }

    #[test]
    fn env_overrides_file_values_and_empty_lists_clear_them() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join(".phonecut.json"),
            r#"{"settle_ms":111,"allow_packages":["com.file.*"],"deny_packages":["com.file.deny"]}"#,
        )
        .unwrap();

        let config = Config::load_from(&project, None, |key| match key {
            "PHONECUT_SETTLE_MS" => Some("250".to_string()),
            "PHONECUT_SWIPE_MS" => Some("350".to_string()),
            "PHONECUT_FOCUS_MS" => Some("60".to_string()),
            "PHONECUT_ALLOW_PACKAGES" => Some(" a, ,b ".to_string()),
            "PHONECUT_DENY_PACKAGES" => Some(String::new()),
            _ => None,
        })
        .unwrap();

        assert_eq!(config.settle_ms, 250);
        assert_eq!(config.swipe_ms, 350);
        assert_eq!(config.focus_ms, 60);
        assert_eq!(
            config.allow_packages,
            vec!["a".to_string(), "b".to_string()]
        );
        assert!(config.deny_packages.is_empty());
    }

    #[test]
    fn explicit_phonecut_config_overrides_project_search() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(".phonecut.json"), r#"{"settle_ms":111}"#).unwrap();
        let custom = root.path().join("custom.json");
        std::fs::write(&custom, r#"{"settle_ms":333}"#).unwrap();

        let config = Config::load_from(&project, None, |key: &str| {
            (key == "PHONECUT_CONFIG").then(|| custom.display().to_string())
        })
        .unwrap();
        assert_eq!(config.settle_ms, 333);
    }

    #[test]
    fn malformed_project_config_names_the_path() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let config_path = project.join(".phonecut.json");
        std::fs::write(&config_path, "{ not json").unwrap();

        let err = Config::load_from(&project, None, |_| None).unwrap_err();
        assert!(format!("{err:#}").contains(&config_path.display().to_string()));
    }

    #[test]
    fn parse_package_list_and_settle_helpers() {
        assert_eq!(
            parse_package_list(Some(" a, ,b ")),
            vec!["a".to_string(), "b".to_string()]
        );
        assert!(parse_package_list(None).is_empty());
        assert_eq!(parse_settle_ms(Some("0")).unwrap(), 0);
        assert_eq!(parse_settle_ms(Some(" 500 ")).unwrap(), 500);
        assert!(parse_settle_ms(Some("abc")).is_err());
        assert!(parse_settle_ms(Some("-1")).is_err());
        assert_eq!(parse_settle_ms(None).unwrap(), 200);
    }

    #[test]
    fn check_package_applies_allow_to_deeplinks() {
        let c = Config {
            allow_packages: vec!["com.example.*".into()],
            ..Config::default()
        };
        assert!(c.check_package("com.example.app").is_ok());
        let err = c.check_package("https://good.example/page").unwrap_err();
        assert!(format!("{err}").contains("not in allow_packages"));
    }

    #[test]
    fn invalid_glob_pattern_is_an_error() {
        let c = Config {
            deny_packages: vec!["[unclosed".into()],
            ..Config::default()
        };
        assert!(c.is_allowed(AppAction::Launch, "com.any.app").is_err());
    }

    #[test]
    fn validate_compiles_all_package_globs() {
        let ok = Config {
            allow_packages: vec!["com.example.*".into()],
            deny_packages: vec!["com.app?".into()],
            ..Config::default()
        };
        assert!(ok.validate().is_ok());

        let bad = Config {
            deny_packages: vec!["[unclosed".into()],
            ..Config::default()
        };
        let err = bad.validate().unwrap_err();
        assert!(format!("{err:#}").contains("[unclosed"));
    }

    #[test]
    fn load_with_source_reports_resolved_path() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(".phonecut.json"), r#"{"settle_ms":111}"#).unwrap();

        let (config, source) = Config::load_from_with_source(&project, None, |_| None).unwrap();
        assert_eq!(config.settle_ms, 111);
        assert_eq!(source, Some(project.join(".phonecut.json")));
    }

    #[test]
    fn load_with_source_returns_none_for_defaults() {
        let empty = tempfile::tempdir().unwrap();
        let (config, source) = Config::load_from_with_source(empty.path(), None, |_| None).unwrap();
        assert_eq!(config.settle_ms, 200);
        assert_eq!(config.swipe_ms, 200);
        assert_eq!(config.focus_ms, 100);
        assert_eq!(source, None);
    }

    #[test]
    fn load_with_source_reports_malformed_json() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(".phonecut.json"), "{ not json").unwrap();

        let err = Config::load_from_with_source(root.path(), None, |_| None).unwrap_err();
        assert!(format!("{err:#}").contains(".phonecut.json"));
    }

    #[test]
    fn default_config_has_idle_detection_and_3s_max_settle() {
        let c = Config::default();
        assert!(c.idle_detection);
        assert_eq!(c.max_settle_ms, 3_000);
        assert_eq!(c.settle_profile, None);
    }

    #[test]
    fn settle_profile_default_ms_values() {
        assert_eq!(SettleProfile::IosSimulator.default_ms(), 150);
        assert_eq!(SettleProfile::AndroidUsb.default_ms(), 300);
        assert_eq!(SettleProfile::AndroidEmulator.default_ms(), 300);
        assert_eq!(SettleProfile::AndroidWireless.default_ms(), 450);
    }

    #[test]
    fn settle_profile_detection_from_device_id() {
        assert_eq!(
            SettleProfile::detect("emulator-5554"),
            SettleProfile::AndroidEmulator
        );
        assert_eq!(
            SettleProfile::detect("192.168.1.50:5555"),
            SettleProfile::AndroidWireless
        );
        assert_eq!(
            SettleProfile::detect("localhost:5555"),
            SettleProfile::AndroidWireless
        );
        assert_eq!(
            SettleProfile::detect("ABC123XYZ"),
            SettleProfile::AndroidUsb
        );
    }

    #[test]
    fn settle_profile_for_platform_prefers_ios_simulator() {
        use crate::driver::Platform;
        assert_eq!(
            SettleProfile::for_platform(&Platform::Ios, "any-ios-id"),
            SettleProfile::IosSimulator
        );
        assert_eq!(
            SettleProfile::for_platform(&Platform::Android, "emulator-5554"),
            SettleProfile::AndroidEmulator
        );
        assert_eq!(
            SettleProfile::for_platform(&Platform::Android, "USB-123"),
            SettleProfile::AndroidUsb
        );
    }

    #[test]
    fn config_settle_profile_env_override() {
        let dir = tempfile::tempdir().unwrap();
        let c = Config::load_from(dir.path(), None, |key| {
            if key == "PHONECUT_SETTLE_PROFILE" {
                Some("android_wireless".to_string())
            } else if key == "PHONECUT_IDLE_DETECTION" {
                Some("false".to_string())
            } else if key == "PHONECUT_MAX_SETTLE_MS" {
                Some("5000".to_string())
            } else {
                None
            }
        })
        .unwrap();
        assert_eq!(c.settle_profile, Some("android_wireless".to_string()));
        assert!(!c.idle_detection);
        assert_eq!(c.max_settle_ms, 5000);
    }
}
