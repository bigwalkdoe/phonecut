use crate::driver::{RawUiNode, Rect};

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

/// Apply the four-stage pruning pipeline to a raw UI tree.
///
/// Stages 1 (viewport/visibility culling) through 3 (structural flattening)
/// run here; Stage 4 (refs + compact Markdown) is completed in Task 5. The
/// returned `refs` and `markdown` are empty until then.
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

fn push_own_label(
    node: &mut RawUiNode,
    texts: &mut Vec<String>,
    descs: &mut Vec<String>,
) {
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

fn collect_all_labels(
    node: &mut RawUiNode,
    texts: &mut Vec<String>,
    descs: &mut Vec<String>,
) {
    push_own_label(node, texts, descs);
    for child in &mut node.children {
        collect_all_labels(child, texts, descs);
    }
}

/// Remove pure label subtrees and clear labels on labeled containers that
/// still contain clickable descendants, collecting everything into `texts`
/// and `descs`. Clickable subtrees are left untouched (they hoist their own
/// labels).
fn collect_into(
    children: &mut Vec<RawUiNode>,
    texts: &mut Vec<String>,
    descs: &mut Vec<String>,
) {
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

fn stage2_hoist(node: RawUiNode) -> RawUiNode {
    let mut node = node;
    hoist_subtree(&mut node);
    node
}

pub fn prune_tree(root: RawUiNode, screen_w: i32, screen_h: i32) -> PrunedTree {
    match stage1_cull(root, screen_w, screen_h) {
        Some(root) => {
            let root = stage2_hoist(root);
            PrunedTree {
                root,
                refs: Vec::new(),
                markdown: String::new(),
            }
        }
        None => PrunedTree {
            root: empty_root(),
            refs: Vec::new(),
            markdown: String::new(),
        },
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
        assert_eq!(pruned.root.children.len(), 1);
        assert_eq!(pruned.root.children[0].class_name, "android.widget.TextView");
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
        let container = &pruned.root.children[0];
        assert_eq!(container.class_name, "android.widget.LinearLayout");
        assert_eq!(container.text, None, "hoisted label must not be duplicated");
        assert_eq!(container.children.len(), 1);
        assert_eq!(container.children[0].text.as_deref(), Some("OK"));
    }
}
