use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;

use crate::driver::{RawUiNode, Rect};

use super::normalize_resource_id;

const DEFAULT_CLASS: &str = "XCUIElementTypeOther";
const WRAPPER_KEYS: &[&str] = &["root", "node", "element", "tree", "uiTree", "nodes"];

/// Parse a tolerant `idb ui describe-all` JSON document into its root node.
///
/// idb output shape varies by version: it may be a top-level array, a single
/// object, or an object wrapping the tree (`root`/`tree`/`nodes`/...). Missing
/// fields default sensibly and frame/bounds accept objects or four-number
/// arrays; malformed JSON or non-node documents return an error.
pub fn parse_idb_json(input: &str) -> Result<RawUiNode> {
    let value: Value =
        serde_json::from_str(input).context("parsing idb ui describe-all output as JSON")?;
    parse_idb_value(value)
}

fn parse_idb_value(value: Value) -> Result<RawUiNode> {
    match value {
        Value::Array(items) => {
            if items.is_empty() {
                bail!("idb describe-all JSON array is empty");
            }
            if items.len() == 1 {
                return parse_idb_value(items.into_iter().next().expect("checked length"));
            }
            let mut children = Vec::with_capacity(items.len());
            for item in items {
                children.push(parse_idb_value(item)?);
            }
            let mut bounds = children
                .first()
                .map(|node| node.bounds)
                .unwrap_or_else(|| Rect {
                    x1: 0,
                    y1: 0,
                    x2: 0,
                    y2: 0,
                });
            for child in &children {
                bounds = Rect {
                    x1: bounds.x1.min(child.bounds.x1),
                    y1: bounds.y1.min(child.bounds.y1),
                    x2: bounds.x2.max(child.bounds.x2),
                    y2: bounds.y2.max(child.bounds.y2),
                };
            }
            Ok(RawUiNode {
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
                children,
            })
        }
        Value::Object(map) => {
            for key in WRAPPER_KEYS {
                if let Some(inner) = map.get(*key) {
                    if matches!(inner, Value::Object(_) | Value::Array(_)) {
                        return parse_idb_value(inner.clone());
                    }
                }
            }
            if !looks_like_node(&map) {
                bail!("idb describe-all JSON object does not look like a UI node: {map:?}");
            }
            parse_node(&map)
        }
        _ => bail!("idb describe-all node must be a JSON object or array"),
    }
}

fn parse_node(map: &serde_json::Map<String, Value>) -> Result<RawUiNode> {
    let class_name = first_string(map, &["class", "className", "type"])
        .unwrap_or_else(|| DEFAULT_CLASS.to_string());
    let text = first_string(map, &["value", "name", "title", "label"]);
    let content_desc = first_string(
        map,
        &["contentDesc", "description", "accessibilityLabel", "help"],
    );
    let resource_id =
        normalize_resource_id(first_string(map, &["identifier", "resourceId", "id"]), None);
    let clickable = first_bool(
        map,
        &["clickable", "isClickable", "isHittable", "tapEnabled"],
    )
    .unwrap_or(false);
    let enabled = first_bool(map, &["enabled", "isEnabled"]).unwrap_or(true);
    let focused = first_bool(map, &["focused", "isFocused"]).unwrap_or(false);
    let checked = first_bool(map, &["checked", "isSelected", "selected"]);
    let visible = match first_bool(map, &["visible", "isVisible"]) {
        Some(visible) => visible,
        None => first_bool(map, &["isHidden"])
            .map(|hidden| !hidden)
            .unwrap_or(true),
    };
    let password = first_bool(
        map,
        &[
            "password",
            "isPassword",
            "secureTextEntry",
            "isSecureTextEntry",
        ],
    )
    .unwrap_or_else(|| class_name.contains("SecureTextField"));
    let bounds = parse_bounds(map)?;
    let children = match map.get("children") {
        Some(Value::Array(items)) => {
            let mut children = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::Object(_) | Value::Array(_) => {
                        children.push(parse_idb_value(item.clone())?)
                    }
                    _ => {}
                }
            }
            children
        }
        _ => Vec::new(),
    };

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
        children,
    })
}

fn parse_bounds(map: &serde_json::Map<String, Value>) -> Result<Rect> {
    if let Some(frame) = map.get("frame") {
        if let Some(rect) = parse_bounds_value(frame)? {
            return Ok(rect);
        }
    }
    if let Some(bounds) = map.get("bounds") {
        if let Some(rect) = parse_bounds_value(bounds)? {
            return Ok(rect);
        }
    }
    if let (Some(x), Some(y), Some(width), Some(height)) = (
        json_i64(map.get("x")),
        json_i64(map.get("y")),
        json_i64(map.get("width")),
        json_i64(map.get("height")),
    ) {
        return Ok(Rect {
            x1: x as i32,
            y1: y as i32,
            x2: x as i32 + width as i32,
            y2: y as i32 + height as i32,
        });
    }
    Ok(Rect {
        x1: 0,
        y1: 0,
        x2: 0,
        y2: 0,
    })
}

fn parse_bounds_value(value: &Value) -> Result<Option<Rect>> {
    match value {
        Value::Object(map) => {
            if let (Some(x), Some(y), Some(width), Some(height)) = (
                json_i64(map.get("x")),
                json_i64(map.get("y")),
                json_i64(map.get("width")),
                json_i64(map.get("height")),
            ) {
                return Ok(Some(Rect {
                    x1: x as i32,
                    y1: y as i32,
                    x2: x as i32 + width as i32,
                    y2: y as i32 + height as i32,
                }));
            }
            if let (Some(x1), Some(y1), Some(x2), Some(y2)) = (
                json_i64(map.get("x1")),
                json_i64(map.get("y1")),
                json_i64(map.get("x2")),
                json_i64(map.get("y2")),
            ) {
                return Ok(Some(Rect {
                    x1: x1 as i32,
                    y1: y1 as i32,
                    x2: x2 as i32,
                    y2: y2 as i32,
                }));
            }
            Ok(None)
        }
        Value::Array(items) => {
            let mut numbers = Vec::with_capacity(items.len());
            for item in items {
                numbers.push(
                    json_i64(Some(item)).ok_or_else(|| {
                        anyhow!("frame array contains a non-numeric value: {item}")
                    })?,
                );
            }
            match numbers.as_slice() {
                [x, y, width, height] => Ok(Some(Rect {
                    x1: *x as i32,
                    y1: *y as i32,
                    x2: *x as i32 + *width as i32,
                    y2: *y as i32 + *height as i32,
                })),
                _ => Ok(None),
            }
        }
        Value::String(text) => parse_bounds_string(text).map(Some),
        _ => Ok(None),
    }
}

fn parse_bounds_string(text: &str) -> Result<Rect> {
    let trimmed = text.trim();
    if trimmed.starts_with('[') {
        let Some(rest) = trimmed.strip_prefix('[') else {
            unreachable!("checked the prefix above");
        };
        let Some((first, rest)) = rest.split_once("][") else {
            bail!("malformed bounds {text:?}: expected [x1,y1][x2,y2]");
        };
        let Some(second) = rest.strip_suffix(']') else {
            bail!("malformed bounds {text:?}: expected [x1,y1][x2,y2]");
        };
        let parse_pair = |pair: &str| -> Result<(i64, i64)> {
            let mut parts = pair.split(',');
            let x = parts
                .next()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| anyhow!("malformed bounds {text:?}: missing x"))?
                .parse::<i64>()
                .map_err(|_| anyhow!("malformed bounds {text:?}: invalid x"))?;
            let y = parts
                .next()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| anyhow!("malformed bounds {text:?}: missing y"))?
                .parse::<i64>()
                .map_err(|_| anyhow!("malformed bounds {text:?}: invalid y"))?;
            if parts.next().is_some() {
                bail!("malformed bounds {text:?}: too many coordinates");
            }
            Ok((x, y))
        };
        let (x1, y1) = parse_pair(first)?;
        let (x2, y2) = parse_pair(second)?;
        return Ok(Rect {
            x1: x1 as i32,
            y1: y1 as i32,
            x2: x2 as i32,
            y2: y2 as i32,
        });
    }

    let parts: Vec<&str> = trimmed
        .split([',', ' '])
        .filter(|part| !part.is_empty())
        .collect();
    let [x, y, width, height] = <[_; 4]>::try_from(parts.as_slice())
        .map_err(|_| anyhow!("malformed bounds {text:?}: expected 4 numbers"))?;
    let x: i64 = x
        .parse()
        .map_err(|_| anyhow!("malformed bounds {text:?}: invalid x"))?;
    let y: i64 = y
        .parse()
        .map_err(|_| anyhow!("malformed bounds {text:?}: invalid y"))?;
    let width: i64 = width
        .parse()
        .map_err(|_| anyhow!("malformed bounds {text:?}: invalid width"))?;
    let height: i64 = height
        .parse()
        .map_err(|_| anyhow!("malformed bounds {text:?}: invalid height"))?;
    Ok(Rect {
        x1: x as i32,
        y1: y as i32,
        x2: x as i32 + width as i32,
        y2: y as i32 + height as i32,
    })
}

fn looks_like_node(map: &serde_json::Map<String, Value>) -> bool {
    const KEYS: &[&str] = &[
        "frame",
        "bounds",
        "children",
        "class",
        "className",
        "type",
        "name",
        "title",
        "label",
        "value",
        "identifier",
        "resourceId",
        "id",
        "x",
        "y",
        "width",
        "height",
    ];
    KEYS.iter().any(|key| map.contains_key(*key))
}

fn first_string(map: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|key| json_string(map.get(*key)))
        .find(|value| !value.trim().is_empty())
}

fn json_string(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        _ => None,
    }
}

fn first_bool(map: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<bool> {
    keys.iter()
        .filter_map(|key| parse_bool_value(map.get(*key)))
        .next()
}

fn parse_bool_value(value: Option<&Value>) -> Option<bool> {
    match value? {
        Value::Bool(value) => Some(*value),
        Value::String(text) => match text.trim() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        Value::Number(number) => number.as_i64().map(|value| value != 0),
        _ => None,
    }
}

fn json_i64(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|value| value as i64)),
        Value::String(text) => text
            .trim()
            .parse::<i64>()
            .ok()
            .or_else(|| text.trim().parse::<f64>().ok().map(|value| value as i64)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::parse_idb_json;
    use crate::driver::Rect;

    #[test]
    fn parses_array_root_with_frames_and_common_fields() {
        let json = r#"[
            {
                "type": "window",
                "frame": {"x": 0, "y": 0, "width": 390, "height": 844},
                "children": [
                    {
                        "type": "button",
                        "frame": {"x": 20, "y": 100, "width": 100, "height": 40},
                        "title": "Save",
                        "isHittable": true,
                        "isEnabled": true
                    }
                ]
            }
        ]"#;

        let root = parse_idb_json(json).unwrap();

        assert_eq!(root.class_name, "window");
        assert_eq!(
            root.bounds,
            Rect {
                x1: 0,
                y1: 0,
                x2: 390,
                y2: 844,
            }
        );
        assert_eq!(root.children.len(), 1);
        let child = &root.children[0];
        assert_eq!(child.class_name, "button");
        assert_eq!(child.text.as_deref(), Some("Save"));
        assert!(child.clickable);
        assert!(child.enabled);
        assert_eq!(
            child.bounds,
            Rect {
                x1: 20,
                y1: 100,
                x2: 120,
                y2: 140,
            }
        );
    }

    #[test]
    fn parses_object_wrapper_and_alternative_field_names() {
        let json = r#"{"root": {"type": "cell", "label": "OK", "frame": [10, 20, 30, 40], "isHittable": false, "isEnabled": false, "isSelected": true}}"#;

        let root = parse_idb_json(json).unwrap();

        assert_eq!(root.class_name, "cell");
        assert_eq!(root.text.as_deref(), Some("OK"));
        assert_eq!(
            root.bounds,
            Rect {
                x1: 10,
                y1: 20,
                x2: 40,
                y2: 60,
            }
        );
        assert!(!root.clickable);
        assert!(!root.enabled);
        assert_eq!(root.checked, Some(true));
    }

    #[test]
    fn normalizes_dotted_identifier_prefix_but_keeps_framework_identifiers() {
        let root = parse_idb_json(
            r#"[{"type": "button", "identifier": "com.example.app:id/foo", "frame": [0, 0, 10, 10]}]"#,
        )
        .unwrap();
        assert_eq!(root.resource_id.as_deref(), Some("foo"));

        let root = parse_idb_json(
            r#"{"type": "image", "identifier": "android:id/icon", "frame": [0, 0, 10, 10]}"#,
        )
        .unwrap();
        assert_eq!(root.resource_id.as_deref(), Some("android:id/icon"));
    }

    #[test]
    fn missing_fields_default_sensibly() {
        let root =
            parse_idb_json(r#"{"frame": {"x": 5, "y": 6, "width": 7, "height": 8}}"#).unwrap();

        assert_eq!(root.class_name, "XCUIElementTypeOther");
        assert_eq!(root.text, None);
        assert_eq!(root.content_desc, None);
        assert_eq!(root.resource_id, None);
        assert!(!root.clickable);
        assert!(root.enabled);
        assert!(!root.focused);
        assert_eq!(root.checked, None);
        assert!(root.visible);
        assert_eq!(
            root.bounds,
            Rect {
                x1: 5,
                y1: 6,
                x2: 12,
                y2: 14,
            }
        );
        assert!(root.children.is_empty());
    }

    #[test]
    fn parses_bounds_strings_and_hidden_state() {
        let root = parse_idb_json(r#"{"bounds": "[0,0][10,20]", "isHidden": true}"#).unwrap();

        assert_eq!(
            root.bounds,
            Rect {
                x1: 0,
                y1: 0,
                x2: 10,
                y2: 20,
            }
        );
        assert!(!root.visible);
        assert_eq!(root.class_name, "XCUIElementTypeOther");
    }

    #[test]
    fn multiple_top_level_nodes_become_a_synthetic_viewgroup() {
        let json = r#"[
            {"frame": {"x": 0, "y": 0, "width": 10, "height": 10}},
            {"frame": {"x": 20, "y": 30, "width": 5, "height": 5}}
        ]"#;

        let root = parse_idb_json(json).unwrap();

        assert_eq!(root.class_name, "ViewGroup");
        assert_eq!(root.children.len(), 2);
        assert_eq!(
            root.bounds,
            Rect {
                x1: 0,
                y1: 0,
                x2: 25,
                y2: 35,
            }
        );
    }

    #[test]
    fn malformed_json_or_non_node_documents_return_error() {
        assert!(parse_idb_json("{ not json").is_err());
        assert!(parse_idb_json("[]").is_err());
        assert!(parse_idb_json(r#""string""#).is_err());
        assert!(parse_idb_json(r#"{"foo": 1}"#).is_err());
    }
}
