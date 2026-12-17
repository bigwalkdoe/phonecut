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
pub fn prune_tree(root: RawUiNode, screen_w: i32, screen_h: i32) -> PrunedTree {
    match stage1_cull(root, screen_w, screen_h) {
        Some(root) => PrunedTree {
            root,
            refs: Vec::new(),
            markdown: String::new(),
        },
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
}
