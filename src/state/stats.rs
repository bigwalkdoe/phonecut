//! Telemetry: raw vs pruned byte/token savings, tool invocation counts, and
//! average settle latency.
//!
//! Records are aggregated in memory and persisted atomically to
//! `$XDG_STATE_HOME/phonecut/stats.json`. A single `StatsStore` lives inside
//! [`crate::mcp::tools::ToolExecutor`] and is shared by every tool call, so
//! concurrent MCP requests are serialized behind a mutex.
//!
//! `STATS_SCHEMA_VERSION` is bumped whenever the shape of `stats.json`
//! changes so consumers can detect stale files.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Current on-disk stats schema version. Bumped whenever the shape of
/// `stats.json` changes so consumers can detect stale files.
pub const STATS_SCHEMA_VERSION: u64 = 1;

/// Approximate bytes per LLM token (4 chars/token is a common heuristic).
const BYTES_PER_TOKEN: u64 = 4;

/// Default settle milliseconds recorded when no explicit settle was applied.
const DEFAULT_SETTLE_MS: u64 = 0;

/// Raw counters before derived fields (tokens saved, average settle) are
/// computed at read time.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StatsCounters {
    raw_bytes: u64,
    pruned_bytes: u64,
    tool_counts: HashMap<String, u64>,
    settle_total_ms: u64,
    settle_count: u64,
    last_updated: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TelemetryStats {
    pub schema_version: u64,
    pub raw_bytes: u64,
    pub pruned_bytes: u64,
    pub tokens_saved: u64,
    pub tool_counts: Vec<(String, u64)>,
    pub settle_avg_ms: u64,
    pub last_updated: Option<u64>,
}

#[derive(Debug, Default)]
pub struct StatsStore {
    path: PathBuf,
    counters: Mutex<StatsCounters>,
}

impl StatsStore {
    /// Resolve `$XDG_STATE_HOME/phonecut/stats.json` (`dirs::state_dir()` on
    /// Linux honors `XDG_STATE_HOME`).
    pub fn default_path() -> PathBuf {
        let state_dir = dirs::state_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("phonecut");
        let _ = fs::create_dir_all(&state_dir);
        state_dir.join("stats.json")
    }

    pub fn new() -> Self {
        Self::with_path(Self::default_path())
    }

    pub fn with_path(path: PathBuf) -> Self {
        let counters = load_counters(&path).unwrap_or_default();
        Self {
            path,
            counters: Mutex::new(counters),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn guard(&self) -> MutexGuard<'_, StatsCounters> {
        self.counters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Record a UI-tree pruning: raw bytes before pruning, pruned bytes after.
    pub fn record_tree(&self, raw_bytes: usize, pruned_bytes: usize) {
        let mut counters = self.guard();
        counters.raw_bytes = counters.raw_bytes.saturating_add(raw_bytes as u64);
        counters.pruned_bytes = counters.pruned_bytes.saturating_add(pruned_bytes as u64);
        counters.last_updated = Some(now_unix_secs());
        persist(&self.path, &counters).ok();
    }

    /// Record one invocation of `tool_name`.
    pub fn record_tool(&self, tool_name: &str) {
        let mut counters = self.guard();
        *counters
            .tool_counts
            .entry(tool_name.to_string())
            .or_default() += 1;
        counters.last_updated = Some(now_unix_secs());
        persist(&self.path, &counters).ok();
    }

    /// Record a settle delay of `milliseconds`.
    pub fn record_settle(&self, milliseconds: u64) {
        let mut counters = self.guard();
        counters.settle_total_ms = counters.settle_total_ms.saturating_add(milliseconds);
        counters.settle_count = counters.settle_count.saturating_add(1);
        counters.last_updated = Some(now_unix_secs());
        persist(&self.path, &counters).ok();
    }

    /// Snapshot derived stats for display / `--json` output.
    pub fn snapshot(&self) -> TelemetryStats {
        let counters = self.guard();
        let tokens_saved =
            counters.raw_bytes.saturating_sub(counters.pruned_bytes) / BYTES_PER_TOKEN;
        let settle_avg_ms = if counters.settle_count > 0 {
            counters
                .settle_total_ms
                .checked_div(counters.settle_count)
                .unwrap_or(0)
        } else {
            DEFAULT_SETTLE_MS
        };
        let mut tool_counts: Vec<(String, u64)> = counters
            .tool_counts
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        tool_counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        TelemetryStats {
            schema_version: STATS_SCHEMA_VERSION,
            raw_bytes: counters.raw_bytes,
            pruned_bytes: counters.pruned_bytes,
            tokens_saved,
            tool_counts,
            settle_avg_ms,
            last_updated: counters.last_updated,
        }
    }
}

/// Approximate token count for a byte length (4 chars/token).
pub fn estimate_tokens(bytes: usize) -> u64 {
    (bytes as u64) / BYTES_PER_TOKEN
}

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn load_counters(path: &Path) -> Result<StatsCounters> {
    let content = fs::read_to_string(path)
        .with_context(|| format!("failed to read stats file {}", path.display()))?;
    let counters: StatsCounters = serde_json::from_str(&content)
        .with_context(|| format!("failed to parse stats file {}", path.display()))?;
    Ok(counters)
}

fn persist(path: &Path, counters: &StatsCounters) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let json = serde_json::to_string_pretty(counters).expect("stats serializes");
    let temp = path.with_extension("stats.json.tmp");
    fs::write(&temp, json)?;
    fs::rename(&temp, path)?;
    Ok(())
}

/// Convenience: render the JSON envelope expected by the `--json` CLI flag.
pub fn stats_envelope(stats: &TelemetryStats) -> serde_json::Value {
    json!({ "ok": true, "output": stats })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimate_tokens_divides_by_four() {
        assert_eq!(estimate_tokens(0), 0);
        assert_eq!(estimate_tokens(4), 1);
        assert_eq!(estimate_tokens(5), 1);
        assert_eq!(estimate_tokens(8), 2);
    }

    #[test]
    fn snapshot_derives_tokens_and_average_settle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stats.json");
        let store = StatsStore::with_path(path);
        store.record_tree(1000, 400);
        store.record_tree(2000, 800);
        store.record_tool("mobile_tap");
        store.record_tool("mobile_tap");
        store.record_tool("mobile_get_ui_tree");
        store.record_settle(300);
        store.record_settle(300);

        let snapshot = store.snapshot();
        assert_eq!(snapshot.schema_version, STATS_SCHEMA_VERSION);
        assert_eq!(snapshot.raw_bytes, 3000);
        assert_eq!(snapshot.pruned_bytes, 1200);
        // (3000 - 1200) / 4 = 450
        assert_eq!(snapshot.tokens_saved, 450);
        assert_eq!(snapshot.settle_avg_ms, 300);
        let counts: std::collections::HashMap<_, _> =
            snapshot.tool_counts.iter().cloned().collect();
        assert_eq!(counts.get("mobile_tap"), Some(&2));
        assert_eq!(counts.get("mobile_get_ui_tree"), Some(&1));
        assert!(snapshot.last_updated.is_some());
    }

    #[test]
    fn empty_store_has_zero_average_settle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stats.json");
        let store = StatsStore::with_path(path);
        let snapshot = store.snapshot();
        assert_eq!(snapshot.raw_bytes, 0);
        assert_eq!(snapshot.pruned_bytes, 0);
        assert_eq!(snapshot.tokens_saved, 0);
        assert_eq!(snapshot.settle_avg_ms, DEFAULT_SETTLE_MS);
        assert!(snapshot.tool_counts.is_empty());
    }

    #[test]
    fn persistence_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stats.json");
        {
            let store = StatsStore::with_path(path.clone());
            store.record_tool("mobile_tap");
            store.record_tree(100, 25);
        }
        let loaded = StatsStore::with_path(path);
        let snapshot = loaded.snapshot();
        assert_eq!(snapshot.raw_bytes, 100);
        assert_eq!(snapshot.pruned_bytes, 25);
        let counts: std::collections::HashMap<_, _> =
            snapshot.tool_counts.iter().cloned().collect();
        assert_eq!(counts.get("mobile_tap"), Some(&1));
    }
}
