use crate::mcp::tools::{ToolContent, ToolResult};
use anyhow::{anyhow, bail, Result};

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

pub fn print_text(result: &ToolResult) -> Result<()> {
    if result.is_error {
        bail!("{}", error_text(result));
    }
    let text = result
        .content
        .iter()
        .find_map(|content| match content {
            ToolContent::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .ok_or_else(|| anyhow!("tool returned no text content"))?;
    print!("{text}");
    if !text.ends_with('\n') {
        println!();
    }
    Ok(())
}
