use tapmcp::driver::Rect;
use tapmcp::pruner::prune_tree;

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

    let root = tapmcp::pruner::android_xml::parse_android_xml(xml).unwrap();
    let tree = prune_tree(root, 1080, 1920);

    assert_eq!(tree.root.class_name, "android.widget.Button");
    assert_eq!(tree.root.text.as_deref(), Some("Save"));
    assert_eq!(
        tree.refs,
        vec![(1, Rect {
            x1: 100,
            y1: 100,
            x2: 400,
            y2: 200,
        })]
    );
    assert!(tree.markdown.contains("[1]"));
    assert!(!tree.markdown.contains("Hidden"));
}