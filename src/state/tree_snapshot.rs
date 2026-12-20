use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use anyhow::{Context, Result};

use crate::pruner::PrunedTree;

/// Per-device previous pruned UI trees used by semantic diff mode.
///
/// A snapshot is replaced whenever a fresh tree is produced (full or diff
/// mode), so the next comparison always uses the most recent tree for that
/// exact pruning mode. When a path is configured the store is persisted to a
/// JSON file so separate CLI invocations can diff against the last tree.
#[derive(Debug, Default)]
pub struct TreeSnapshotStore {
    snapshots: Mutex<HashMap<String, PrunedTree>>,
    path: Option<PathBuf>,
}

impl TreeSnapshotStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a store backed by `path`, loading any existing snapshots.
    /// A missing or corrupt snapshot file starts empty rather than failing
    /// the tool call; the next successful tree replaces it.
    pub fn with_path(path: PathBuf) -> Self {
        let snapshots = load_map(&path).unwrap_or_default();
        Self {
            snapshots: Mutex::new(snapshots),
            path: Some(path),
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn guard(&self) -> MutexGuard<'_, HashMap<String, PrunedTree>> {
        self.snapshots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn get(&self, key: &str) -> Option<PrunedTree> {
        self.guard().get(key).cloned()
    }

    pub fn insert(&self, key: String, tree: PrunedTree) {
        {
            let mut snapshots = self.guard();
            snapshots.insert(key, tree.clone());
        }
        if let Some(path) = self.path.as_deref() {
            let snapshots = self.guard().clone();
            if let Err(err) = save_map(path, &snapshots) {
                tracing::warn!(
                    "failed to persist tree snapshot {}: {err:#}",
                    path.display()
                );
            }
        }
    }

    pub fn remove(&self, key: &str) -> bool {
        self.guard().remove(key).is_some()
    }

    pub fn clear(&self) {
        self.guard().clear();
        if let Some(path) = self.path.as_deref() {
            let empty = HashMap::new();
            if let Err(err) = save_map(path, &empty) {
                tracing::warn!("failed to clear tree snapshot {}: {err:#}", path.display());
            }
        }
    }

    pub fn len(&self) -> usize {
        self.guard().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn load_map(path: &Path) -> Result<HashMap<String, PrunedTree>> {
    match fs::read_to_string(path) {
        Ok(content) => serde_json::from_str(&content)
            .with_context(|| format!("parsing tree snapshot {}", path.display())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(HashMap::new()),
        Err(err) => Err(err).with_context(|| format!("reading tree snapshot {}", path.display())),
    }
}

fn save_map(path: &Path, snapshots: &HashMap<String, PrunedTree>) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating cache directory {}", parent.display()))?;
    }
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "snapshots.json".to_string());
    let tmp = path.with_file_name(format!(".{file_name}.tmp.{}", std::process::id()));
    let encoded = serde_json::to_string_pretty(snapshots)
        .with_context(|| format!("serializing tree snapshots {}", path.display()))?;
    fs::write(&tmp, encoded).with_context(|| format!("writing tree snapshot {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("replacing tree snapshot {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::TreeSnapshotStore;
    use crate::driver::RawUiNode;
    use crate::pruner::prune_tree;
    use tempfile::tempdir;

    fn tree() -> crate::pruner::PrunedTree {
        prune_tree(
            RawUiNode {
                class_name: "ViewGroup".to_string(),
                resource_id: None,
                text: None,
                content_desc: None,
                clickable: false,
                enabled: true,
                focused: false,
                checked: None,
                password: false,
                visible: true,
                bounds: crate::driver::Rect {
                    x1: 0,
                    y1: 0,
                    x2: 10,
                    y2: 10,
                },
                children: Vec::new(),
            },
            100,
            100,
        )
    }

    #[test]
    fn insert_get_remove_and_clear() {
        let store = TreeSnapshotStore::new();
        assert!(store.is_empty());
        store.insert("device".to_string(), tree());
        assert_eq!(store.len(), 1);
        assert!(store.get("device").is_some());
        assert!(store.remove("device"));
        assert!(store.get("device").is_none());
        store.insert("device".to_string(), tree());
        store.clear();
        assert!(store.is_empty());
    }

    #[test]
    fn file_backened_store_round_trips() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("snapshots.json");
        let store = TreeSnapshotStore::with_path(path.clone());
        assert!(store.is_empty());
        assert_eq!(store.path(), Some(path.as_path()));

        store.insert("emulator-5554".to_string(), tree());
        assert!(!store.is_empty());

        let reloaded = TreeSnapshotStore::with_path(path);
        assert_eq!(reloaded.len(), 1);
        assert!(reloaded.get("emulator-5554").is_some());
    }

    #[test]
    fn corrupt_snapshot_starts_empty() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("snapshots.json");
        std::fs::write(&path, "{ not json").unwrap();
        let store = TreeSnapshotStore::with_path(path);
        assert!(store.is_empty());
    }
}
