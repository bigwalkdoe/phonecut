use phonecut::driver::{RawUiNode, Rect};
use phonecut::pruner::{diff_trees, prune_tree, PrunedTree};

fn leaf(class: &str, text: &str, resource_id: Option<&str>) -> RawUiNode {
    RawUiNode {
        class_name: class.to_string(),
        resource_id: resource_id.map(str::to_string),
        text: Some(text.to_string()),
        content_desc: None,
        clickable: true,
        enabled: true,
        focused: false,
        checked: None,
        password: false,
        visible: true,
        bounds: Rect {
            x1: 0,
            y1: 0,
            x2: 100,
            y2: 100,
        },
        children: Vec::new(),
    }
}

fn root(children: Vec<RawUiNode>) -> RawUiNode {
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
        bounds: Rect {
            x1: 0,
            y1: 0,
            x2: 1080,
            y2: 1920,
        },
        children,
    }
}

fn pruned(children: Vec<RawUiNode>) -> PrunedTree {
    prune_tree(root(children), 1080, 1920)
}

#[test]
fn identical_trees_produce_empty_diff() {
    let previous = pruned(vec![
        leaf("android.widget.Button", "Save", Some("com.example:save")),
        leaf(
            "android.widget.Button",
            "Cancel",
            Some("com.example:cancel"),
        ),
    ]);
    let current = pruned(vec![
        leaf("android.widget.Button", "Save", Some("com.example:save")),
        leaf(
            "android.widget.Button",
            "Cancel",
            Some("com.example:cancel"),
        ),
    ]);

    let diff = diff_trees(Some(&previous), &current);

    assert!(!diff.full_fallback);
    assert_eq!(diff.added, 0);
    assert_eq!(diff.modified, 0);
    assert_eq!(diff.removed, 0);
    assert_eq!(diff.unchanged, 2); // two leaves; the root container is excluded
    assert!(diff.header.contains("+0 added"));
    assert!(diff.header.contains("~0 changed"));
    assert!(diff.header.contains("-0 removed"));
    assert_eq!(diff.markdown, format!("{}\n", diff.header));
}

#[test]
fn scroll_shift_reports_only_new_and_removed_items() {
    let previous = pruned(vec![
        leaf("android.widget.TextView", "One", None),
        leaf("android.widget.TextView", "Two", None),
        leaf("android.widget.TextView", "Three", None),
    ]);
    let current = pruned(vec![
        leaf("android.widget.TextView", "Two", None),
        leaf("android.widget.TextView", "Three", None),
        leaf("android.widget.TextView", "Four", None),
    ]);

    let diff = diff_trees(Some(&previous), &current);

    assert!(!diff.full_fallback);
    assert_eq!(diff.added, 1);
    assert_eq!(diff.removed, 1);
    assert_eq!(diff.modified, 0);
    assert!(diff.markdown.lines().any(
        |line| line.starts_with('+') && line.contains("android.widget.TextView text=\"Four\"")
    ));
    assert!(
        diff.markdown
            .lines()
            .any(|line| line.starts_with('-')
                && line.contains("android.widget.TextView text=\"One\""))
    );
}

#[test]
fn text_change_with_resource_id_is_modified() {
    let previous = pruned(vec![
        leaf("android.widget.TextView", "Old", Some("com.example:status")),
        leaf("android.widget.TextView", "Stable", None),
    ]);
    let current = pruned(vec![
        leaf("android.widget.TextView", "New", Some("com.example:status")),
        leaf("android.widget.TextView", "Stable", None),
    ]);

    let diff = diff_trees(Some(&previous), &current);

    assert!(!diff.full_fallback);
    assert_eq!(diff.modified, 1);
    assert_eq!(diff.added, 0);
    assert_eq!(diff.removed, 0);
    assert!(
        diff.markdown
            .lines()
            .any(|line| line.starts_with('~')
                && line.contains("android.widget.TextView text=\"New\""))
    );
}

#[test]
fn large_change_falls_back_to_full_tree() {
    let previous = pruned(vec![
        leaf("android.widget.TextView", "A", None),
        leaf("android.widget.TextView", "B", None),
        leaf("android.widget.TextView", "C", None),
        leaf("android.widget.TextView", "D", None),
        leaf("android.widget.TextView", "E", None),
    ]);
    let current = pruned(vec![
        leaf("android.widget.TextView", "X", None),
        leaf("android.widget.TextView", "Y", None),
        leaf("android.widget.TextView", "Z", None),
    ]);

    let diff = diff_trees(Some(&previous), &current);

    assert!(diff.full_fallback);
    assert!(diff.markdown.contains("full tree fallback"));
    assert!(diff.markdown.contains("android.widget.TextView text=\"X\""));
    assert!(diff.markdown.contains("android.widget.TextView text=\"Z\""));
}

#[test]
fn no_previous_snapshot_falls_back_to_full_tree() {
    let current = pruned(vec![leaf("android.widget.Button", "Go", None)]);

    let diff = diff_trees(None, &current);

    assert!(diff.full_fallback);
    assert!(diff.header.contains("no prior snapshot"));
    assert!(diff.markdown.contains("text=\"Go\""));
}
