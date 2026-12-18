use quick_xml::events::{BytesStart, Event};
use quick_xml::XmlVersion;

use crate::driver::{RawUiNode, Rect};

use super::normalize_resource_id;

const NODE: &[u8] = b"node";

/// Parse an Android `uiautomator` XML dump into its root `RawUiNode`.
///
/// Text is stored in attributes by uiautomator, so text content events are
/// ignored; attribute values are entity-decoded and normalized by quick-xml.
pub fn parse_android_xml(xml: &str) -> anyhow::Result<RawUiNode> {
    let mut reader = quick_xml::Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut stack: Vec<RawUiNode> = Vec::new();
    let mut root: Option<RawUiNode> = None;
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(start)) => {
                if start.name().as_ref() == NODE {
                    stack.push(node_from_start(&start)?);
                }
            }
            Ok(Event::Empty(empty)) => {
                if empty.name().as_ref() == NODE {
                    let node = node_from_start(&empty)?;
                    attach_node(&mut stack, &mut root, node)?;
                }
            }
            Ok(Event::End(end)) => {
                if end.name().as_ref() == NODE {
                    let node = stack
                        .pop()
                        .ok_or_else(|| anyhow::anyhow!("unmatched </node> in uiautomator dump"))?;
                    attach_node(&mut stack, &mut root, node)?;
                }
            }
            Ok(Event::Eof) => {
                if !stack.is_empty() {
                    return Err(anyhow::anyhow!(
                        "unclosed <node> element ({} still open) in uiautomator dump",
                        stack.len()
                    ));
                }
                break;
            }
            // Text and entity events are not used: uiautomator stores text in
            // attributes, and quick-xml reports entity references separately.
            Ok(Event::Text(_))
            | Ok(Event::GeneralRef(_))
            | Ok(Event::Comment(_))
            | Ok(Event::CData(_))
            | Ok(Event::Decl(_))
            | Ok(Event::PI(_))
            | Ok(Event::DocType(_)) => {}
            Err(err) => {
                return Err(anyhow::Error::new(err).context(format!(
                    "invalid uiautomator XML at byte {}",
                    reader.error_position()
                )));
            }
        }
        buf.clear();
    }

    root.ok_or_else(|| anyhow::anyhow!("no <node> found in uiautomator dump"))
}

fn attach_node(
    stack: &mut [RawUiNode],
    root: &mut Option<RawUiNode>,
    node: RawUiNode,
) -> anyhow::Result<()> {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
        Ok(())
    } else if root.is_none() {
        *root = Some(node);
        Ok(())
    } else {
        Err(anyhow::anyhow!(
            "multiple top-level <node> elements in uiautomator dump"
        ))
    }
}

fn node_from_start(start: &BytesStart<'_>) -> anyhow::Result<RawUiNode> {
    let mut class_name: Option<String> = None;
    let mut resource_id: Option<String> = None;
    let mut package: Option<String> = None;
    let mut text: Option<String> = None;
    let mut content_desc: Option<String> = None;
    let mut clickable = false;
    let mut enabled = true;
    let mut focused = false;
    let mut checked: Option<bool> = None;
    let mut password = false;
    let mut visible = true;
    let mut bounds: Option<Rect> = None;

    for attribute in start.attributes() {
        let attribute = attribute?;
        let key = attribute.key.as_ref();
        let value = attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|err| {
                anyhow::anyhow!("invalid attribute {}: {err}", String::from_utf8_lossy(key))
            })?
            .into_owned();

        match key {
            b"class" => class_name = Some(value),
            b"resource-id" => resource_id = optional_non_empty(value),
            b"package" => package = optional_non_empty(value),
            b"text" => text = optional_non_empty(value),
            b"content-desc" => content_desc = optional_non_empty(value),
            b"clickable" => clickable = parse_bool(&value, "clickable")?,
            b"enabled" => enabled = parse_bool(&value, "enabled")?,
            b"focused" => focused = parse_bool(&value, "focused")?,
            b"checked" => checked = parse_optional_bool(&value, "checked")?,
            b"password" => password = parse_bool(&value, "password")?,
            b"visible" => visible = parse_bool(&value, "visible")?,
            b"bounds" => bounds = Some(parse_bounds(&value)?),
            _ => {}
        }
    }

    let bounds =
        bounds.ok_or_else(|| anyhow::anyhow!("<node> missing required bounds attribute"))?;
    let class_name = class_name.unwrap_or_else(|| "android.view.View".to_string());
    let resource_id = normalize_resource_id(resource_id, package.as_deref());

    Ok(RawUiNode {
        class_name,
        resource_id,
        text,
        content_desc,
        clickable,
        enabled,
        focused,
        checked,
        password,
        visible,
        bounds,
        children: Vec::new(),
    })
}

fn optional_non_empty(value: String) -> Option<String> {
    if value.trim().is_empty() {
        None
    } else {
        Some(value)
    }
}

fn parse_bool(value: &str, name: &str) -> anyhow::Result<bool> {
    match value.trim() {
        "true" => Ok(true),
        "false" => Ok(false),
        other => anyhow::bail!("invalid boolean for {name}: {other:?}"),
    }
}

fn parse_optional_bool(value: &str, name: &str) -> anyhow::Result<Option<bool>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    Ok(Some(parse_bool(value, name)?))
}

fn parse_bounds(input: &str) -> anyhow::Result<Rect> {
    let input = input.trim();
    let Some(rest) = input.strip_prefix('[') else {
        anyhow::bail!("malformed bounds {input:?}: expected [x1,y1][x2,y2]");
    };
    let Some((first, rest)) = rest.split_once("][") else {
        anyhow::bail!("malformed bounds {input:?}: expected two bracket pairs");
    };
    let Some(second) = rest.strip_suffix(']') else {
        anyhow::bail!("malformed bounds {input:?}: expected [x1,y1][x2,y2]");
    };

    let parse_pair = |pair: &str, label: &str| -> anyhow::Result<(i32, i32)> {
        let mut parts = pair.split(',');
        let x = parts
            .next()
            .ok_or_else(|| anyhow::anyhow!("malformed bounds {input:?}: missing {label} x"))?
            .trim()
            .parse::<i32>()
            .map_err(|_| anyhow::anyhow!("malformed bounds {input:?}: invalid {label} x"))?;
        let y = parts
            .next()
            .ok_or_else(|| anyhow::anyhow!("malformed bounds {input:?}: missing {label} y"))?
            .trim()
            .parse::<i32>()
            .map_err(|_| anyhow::anyhow!("malformed bounds {input:?}: invalid {label} y"))?;
        if parts.next().is_some() {
            anyhow::bail!("malformed bounds {input:?}: too many coordinates in {label}");
        }
        Ok((x, y))
    };

    let (x1, y1) = parse_pair(first, "first")?;
    let (x2, y2) = parse_pair(second, "second")?;
    Ok(Rect { x1, y1, x2, y2 })
}

#[cfg(test)]
mod tests {
    use super::parse_android_xml;
    use crate::driver::Rect;

    #[test]
    fn parses_nested_children_and_maps_attributes() {
        let xml = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<hierarchy rotation="0">
  <node index="0" text="Root" resource-id="com.example:id/root" class="android.widget.FrameLayout" package="com.example" content-desc="RootDesc" clickable="false" enabled="true" focused="false" checked="false" bounds="[0,0][1080,1920]">
    <node index="1" text="Save" resource-id="com.example:id/save" class="android.widget.Button" package="com.example" content-desc="" clickable="true" enabled="true" focused="false" checked="false" bounds="[100,100][400,200]" />
  </node>
</hierarchy>"#;

        let root = parse_android_xml(xml).unwrap();

        assert_eq!(root.class_name, "android.widget.FrameLayout");
        assert_eq!(root.text.as_deref(), Some("Root"));
        assert_eq!(root.resource_id.as_deref(), Some("root"));
        assert_eq!(root.content_desc.as_deref(), Some("RootDesc"));
        assert!(!root.clickable);
        assert!(root.enabled);
        assert!(!root.focused);
        assert_eq!(root.checked, Some(false));
        assert_eq!(
            root.bounds,
            Rect {
                x1: 0,
                y1: 0,
                x2: 1080,
                y2: 1920,
            }
        );
        assert_eq!(root.children.len(), 1);

        let child = &root.children[0];
        assert_eq!(child.class_name, "android.widget.Button");
        assert_eq!(child.text.as_deref(), Some("Save"));
        assert_eq!(child.resource_id.as_deref(), Some("save"));
        assert!(child.clickable);
        assert_eq!(
            child.bounds,
            Rect {
                x1: 100,
                y1: 100,
                x2: 400,
                y2: 200,
            }
        );
        assert!(child.children.is_empty());
    }

    #[test]
    fn strips_matching_package_prefix_and_keeps_other_resource_ids() {
        let xml = r#"<hierarchy>
  <node index="0" text="" resource-id="com.example:id/save" class="android.widget.FrameLayout" package="com.example" content-desc="" bounds="[0,0][100,100]">
    <node index="1" text="" resource-id="android:id/icon" class="android.widget.ImageView" package="com.example" content-desc="" bounds="[0,0][10,10]" />
    <node index="2" text="" resource-id="com.other:id/foo" class="android.widget.ImageView" package="com.example" content-desc="" bounds="[0,0][10,10]" />
  </node>
</hierarchy>"#;

        let root = parse_android_xml(xml).unwrap();

        assert_eq!(root.resource_id.as_deref(), Some("save"));
        assert_eq!(
            root.children[0].resource_id.as_deref(),
            Some("android:id/icon")
        );
        assert_eq!(
            root.children[1].resource_id.as_deref(),
            Some("com.other:id/foo")
        );
    }

    #[test]
    fn self_closing_node_has_no_children_and_empty_attributes_are_none() {
        let xml = r#"<hierarchy><node index="0" text="" resource-id="" class="android.widget.Button" package="p" content-desc="" clickable="true" enabled="false" focused="false" bounds="[0,0][10,20]" /></hierarchy>"#;

        let root = parse_android_xml(xml).unwrap();

        assert!(root.children.is_empty());
        assert_eq!(root.text, None);
        assert_eq!(root.resource_id, None);
        assert_eq!(root.content_desc, None);
        assert!(root.clickable);
        assert!(!root.enabled);
        assert_eq!(root.checked, None);
    }

    #[test]
    fn decodes_entities_and_parses_negative_bounds() {
        let xml = r#"<hierarchy><node text="A &amp; B &lt; C" resource-id="" class="android.widget.TextView" bounds="[-10,-20][100,200]" /></hierarchy>"#;

        let root = parse_android_xml(xml).unwrap();

        assert_eq!(root.text.as_deref(), Some("A & B < C"));
        assert_eq!(
            root.bounds,
            Rect {
                x1: -10,
                y1: -20,
                x2: 100,
                y2: 200,
            }
        );
    }

    #[test]
    fn malformed_bounds_returns_error() {
        let xml = r#"<hierarchy><node text="X" class="android.widget.TextView" bounds="[0,0][x]" /></hierarchy>"#;

        assert!(parse_android_xml(xml).is_err());
    }

    #[test]
    fn missing_node_returns_error() {
        let xml = r#"<hierarchy rotation="0" />"#;

        assert!(parse_android_xml(xml).is_err());
    }
}
