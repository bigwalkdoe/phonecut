use crate::driver::{DeviceInfo, Platform, Rect};
use crate::mcp::tools::{ToolContent, ToolResult};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

pub fn error_text(result: &ToolResult) -> String {
    result
        .content
        .iter()
        .find_map(|content| match content {
            ToolContent::Text { text } => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_else(|| "tool failed".to_string())
}

pub fn result_text(result: &ToolResult) -> Result<&str> {
    if result.is_error {
        bail!("{}", error_text(result));
    }
    result
        .content
        .iter()
        .find_map(|content| match content {
            ToolContent::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .ok_or_else(|| anyhow!("tool returned no text content"))
}

pub fn print_text(result: &ToolResult) -> Result<()> {
    let text = result_text(result)?;
    print!("{text}");
    if !text.ends_with('\n') {
        println!();
    }
    Ok(())
}

pub fn success_envelope(output: &str) -> Value {
    json!({ "ok": true, "output": output })
}

pub fn error_envelope(error: &str) -> Value {
    json!({ "ok": false, "error": error })
}

/// Print a tool result as text, or as a stable JSON envelope when `json` is
/// set. In JSON mode, tool errors are written to stdout as `{"ok":false,...}`
/// and returned as an error so the process exits nonzero.
pub fn emit_result(result: &ToolResult, json: bool) -> Result<()> {
    if !json {
        return print_text(result);
    }
    if result.is_error {
        let message = error_text(result);
        println!(
            "{}",
            serde_json::to_string(&error_envelope(&message)).expect("envelope serializes")
        );
        bail!("{message}");
    }
    let text = result_text(result)?;
    println!(
        "{}",
        serde_json::to_string(&success_envelope(text)).expect("envelope serializes")
    );
    Ok(())
}

pub fn reject_json_for_binary(json: bool, command: &str) -> Result<()> {
    if json {
        bail!("the --json flag is not supported with {command} (binary output)");
    }
    Ok(())
}

/// Print an error envelope in JSON mode and return the error for a nonzero exit.
pub fn fail_json(json: bool, message: &str) -> Result<()> {
    if json {
        println!(
            "{}",
            serde_json::to_string(&error_envelope(message)).expect("envelope serializes")
        );
    }
    bail!("{message}")
}

fn render_table(headers: &[String], rows: &[Vec<String>]) -> String {
    let widths: Vec<usize> = (0..headers.len())
        .map(|index| {
            headers[index].chars().count().max(
                rows.iter()
                    .map(|row| row[index].chars().count())
                    .max()
                    .unwrap_or(0),
            )
        })
        .collect();
    let render = |cells: &[String]| -> String {
        let mut line = String::new();
        for (index, width) in widths.iter().enumerate() {
            if index > 0 {
                line.push_str("  ");
            }
            line.push_str(&format!("{:<width$}", cells[index], width = width));
        }
        line
    };
    let mut lines = vec![render(headers)];
    let separator: Vec<String> = widths.iter().map(|width| "-".repeat(*width)).collect();
    lines.push(render(&separator));
    for row in rows {
        lines.push(render(row));
    }
    lines.join("\n")
}

pub fn render_devices_table(devices: &[DeviceInfo]) -> String {
    if devices.is_empty() {
        return "no connected devices".to_string();
    }
    let headers = vec![
        "DEVICE ID".to_string(),
        "PLATFORM".to_string(),
        "NAME".to_string(),
        "STATE".to_string(),
        "OS VERSION".to_string(),
    ];
    let rows: Vec<Vec<String>> = devices
        .iter()
        .map(|device| {
            let platform = match device.platform {
                Platform::Android => "android",
                Platform::Ios => "ios",
            };
            vec![
                device.device_id.clone(),
                platform.to_string(),
                device.name.clone(),
                device.state.clone(),
                device.os_version.clone(),
            ]
        })
        .collect();
    render_table(&headers, &rows)
}

pub fn render_refs_summary(refs: &[(u32, Rect)]) -> String {
    if refs.is_empty() {
        return "no cached refs".to_string();
    }
    let headers = vec!["REF".to_string(), "BOUNDS".to_string()];
    let rows: Vec<Vec<String>> = refs
        .iter()
        .map(|(id, rect)| {
            vec![
                id.to_string(),
                format!("{},{},{},{}", rect.x1, rect.y1, rect.x2, rect.y2),
            ]
        })
        .collect();
    render_table(&headers, &rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::{DeviceInfo, Platform};

    fn device(id: &str, platform: Platform) -> DeviceInfo {
        DeviceInfo {
            device_id: id.to_string(),
            platform,
            name: id.to_string(),
            state: "device".to_string(),
            os_version: "14".to_string(),
        }
    }

    #[test]
    fn devices_table_contains_columns_and_rows() {
        let devices = vec![
            device("emulator-5554", Platform::Android),
            device("00000000-0000-0000-0000-000000000001", Platform::Ios),
        ];
        let table = render_devices_table(&devices);
        assert!(table.contains("DEVICE ID"));
        assert!(table.contains("emulator-5554"));
        assert!(table.contains("android"));
        assert!(table.contains("00000000-0000-0000-0000-000000000001"));
        assert!(table.contains("ios"));
        assert_eq!(table.lines().count(), 4, "header, separator, two rows");
    }

    #[test]
    fn devices_table_empty_is_message() {
        assert_eq!(render_devices_table(&[]), "no connected devices");
    }

    #[test]
    fn refs_summary_lists_bounds() {
        let refs = vec![(
            1,
            Rect {
                x1: 1,
                y1: 2,
                x2: 3,
                y2: 4,
            },
        )];
        let table = render_refs_summary(&refs);
        assert!(table.contains("REF"));
        assert!(table.contains("1,2,3,4"));
        assert_eq!(render_refs_summary(&[]), "no cached refs");
    }

    #[test]
    fn envelopes_are_stable_json() {
        assert_eq!(
            success_envelope("ok"),
            serde_json::json!({ "ok": true, "output": "ok" })
        );
        assert_eq!(
            error_envelope("bad"),
            serde_json::json!({ "ok": false, "error": "bad" })
        );
    }

    #[test]
    fn json_guard_rejects_binary_only() {
        assert!(reject_json_for_binary(false, "screenshot").is_ok());
        let err = reject_json_for_binary(true, "screenshot").unwrap_err();
        assert!(format!("{err}").contains("not supported with screenshot"));
    }
}
