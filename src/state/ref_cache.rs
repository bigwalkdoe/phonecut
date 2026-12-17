use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use crate::driver::Rect;

/// Per-device `[ref_id] -> Rect` cache used to resolve taps/text/swipes by
/// ref. `insert` replaces a device's refs (a fresh dump supersedes the old
/// set); `insert_one` updates a single entry without replacing the device.
#[derive(Debug, Default)]
pub struct RefCache {
    entries: Mutex<HashMap<String, HashMap<u32, Rect>>>,
}

impl RefCache {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn guard(&self) -> MutexGuard<'_, HashMap<String, HashMap<u32, Rect>>> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Replace all refs for `device_id` and return the previous number of refs.
    pub fn insert(&self, device_id: &str, refs: &[(u32, Rect)]) -> usize {
        let mut entries = self.guard();
        let previous = entries.insert(
            device_id.to_string(),
            refs.iter().map(|(id, rect)| (*id, *rect)).collect(),
        );
        previous.map_or(0, |map| map.len())
    }

    /// Insert or update one ref for `device_id`.
    pub fn insert_one(&self, device_id: &str, ref_id: u32, rect: Rect) {
        self.guard()
            .entry(device_id.to_string())
            .or_default()
            .insert(ref_id, rect);
    }

    pub fn get(&self, device_id: &str, ref_id: u32) -> Option<Rect> {
        self.guard()
            .get(device_id)
            .and_then(|map| map.get(&ref_id))
            .copied()
    }

    pub fn remove(&self, device_id: &str, ref_id: u32) -> bool {
        let mut entries = self.guard();
        match entries.get_mut(device_id) {
            Some(map) => map.remove(&ref_id).is_some(),
            None => false,
        }
    }

    /// Remove all refs for `device_id` and return how many were removed.
    pub fn clear_device(&self, device_id: &str) -> usize {
        self.guard().remove(device_id).map_or(0, |map| map.len())
    }

    pub fn clear(&self) {
        self.guard().clear();
    }

    pub fn device_len(&self, device_id: &str) -> usize {
        self.guard().get(device_id).map_or(0, |map| map.len())
    }

    /// Return a snapshot of all refs for `device_id`, sorted ascending by ref id.
    /// Returns an empty vec for an unknown device.
    pub fn refs(&self, device_id: &str) -> Vec<(u32, Rect)> {
        let entries = self.guard();
        let Some(map) = entries.get(device_id) else {
            return Vec::new();
        };
        let mut refs: Vec<(u32, Rect)> = map.iter().map(|(id, rect)| (*id, *rect)).collect();
        refs.sort_unstable_by_key(|(id, _)| *id);
        refs
    }

    pub fn len(&self) -> usize {
        self.guard().values().map(|map| map.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::RefCache;
    use crate::driver::Rect;

    fn rect(x1: i32, y1: i32, x2: i32, y2: i32) -> Rect {
        Rect { x1, y1, x2, y2 }
    }

    #[test]
    fn insert_then_get_returns_rect() {
        let cache = RefCache::new();
        let r = rect(1, 2, 3, 4);
        cache.insert("emulator-5554", &[(1, r)]);
        assert_eq!(cache.get("emulator-5554", 1), Some(r));
        assert_eq!(cache.device_len("emulator-5554"), 1);
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn insert_replaces_the_devices_refs() {
        let cache = RefCache::new();
        cache.insert("d", &[(1, rect(0, 0, 10, 10))]);
        cache.insert("d", &[(2, rect(20, 20, 30, 30))]);
        assert_eq!(cache.get("d", 1), None);
        assert_eq!(cache.get("d", 2), Some(rect(20, 20, 30, 30)));
        assert_eq!(cache.device_len("d"), 1);
    }

    #[test]
    fn insert_one_updates_without_replacing() {
        let cache = RefCache::new();
        cache.insert("d", &[(1, rect(0, 0, 10, 10))]);
        cache.insert_one("d", 2, rect(20, 20, 30, 30));
        assert_eq!(cache.get("d", 1), Some(rect(0, 0, 10, 10)));
        assert_eq!(cache.get("d", 2), Some(rect(20, 20, 30, 30)));
        cache.insert_one("d", 1, rect(40, 40, 50, 50));
        assert_eq!(cache.get("d", 1), Some(rect(40, 40, 50, 50)));
        assert_eq!(cache.device_len("d"), 2);
    }

    #[test]
    fn devices_are_isolated() {
        let cache = RefCache::new();
        cache.insert("a", &[(1, rect(0, 0, 1, 1))]);
        cache.insert("b", &[(2, rect(2, 2, 3, 3))]);
        assert_eq!(cache.get("a", 1), Some(rect(0, 0, 1, 1)));
        assert_eq!(cache.get("b", 2), Some(rect(2, 2, 3, 3)));
        assert_eq!(cache.get("a", 2), None);
        assert_eq!(cache.get("b", 1), None);
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn remove_and_clear_device() {
        let cache = RefCache::new();
        cache.insert("d", &[(1, rect(0, 0, 1, 1)), (2, rect(2, 2, 3, 3))]);
        assert!(cache.remove("d", 1));
        assert!(!cache.remove("d", 1));
        assert_eq!(cache.get("d", 1), None);
        assert_eq!(cache.device_len("d"), 1);
        assert_eq!(cache.clear_device("d"), 1);
        assert_eq!(cache.device_len("d"), 0);
        assert_eq!(cache.len(), 0);
        assert!(cache.is_empty());
    }

    #[test]
    fn clear_empties_all_devices() {
        let cache = RefCache::new();
        cache.insert("a", &[(1, rect(0, 0, 1, 1))]);
        cache.insert("b", &[(2, rect(2, 2, 3, 3))]);
        assert_eq!(cache.len(), 2);
        cache.clear();
        assert_eq!(cache.len(), 0);
        assert!(cache.is_empty());
        assert_eq!(cache.device_len("a"), 0);
        assert_eq!(cache.get("a", 1), None);
    }

    #[test]
    fn concurrent_writes_are_safe() {
        let cache = std::sync::Arc::new(RefCache::new());
        let mut handles = Vec::new();
        for t in 0..4 {
            let cache = cache.clone();
            handles.push(std::thread::spawn(move || {
                for i in 0..100 {
                    cache.insert_one(
                        &format!("device-{t}"),
                        (t * 100 + i) as u32,
                        rect(t, i, t + 1, i + 1),
                    );
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(cache.len(), 400);
        for t in 0..4 {
            assert_eq!(cache.device_len(&format!("device-{t}")), 100);
        }
    }

    #[test]
    fn concurrent_same_key_last_writer_wins() {
        let cache = std::sync::Arc::new(RefCache::new());
        let mut handles = Vec::new();
        for value in 0..4u32 {
            let cache = cache.clone();
            handles.push(std::thread::spawn(move || {
                for _ in 0..100 {
                    cache.insert_one("d", 1, rect(value as i32, 0, value as i32 + 1, 1));
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        let final_rect = cache.get("d", 1).expect("key exists");
        assert!(
            (0..4).contains(&(final_rect.x1)),
            "final value must be one of the writers"
        );
    }

    #[test]
    fn refs_returns_sorted_snapshot_and_empty_for_unknown_device() {
        let cache = RefCache::new();
        cache.insert_one("d", 3, rect(3, 3, 4, 4));
        cache.insert_one("d", 1, rect(1, 1, 2, 2));
        cache.insert_one("d", 2, rect(2, 2, 3, 3));
        assert_eq!(
            cache
                .refs("d")
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(cache.refs("d")[0].1, rect(1, 1, 2, 2));
        assert!(cache.refs("missing").is_empty());
    }
}
