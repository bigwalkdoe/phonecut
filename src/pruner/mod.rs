pub mod android_xml;
pub mod ios_json;

use crate::driver::{RawUiNode, Rect};

/// Strip an Android/iOS resource-id namespace prefix at parse time.
///
/// Android passes the node's `package` attribute: the exact `<package>:id/`
/// prefix is stripped, and any other form is left unchanged. When no package
/// is available, a dotted `:id/` prefix (for example `com.example:id/foo`) is
/// stripped; undotted framework IDs such as `android:id/icon` stay intact.
/// Empty remainders become `None`.
pub(crate) fn normalize_resource_id(
    resource_id: Option<String>,
    package: Option<&str>,
) -> Option<String> {
    let resource_id = resource_id?;
    if resource_id.trim().is_empty() {
        return None;
    }

    let remainder = match package.filter(|package| !package.trim().is_empty()) {
        Some(package) => resource_id
            .strip_prefix(package)
            .and_then(|rest| rest.strip_prefix(":id/")),
        None => resource_id
            .split_once(":id/")
            .filter(|(prefix, _)| prefix.contains('.'))
            .map(|(_, rest)| rest),
    };

    match remainder {
        Some(rest) if rest.trim().is_empty() => None,
        Some(rest) => Some(rest.to_string()),
        None => Some(resource_id),
    }
}

#[derive(Debug, Clone)]
pub struct PrunedTree {
    pub root: RawUiNode,
    pub refs: Vec<(u32, Rect)>,
    pub markdown: String,
}

fn empty_root() -> RawUiNode {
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
            x2: 0,
            y2: 0,
        },
        children: Vec::new(),
    }
}

fn stage1_cull(node: RawUiNode, screen_w: i32, screen_h: i32) -> Option<RawUiNode> {
    if screen_w <= 0 || screen_h <= 0 {
        return None;
    }
    if !node.visible || !node.bounds.is_valid(screen_w, screen_h) {
        return None;
    }
    let mut node = node;
    node.children = node
        .children
        .into_iter()
        .filter_map(|child| stage1_cull(child, screen_w, screen_h))
        .collect();
    Some(node)
}

/// Returns `true` if `node` carries a non-empty direct `text` or `content_desc`.
fn has_direct_label(node: &RawUiNode) -> bool {
    node.text
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty())
        || node
            .content_desc
            .as_deref()
            .is_some_and(|desc| !desc.trim().is_empty())
}

fn contains_clickable(node: &RawUiNode) -> bool {
    node.clickable || node.children.iter().any(contains_clickable)
}

fn push_own_label(node: &mut RawUiNode, texts: &mut Vec<String>, descs: &mut Vec<String>) {
    if let Some(text) = node.text.take() {
        if !text.trim().is_empty() {
            texts.push(text);
        }
    }
    if let Some(desc) = node.content_desc.take() {
        if !desc.trim().is_empty() {
            descs.push(desc);
        }
    }
}

fn collect_all_labels(node: &mut RawUiNode, texts: &mut Vec<String>, descs: &mut Vec<String>) {
    push_own_label(node, texts, descs);
    for child in &mut node.children {
        collect_all_labels(child, texts, descs);
    }
}

/// Remove pure label subtrees and clear labels on labeled containers that
/// still contain clickable descendants, collecting everything into `texts`
/// and `descs`. Clickable subtrees are left untouched (they hoist their own
/// labels).
fn collect_into(children: &mut Vec<RawUiNode>, texts: &mut Vec<String>, descs: &mut Vec<String>) {
    let mut kept = Vec::with_capacity(children.len());
    for mut child in children.drain(..) {
        if child.clickable {
            kept.push(child);
        } else if has_direct_label(&child) {
            if contains_clickable(&child) {
                push_own_label(&mut child, texts, descs);
                collect_into(&mut child.children, texts, descs);
                kept.push(child);
            } else {
                collect_all_labels(&mut child, texts, descs);
                // Pure label subtree: dropped so it is not duplicated.
            }
        } else {
            collect_into(&mut child.children, texts, descs);
            kept.push(child);
        }
    }
    *children = kept;
}

fn join_labels(labels: Vec<String>) -> Option<String> {
    let filtered: Vec<String> = labels
        .into_iter()
        .filter(|label| !label.trim().is_empty())
        .collect();
    if filtered.is_empty() {
        None
    } else {
        Some(filtered.join(" | "))
    }
}

/// Hoist labels into every clickable node in the subtree, post-order, so a
/// clickable parent never absorbs labels from a clickable child and a
/// clickable child always gets its own hoisted label.
fn hoist_into(node: &mut RawUiNode) {
    for child in &mut node.children {
        hoist_subtree(child);
    }
    if !has_direct_label(node) {
        let mut texts = Vec::new();
        let mut descs = Vec::new();
        collect_into(&mut node.children, &mut texts, &mut descs);
        if let Some(joined) = join_labels(texts) {
            node.text = Some(joined);
        }
        if let Some(joined) = join_labels(descs) {
            node.content_desc = Some(joined);
        }
    }
}

fn hoist_subtree(node: &mut RawUiNode) {
    if node.clickable {
        hoist_into(node);
    } else {
        for child in &mut node.children {
            hoist_subtree(child);
        }
    }
}

const WRAPPER_CLASSES: &[&str] = &[
    "FrameLayout",
    "LinearLayout",
    "RelativeLayout",
    "ViewGroup",
    "ScrollView",
    "XCUIElementTypeOther",
];

fn simple_class(class_name: &str) -> &str {
    class_name.rsplit('.').next().unwrap_or(class_name)
}

fn is_meaningful_resource_id(resource_id: &Option<String>) -> bool {
    match resource_id {
        Some(id) => {
            let id = id.trim();
            !id.is_empty() && !id.starts_with("android/")
        }
        None => false,
    }
}

fn is_flattenable_wrapper(node: &RawUiNode) -> bool {
    WRAPPER_CLASSES.contains(&simple_class(&node.class_name))
        && !node.clickable
        && node
            .text
            .as_deref()
            .map_or(true, |text| text.trim().is_empty())
        && node
            .content_desc
            .as_deref()
            .map_or(true, |desc| desc.trim().is_empty())
        && !is_meaningful_resource_id(&node.resource_id)
}

/// Recursively unwrap structural containers, splicing their children into the
/// parent. Returns the flattened roots; a non-wrapper node yields exactly one
/// element with its children flattened.
fn stage3_flatten(node: RawUiNode) -> Vec<RawUiNode> {
    if is_flattenable_wrapper(&node) {
        let mut flattened = Vec::new();
        for child in node.children {
            flattened.extend(stage3_flatten(child));
        }
        flattened
    } else {
        let mut node = node;
        let mut children = Vec::with_capacity(node.children.len());
        for child in node.children.drain(..) {
            children.extend(stage3_flatten(child));
        }
        node.children = children;
        vec![node]
    }
}

fn stage2_hoist(node: RawUiNode) -> RawUiNode {
    let mut node = node;
    hoist_subtree(&mut node);
    node
}

fn assign_refs(root: &mut RawUiNode, next: &mut u32, out: &mut Vec<(u32, Rect)>) {
    if root.clickable {
        out.push((*next, root.bounds));
        *next += 1;
    }
    for child in &mut root.children {
        assign_refs(child, next, out);
    }
}

fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", ch as u32));
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn push_string_field(out: &mut String, name: &str, value: &Option<String>) {
    let Some(value) = value.as_deref() else {
        return;
    };
    if value.trim().is_empty() {
        return;
    }
    out.push(' ');
    out.push_str(name);
    out.push('=');
    out.push_str(&json_escape(value));
}

#[allow(clippy::too_many_arguments)]
fn serialize_node(
    node: &RawUiNode,
    depth: usize,
    refs: &[(u32, Rect)],
    ref_index: &mut usize,
    out: &mut String,
) {
    if depth > 0 {
        out.push_str(&" ".repeat(depth * 2));
    }
    out.push_str("- ");
    if node.clickable {
        let (id, rect) = refs
            .get(*ref_index)
            .expect("missing ref for clickable node");
        assert_eq!(rect, &node.bounds, "refs must be in DFS pre-order");
        *ref_index += 1;
        out.push_str(&format!("[{id}] "));
    }
    out.push_str(&node.class_name);
    push_string_field(out, "text", &node.text);
    push_string_field(out, "content-desc", &node.content_desc);
    push_string_field(out, "res", &node.resource_id);
    out.push_str(&format!(
        " bounds=\"{},{},{},{}\"",
        node.bounds.x1, node.bounds.y1, node.bounds.x2, node.bounds.y2
    ));
    if node.clickable {
        out.push_str(" clickable");
    }
    if node.enabled {
        out.push_str(" enabled");
    }
    if node.focused {
        out.push_str(" focused");
    }
    if let Some(checked) = node.checked {
        out.push_str(if checked {
            " checked=true"
        } else {
            " checked=false"
        });
    }
    out.push('\n');
    for child in &node.children {
        serialize_node(child, depth + 1, refs, ref_index, out);
    }
}

/// Compact Markdown: one line per node, indented two spaces per depth, with a
/// `[ref_id]` prefix on clickable nodes. Refs are consumed in DFS pre-order,
/// matching `assign_refs`.
fn serialize_markdown(root: &RawUiNode, refs: &[(u32, Rect)]) -> String {
    let mut out = String::new();
    let mut ref_index = 0;
    serialize_node(root, 0, refs, &mut ref_index, &mut out);
    while out.ends_with('\n') {
        out.pop();
    }
    out
}

/// Apply the four-stage pruning pipeline to a raw UI tree.
///
/// Stage 1 culls invisible/off-screen subtrees, Stage 2 hoists labels into
/// clickable nodes, Stage 3 flattens structural containers, and Stage 4
/// assigns contiguous DFS-pre-order refs to clickable nodes and serializes a
/// compact Markdown representation.
pub fn prune_tree(root: RawUiNode, screen_w: i32, screen_h: i32) -> PrunedTree {
    prune_tree_opts(root, screen_w, screen_h, false)
}

/// Like [`prune_tree`], but when `include_non_interactive` is true, stages 2
/// (label hoisting) and 3 (structural flattening) and synthetic-root wrapping
/// are skipped so wrappers and non-interactive labels are preserved. Stage 1
/// culling and Stage 4 ref assignment/serialization always run.
pub fn prune_tree_opts(
    root: RawUiNode,
    screen_w: i32,
    screen_h: i32,
    include_non_interactive: bool,
) -> PrunedTree {
    let Some(root) = stage1_cull(root, screen_w, screen_h) else {
        return PrunedTree {
            root: empty_root(),
            refs: Vec::new(),
            markdown: String::new(),
        };
    };
    let mut root = if include_non_interactive {
        root
    } else {
        let root = stage2_hoist(root);
        let roots = stage3_flatten(root);
        if roots.len() == 1 {
            roots.into_iter().next().expect("checked length")
        } else if roots.is_empty() {
            return PrunedTree {
                root: empty_root(),
                refs: Vec::new(),
                markdown: String::new(),
            };
        } else {
            let bounds = roots
                .first()
                .map(|node| node.bounds)
                .unwrap_or_else(|| Rect {
                    x1: 0,
                    y1: 0,
                    x2: 0,
                    y2: 0,
                });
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
                bounds,
                children: roots,
            }
        }
    };
    let mut refs = Vec::new();
    let mut next = 1;
    assign_refs(&mut root, &mut next, &mut refs);
    let markdown = serialize_markdown(&root, &refs);
    PrunedTree {
        root,
        refs,
        markdown,
    }
}

/// Convenience alias for [`prune_tree_opts`] with an explicit
/// `include_non_interactive` flag.
pub fn prune_tree_with(
    root: RawUiNode,
    screen_w: i32,
    screen_h: i32,
    include_non_interactive: bool,
) -> PrunedTree {
    prune_tree_opts(root, screen_w, screen_h, include_non_interactive)
}

/// Normalized identity/signature for one pruned node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeSignature {
    pub role: String,
    pub resource_id: Option<String>,
    pub text: Option<String>,
    pub content_desc: Option<String>,
}

impl NodeSignature {
    fn of(node: &RawUiNode) -> Self {
        Self {
            role: node.class_name.clone(),
            resource_id: node.resource_id.clone(),
            text: node.text.clone(),
            content_desc: node.content_desc.clone(),
        }
    }
}

#[derive(Debug, Clone)]
struct FlatNode {
    node: RawUiNode,
    ref_id: Option<u32>,
}

/// Flatten a pruned tree in DFS pre-order, assigning the same contiguous
/// pre-clickable refs used by [`assign_refs`].
fn flatten_with_refs(root: &RawUiNode) -> Vec<FlatNode> {
    fn walk(node: &RawUiNode, next: &mut u32, out: &mut Vec<FlatNode>) {
        let ref_id = if node.clickable {
            let id = *next;
            *next += 1;
            Some(id)
        } else {
            None
        };
        out.push(FlatNode {
            node: node.clone(),
            ref_id,
        });
        for child in &node.children {
            walk(child, next, out);
        }
    }

    let mut out = Vec::new();
    let mut next = 1u32;
    walk(root, &mut next, &mut out);
    out
}

/// Render a single node line using the same fields as the full markdown
/// serializer, optionally prefixed with a fresh `[ref_id]`.
fn format_node_line(node: &RawUiNode, ref_id: Option<u32>) -> String {
    let mut out = String::new();
    if let Some(id) = ref_id {
        out.push_str(&format!("[{id}] "));
    }
    out.push_str(&node.class_name);
    push_string_field(&mut out, "text", &node.text);
    push_string_field(&mut out, "content-desc", &node.content_desc);
    push_string_field(&mut out, "res", &node.resource_id);
    out.push_str(&format!(
        " bounds=\"{},{},{},{}\"",
        node.bounds.x1, node.bounds.y1, node.bounds.x2, node.bounds.y2
    ));
    if node.clickable {
        out.push_str(" clickable");
    }
    if node.enabled {
        out.push_str(" enabled");
    }
    if node.focused {
        out.push_str(" focused");
    }
    if let Some(checked) = node.checked {
        out.push_str(if checked {
            " checked=true"
        } else {
            " checked=false"
        });
    }
    out
}

fn full_tree_fallback(current: &PrunedTree, changed: usize, reason: String) -> DiffResult {
    let header = if reason.is_empty() {
        "[Diff: full tree (no prior snapshot)]".to_string()
    } else {
        format!("[Diff: full tree fallback ({reason}; {changed} changes)]")
    };
    DiffResult {
        header: header.clone(),
        markdown: format!("{header}\n{}", current.markdown.trim_end()),
        full_fallback: true,
        added: 0,
        modified: 0,
        removed: 0,
        unchanged: 0,
    }
}

/// Result of comparing the current pruned tree with the previous one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffResult {
    pub header: String,
    pub markdown: String,
    pub full_fallback: bool,
    pub added: usize,
    pub modified: usize,
    pub removed: usize,
    pub unchanged: usize,
}

/// Diff two pruned trees.
///
/// Matching is exact on the normalized `(role, resource_id, text,
/// content_desc)` signature first, then by `resource_id` so text/content edits
/// are reported as modified rather than remove/add. When more than 70% of the
/// current nodes changed (or there is no previous snapshot), the full current
/// markdown is returned with `full_fallback` set.
pub fn diff_trees(previous: Option<&PrunedTree>, current: &PrunedTree) -> DiffResult {
    let Some(previous) = previous else {
        return full_tree_fallback(current, 0, String::new());
    };

    let mut previous_nodes = flatten_with_refs(&previous.root);
    let mut current_nodes = flatten_with_refs(&current.root);
    // The root container is not actionable and its presence does not indicate
    // a user-facing change. Drop it from counts and ratios, but keep the ref
    // numbering from the pre-order walk so remaining IDs match the full tree.
    if !previous_nodes.is_empty() {
        previous_nodes.remove(0);
    }
    if !current_nodes.is_empty() {
        current_nodes.remove(0);
    }
    if current_nodes.is_empty() {
        return full_tree_fallback(current, 0, "empty current tree".to_string());
    }

    let mut matched: Vec<Option<usize>> = vec![None; current_nodes.len()];
    let mut exact = vec![false; current_nodes.len()];
    let mut used_previous = vec![false; previous_nodes.len()];
    let mut used_current = vec![false; current_nodes.len()];

    for i in 0..current_nodes.len() {
        let signature = NodeSignature::of(&current_nodes[i].node);
        if let Some(j) = previous_nodes.iter().enumerate().position(|(j, previous)| {
            !used_previous[j] && !used_current[i] && NodeSignature::of(&previous.node) == signature
        }) {
            used_previous[j] = true;
            used_current[i] = true;
            matched[i] = Some(j);
            exact[i] = true;
        }
    }

    for i in 0..current_nodes.len() {
        if used_current[i] {
            continue;
        }
        let Some(resource_id) = current_nodes[i].node.resource_id.as_deref() else {
            continue;
        };
        if let Some(j) = previous_nodes.iter().enumerate().position(|(j, previous)| {
            !used_previous[j] && previous.node.resource_id.as_deref() == Some(resource_id)
        }) {
            used_previous[j] = true;
            used_current[i] = true;
            matched[i] = Some(j);
        }
    }

    let mut added = 0;
    let mut modified = 0;
    let mut removed = 0;
    let mut unchanged = 0;
    let mut body = String::new();

    for i in 0..current_nodes.len() {
        match matched[i] {
            Some(_) if exact[i] => {
                unchanged += 1;
            }
            Some(_) => {
                modified += 1;
                body.push_str(&format!(
                    "~ {}\n",
                    format_node_line(&current_nodes[i].node, current_nodes[i].ref_id)
                ));
            }
            None => {
                added += 1;
                body.push_str(&format!(
                    "+ {}\n",
                    format_node_line(&current_nodes[i].node, current_nodes[i].ref_id)
                ));
            }
        }
    }

    for j in 0..previous_nodes.len() {
        if !used_previous[j] {
            removed += 1;
            body.push_str(&format!(
                "- {}\n",
                format_node_line(&previous_nodes[j].node, None)
            ));
        }
    }

    let changed = added + modified + removed;
    let ratio = changed as f64 / current_nodes.len().max(1) as f64;
    if ratio > 0.70 {
        return full_tree_fallback(
            current,
            changed,
            format!("{:.0}% of nodes changed", ratio * 100.0),
        );
    }

    let header = format!(
        "[Diff: +{added} added, ~{modified} changed, -{removed} removed; {unchanged} unchanged omitted]"
    );
    DiffResult {
        header: header.clone(),
        markdown: format!("{header}\n{body}"),
        full_fallback: false,
        added,
        modified,
        removed,
        unchanged,
    }
}

#[cfg(test)]
mod tests {
    use crate::driver::{RawUiNode, Rect};

    fn node(class: &str, visible: bool, bounds: Rect) -> RawUiNode {
        RawUiNode {
            class_name: class.to_string(),
            resource_id: None,
            text: None,
            content_desc: None,
            clickable: false,
            enabled: true,
            focused: false,
            checked: None,
            password: false,
            visible,
            bounds,
            children: Vec::new(),
        }
    }

    #[test]
    fn stage1_drops_invisible_subtree_but_keeps_valid_siblings() {
        let child = node(
            "android.widget.TextView",
            true,
            Rect {
                x1: 0,
                y1: 0,
                x2: 100,
                y2: 40,
            },
        );
        let hidden = node(
            "android.widget.LinearLayout",
            false,
            Rect {
                x1: 0,
                y1: 100,
                x2: 300,
                y2: 200,
            },
        );
        let root = RawUiNode {
            children: vec![child, hidden],
            ..node(
                "android.widget.ConstraintLayout",
                true,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 1080,
                    y2: 1920,
                },
            )
        };
        let pruned = super::prune_tree(root, 1080, 1920);
        assert_eq!(pruned.root.children.len(), 1);
        assert_eq!(
            pruned.root.children[0].class_name,
            "android.widget.TextView"
        );
    }

    #[test]
    fn stage1_drops_nodes_with_invalid_bounds() {
        let zero_size = node(
            "android.widget.Button",
            true,
            Rect {
                x1: 5,
                y1: 5,
                x2: 5,
                y2: 40,
            },
        );
        let off_screen = node(
            "android.widget.Button",
            true,
            Rect {
                x1: 2000,
                y1: 0,
                x2: 2100,
                y2: 100,
            },
        );
        let valid = node(
            "android.widget.Button",
            true,
            Rect {
                x1: 100,
                y1: 100,
                x2: 200,
                y2: 200,
            },
        );
        let root = RawUiNode {
            children: vec![zero_size, off_screen, valid],
            ..node(
                "android.widget.ConstraintLayout",
                true,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 1080,
                    y2: 1920,
                },
            )
        };
        let pruned = super::prune_tree(root, 1080, 1920);
        assert_eq!(pruned.root.children.len(), 1);
        assert_eq!(
            pruned.root.children[0].bounds,
            Rect {
                x1: 100,
                y1: 100,
                x2: 200,
                y2: 200,
            }
        );
    }

    #[test]
    fn stage1_drops_entire_subtree_when_invisible_ancestor_is_invalid() {
        let grandchild = node(
            "android.widget.Button",
            true,
            Rect {
                x1: 1,
                y1: 1,
                x2: 50,
                y2: 50,
            },
        );
        let hidden_parent = node(
            "android.view.ViewGroup",
            false,
            Rect {
                x1: 0,
                y1: 0,
                x2: 100,
                y2: 100,
            },
        );
        let root = RawUiNode {
            children: vec![RawUiNode {
                children: vec![grandchild],
                ..hidden_parent
            }],
            ..node(
                "android.widget.FrameLayout",
                true,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 1080,
                    y2: 1920,
                },
            )
        };
        let pruned = super::prune_tree(root, 1080, 1920);
        assert!(pruned.root.children.is_empty());
        assert!(pruned.markdown.is_empty());
    }

    fn labeled(
        class: &str,
        clickable: bool,
        bounds: Rect,
        text: Option<&str>,
        content_desc: Option<&str>,
    ) -> RawUiNode {
        RawUiNode {
            class_name: class.to_string(),
            resource_id: None,
            text: text.map(str::to_string),
            content_desc: content_desc.map(str::to_string),
            clickable,
            enabled: true,
            focused: false,
            checked: None,
            password: false,
            visible: true,
            bounds,
            children: Vec::new(),
        }
    }

    fn with_children(mut node: RawUiNode, children: Vec<RawUiNode>) -> RawUiNode {
        node.children = children;
        node
    }

    #[test]
    fn stage2_hoists_label_from_non_clickable_child_and_removes_duplicate() {
        let label = labeled(
            "android.widget.TextView",
            false,
            Rect {
                x1: 0,
                y1: 0,
                x2: 100,
                y2: 40,
            },
            Some("Save"),
            None,
        );
        let button = labeled(
            "android.widget.Button",
            true,
            Rect {
                x1: 0,
                y1: 50,
                x2: 100,
                y2: 100,
            },
            None,
            None,
        );
        let root = RawUiNode {
            children: vec![label, button],
            ..labeled(
                "android.widget.LinearLayout",
                true,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 100,
                    y2: 120,
                },
                None,
                None,
            )
        };
        let pruned = super::prune_tree(root, 1080, 1920);
        assert_eq!(pruned.root.children.len(), 1);
        assert_eq!(pruned.root.children[0].class_name, "android.widget.Button");
        assert_eq!(pruned.root.text.as_deref(), Some("Save"));
    }

    #[test]
    fn stage2_joins_multiple_labels_with_pipe_in_document_order() {
        let first = labeled(
            "android.widget.TextView",
            false,
            Rect {
                x1: 0,
                y1: 0,
                x2: 100,
                y2: 20,
            },
            Some("First"),
            None,
        );
        let second = labeled(
            "android.widget.TextView",
            false,
            Rect {
                x1: 0,
                y1: 20,
                x2: 100,
                y2: 40,
            },
            Some("Second"),
            None,
        );
        let root = RawUiNode {
            children: vec![first, second],
            ..labeled(
                "android.widget.LinearLayout",
                true,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 100,
                    y2: 40,
                },
                None,
                None,
            )
        };
        let pruned = super::prune_tree(root, 1080, 1920);
        assert_eq!(pruned.root.text.as_deref(), Some("First | Second"));
        assert!(pruned.root.children.is_empty());
    }

    #[test]
    fn stage2_does_not_hoist_when_parent_has_direct_text_or_desc() {
        let hidden_a = labeled(
            "android.widget.TextView",
            false,
            Rect {
                x1: 10,
                y1: 110,
                x2: 200,
                y2: 150,
            },
            Some("Hidden"),
            None,
        );
        let button_a = with_children(
            labeled(
                "android.widget.Button",
                true,
                Rect {
                    x1: 10,
                    y1: 10,
                    x2: 200,
                    y2: 100,
                },
                Some("Direct"),
                None,
            ),
            vec![hidden_a],
        );
        let hidden_b = labeled(
            "android.widget.TextView",
            false,
            Rect {
                x1: 10,
                y1: 310,
                x2: 200,
                y2: 350,
            },
            Some("Hidden2"),
            None,
        );
        let button_b = with_children(
            labeled(
                "android.widget.Button",
                true,
                Rect {
                    x1: 10,
                    y1: 200,
                    x2: 200,
                    y2: 300,
                },
                None,
                Some("Desc"),
            ),
            vec![hidden_b],
        );
        let root = with_children(
            labeled(
                "android.widget.FrameLayout",
                false,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 1080,
                    y2: 1920,
                },
                None,
                None,
            ),
            vec![button_a, button_b],
        );
        let pruned = super::prune_tree(root, 1080, 1920);
        assert_eq!(pruned.root.children.len(), 2);
        let button_a = &pruned.root.children[0];
        assert_eq!(button_a.text.as_deref(), Some("Direct"));
        assert_eq!(button_a.children.len(), 1);
        assert_eq!(button_a.children[0].text.as_deref(), Some("Hidden"));
        let button_b = &pruned.root.children[1];
        assert_eq!(button_b.content_desc.as_deref(), Some("Desc"));
        assert_eq!(button_b.children.len(), 1);
        assert_eq!(button_b.children[0].text.as_deref(), Some("Hidden2"));
    }

    #[test]
    fn stage2_preserves_clickable_descendants_inside_labeled_container() {
        let button = labeled(
            "android.widget.Button",
            true,
            Rect {
                x1: 0,
                y1: 20,
                x2: 100,
                y2: 60,
            },
            Some("OK"),
            None,
        );
        let container = with_children(
            labeled(
                "android.widget.LinearLayout",
                false,
                Rect {
                    x1: 0,
                    y1: 10,
                    x2: 200,
                    y2: 100,
                },
                Some("Group"),
                None,
            ),
            vec![button],
        );
        let root = with_children(
            labeled(
                "android.widget.LinearLayout",
                true,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 200,
                    y2: 200,
                },
                None,
                None,
            ),
            vec![container],
        );
        let pruned = super::prune_tree(root, 1080, 1920);
        assert_eq!(pruned.root.text.as_deref(), Some("Group"));
        assert_eq!(pruned.root.children.len(), 1);
        // Stage 3 flattens the now label-free container, splicing the
        // clickable descendant into the root; it must not be dropped.
        let button = &pruned.root.children[0];
        assert_eq!(button.class_name, "android.widget.Button");
        assert_eq!(button.text.as_deref(), Some("OK"));
    }

    #[test]
    fn stage3_unwraps_plain_wrappers_and_preserves_order() {
        let text_view = labeled(
            "android.widget.TextView",
            false,
            Rect {
                x1: 0,
                y1: 0,
                x2: 100,
                y2: 40,
            },
            Some("Label"),
            None,
        );
        let button = labeled(
            "android.widget.Button",
            true,
            Rect {
                x1: 0,
                y1: 50,
                x2: 100,
                y2: 100,
            },
            None,
            None,
        );
        let linear = with_children(
            labeled(
                "android.widget.LinearLayout",
                false,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 100,
                    y2: 120,
                },
                None,
                None,
            ),
            vec![text_view, button],
        );
        let frame = with_children(
            labeled(
                "android.widget.FrameLayout",
                false,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 100,
                    y2: 200,
                },
                None,
                None,
            ),
            vec![linear],
        );
        let root = with_children(
            labeled(
                "android.widget.ConstraintLayout",
                false,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 100,
                    y2: 200,
                },
                None,
                None,
            ),
            vec![frame],
        );
        let pruned = super::prune_tree(root, 1080, 1920);
        assert_eq!(pruned.root.class_name, "android.widget.ConstraintLayout");
        assert_eq!(pruned.root.children.len(), 2);
        assert_eq!(
            pruned.root.children[0].class_name,
            "android.widget.TextView"
        );
        assert_eq!(pruned.root.children[1].class_name, "android.widget.Button");
    }

    #[test]
    fn stage3_stops_at_wrapper_with_text_or_desc_or_resource_id() {
        let make_button = |y: i32| {
            labeled(
                "android.widget.Button",
                true,
                Rect {
                    x1: 0,
                    y1: y,
                    x2: 100,
                    y2: y + 40,
                },
                Some("Tap"),
                None,
            )
        };
        let mut text_wrapper = labeled(
            "android.widget.LinearLayout",
            false,
            Rect {
                x1: 0,
                y1: 0,
                x2: 100,
                y2: 80,
            },
            Some("Header"),
            None,
        );
        text_wrapper = with_children(text_wrapper, vec![make_button(0)]);
        let mut desc_wrapper = labeled(
            "android.widget.FrameLayout",
            false,
            Rect {
                x1: 0,
                y1: 80,
                x2: 100,
                y2: 160,
            },
            None,
            Some("Desc"),
        );
        desc_wrapper = with_children(desc_wrapper, vec![make_button(80)]);
        let mut res_wrapper = labeled(
            "android.widget.RelativeLayout",
            false,
            Rect {
                x1: 0,
                y1: 160,
                x2: 100,
                y2: 240,
            },
            None,
            None,
        );
        res_wrapper.resource_id = Some("com.example:id/header".to_string());
        let res_wrapper = with_children(res_wrapper, vec![make_button(160)]);
        let root = with_children(
            labeled(
                "android.widget.ConstraintLayout",
                false,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 100,
                    y2: 240,
                },
                None,
                None,
            ),
            vec![text_wrapper, desc_wrapper, res_wrapper],
        );
        let pruned = super::prune_tree(root, 1080, 1920);
        assert_eq!(pruned.root.children.len(), 3);
        assert_eq!(
            pruned.root.children[0].class_name,
            "android.widget.LinearLayout"
        );
        assert_eq!(pruned.root.children[0].text.as_deref(), Some("Header"));
        assert_eq!(
            pruned.root.children[1].class_name,
            "android.widget.FrameLayout"
        );
        assert_eq!(
            pruned.root.children[1].content_desc.as_deref(),
            Some("Desc")
        );
        assert_eq!(
            pruned.root.children[2].class_name,
            "android.widget.RelativeLayout"
        );
        assert_eq!(
            pruned.root.children[2].resource_id.as_deref(),
            Some("com.example:id/header")
        );
        for wrapper in &pruned.root.children {
            assert_eq!(wrapper.children.len(), 1);
            assert_eq!(wrapper.children[0].class_name, "android.widget.Button");
        }
    }

    #[test]
    fn stage3_does_not_unwrap_clickable_wrapper() {
        let inner = labeled(
            "android.widget.TextView",
            false,
            Rect {
                x1: 0,
                y1: 0,
                x2: 100,
                y2: 40,
            },
            Some("Inside"),
            None,
        );
        let card = with_children(
            labeled(
                "android.widget.FrameLayout",
                true,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 100,
                    y2: 100,
                },
                Some("Card"),
                None,
            ),
            vec![inner],
        );
        let root = with_children(
            labeled(
                "android.widget.ConstraintLayout",
                false,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 100,
                    y2: 200,
                },
                None,
                None,
            ),
            vec![card],
        );
        let pruned = super::prune_tree(root, 1080, 1920);
        assert_eq!(pruned.root.children.len(), 1);
        assert_eq!(
            pruned.root.children[0].class_name,
            "android.widget.FrameLayout"
        );
        assert!(pruned.root.children[0].clickable);
        assert_eq!(pruned.root.children[0].text.as_deref(), Some("Card"));
        assert_eq!(pruned.root.children[0].children.len(), 1);
    }

    #[test]
    fn stage3_flattens_nested_wrappers_recursively() {
        let button = labeled(
            "android.widget.Button",
            true,
            Rect {
                x1: 0,
                y1: 0,
                x2: 100,
                y2: 100,
            },
            None,
            None,
        );
        let relative = with_children(
            labeled(
                "android.widget.RelativeLayout",
                false,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 100,
                    y2: 100,
                },
                None,
                None,
            ),
            vec![button],
        );
        let linear = with_children(
            labeled(
                "android.widget.LinearLayout",
                false,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 100,
                    y2: 100,
                },
                None,
                None,
            ),
            vec![relative],
        );
        let frame = with_children(
            labeled(
                "android.widget.FrameLayout",
                false,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 100,
                    y2: 100,
                },
                None,
                None,
            ),
            vec![linear],
        );
        let root = with_children(
            labeled(
                "android.widget.ConstraintLayout",
                false,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 100,
                    y2: 200,
                },
                None,
                None,
            ),
            vec![frame],
        );
        let pruned = super::prune_tree(root, 1080, 1920);
        assert_eq!(pruned.root.children.len(), 1);
        assert_eq!(pruned.root.children[0].class_name, "android.widget.Button");
        assert!(pruned.root.children[0].clickable);
    }

    #[test]
    fn stage3_wraps_multiple_root_flattened_children_in_synthetic_viewgroup() {
        let first = labeled(
            "android.widget.Button",
            true,
            Rect {
                x1: 0,
                y1: 0,
                x2: 100,
                y2: 100,
            },
            None,
            None,
        );
        let second = labeled(
            "android.widget.Button",
            true,
            Rect {
                x1: 0,
                y1: 100,
                x2: 100,
                y2: 200,
            },
            None,
            None,
        );
        let frame = with_children(
            labeled(
                "android.widget.FrameLayout",
                false,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 200,
                    y2: 200,
                },
                None,
                None,
            ),
            vec![first, second],
        );
        let pruned = super::prune_tree(frame, 1080, 1920);
        assert_eq!(pruned.root.class_name, "ViewGroup");
        assert!(!pruned.root.clickable);
        assert_eq!(pruned.root.children.len(), 2);
        assert_eq!(pruned.root.children[0].class_name, "android.widget.Button");
        assert_eq!(pruned.root.children[1].class_name, "android.widget.Button");
    }

    #[test]
    fn stage4_returns_empty_tree_when_root_is_culled() {
        let mut root = labeled(
            "android.widget.FrameLayout",
            false,
            Rect {
                x1: 0,
                y1: 0,
                x2: 100,
                y2: 100,
            },
            None,
            None,
        );
        root.visible = false;
        let pruned = super::prune_tree(root, 1080, 1920);
        assert!(pruned.refs.is_empty());
        assert!(pruned.markdown.is_empty());
        assert_eq!(
            pruned.root.bounds,
            Rect {
                x1: 0,
                y1: 0,
                x2: 0,
                y2: 0,
            }
        );
    }

    #[test]
    fn prune_tree_opts_keep_non_interactive_preserves_wrappers_and_labels() {
        let label = labeled(
            "android.widget.TextView",
            false,
            Rect {
                x1: 0,
                y1: 0,
                x2: 100,
                y2: 40,
            },
            Some("Save"),
            None,
        );
        let button = labeled(
            "android.widget.Button",
            true,
            Rect {
                x1: 0,
                y1: 50,
                x2: 100,
                y2: 100,
            },
            None,
            None,
        );
        let mut hidden = labeled(
            "android.widget.TextView",
            false,
            Rect {
                x1: 0,
                y1: 90,
                x2: 100,
                y2: 120,
            },
            Some("Hidden"),
            None,
        );
        hidden.visible = false;
        let wrapper = with_children(
            labeled(
                "android.widget.LinearLayout",
                false,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 100,
                    y2: 120,
                },
                None,
                None,
            ),
            vec![label, button, hidden],
        );
        let root = with_children(
            labeled(
                "android.widget.FrameLayout",
                false,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 1080,
                    y2: 1920,
                },
                None,
                None,
            ),
            vec![wrapper],
        );
        let pruned = super::prune_tree_opts(root, 1080, 1920, true);
        assert!(pruned.markdown.contains("FrameLayout"));
        assert!(pruned.markdown.contains("LinearLayout"));
        assert!(pruned.markdown.contains("TextView text=\"Save\""));
        assert!(pruned.markdown.contains("[1] android.widget.Button"));
        assert_eq!(pruned.refs.len(), 1);
        assert!(
            !pruned.markdown.contains("Hidden"),
            "invisible node dropped"
        );
    }

    #[test]
    fn prune_tree_opts_default_matches_prune_tree() {
        let make = || {
            let button = labeled(
                "android.widget.Button",
                true,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 100,
                    y2: 100,
                },
                Some("Go"),
                None,
            );
            with_children(
                labeled(
                    "android.widget.FrameLayout",
                    false,
                    Rect {
                        x1: 0,
                        y1: 0,
                        x2: 100,
                        y2: 200,
                    },
                    None,
                    None,
                ),
                vec![button],
            )
        };
        let a = super::prune_tree(make(), 1080, 1920);
        let b = super::prune_tree_opts(make(), 1080, 1920, false);
        assert_eq!(a.markdown, b.markdown);
        assert_eq!(a.refs, b.refs);
    }

    #[test]
    fn normalize_resource_id_strips_matching_package_prefix() {
        assert_eq!(
            super::normalize_resource_id(Some("com.example:id/foo".into()), Some("com.example")),
            Some("foo".into())
        );
        assert_eq!(
            super::normalize_resource_id(
                Some("com.example:id/email_input".into()),
                Some("com.example")
            ),
            Some("email_input".into())
        );
        assert_eq!(
            super::normalize_resource_id(None, Some("com.example")),
            None
        );
    }

    #[test]
    fn normalize_resource_id_leaves_non_matching_ids_unchanged() {
        assert_eq!(
            super::normalize_resource_id(Some("com.other:id/foo".into()), Some("com.example")),
            Some("com.other:id/foo".into())
        );
        assert_eq!(
            super::normalize_resource_id(Some("com.example:id/foo".into()), Some("com.other")),
            Some("com.example:id/foo".into())
        );
        assert_eq!(
            super::normalize_resource_id(Some("save".into()), None),
            Some("save".into())
        );
    }

    #[test]
    fn normalize_resource_id_returns_none_for_empty_remainder() {
        assert_eq!(
            super::normalize_resource_id(Some("com.example:id/".into()), Some("com.example")),
            None
        );
        assert_eq!(
            super::normalize_resource_id(Some("com.example:id/".into()), None),
            None
        );
    }

    #[test]
    fn normalize_resource_id_ios_heuristic_only_strips_dotted_prefix_without_package() {
        assert_eq!(
            super::normalize_resource_id(Some("com.example.app:id/foo".into()), None),
            Some("foo".into())
        );
        assert_eq!(
            super::normalize_resource_id(Some("android:id/icon".into()), None),
            Some("android:id/icon".into())
        );
        assert_eq!(
            super::normalize_resource_id(Some("android:id/icon".into()), Some("com.example")),
            Some("android:id/icon".into())
        );
        assert_eq!(
            super::normalize_resource_id(
                Some("com.example:id/foo".into()),
                Some("com.example.app")
            ),
            Some("com.example:id/foo".into())
        );
    }
}
