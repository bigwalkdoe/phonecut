use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use crate::pruner::PrunedTree;

/// Per-device previous pruned UI trees used by semantic diff mode.
///
/// A snapshot is replaced whenever a fresh tree is produced (full or diff
/// mode), so the next comparison always uses the most recent tree for that
/// exact pruning mode.
#[derive(Debug, Default)]
pub struct TreeSnapshotStore {
    snapshots: Mutex<HashMap<String, PrunedTree>>,
}

impl TreeSnapshotStore {
    pub fn new() -> Self {
        Self::default()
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
        self.guard().insert(key, tree);
    }

    pub fn remove(&self, key: &str) -> bool {
        self.guard().remove(key).is_some()
    }

    pub fn clear(&self) {
        self.guard().clear();
    }

    pub fn len(&self) -> usize {
        self.guard().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::TreeSnapshotStore;
    use crate::driver::RawUiNode;
    use crate::pruner::prune_tree;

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
}
