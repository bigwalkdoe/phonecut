use phonecut::driver::{RawUiNode, Rect};
use phonecut::pruner::prune_tree;

#[test]
fn parses_hierarchy_and_prunes_end_to_end() {
    let xml = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<hierarchy rotation="0">
  <node index="0" text="" resource-id="" class="android.widget.FrameLayout" package="com.example" content-desc="" clickable="false" enabled="true" focused="false" checked="false" bounds="[0,0][1080,1920]">
    <node index="1" text="Save" resource-id="com.example:id/save" class="android.widget.Button" package="com.example" content-desc="" clickable="true" enabled="true" focused="false" checked="false" bounds="[100,100][400,200]" />
    <node index="2" text="" resource-id="" class="android.widget.FrameLayout" package="com.example" content-desc="" clickable="false" enabled="true" focused="false" checked="false" bounds="[0,200][1080,400]" visible="false">
      <node index="3" text="Hidden" resource-id="" class="android.widget.TextView" package="com.example" content-desc="" clickable="false" enabled="true" focused="false" checked="false" bounds="[10,210][200,300]" />
    </node>
  </node>
</hierarchy>"#;

    let root = phonecut::pruner::android_xml::parse_android_xml(xml).unwrap();
    let tree = prune_tree(root, 1080, 1920);

    assert_eq!(tree.root.class_name, "android.widget.Button");
    assert_eq!(tree.root.text.as_deref(), Some("Save"));
    assert_eq!(
        tree.refs,
        vec![(
            1,
            Rect {
                x1: 100,
                y1: 100,
                x2: 400,
                y2: 200,
            }
        )]
    );
    assert!(tree.markdown.contains("[1]"));
    assert!(!tree.markdown.contains("Hidden"));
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

fn meaningful_resource_id(resource_id: &Option<String>) -> bool {
    resource_id
        .as_deref()
        .is_some_and(|id| !id.trim().is_empty() && !id.trim().starts_with("android/"))
}

fn has_marked_wrapper(node: &RawUiNode) -> bool {
    if !WRAPPER_CLASSES.contains(&simple_class(&node.class_name)) {
        return false;
    }
    node.clickable
        || node
            .text
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty())
        || node
            .content_desc
            .as_deref()
            .is_some_and(|desc| !desc.trim().is_empty())
        || meaningful_resource_id(&node.resource_id)
}

fn assert_no_unmarked_wrappers(node: &RawUiNode, is_root: bool) {
    let is_wrapper = WRAPPER_CLASSES.contains(&simple_class(&node.class_name));
    if !is_root && is_wrapper && !has_marked_wrapper(node) {
        panic!(
            "unmarked wrapper survived: {} at {:?}",
            node.class_name, node.bounds
        );
    }
    for child in &node.children {
        assert_no_unmarked_wrappers(child, false);
    }
}

fn expected_refs(node: &RawUiNode, out: &mut Vec<(u32, Rect)>) {
    if node.clickable {
        out.push((out.len() as u32 + 1, node.bounds));
    }
    for child in &node.children {
        expected_refs(child, out);
    }
}

fn count_nodes(node: &RawUiNode) -> usize {
    1 + node.children.iter().map(count_nodes).sum::<usize>()
}

fn contains_text(node: &RawUiNode, text: &str) -> bool {
    node.text.as_deref() == Some(text)
        || node.children.iter().any(|child| contains_text(child, text))
}

fn contains_resource(node: &RawUiNode, resource_id: &str) -> bool {
    node.resource_id.as_deref() == Some(resource_id)
        || node
            .children
            .iter()
            .any(|child| contains_resource(child, resource_id))
}

fn find_text<'a>(node: &'a RawUiNode, text: &str) -> Option<&'a RawUiNode> {
    if node.text.as_deref() == Some(text) {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| find_text(child, text))
}

#[test]
fn realistic_fixture_prunes_and_assigns_contiguous_refs() {
    let xml = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/sample_ui.xml"
    ))
    .expect("read tests/fixtures/sample_ui.xml");
    let root = phonecut::pruner::android_xml::parse_android_xml(&xml).unwrap();
    let tree = prune_tree(root, 1080, 1920);

    // No unmarked wrapper survives anywhere below the synthetic root.
    assert_no_unmarked_wrappers(&tree.root, true);

    // The invisible subtree is gone entirely.
    assert!(!contains_text(&tree.root, "Hidden button"));
    assert!(!contains_resource(&tree.root, "com.example:id/hidden"));

    // The clickable card hoisted its two labels and dropped the duplicates.
    assert!(!contains_text(&tree.root, "Expand your"));
    assert!(!contains_text(&tree.root, "next step"));
    let card = find_text(&tree.root, "Expand your | next step")
        .expect("card should carry the hoisted label");
    assert!(card.clickable);

    // Refs are contiguous, match the final clickable tree in DFS pre-order,
    // and the Markdown has one line per node with each ref exactly once.
    let mut expected = Vec::new();
    expected_refs(&tree.root, &mut expected);
    assert_eq!(tree.refs, expected);
    assert_eq!(tree.refs.first().map(|(id, _)| *id), Some(1));
    assert!(tree.refs.windows(2).all(|pair| pair[1].0 == pair[0].0 + 1));
    assert_eq!(tree.markdown.lines().count(), count_nodes(&tree.root));
    for (id, _) in &tree.refs {
        assert_eq!(tree.markdown.matches(&format!("[{id}]")).count(), 1);
    }
}
