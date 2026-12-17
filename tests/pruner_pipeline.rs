use phonecut::driver::{RawUiNode, Rect};
use phonecut::pruner::android_xml::parse_android_xml;
use phonecut::pruner::ios_json::parse_idb_json;
use phonecut::pruner::prune_tree;

fn node(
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

fn expected_refs(node: &RawUiNode, out: &mut Vec<(u32, Rect)>) {
    if node.clickable {
        out.push((out.len() as u32 + 1, node.bounds));
    }
    for child in &node.children {
        expected_refs(child, out);
    }
}

fn count_text(node: &RawUiNode, text: &str) -> usize {
    let mut count = usize::from(node.text.as_deref() == Some(text));
    for child in &node.children {
        count += count_text(child, text);
    }
    count
}

fn contains_text(node: &RawUiNode, text: &str) -> bool {
    node.text.as_deref() == Some(text)
        || node.children.iter().any(|child| contains_text(child, text))
}

fn contains_class(node: &RawUiNode, class: &str) -> bool {
    node.class_name == class
        || node
            .children
            .iter()
            .any(|child| contains_class(child, class))
}

fn count_nodes(node: &RawUiNode) -> usize {
    1 + node.children.iter().map(count_nodes).sum::<usize>()
}

fn find_node(node: &RawUiNode, predicate: &mut dyn Fn(&RawUiNode) -> bool) -> Option<RawUiNode> {
    if predicate(node) {
        return Some(node.clone());
    }
    node.children
        .iter()
        .find_map(|child| find_node(child, &mut *predicate))
}

#[test]
fn assigns_refs_in_dfs_preorder_starting_at_one_for_clickable_nodes_only() {
    let ok = node(
        "android.widget.Button",
        true,
        Rect {
            x1: 10,
            y1: 60,
            x2: 200,
            y2: 120,
        },
        Some("OK"),
        None,
    );
    let nested_text = node(
        "android.widget.TextView",
        false,
        Rect {
            x1: 10,
            y1: 130,
            x2: 200,
            y2: 180,
        },
        Some("Nested"),
        None,
    );
    let linear = with_children(
        node(
            "android.widget.LinearLayout",
            true,
            Rect {
                x1: 0,
                y1: 50,
                x2: 400,
                y2: 200,
            },
            None,
            None,
        ),
        vec![ok, nested_text],
    );
    let done = node(
        "android.widget.Button",
        true,
        Rect {
            x1: 400,
            y1: 50,
            x2: 600,
            y2: 150,
        },
        Some("Done"),
        None,
    );
    let label = node(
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
    let root = with_children(
        node(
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
        vec![label, linear, done],
    );

    let tree = prune_tree(root, 1080, 1920);

    assert_eq!(
        tree.refs,
        vec![
            (
                1,
                Rect {
                    x1: 0,
                    y1: 50,
                    x2: 400,
                    y2: 200,
                }
            ),
            (
                2,
                Rect {
                    x1: 10,
                    y1: 60,
                    x2: 200,
                    y2: 120,
                }
            ),
            (
                3,
                Rect {
                    x1: 400,
                    y1: 50,
                    x2: 600,
                    y2: 150,
                }
            ),
        ]
    );

    let mut expected = Vec::new();
    expected_refs(&tree.root, &mut expected);
    assert_eq!(tree.refs, expected);

    for id in 1..=3 {
        assert!(tree.markdown.contains(&format!("[{id}]")));
    }
    assert_eq!(
        count_text(&tree.root, "Nested"),
        1,
        "hoisted label must not leave a duplicate TextView"
    );
}

#[test]
fn serializes_compact_markdown_with_bounds_flags_and_escaped_text() {
    let button = node(
        "android.widget.Button",
        true,
        Rect {
            x1: 10,
            y1: 20,
            x2: 100,
            y2: 60,
        },
        Some(r#"Say "hi""#),
        Some("Desc"),
    );

    let tree = prune_tree(button, 1080, 1920);

    let expected = r#"- [1] android.widget.Button text="Say \"hi\"" content-desc="Desc" bounds="10,20,100,60" clickable enabled"#;
    assert_eq!(tree.markdown, expected);
    assert_eq!(
        tree.refs,
        vec![(
            1,
            Rect {
                x1: 10,
                y1: 20,
                x2: 100,
                y2: 60,
            }
        )]
    );
}

#[test]
fn serializes_focus_and_checked_flags() {
    let mut button = node(
        "android.widget.CheckBox",
        true,
        Rect {
            x1: 0,
            y1: 0,
            x2: 100,
            y2: 50,
        },
        Some("Check"),
        None,
    );
    button.focused = true;
    button.checked = Some(true);

    let tree = prune_tree(button, 1080, 1920);

    let expected = r#"- [1] android.widget.CheckBox text="Check" bounds="0,0,100,50" clickable enabled focused checked=true"#;
    assert_eq!(tree.markdown, expected);
}

#[test]
fn full_pipeline_culls_hoists_flattens_then_assigns_refs() {
    let title = node(
        "android.widget.TextView",
        false,
        Rect {
            x1: 10,
            y1: 10,
            x2: 400,
            y2: 80,
        },
        Some("Title"),
        None,
    );
    let save = node(
        "android.widget.Button",
        true,
        Rect {
            x1: 10,
            y1: 100,
            x2: 300,
            y2: 200,
        },
        Some("Save"),
        None,
    );
    let cancel = node(
        "android.widget.Button",
        true,
        Rect {
            x1: 400,
            y1: 100,
            x2: 600,
            y2: 200,
        },
        Some("Cancel"),
        None,
    );
    let card = with_children(
        node(
            "android.widget.LinearLayout",
            true,
            Rect {
                x1: 0,
                y1: 0,
                x2: 1080,
                y2: 300,
            },
            None,
            None,
        ),
        vec![title, save, cancel],
    );
    let wrapper = with_children(
        node(
            "android.widget.FrameLayout",
            false,
            Rect {
                x1: 0,
                y1: 0,
                x2: 1080,
                y2: 400,
            },
            None,
            None,
        ),
        vec![card],
    );

    let hidden_button = node(
        "android.widget.Button",
        true,
        Rect {
            x1: 10,
            y1: 410,
            x2: 300,
            y2: 500,
        },
        Some("Hidden"),
        None,
    );
    let mut hidden_container = with_children(
        node(
            "android.widget.FrameLayout",
            false,
            Rect {
                x1: 0,
                y1: 400,
                x2: 1080,
                y2: 800,
            },
            None,
            None,
        ),
        vec![hidden_button],
    );
    hidden_container.visible = false;

    let done = node(
        "android.widget.Button",
        true,
        Rect {
            x1: 10,
            y1: 900,
            x2: 300,
            y2: 1000,
        },
        Some("Done"),
        None,
    );
    let root = with_children(
        node(
            "android.widget.ConstraintLayout",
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
        vec![wrapper, hidden_container, done],
    );

    let tree = prune_tree(root, 1080, 1920);

    assert_eq!(
        tree.refs,
        vec![
            (
                1,
                Rect {
                    x1: 0,
                    y1: 0,
                    x2: 1080,
                    y2: 300,
                }
            ),
            (
                2,
                Rect {
                    x1: 10,
                    y1: 100,
                    x2: 300,
                    y2: 200,
                }
            ),
            (
                3,
                Rect {
                    x1: 400,
                    y1: 100,
                    x2: 600,
                    y2: 200,
                }
            ),
            (
                4,
                Rect {
                    x1: 10,
                    y1: 900,
                    x2: 300,
                    y2: 1000,
                }
            ),
        ]
    );

    let mut expected = Vec::new();
    expected_refs(&tree.root, &mut expected);
    assert_eq!(tree.refs, expected);

    assert_eq!(count_text(&tree.root, "Title"), 1);
    assert!(!contains_text(&tree.root, "Hidden"));
    assert!(!contains_class(&tree.root, "android.widget.FrameLayout"));
    assert_eq!(tree.markdown.lines().count(), count_nodes(&tree.root));
    for (id, _) in &tree.refs {
        assert_eq!(tree.markdown.matches(&format!("[{id}]")).count(), 1);
    }
}

#[test]
fn android_login_fixture_preserves_password_field_after_pruning() {
    let xml = std::fs::read_to_string("tests/fixtures/android_login_noisy.xml").unwrap();
    let root = parse_android_xml(&xml).expect("parse android login fixture");
    let tree = prune_tree(root, 1080, 1920);

    let password = find_node(&tree.root, &mut |node| node.password)
        .expect("password field should survive the pruning pipeline");
    assert!(password.class_name.contains("EditText"));
    assert_eq!(password.text, None);

    let sign_in = tree
        .refs
        .iter()
        .find(|(_, rect)| {
            *rect
                == Rect {
                    x1: 24,
                    y1: 780,
                    x2: 1056,
                    y2: 900,
                }
        })
        .expect("Sign in button should keep its ref");
    assert_eq!(sign_in.0, 1);
}

#[test]
fn ios_login_fixture_preserves_secure_text_field() {
    let json = std::fs::read_to_string("tests/fixtures/ios_login_noisy.json").unwrap();
    let root = parse_idb_json(&json).expect("parse ios login fixture");
    let tree = prune_tree(root, 390, 844);

    let secure = find_node(&tree.root, &mut |node| node.password)
        .expect("secure text field should survive the pruning pipeline");
    assert!(secure.class_name.contains("SecureTextField"));
    assert_eq!(secure.text.as_deref(), Some("password_input"));

    assert!(tree.refs.iter().any(|(_, rect)| *rect
        == Rect {
            x1: 20,
            y1: 780,
            x2: 370,
            y2: 900,
        }));
}
