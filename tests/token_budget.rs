//! Token-budget gate for the v1.0.0 fixture corpus.
//!
//! Asserts, for every committed fixture, that pruning is deterministic (same
//! markdown and refs across repeated runs), that the pruned tree stays under a
//! per-fixture byte ceiling, and that the corpus-wide mean byte reduction
//! clears the 70% target. Wired as a required CI check.

use std::collections::BTreeMap;
use std::path::PathBuf;

use phonecut::pruner::android_xml::parse_android_xml;
use phonecut::pruner::ios_json::parse_idb_json;
use phonecut::pruner::{prune_tree, PrunedTree};
use phonecut::state::stats::estimate_tokens;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct Manifest {
    schema_version: u32,
    mean_reduction_min_pct: f64,
    fixtures: BTreeMap<String, FixtureBudget>,
}

#[derive(Debug, Deserialize)]
struct FixtureBudget {
    max_pruned_bytes: usize,
}

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn load_manifest() -> Manifest {
    let path = fixtures_dir().join("budget.json");
    let text = std::fs::read_to_string(&path).expect("read budget manifest");
    serde_json::from_str(&text).expect("parse budget manifest")
}

fn parse_fixture(name: &str, raw: &str) -> phonecut::driver::RawUiNode {
    if name.ends_with(".xml") {
        parse_android_xml(raw).unwrap_or_else(|e| panic!("parse {name}: {e:#}"))
    } else if name.ends_with(".json") {
        parse_idb_json(raw).unwrap_or_else(|e| panic!("parse {name}: {e:#}"))
    } else {
        panic!("unsupported fixture extension: {name}")
    }
}

fn prune_fixture(name: &str, raw: &str) -> PrunedTree {
    let root = parse_fixture(name, raw);
    prune_tree(root, 1080, 1920)
}

#[test]
fn fixture_corpus_meets_token_budget() {
    let manifest = load_manifest();
    assert_eq!(manifest.schema_version, 1);
    assert!(!manifest.fixtures.is_empty(), "empty budget manifest");

    let mut total_raw = 0usize;
    let mut total_pruned = 0usize;

    for (name, budget) in &manifest.fixtures {
        let path = fixtures_dir().join(name);
        let raw =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read fixture {name}: {e}"));

        // Deterministic refs and markdown across repeated pruning.
        let first = prune_fixture(name, &raw);
        let second = prune_fixture(name, &raw);
        assert_eq!(
            first.markdown, second.markdown,
            "non-deterministic markdown for {name}"
        );
        assert_eq!(first.refs, second.refs, "non-deterministic refs for {name}");

        let pruned_bytes = first.markdown.len();
        assert!(
            pruned_bytes <= budget.max_pruned_bytes,
            "{name}: pruned {pruned_bytes} bytes exceeds ceiling {}",
            budget.max_pruned_bytes
        );

        // Every fixture must actually save tokens.
        let tokens_saved = estimate_tokens(raw.len().saturating_sub(pruned_bytes));
        assert!(tokens_saved > 0, "{name}: no tokens saved");

        total_raw += raw.len();
        total_pruned += pruned_bytes;
    }

    let mean_reduction = (1.0 - total_pruned as f64 / total_raw as f64) * 100.0;
    assert!(
        mean_reduction >= manifest.mean_reduction_min_pct,
        "mean reduction {mean_reduction:.1}% below {}%",
        manifest.mean_reduction_min_pct
    );
}

#[test]
fn every_committed_fixture_is_in_the_budget_manifest() {
    let manifest = load_manifest();
    let mut found = Vec::new();
    for entry in std::fs::read_dir(fixtures_dir()).expect("read fixtures dir") {
        let path = entry.expect("dir entry").path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .expect("fixture filename");
        if (name.ends_with(".xml") || name.ends_with(".json")) && name != "budget.json" {
            found.push(name.to_string());
        }
    }
    found.sort();
    let mut expected: Vec<String> = manifest.fixtures.keys().cloned().collect();
    expected.sort();
    assert_eq!(
        found, expected,
        "committed fixtures and budget manifest are out of sync"
    );
}
