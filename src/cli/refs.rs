use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;

use crate::driver::Rect;

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredRef {
    ref_id: u32,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
}

pub type RefStore = BTreeMap<String, Vec<StoredRef>>;

pub fn cache_path() -> Result<PathBuf> {
    if let Some(value) = std::env::var_os("PHONECUT_CACHE_PATH") {
        let path = PathBuf::from(value);
        if !path.as_os_str().is_empty() {
            return Ok(path);
        }
    }
    if let Some(value) = std::env::var_os("XDG_CACHE_HOME") {
        let path = PathBuf::from(value);
        if !path.as_os_str().is_empty() {
            return Ok(path.join("phonecut").join("refs.json"));
        }
    }
    if let Some(value) = std::env::var_os("HOME") {
        let home = PathBuf::from(value);
        if !home.as_os_str().is_empty() {
            return Ok(home.join(".cache").join("phonecut").join("refs.json"));
        }
    }
    bail!("cannot determine cache path; set PHONECUT_CACHE_PATH, XDG_CACHE_HOME, or HOME")
}

/// Path for the per-device previous-tree snapshots used by `--diff`.
///
/// Defaults to `snapshots.json` beside the ref cache, and can be overridden
/// with `PHONECUT_SNAPSHOT_PATH`.
pub fn snapshot_path() -> Result<PathBuf> {
    if let Some(value) = std::env::var_os("PHONECUT_SNAPSHOT_PATH") {
        let path = PathBuf::from(value);
        if !path.as_os_str().is_empty() {
            return Ok(path);
        }
    }
    let cache = cache_path()?;
    let parent = cache
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| anyhow::anyhow!("cache path has no parent directory"))?;
    Ok(parent.join("snapshots.json"))
}

pub fn load_store(path: &Path) -> Result<RefStore> {
    match fs::read_to_string(path) {
        Ok(content) => serde_json::from_str(&content)
            .with_context(|| format!("parsing ref cache {}", path.display())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(err) => Err(err).with_context(|| format!("reading ref cache {}", path.display())),
    }
}

pub fn save_store(path: &Path, store: &RefStore) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating cache directory {}", parent.display()))?;
    }
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "refs.json".to_string());
    let tmp = path.with_file_name(format!(".{file_name}.tmp.{}", process::id()));
    let encoded = serde_json::to_string_pretty(store)?;
    fs::write(&tmp, encoded).with_context(|| format!("writing cache {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("replacing cache {}", path.display()))
}

pub fn refs_to_store(_device: &str, refs: &[(u32, Rect)]) -> Vec<StoredRef> {
    let mut entries: Vec<StoredRef> = refs
        .iter()
        .map(|(ref_id, rect)| StoredRef {
            ref_id: *ref_id,
            x1: rect.x1,
            y1: rect.y1,
            x2: rect.x2,
            y2: rect.y2,
        })
        .collect();
    entries.sort_by_key(|entry| entry.ref_id);
    entries
}

pub fn store_to_refs(device: &str, store: &RefStore) -> Option<Vec<(u32, Rect)>> {
    store.get(device).map(|entries| {
        entries
            .iter()
            .map(|entry| {
                (
                    entry.ref_id,
                    Rect {
                        x1: entry.x1,
                        y1: entry.y1,
                        x2: entry.x2,
                        y2: entry.y2,
                    },
                )
            })
            .collect()
    })
}

pub fn render_list(store: &RefStore) -> String {
    if store.is_empty() {
        return "no cached refs".to_string();
    }
    let mut rows: Vec<[String; 3]> = Vec::new();
    for (device, entries) in store {
        for entry in entries {
            rows.push([
                device.clone(),
                entry.ref_id.to_string(),
                format!("{},{},{},{}", entry.x1, entry.y1, entry.x2, entry.y2),
            ]);
        }
    }
    let width = |index: usize| {
        rows.iter()
            .map(|row| row[index].chars().count())
            .max()
            .unwrap_or(0)
    };
    let (w0, w1) = (width(0), width(1));
    let mut lines = vec![format!(
        "{:<w0$}  {:<w1$}  {}",
        "DEVICE",
        "REF",
        "BOUNDS",
        w0 = w0,
        w1 = w1
    )];
    for row in rows {
        lines.push(format!(
            "{:<w0$}  {:<w1$}  {}",
            row[0],
            row[1],
            row[2],
            w0 = w0,
            w1 = w1
        ));
    }
    lines.join("\n")
}

pub fn clear(store: &mut RefStore, device: Option<&str>) -> usize {
    match device {
        Some(id) => {
            if let Some(entries) = store.remove(id) {
                entries.len()
            } else {
                0
            }
        }
        None => {
            let count: usize = store.values().map(|entries| entries.len()).sum();
            if count > 0 {
                store.clear();
            }
            count
        }
    }
}

/// Render `refs list` as a JSON value: `{"path": ..., "refs": [{device, ref_id, x1, y1, x2, y2}]}`.
pub fn list_json(store: &RefStore, path: &Path) -> serde_json::Value {
    let refs: Vec<serde_json::Value> = store
        .iter()
        .flat_map(|(device, entries)| {
            entries.iter().map(move |entry| {
                serde_json::json!({
                    "device": device,
                    "ref_id": entry.ref_id,
                    "x1": entry.x1,
                    "y1": entry.y1,
                    "x2": entry.x2,
                    "y2": entry.y2,
                })
            })
        })
        .collect();
    serde_json::json!({
        "path": path.display().to_string(),
        "refs": refs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn store_with() -> RefStore {
        let mut store = RefStore::new();
        store.insert(
            "emulator-5554".to_string(),
            vec![StoredRef {
                ref_id: 1,
                x1: 0,
                y1: 0,
                x2: 10,
                y2: 20,
            }],
        );
        store.insert(
            "00000000-0000-0000-0000-000000000001".to_string(),
            vec![StoredRef {
                ref_id: 1,
                x1: 1,
                y1: 1,
                x2: 2,
                y2: 3,
            }],
        );
        store
    }

    #[test]
    fn render_list_shows_all_devices_and_refs() {
        let out = render_list(&store_with());
        assert!(out.contains("DEVICE"));
        assert!(out.contains("emulator-5554"));
        assert!(out.contains("00000000-0000-0000-0000-000000000001"));
        assert!(out.contains("0,0,10,20"));
    }

    #[test]
    fn render_list_empty_is_message() {
        assert_eq!(render_list(&RefStore::new()), "no cached refs");
    }

    #[test]
    fn clear_all_and_single_device() {
        let mut store = store_with();
        assert_eq!(clear(&mut store, None), 2);
        assert!(store.is_empty());

        let mut store = store_with();
        assert_eq!(clear(&mut store, Some("emulator-5554")), 1);
        assert_eq!(store.len(), 1);
        assert!(store.contains_key("00000000-0000-0000-0000-000000000001"));
        assert_eq!(clear(&mut store, Some("missing")), 0);
    }

    #[test]
    fn list_json_emits_path_and_refs() {
        let store = store_with();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("refs.json");
        let value = list_json(&store, &path);
        assert_eq!(value["path"], path.display().to_string());
        let refs = value["refs"].as_array().expect("refs is an array");
        assert_eq!(refs.len(), 2);
        let save = refs
            .iter()
            .find(|r| r["device"] == "emulator-5554")
            .expect("has emulator ref");
        assert_eq!(save["ref_id"], 1);
        assert_eq!(save["x1"], 0);
        assert_eq!(save["y1"], 0);
        assert_eq!(save["x2"], 10);
        assert_eq!(save["y2"], 20);
    }

    #[test]
    fn list_json_empty_when_no_refs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("refs.json");
        let value = list_json(&RefStore::new(), &path);
        assert_eq!(value["path"], path.display().to_string());
        assert_eq!(value["refs"].as_array().expect("refs is an array").len(), 0);
    }

    #[test]
    fn store_round_trips_through_disk() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("refs.json");
        let store = store_with();
        save_store(&path, &store).unwrap();
        assert_eq!(load_store(&path).unwrap(), store);
    }

    #[test]
    fn missing_store_is_empty() {
        let dir = tempdir().unwrap();
        let store = load_store(&dir.path().join("missing.json")).unwrap();
        assert!(store.is_empty());
    }

    #[test]
    fn malformed_store_is_error() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("bad.json");
        std::fs::write(&path, "{ not json").unwrap();
        assert!(load_store(&path).is_err());
    }
}
