use std::path::{Path, PathBuf};

use anyhow::{bail, Context};
use globset::Glob;

use crate::driver::AppAction;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Config {
    pub settle_ms: u64,
    pub allow_packages: Vec<String>,
    pub deny_packages: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            settle_ms: 400,
            allow_packages: Vec::new(),
            deny_packages: Vec::new(),
        }
    }
}

impl Config {
    pub fn config_path() -> anyhow::Result<PathBuf> {
        resolve_path(
            std::env::var("PHONECUT_CONFIG").ok().as_deref(),
            dirs::config_dir(),
        )
        .ok_or_else(|| anyhow::anyhow!("cannot determine config path; set PHONECUT_CONFIG"))
    }

    pub fn load() -> anyhow::Result<Self> {
        let path = Self::config_path()?;
        if !path.exists() {
            return Ok(Self::default());
        }
        Self::load_from_path(&path)
    }

    pub fn load_from_path(path: &Path) -> anyhow::Result<Self> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        let config: Self = serde_json::from_str(&content)
            .with_context(|| format!("failed to parse config {}", path.display()))?;
        Ok(config)
    }

    pub fn is_allowed(&self, action: AppAction, target: &str) -> anyhow::Result<bool> {
        if matches_any(&self.deny_packages, target)? {
            return Ok(false);
        }
        if action != AppAction::OpenDeeplink
            && !self.allow_packages.is_empty()
            && !matches_any(&self.allow_packages, target)?
        {
            return Ok(false);
        }
        Ok(true)
    }

    pub fn check_target(&self, action: AppAction, target: &str) -> anyhow::Result<()> {
        if !self.is_allowed(action, target)? {
            if matches_any(&self.deny_packages, target)? {
                bail!("target {target:?} is blocked by deny_packages");
            }
            bail!("target {target:?} is not in allow_packages");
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

fn resolve_path(env_override: Option<&str>, config_dir: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(value) = env_override {
        if !value.trim().is_empty() {
            return Some(PathBuf::from(value));
        }
    }
    config_dir.map(|d| d.join("phonecut").join("config.json"))
}

#[cfg(test)]
mod tests {
    use super::{resolve_path, Config};
    use crate::driver::AppAction;

    #[test]
    fn default_config_uses_400ms_settle_and_no_package_filters() {
        let c = Config::default();
        assert_eq!(c.settle_ms, 400);
        assert!(c.allow_packages.is_empty());
        assert!(c.deny_packages.is_empty());
        assert!(c.is_allowed(AppAction::Launch, "com.any.app").unwrap());
    }

    #[test]
    fn deny_packages_matches_exact_and_glob_targets() {
        let c = Config {
            deny_packages: vec!["com.evil.app".into(), "com.example.ads*".into()],
            ..Config::default()
        };
        assert!(!c.is_allowed(AppAction::Launch, "com.evil.app").unwrap());
        assert!(!c.is_allowed(AppAction::Launch, "com.example.ads-sdk").unwrap());
        assert!(c.is_allowed(AppAction::Launch, "com.other.app").unwrap());
        let err = c.check_target(AppAction::Launch, "com.evil.app").unwrap_err();
        assert!(format!("{err}").contains("blocked by deny_packages"));
    }

    #[test]
    fn allow_packages_restricts_package_actions_when_non_empty() {
        let c = Config {
            allow_packages: vec!["com.example.*".into()],
            ..Config::default()
        };
        assert!(c.is_allowed(AppAction::Launch, "com.example.app").unwrap());
        assert!(!c.is_allowed(AppAction::Stop, "com.other.app").unwrap());
        assert!(!c.is_allowed(AppAction::ClearData, "com.other.app").unwrap());
        let err = c.check_target(AppAction::Launch, "com.other.app").unwrap_err();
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
        let err = c.check_target(AppAction::Launch, "com.example.evil").unwrap_err();
        assert!(format!("{err}").contains("blocked by deny_packages"));
    }

    #[test]
    fn open_deeplink_ignores_allow_packages_but_honors_deny() {
        let c = Config {
            allow_packages: vec!["com.example.*".into()],
            deny_packages: vec!["https://evil.example/*".into()],
            ..Config::default()
        };
        assert!(c.is_allowed(AppAction::OpenDeeplink, "https://good.example/page").unwrap());
        assert!(!c.is_allowed(AppAction::OpenDeeplink, "https://evil.example/x").unwrap());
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
        assert_eq!(c.deny_packages, vec!["com.bad".to_string()]);
        assert!(c.allow_packages.is_empty());

        std::fs::write(&path, "{ not json").unwrap();
        let err = Config::load_from_path(&path).unwrap_err();
        assert!(format!("{err:#}").contains(&path.display().to_string()));
    }

    #[test]
    fn resolve_path_prefers_nonempty_env_then_config_dir() {
        assert_eq!(
            resolve_path(Some("/custom.json"), Some("/config".into())),
            Some("/custom.json".into())
        );
        assert_eq!(
            resolve_path(Some("  "), Some("/config".into())),
            Some("/config/phonecut/config.json".into())
        );
        assert_eq!(
            resolve_path(None, Some("/config".into())),
            Some("/config/phonecut/config.json".into())
        );
        assert_eq!(resolve_path(None, None), None);
    }

    #[test]
    fn invalid_glob_pattern_is_an_error() {
        let c = Config {
            deny_packages: vec!["[unclosed".into()],
            ..Config::default()
        };
        assert!(c.is_allowed(AppAction::Launch, "com.any.app").is_err());
    }
}
