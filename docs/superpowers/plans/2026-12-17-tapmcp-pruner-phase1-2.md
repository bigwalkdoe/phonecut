# tapmcp Pruner Phases 1–2 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver the 4-stage Android UI-tree pruning pipeline (viewport/visibility culling, label hoisting, structural flattening, ref assignment + compact Markdown) and a `quick-xml` parser for `uiautomator` dumps, with full unit and integration tests, verified by `cargo test` before any Phase 3/4 work.

**Architecture:** A Rust library crate with `driver::RawUiNode` as the neutral tree type, `pruner::prune_tree` as a deterministic four-stage pipeline, and `pruner::android_xml` as the XML front end. No Android/iOS runtime calls in Phases 1–2; everything is pure functions over `RawUiNode` and strings.

**Tech Stack:** Rust 2021 / MSRV 1.80+, `cargo test`, `serde` derive, `quick-xml` 0.41 (already in the local cargo cache), `anyhow`/`thiserror` for parser errors.

**Spec:** `SPEC.md` — sections 3, 4, and 6. The file ends mid-sentence at the Stage 4 heading, so Stage 4's output format is a ledgered ruling below.

**Global Constraints:**
- Edition 2021, MSRV 1.80+.
- `RawUiNode` field names and shape per SPEC.md section 4. Refs are not a field on the node; they live in the pipeline result.
- Pipeline order is fixed: 1 cull → 2 hoist → 3 flatten → 4 refs/serialize.
- Deterministic output: no `HashMap` iteration order in serialized Markdown; refs start at 1 in DFS pre-order.
- Phases 3–4 are out of scope for this plan. Do not implement drivers, `RefCache`, vision/annotation, MCP tools, installer, or CLI yet.

**Rulings (SPEC.md is truncated at the Stage 4 heading):**
- Stage 4: assign `u32` refs starting at 1 in DFS pre-order to `clickable == true` nodes only. `prune_tree` returns `PrunedTree { root, refs: Vec<(u32, Rect)>, markdown: String }`. Markdown lines are `- [ref] class text="..." content-desc="..." res="..." bounds="x1,y1,x2,y2" clickable enabled focused checked=true`, indented two spaces per depth, string values JSON-escaped and sanitized to one line.
- Stage 3: a `resource_id` is meaningful when non-empty and not framework-internal (`android/` prefix). Wrapper classes are matched by simple name (also accepts fully-qualified names ending in that simple name).
- If Stage 3 flattens the root into multiple children, the pipeline wraps them in a synthetic non-clickable `ViewGroup` root so the public API keeps one root. A culled root yields an empty synthetic root with bounds `0,0,0,0`, empty refs, and empty Markdown.
- Phase 1 = tasks 1–5; Phase 2 = task 6; task 7 is the phase gate.

**Review Focus:**
- Invisible ancestor with valid descendants: the whole subtree must disappear, not just the ancestor. Pinned by Task 2 tests.
- Clickable parent with nested clickable descendants and hoisted labels: hoisting must not drop clickable descendants or duplicate labels. Pinned by Task 3 tests.
- Wrapper chain with text/content-desc/resource-id: flattening must stop at meaningful boundaries. Pinned by Task 4 tests.
- Bounds at screen edges/off-screen: `Rect::is_valid` semantics must decide drop vs keep consistently. Pinned by Task 2 tests.
- XML escaping/self-closing/malformed bounds: the parser must map attributes exactly and fail loudly on malformed bounds. Pinned by Task 6 tests.

---

### Task 1: Scaffold, core types, and baseline tests

**Files:**
- Create: `Cargo.toml`
- Create: `src/lib.rs`
- Create: `src/driver/mod.rs`
- Create: `.gitignore`

**Interfaces:**
- Produces: `tapmcp::driver::{Platform, DeviceInfo, Rect, RawUiNode}` with the SPEC.md section 4 shapes.
- Consumes: nothing.

- [ ] **Step 1: Write the failing test**

```rust
// src/driver/mod.rs (tests module)
#[test]
fn rect_center_averages_coordinates() {
    let r = Rect { x1: 10, y1: 20, x2: 30, y2: 50 };
    assert_eq!(r.center(), (20, 35));
}

#[test]
fn rect_is_valid_requires_positive_area_and_screen_overlap() {
    let screen = (1080, 1920);
    assert!(Rect { x1: 0, y1: 0, x2: 1080, y2: 1920 }.is_valid(1080, 1920));
    assert!(!Rect { x1: 10, y1: 10, x2: 10, y2: 20 }.is_valid(1080, 1920)); // zero width
    assert!(!Rect { x1: 2000, y1: 0, x2: 3000, y2: 100 }.is_valid(1080, 1920)); // right of screen
    assert!(Rect { x1: -50, y1: 0, x2: 50, y2: 100 }.is_valid(1080, 1920)); // negative x1 still overlaps
}
```

Run: `cargo test --lib rect_center_averages_coordinates`
Expected: FAIL — `tapmcp::driver` or `Rect` does not exist.

- [ ] **Step 2: Implement the scaffold**

`Cargo.toml`: package `tapmcp`, edition 2021, `[lib] name = "tapmcp"`, dependency `serde = { version = "1", features = ["derive"] }`. Add `/target` and `.superpowers/` to `.gitignore`.

`src/lib.rs`: `pub mod driver;` (Task 2 adds `pub mod pruner;`).

`src/driver/mod.rs`: the spec's `Platform`, `DeviceInfo`, `Rect` (with `center` and `is_valid`), and `RawUiNode` exactly as specified. Add `#[derive(Debug, Clone, PartialEq)]` to `RawUiNode` for tests; `Serialize`/`Deserialize` on the spec's types. Fix the last assertion above to the implementation's actual `Rect::is_valid` contract (x2 > x1, y2 > y1, x2 > 0, y2 > 0, x1 < screen_w, y1 < screen_h); a negative x1 that still overlaps is valid.

- [ ] **Step 3: Run the tests**

Run: `cargo test --lib`
Expected: PASS for the new rect tests; no warnings.

- [ ] **Step 4: Commit**

```bash
git add Cargo.toml Cargo.lock src .gitignore
git commit -m "feat: scaffold tapmcp core abstractions"
```

---

### Task 2: Stage 1 — viewport and visibility culling

**Files:**
- Create: `src/pruner/mod.rs` (pipeline skeleton + `PrunedTree`)
- Modify: `src/lib.rs` (export `pruner`)
- Test: in-crate unit tests in `src/pruner/mod.rs`

**Interfaces:**
- Consumes: `tapmcp::driver::{RawUiNode, Rect}`.
- Produces: `pruner::PrunedTree { root: RawUiNode, refs: Vec<(u32, Rect)>, markdown: String }` and `pruner::prune_tree(root: RawUiNode, screen_w: i32, screen_h: i32) -> PrunedTree` (at this point refs/markdown are empty; Tasks 4–5 fill them).

- [ ] **Step 1: Write the failing tests**

```rust
// src/pruner/mod.rs tests
fn node(class: &str, visible: bool, bounds: Rect) -> RawUiNode { /* helper with clickable=false, enabled=true, children=vec![] */ }

#[test]
fn stage1_drops_invisible_subtree_but_keeps_valid_siblings() {
    let child = node("android.widget.TextView", true, Rect { x1: 0, y1: 0, x2: 100, y2: 40 });
    let hidden = node("android.widget.LinearLayout", false, Rect { x1: 0, y1: 100, x2: 300, y2: 200 });
    let root = RawUiNode { children: vec![child, hidden], ..node("android.widget.FrameLayout", true, Rect { x1: 0, y1: 0, x2: 1080, y2: 1920 }) };
    let pruned = prune_tree(root, 1080, 1920);
    assert_eq!(pruned.root.children.len(), 1);
    assert_eq!(pruned.root.children[0].class_name, "android.widget.TextView");
}

#[test]
fn stage1_drops_nodes_with_invalid_bounds() {
    let zero_size = node("android.widget.Button", true, Rect { x1: 5, y1: 5, x2: 5, y2: 40 });
    let off_screen = node("android.widget.Button", true, Rect { x1: 2000, y1: 0, x2: 2100, y2: 100 });
    let valid = node("android.widget.Button", true, Rect { x1: 100, y1: 100, x2: 200, y2: 200 });
    let root = RawUiNode { children: vec![zero_size, off_screen, valid], ..node("android.widget.FrameLayout", true, Rect { x1: 0, y1: 0, x2: 1080, y2: 1920 }) };
    let pruned = prune_tree(root, 1080, 1920);
    assert_eq!(pruned.root.children.len(), 1);
    assert_eq!(pruned.root.children[0].bounds, Rect { x1: 100, y1: 100, x2: 200, y2: 200 });
}

#[test]
fn stage1_drops_entire_subtree_when_invisible_ancestor_is_invalid() {
    let grandchild = node("android.widget.Button", true, Rect { x1: 1, y1: 1, x2: 50, y2: 50 });
    let hidden_parent = node("android.view.ViewGroup", false, Rect { x1: 0, y1: 0, x2: 100, y2: 100 });
    let root = RawUiNode { children: vec![RawUiNode { children: vec![grandchild], ..hidden_parent }], ..node("android.widget.FrameLayout", true, Rect { x1: 0, y1: 0, x2: 1080, y2: 1920 }) };
    let pruned = prune_tree(root, 1080, 1920);
    assert!(pruned.root.children.is_empty());
    assert!(pruned.markdown.is_empty());
}
```

Run: `cargo test --lib stage1`
Expected: FAIL — `prune_tree`/`PrunedTree` not implemented (or stage1 missing).

- [ ] **Step 2: Implement Stage 1**

Add `PrunedTree` and `prune_tree` to `src/pruner/mod.rs`. Implement private `fn stage1_cull(node: RawUiNode, screen_w: i32, screen_h: i32) -> Option<RawUiNode>` that returns `None` when `!node.visible || !node.bounds.is_valid(...)` or when the screen is degenerate, otherwise rebuilds the node with recursively culled children. `prune_tree` applies stage 1; for now sets `refs` and `markdown` to empty and, if the root is culled, uses a synthetic empty root (`class_name "ViewGroup"`, bounds `0,0,0,0`, `visible: true`, no children).

- [ ] **Step 3: Verify green and commit**

Run: `cargo test --lib stage1` then `cargo test --lib`
Expected: PASS. Commit: `git add src/pruner/mod.rs src/lib.rs && git commit -m "feat(pruner): stage 1 viewport and visibility culling"`

---

### Task 3: Stage 2 — label and text hoisting

**Files:**
- Modify: `src/pruner/mod.rs`
- Test: in-crate unit tests in `src/pruner/mod.rs`

**Interfaces:**
- Consumes: `RawUiNode` from Task 1.
- Produces: `prune_tree` applies Stage 2 before Stage 3/4.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn stage2_hoists_label_from_non_clickable_child_and_removes_duplicate() {
    let label = node("android.widget.TextView", true, Rect { x1: 0, y1: 0, x2: 100, y2: 40 });
    // give it text/content_desc in the fixture helper
    let button = node("android.widget.Button", true, Rect { x1: 0, y1: 50, x2: 100, y2: 100 });
    let mut root = node("android.widget.LinearLayout", true, Rect { x1: 0, y1: 0, x2: 100, y2: 120 });
    root.clickable = true;
    root.children = vec![label, button];
    let pruned = prune_tree(root, 1080, 1920);
    assert_eq!(pruned.root.children.len(), 1); // only the button
    assert_eq!(pruned.root.children[0].class_name, "android.widget.Button");
    assert_eq!(pruned.root.text.as_deref(), Some("Save"));
}

#[test]
fn stage2_joins_multiple_labels_with_pipe_in_document_order() {
    // clickable parent with two non-clickable TextViews "First" and "Second"
    // assert root.text == Some("First | Second")
}

#[test]
fn stage2_does_not_hoist_when_parent_has_direct_text_or_desc() {
    // clickable parent with text="Direct" and a labeled child
    // assert parent.text == Some("Direct") and child still present (not consumed)
}

#[test]
fn stage2_preserves_clickable_descendants_inside_labeled_container() {
    // clickable grandparent > non-clickable container(text "Group") > clickable button(text "OK")
    // assert the button still exists, the container's label is not duplicated on the button,
    // and the grandparent's text includes "Group"
}
```

Run: `cargo test --lib stage2`
Expected: FAIL — hoisting not implemented.

- [ ] **Step 2: Implement Stage 2**

Implement private `fn stage2_hoist(node: RawUiNode) -> RawUiNode`:
1. Recurse into children first.
2. If `node.clickable` and it has no non-empty direct `text`/`content_desc`, collect labels from non-clickable descendants in document order, detach pure label subtrees (non-clickable, no clickable descendant, has a label), and for non-pure labeled containers clear their own label while keeping clickable descendants.
3. Join collected texts with `" | "` into `text` and descriptions into `content_desc` (only when non-empty).
4. Leave non-clickable nodes unchanged except for recursive child processing.

Wire `prune_tree` to `stage1_cull` → `stage2_hoist` → (Stage 3 in Task 4).

- [ ] **Step 3: Verify green and commit**

Run: `cargo test --lib stage2` then `cargo test --lib`
Expected: PASS. Commit: `git add src/pruner/mod.rs && git commit -m "feat(pruner): stage 2 label and text hoisting"`

---

### Task 4: Stage 3 — structural container flattening

**Files:**
- Modify: `src/pruner/mod.rs`
- Test: in-crate unit tests in `src/pruner/mod.rs`

**Interfaces:**
- Consumes: `RawUiNode` from Tasks 1–3.
- Produces: Stage 3 runs after hoisting; multi-child root flattening wraps in a synthetic non-clickable `ViewGroup`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn stage3_unwraps_plain_wrappers_and_preserves_order() {
    // FrameLayout > [LinearLayout > TextView, Button], Button clickable
    // assert root is Button? or flattened children; no wrapper class remains
}

#[test]
fn stage3_stops_at_wrapper_with_text_or_desc_or_resource_id() {
    // LinearLayout with text="Header" must remain a node (not unwrapped)
}

#[test]
fn stage3_does_not_unwrap_clickable_wrapper() {
    // FrameLayout clickable=true with one TextView child must remain
}

#[test]
fn stage3_flattens_nested_wrappers_recursively() {
    // FrameLayout > LinearLayout > RelativeLayout > Button; assert Button is root/child with no wrappers
}
```

Run: `cargo test --lib stage3`
Expected: FAIL — flattening not implemented.

- [ ] **Step 2: Implement Stage 3**

Implement private `fn stage3_flatten(node: RawUiNode) -> Vec<RawUiNode>`: if the node's simple class is in the wrapper list, it is non-clickable, has empty text/content_desc, and no meaningful resource_id, recurse into children and concatenate their flattened results; otherwise recurse into children and return `vec![node]`. In `prune_tree`, flatten the post-Stage-2 root; if it yields multiple roots, wrap them in a synthetic non-clickable `ViewGroup` (bounds of the first, `visible: true`). If zero roots, use the empty synthetic root.

- [ ] **Step 3: Verify green and commit**

Run: `cargo test --lib stage3` then `cargo test --lib`
Expected: PASS. Commit: `git add src/pruner/mod.rs && git commit -m "feat(pruner): stage 3 structural container flattening"`

---

### Task 5: Stage 4 — ref assignment, compact Markdown, and full pipeline

**Files:**
- Modify: `src/pruner/mod.rs`
- Create: `tests/pruner_pipeline.rs`
- Test: in-crate unit tests + integration test

**Interfaces:**
- Consumes: `PrunedTree`/`prune_tree` from Tasks 2–4.
- Produces: `PrunedTree.refs` and `PrunedTree.markdown` fully populated; integration tests exercise XML-free trees.

- [ ] **Step 1: Write the failing tests**

```rust
// tests/pruner_pipeline.rs
use tapmcp::driver::{RawUiNode, Rect};
use tapmcp::pruner::prune_tree;

fn clickable(class: &str, x1: i32, y1: i32, x2: i32, y2: i32) -> RawUiNode { /* ... */ }

#[test]
fn assigns_refs_in_dfs_preorder_starting_at_one_for_clickable_nodes_only() {
    // root FrameLayout > [TextView, LinearLayout(clickable) > [Button, TextView], Button]
    let tree = prune_tree(root, 1080, 1920);
    assert_eq!(tree.refs, vec![(1, rect_of_first_clickable), (2, rect_of_nested_clickable), (3, rect_of_last_clickable)]);
    assert!(tree.markdown.contains("[1]"));
    assert!(tree.markdown.contains("[2]"));
    assert!(tree.markdown.contains("[3]"));
}

#[test]
fn serializes_compact_markdown_with_bounds_flags_and_escaped_text() {
    // clickable button text = "Say \"hi\"" and content-desc = "Desc"
    // assert exact line: `- [1] android.widget.Button text="Say \"hi\"" content-desc="Desc" bounds="10,20,100,60" clickable enabled`
}

#[test]
fn full_pipeline_culls_hoists_flattens_then_assigns_refs() {
    // XML-shaped fixture: invisible subtree, labeled clickable card, wrapper chain
    // assert: invisible subtree gone, no duplicate label, no wrapper classes, refs contiguous 1..N
}
```

Run: `cargo test --test pruner_pipeline`
Expected: FAIL — `markdown`/`refs` not implemented.

- [ ] **Step 2: Implement Stage 4**

Implement private `fn assign_refs(root: &mut RawUiNode, next: &mut u32, out: &mut Vec<(u32, Rect)>)` (DFS pre-order, only `clickable`, push `(id, node.bounds)`, increment). Implement private `fn serialize_markdown(root: &RawUiNode, refs: &[(u32, Rect)]) -> String` that walks pre-order in the same order, consumes one ref per clickable node, and writes the format above. `prune_tree` now returns the populated root/refs/markdown.

- [ ] **Step 3: Verify green and commit**

Run: `cargo test --test pruner_pipeline` then `cargo test`
Expected: all tests pass. Commit: `git add src/pruner/mod.rs tests/pruner_pipeline.rs && git commit -m "feat(pruner): stage 4 refs and compact markdown"`.

---

### Task 6: Phase 2 — Android `uiautomator` XML parser and end-to-end test

**Files:**
- Modify: `Cargo.toml` (add `quick-xml = "0.41"`, `anyhow`)
- Create: `src/pruner/android_xml.rs`
- Modify: `src/pruner/mod.rs` (`pub mod android_xml;`)
- Create: `tests/xml_pruner.rs`
- Test: unit tests in `android_xml.rs` + integration test

**Interfaces:**
- Consumes: `RawUiNode`, `prune_tree`.
- Produces: `pruner::android_xml::parse_android_xml(xml: &str) -> anyhow::Result<RawUiNode>`.

- [ ] **Step 1: Write the failing tests**

```rust
// tests/xml_pruner.rs
#[test]
fn parses_hierarchy_and_prunes_end_to_end() {
    let xml = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<hierarchy rotation="0">
  <node index="0" text="" resource-id="" class="android.widget.FrameLayout" package="com.example" content-desc="" clickable="false" enabled="true" focused="false" checked="false" bounds="[0,0][1080,1920]">
    <node index="1" text="Save" resource-id="com.example:id/save" class="android.widget.Button" package="com.example" content-desc="" clickable="true" enabled="true" focused="false" checked="false" bounds="[100,100][400,200]" />
    <node index="2" text="" resource-id="" class="android.widget.FrameLayout" package="com.example" content-desc="" clickable="false" enabled="true" focused="false" checked="false" bounds="[0,200][1080,400]">
      <node index="3" text="Hidden" resource-id="" class="android.widget.TextView" package="com.example" content-desc="" clickable="false" enabled="true" focused="false" checked="false" bounds="[10,210][200,300]" />
    </node>
  </node>
</hierarchy>"#;
    let root = tapmcp::pruner::android_xml::parse_android_xml(xml).unwrap();
    let tree = tapmcp::pruner::prune_tree(root, 1080, 1920);
    assert_eq!(tree.root.class_name, "android.widget.Button");
    assert_eq!(tree.root.text.as_deref(), Some("Save"));
    assert_eq!(tree.refs, vec![(1, Rect { x1: 100, y1: 100, x2: 400, y2: 200 })]);
    assert!(tree.markdown.contains("[1]"));
    assert!(!tree.markdown.contains("Hidden"));
}
```

Plus unit tests in `android_xml.rs`:
- parses nested children and maps `class`, `text`, `content-desc`, `resource-id`, boolean flags, and bounds.
- self-closing node has no children; empty string attributes become `None`; missing `checked` becomes `None`.
- decodes entities (`A &amp; B`) and handles negative/edge bounds.
- malformed bounds (`[0,0][x]`) return an error; a document with no `<node>` returns an error.

Run: `cargo test --test xml_pruner`
Expected: FAIL — `android_xml` module/parser missing.

- [ ] **Step 2: Implement the parser**

Use `quick_xml::Reader` with an event stack: on `Start`/`Empty` named `node`, build a `RawUiNode` from attributes (`class`, `text`, `content-desc`, `resource-id`, `clickable`, `enabled`, `focused`, `checked`, `bounds`); nested `node` elements push/pop; `Text` events are ignored (uiautomator stores text in attributes) or used only when the attribute is absent. Parse bounds with a strict `[x1,y1][x2,y2]` parser returning a contextual error. Return the single root `node`; error when absent. Register `pub mod android_xml;` in `src/pruner/mod.rs`.

- [ ] **Step 3: Verify green and commit**

Run: `cargo test --test xml_pruner` then `cargo test`
Expected: PASS. Commit: `git add Cargo.toml Cargo.lock src/pruner/android_xml.rs src/pruner/mod.rs tests/xml_pruner.rs && git commit -m "feat(pruner): add uiautomator XML parser"`.

---

### Task 7: Phase 1–2 gate — full suite and realistic fixture

**Files:**
- Create: `tests/fixtures/sample_ui.xml`
- Modify: `tests/xml_pruner.rs` (fixture integration test)

**Interfaces:**
- Consumes: parser + pruner from Tasks 6.

- [ ] **Step 1: Write the failing test**

Add a test that parses `tests/fixtures/sample_ui.xml` (a ~30-node hierarchy containing wrapper chains, an invisible subtree, a clickable card with a hoisted label, and several buttons) and asserts:
- no node with a wrapper class survives unless it has text/content-desc/meaningful resource-id/clickable,
- every ref in `tree.refs` is contiguous from 1,
- every ref rect equals the corresponding clickable node's bounds (walk the final tree in pre-order),
- Markdown contains exactly one line per node and every `[ref]` appears once.

Run: `cargo test --test xml_pruner realistic_fixture`
Expected: FAIL — fixture/test not present.

- [ ] **Step 2: Add the fixture and assertions**

Write the fixture by hand (no runtime device). Implement the assertions against the public API.

- [ ] **Step 3: Full verification and commit**

Run: `cargo test` (all targets), `cargo build`, and `cargo test --release` if time permits.
Expected: all pass. Commit: `git add tests/fixtures/sample_ui.xml tests/xml_pruner.rs && git commit -m "test(pruner): add realistic end-to-end fixture"`.

Then report: Phase 1 and Phase 2 complete, full suite green, and state that Phase 3/4 were not started per the user's gate.
