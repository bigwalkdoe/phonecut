use anyhow::{bail, Context};
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

static TMP_COUNTER: AtomicU32 = AtomicU32::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallStatus {
    Created,
    Updated,
    Unchanged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOutcome {
    pub path: PathBuf,
    pub status: InstallStatus,
}

struct TargetSpec {
    path: PathBuf,
    root_key: &'static str,
    desired_entry: Value,
}

struct PreparedTarget {
    spec: TargetSpec,
    status: InstallStatus,
    new_content: Option<String>,
    existing_permissions: Option<fs::Permissions>,
}

pub fn install_all(home: &Path, binary: &Path) -> anyhow::Result<Vec<InstallOutcome>> {
    let binary_string = binary.to_string_lossy().to_string();
    let targets = vec![
        TargetSpec {
            path: home.join(".config/opencode/opencode.json"),
            root_key: "mcp",
            desired_entry: serde_json::json!({
                "type": "local",
                "command": [binary_string.clone(), "serve"],
                "enabled": true
            }),
        },
        TargetSpec {
            path: home.join(".cursor/mcp.json"),
            root_key: "mcpServers",
            desired_entry: serde_json::json!({
                "command": binary_string.clone(),
                "args": ["serve"]
            }),
        },
        TargetSpec {
            path: home.join(".claude.json"),
            root_key: "mcpServers",
            desired_entry: serde_json::json!({
                "command": binary_string,
                "args": ["serve"]
            }),
        },
    ];

    // Validation/preparation phase: no writes.
    let mut prepared: Vec<PreparedTarget> = Vec::with_capacity(targets.len());
    for spec in targets {
        prepared.push(prepare_target(spec)?);
    }

    // Write phase.
    let mut outcomes = Vec::with_capacity(prepared.len());
    for target in prepared {
        let path = target.spec.path.clone();
        let status = target.status;
        match status {
            InstallStatus::Unchanged => {}
            InstallStatus::Created => {
                let content = target
                    .new_content
                    .as_ref()
                    .expect("created target must have content");
                write_atomic_new(&path, content)?;
            }
            InstallStatus::Updated => {
                let content = target
                    .new_content
                    .as_ref()
                    .expect("updated target must have content");
                let perms = target
                    .existing_permissions
                    .as_ref()
                    .expect("updated target must have permissions");
                write_atomic_existing(&path, content, perms)?;
            }
        }
        outcomes.push(InstallOutcome { path, status });
    }

    Ok(outcomes)
}

fn prepare_target(spec: TargetSpec) -> anyhow::Result<PreparedTarget> {
    let path = &spec.path;
    if !path.exists() {
        let mut root = Map::new();
        let mut inner = Map::new();
        inner.insert("phonecut".to_string(), spec.desired_entry.clone());
        root.insert(spec.root_key.to_string(), Value::Object(inner));
        let content = serde_json::to_string_pretty(&Value::Object(root))
            .context("failed to serialize config")?
            + "\n";
        return Ok(PreparedTarget {
            spec,
            status: InstallStatus::Created,
            new_content: Some(content),
            existing_permissions: None,
        });
    }

    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    let existing_perms = fs::metadata(path)
        .with_context(|| format!("failed to read metadata for {}", path.display()))?
        .permissions();
    let parsed: Value = serde_json::from_slice(&bytes)
        .with_context(|| format!("failed to parse JSON in {}", path.display()))?;
    let mut root = match parsed {
        Value::Object(map) => map,
        _ => bail!("expected JSON object at root of {}", path.display()),
    };

    if let Some(existing_root_key) = root.get(spec.root_key) {
        if !existing_root_key.is_object() {
            bail!(
                "expected '{}' to be a JSON object in {}",
                spec.root_key,
                path.display()
            );
        }
    }

    let existing_entry = root.get(spec.root_key).and_then(|r| r.get("phonecut"));
    if existing_entry == Some(&spec.desired_entry) {
        return Ok(PreparedTarget {
            spec,
            status: InstallStatus::Unchanged,
            new_content: None,
            existing_permissions: Some(existing_perms),
        });
    }

    let inner = root
        .entry(spec.root_key.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let inner_obj = inner.as_object_mut().ok_or_else(|| {
        anyhow::anyhow!(
            "expected '{}' to be a JSON object in {}",
            spec.root_key,
            path.display()
        )
    })?;
    inner_obj.insert("phonecut".to_string(), spec.desired_entry.clone());

    let content = serde_json::to_string_pretty(&Value::Object(root))
        .context("failed to serialize config")?
        + "\n";

    Ok(PreparedTarget {
        spec,
        status: InstallStatus::Updated,
        new_content: Some(content),
        existing_permissions: Some(existing_perms),
    })
}

fn temp_path_for(path: &Path) -> PathBuf {
    let pid = std::process::id();
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "config.json".to_string());
    path.with_file_name(format!(".{file_name}.tmp-{pid}-{n}"))
}

fn write_atomic_new(path: &Path, content: &str) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    let tmp = temp_path_for(path);
    let result = (|| {
        write_file(&tmp, content, true)?;
        fs::rename(&tmp, path)
            .with_context(|| format!("failed to rename {} to {}", tmp.display(), path.display()))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn write_atomic_existing(
    path: &Path,
    content: &str,
    perms: &fs::Permissions,
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    let tmp = temp_path_for(path);
    let result = (|| {
        write_file(&tmp, content, false)?;
        fs::set_permissions(&tmp, perms.clone())
            .with_context(|| format!("failed to set permissions on {}", tmp.display()))?;
        fs::rename(&tmp, path)
            .with_context(|| format!("failed to rename {} to {}", tmp.display(), path.display()))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn write_file(path: &Path, content: &str, _new_file: bool) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        if _new_file {
            options.mode(0o600);
        }
        let mut f = options
            .open(path)
            .with_context(|| format!("failed to write {}", path.display()))?;
        f.write_all(content.as_bytes())
            .with_context(|| format!("failed to write {}", path.display()))?;
        f.sync_all()
            .with_context(|| format!("failed to sync {}", path.display()))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, content).with_context(|| format!("failed to write {}", path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use tempfile::tempdir;

    fn path(home: &Path, rel: &str) -> PathBuf {
        home.join(rel)
    }

    fn read_json(p: &Path) -> Value {
        let s = fs::read_to_string(p).unwrap();
        serde_json::from_str(&s).unwrap()
    }

    #[test]
    fn creates_all_three_configs_with_expected_entries() {
        let home = tempdir().unwrap();
        let binary = Path::new("/opt/phonecut");
        let outcomes = install_all(home.path(), binary).unwrap();

        assert_eq!(outcomes.len(), 3);
        assert_eq!(
            outcomes[0],
            InstallOutcome {
                path: path(home.path(), ".config/opencode/opencode.json"),
                status: InstallStatus::Created
            }
        );
        assert_eq!(
            outcomes[1],
            InstallOutcome {
                path: path(home.path(), ".cursor/mcp.json"),
                status: InstallStatus::Created
            }
        );
        assert_eq!(
            outcomes[2],
            InstallOutcome {
                path: path(home.path(), ".claude.json"),
                status: InstallStatus::Created
            }
        );

        let opencode = read_json(&outcomes[0].path);
        assert_eq!(
            opencode["mcp"]["phonecut"],
            serde_json::json!({
                "type": "local",
                "command": ["/opt/phonecut", "serve"],
                "enabled": true
            })
        );

        let cursor = read_json(&outcomes[1].path);
        assert_eq!(
            cursor["mcpServers"]["phonecut"],
            serde_json::json!({
                "command": "/opt/phonecut",
                "args": ["serve"]
            })
        );

        let claude = read_json(&outcomes[2].path);
        assert_eq!(
            claude["mcpServers"]["phonecut"],
            serde_json::json!({
                "command": "/opt/phonecut",
                "args": ["serve"]
            })
        );
    }

    #[test]
    fn preserves_existing_keys_and_servers() {
        let home = tempdir().unwrap();
        let binary = Path::new("/opt/phonecut");

        let opencode_path = path(home.path(), ".config/opencode/opencode.json");
        fs::create_dir_all(opencode_path.parent().unwrap()).unwrap();
        fs::write(
            &opencode_path,
            serde_json::to_string_pretty(&serde_json::json!({
                "$schema": "https://example.com/schema.json",
                "theme": "dark",
                "mcp": {
                    "other": {"type": "local", "command": ["other"], "enabled": true}
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let cursor_path = path(home.path(), ".cursor/mcp.json");
        fs::create_dir_all(cursor_path.parent().unwrap()).unwrap();
        fs::write(
            &cursor_path,
            serde_json::to_string_pretty(&serde_json::json!({
                "mcpServers": {
                    "other": {"command": "other", "args": ["x"]}
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let claude_path = path(home.path(), ".claude.json");
        fs::write(
            &claude_path,
            serde_json::to_string_pretty(&serde_json::json!({
                "someSetting": 42,
                "mcpServers": {
                    "other": {"command": "other", "args": ["y"]}
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let outcomes = install_all(home.path(), binary).unwrap();
        assert_eq!(outcomes[0].status, InstallStatus::Updated);
        assert_eq!(outcomes[1].status, InstallStatus::Updated);
        assert_eq!(outcomes[2].status, InstallStatus::Updated);

        let opencode = read_json(&opencode_path);
        assert_eq!(opencode["$schema"], "https://example.com/schema.json");
        assert_eq!(opencode["theme"], "dark");
        assert_eq!(
            opencode["mcp"]["other"],
            serde_json::json!({"type":"local","command":["other"],"enabled":true})
        );
        assert_eq!(
            opencode["mcp"]["phonecut"]["command"],
            serde_json::json!(["/opt/phonecut", "serve"])
        );

        let cursor = read_json(&cursor_path);
        assert_eq!(
            cursor["mcpServers"]["other"],
            serde_json::json!({"command":"other","args":["x"]})
        );
        assert!(cursor["mcpServers"]["phonecut"].is_object());

        let claude = read_json(&claude_path);
        assert_eq!(claude["someSetting"], 42);
        assert_eq!(
            claude["mcpServers"]["other"],
            serde_json::json!({"command":"other","args":["y"]})
        );
        assert!(claude["mcpServers"]["phonecut"].is_object());
    }

    #[test]
    fn second_run_is_idempotent() {
        let home = tempdir().unwrap();
        let binary = Path::new("/opt/phonecut");

        let first = install_all(home.path(), binary).unwrap();
        assert!(first.iter().all(|o| o.status == InstallStatus::Created));

        let bytes_after_first: Vec<Vec<u8>> =
            first.iter().map(|o| fs::read(&o.path).unwrap()).collect();

        let second = install_all(home.path(), binary).unwrap();
        assert_eq!(second.len(), 3);
        assert!(second.iter().all(|o| o.status == InstallStatus::Unchanged));

        for (outcome, before) in second.iter().zip(bytes_after_first.iter()) {
            let after = fs::read(&outcome.path).unwrap();
            assert_eq!(
                &after,
                before,
                "bytes changed for {}",
                outcome.path.display()
            );
        }
    }

    #[test]
    fn malformed_or_wrong_shape_config_fails_without_writing_any_file() {
        let home = tempdir().unwrap();
        let binary = Path::new("/opt/phonecut");

        // malformed claude.json; cursor absent; opencode absent
        let claude_path = path(home.path(), ".claude.json");
        fs::write(&claude_path, "{not json").unwrap();
        let claude_before = fs::read(&claude_path).unwrap();

        let err = install_all(home.path(), binary).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains(".claude.json"),
            "error should name path: {msg}"
        );

        assert!(!path(home.path(), ".config/opencode/opencode.json").exists());
        assert!(!path(home.path(), ".cursor/mcp.json").exists());
        assert_eq!(fs::read(&claude_path).unwrap(), claude_before);

        // root JSON array/non-object
        let home2 = tempdir().unwrap();
        let bad = path(home2.path(), ".claude.json");
        fs::write(&bad, "[1,2,3]").unwrap();
        let err2 = install_all(home2.path(), binary).unwrap_err();
        let msg2 = format!("{err2:#}");
        assert!(msg2.contains(".claude.json"), "{msg2}");

        // mcp existing non-object in opencode
        let home3 = tempdir().unwrap();
        let opencode_path = path(home3.path(), ".config/opencode/opencode.json");
        fs::create_dir_all(opencode_path.parent().unwrap()).unwrap();
        fs::write(&opencode_path, r#"{"mcp": "nope"}"#).unwrap();
        let before = fs::read(&opencode_path).unwrap();
        let err3 = install_all(home3.path(), binary).unwrap_err();
        let msg3 = format!("{err3:#}");
        assert!(msg3.contains("opencode.json"), "{msg3}");
        assert!(msg3.contains("mcp"), "{msg3}");
        assert_eq!(fs::read(&opencode_path).unwrap(), before);
        // no other files created
        assert!(!path(home3.path(), ".cursor/mcp.json").exists());
        assert!(!path(home3.path(), ".claude.json").exists());
    }

    #[cfg(unix)]
    #[test]
    fn preserves_existing_file_permissions() {
        let home = tempdir().unwrap();
        let binary = Path::new("/opt/phonecut");

        let opencode_path = path(home.path(), ".config/opencode/opencode.json");
        fs::create_dir_all(opencode_path.parent().unwrap()).unwrap();
        fs::write(&opencode_path, r#"{"theme":"x"}"#).unwrap();
        fs::set_permissions(&opencode_path, fs::Permissions::from_mode(0o640)).unwrap();

        let outcomes = install_all(home.path(), binary).unwrap();
        let op = outcomes.iter().find(|o| o.path == opencode_path).unwrap();
        assert_eq!(op.status, InstallStatus::Updated);

        let mode = fs::metadata(&opencode_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640);

        // new files get 0o600
        let cursor_path = path(home.path(), ".cursor/mcp.json");
        let cursor_mode = fs::metadata(&cursor_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(cursor_mode, 0o600);
        let claude_path = path(home.path(), ".claude.json");
        let claude_mode = fs::metadata(&claude_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(claude_mode, 0o600);
    }
}
