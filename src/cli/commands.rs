use crate::config::Config;
use crate::driver::DeviceInfo;
use crate::mcp::tools::{ToolContent, ToolExecutor, ToolResult};
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process;
use tracing_subscriber::EnvFilter;

use super::config_cmd;
use super::output::{error_text, print_text};
use super::AppActionCmd;
use super::ConfigCmd;
use super::KeyName;
use super::Shell;
use super::SwipeDir;

pub fn init_tracing() {
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .try_init();
}

pub async fn cmd_serve() -> Result<()> {
    init_tracing();
    let config = Config::from_env()?;
    let tools = ToolExecutor::new(config);
    crate::mcp::run_stdio(tools).await
}

pub fn cmd_install() -> Result<()> {
    let home = home_dir()?;
    let binary = std::env::current_exe().context("failed to determine current executable path")?;
    let outcomes = crate::installer::install_all(&home, &binary)?;
    for outcome in outcomes {
        let status = match outcome.status {
            crate::installer::InstallStatus::Created => "created",
            crate::installer::InstallStatus::Updated => "updated",
            crate::installer::InstallStatus::Unchanged => "unchanged",
        };
        println!("{}: {}", status, outcome.path.display());
    }
    Ok(())
}

pub async fn cmd_doctor() -> Result<()> {
    let config = Config::from_env()?;
    println!("config: ok");
    let mut healthy = true;

    for (label, program, args) in [
        ("adb", "adb", &["version"][..]),
        ("simctl", "xcrun", &["simctl", "help"][..]),
        ("idb", "idb", &["--version"][..]),
    ] {
        match check_tool(program, args) {
            Ok(()) => println!("{label}: ok"),
            Err(reason) => {
                healthy = false;
                println!("{label}: failed ({reason})");
            }
        }
    }

    let devices_line = match list_device_count(config).await {
        Some(n) => format!("devices: {n} connected"),
        None => "devices: unavailable".to_string(),
    };
    println!("{devices_line}");
    if healthy {
        Ok(())
    } else {
        bail!("doctor: one or more required tools are unavailable")
    }
}

fn check_tool(program: &str, args: &[&str]) -> Result<(), String> {
    match std::process::Command::new(program).args(args).output() {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(format!("exit status {}", out.status)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err("not found".to_string()),
        Err(e) => Err(e.to_string()),
    }
}

async fn list_device_count(config: Config) -> Option<usize> {
    let tools = ToolExecutor::new(config);
    let result = tools.call("mobile_list_devices", json!({})).await?;
    if result.is_error {
        return None;
    }
    let text = result.content.iter().find_map(|c| match c {
        ToolContent::Text { text } => Some(text.as_str()),
        _ => None,
    })?;
    let devices: Vec<DeviceInfo> = serde_json::from_str(text).ok()?;
    Some(devices.len())
}

pub async fn cmd_devices() -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let result = call_tool(&tools, "mobile_list_devices", json!({})).await?;
    print_text(&result)
}

pub async fn cmd_completions(shell: Shell) -> Result<()> {
    print!("{}", super::completions::generate(shell));
    Ok(())
}

pub async fn cmd_swipe(device: Option<&str>, direction: SwipeDir) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolve_device(&tools, device).await?;
    let result = call_tool(
        &tools,
        "mobile_swipe_or_key",
        json!({"device_id": device, "direction": direction.as_arg()}),
    )
    .await?;
    print_text(&result)
}

pub async fn cmd_key(device: Option<&str>, key: KeyName) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolve_device(&tools, device).await?;
    let result = call_tool(
        &tools,
        "mobile_swipe_or_key",
        json!({"device_id": device, "key": key.as_arg()}),
    )
    .await?;
    print_text(&result)
}

pub async fn cmd_config(command: ConfigCmd) -> Result<()> {
    let (config, source) = Config::load_with_source()?;
    match command {
        ConfigCmd::Show => {
            config_cmd::show(&config, source.as_ref());
            Ok(())
        }
        ConfigCmd::Validate => config_cmd::validate(&config),
    }
}

pub async fn cmd_tree(device: Option<&str>, include_non_interactive: bool) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolve_device(&tools, device).await?;
    let result = call_tool(
        &tools,
        "mobile_get_ui_tree",
        json!({"device_id": device, "include_non_interactive": include_non_interactive}),
    )
    .await?;
    print_text(&result)?;

    let path = cache_path()?;
    let mut store = load_store(&path)?;
    let refs = tools.ref_cache().refs(&device);
    store.insert(device.clone(), refs_to_store(&device, &refs));
    save_store(&path, &store)
}

pub async fn cmd_tap(device: Option<&str>, ref_id: u32) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolve_device(&tools, device).await?;
    let path = cache_path()?;
    let store = load_store(&path)?;
    let refs = store_to_refs(&device, &store)
        .ok_or_else(|| anyhow!("no cached refs for {device}; run `phonecut tree` first"))?;
    if refs.is_empty() {
        bail!("no cached refs for {device}; run `phonecut tree` first");
    }
    tools.load_refs(&device, &refs);
    let result = call_tool(
        &tools,
        "mobile_tap",
        json!({"device_id": device, "ref_id": ref_id}),
    )
    .await?;
    print_text(&result)
}

pub async fn cmd_type(device: Option<&str>, ref_id: u32, text: &str, submit: bool) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolve_device(&tools, device).await?;
    let path = cache_path()?;
    let store = load_store(&path)?;
    let refs = store_to_refs(&device, &store)
        .ok_or_else(|| anyhow!("no cached refs for {device}; run `phonecut tree` first"))?;
    if refs.is_empty() {
        bail!("no cached refs for {device}; run `phonecut tree` first");
    }
    tools.load_refs(&device, &refs);
    let result = call_tool(
        &tools,
        "mobile_input_text",
        json!({"device_id": device, "ref_id": ref_id, "text": text, "submit": submit}),
    )
    .await?;
    print_text(&result)
}

pub async fn cmd_app(device: Option<&str>, action: AppActionCmd) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolve_device(&tools, device).await?;
    let (action, target) = match action {
        AppActionCmd::Launch { target } => ("launch", target),
        AppActionCmd::Stop { target } => ("stop", target),
        AppActionCmd::Clear { target } => ("clear_data", target),
        AppActionCmd::Deeplink { target } => ("open_deeplink", target),
    };
    let result = call_tool(
        &tools,
        "mobile_app_control",
        json!({"device_id": device, "action": action, "target": target}),
    )
    .await?;
    print_text(&result)
}

pub async fn cmd_screenshot(
    device: Option<&str>,
    output: Option<PathBuf>,
    max_dimension: u32,
    annotate_refs: bool,
) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolve_device(&tools, device).await?;
    let result = call_tool(
        &tools,
        "mobile_screenshot",
        json!({
            "device_id": device,
            "max_dimension": max_dimension,
            "annotate_refs": annotate_refs,
        }),
    )
    .await?;
    if result.is_error {
        bail!("{}", error_text(&result));
    }
    let encoded = result
        .content
        .iter()
        .find_map(|content| match content {
            ToolContent::Image { data, mime_type } if mime_type == "image/png" => {
                Some(data.as_str())
            }
            _ => None,
        })
        .ok_or_else(|| anyhow!("screenshot did not return a PNG image"))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .context("decoding screenshot PNG")?;
    match output {
        Some(path) => {
            fs::write(&path, &bytes)
                .with_context(|| format!("writing screenshot to {}", path.display()))?;
            println!("saved: {}", path.display());
        }
        None => {
            let stdout = io::stdout();
            let mut lock = stdout.lock();
            lock.write_all(&bytes)?;
            lock.flush()?;
        }
    }
    Ok(())
}

pub async fn cmd_logs(
    device: Option<&str>,
    package: Option<&str>,
    level: &str,
    tail: usize,
) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolve_device(&tools, device).await?;
    let result = call_tool(
        &tools,
        "mobile_get_logs",
        json!({
            "device_id": device,
            "package_filter": package,
            "level": level.to_lowercase(),
            "tail_lines": tail,
        }),
    )
    .await?;
    print_text(&result)
}

async fn call_tool(tools: &ToolExecutor, name: &str, args: Value) -> Result<ToolResult> {
    tools
        .call(name, args)
        .await
        .ok_or_else(|| anyhow!("unknown tool: {name}"))
}

async fn resolve_device(tools: &ToolExecutor, explicit: Option<&str>) -> Result<String> {
    if let Some(device) = explicit {
        return Ok(device.to_string());
    }
    let result = call_tool(tools, "mobile_list_devices", json!({})).await?;
    let text = result
        .content
        .iter()
        .find_map(|content| match content {
            ToolContent::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .ok_or_else(|| anyhow!("device list returned no text"))?;
    if result.is_error {
        bail!("{text}");
    }
    let devices: Vec<DeviceInfo> =
        serde_json::from_str(text).context("parsing mobile_list_devices output")?;
    match devices.as_slice() {
        [] => bail!("no connected devices"),
        [one] => Ok(one.device_id.clone()),
        many => {
            let ids = many
                .iter()
                .map(|device| device.device_id.clone())
                .collect::<Vec<_>>()
                .join(", ");
            bail!("multiple devices connected ({ids}); pass --device <id>")
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct StoredRef {
    ref_id: u32,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
}

type RefStore = BTreeMap<String, Vec<StoredRef>>;

fn cache_path() -> Result<PathBuf> {
    if let Some(value) = std::env::var_os("PHONECUT_CACHE_PATH") {
        let path = PathBuf::from(value);
        if !path.as_os_str().is_empty() {
            return Ok(path);
        }
    }
    if let Some(value) = std::env::var_os("XDG_CACHE_HOME") {
        let path = PathBuf::from(value);
        if !path.as_os_str().is_empty() {
            return Ok(path.join("phonecut").join("refs.json"));
        }
    }
    if let Some(value) = std::env::var_os("HOME") {
        let home = PathBuf::from(value);
        if !home.as_os_str().is_empty() {
            return Ok(home.join(".cache").join("phonecut").join("refs.json"));
        }
    }
    bail!("cannot determine cache path; set PHONECUT_CACHE_PATH, XDG_CACHE_HOME, or HOME")
}

fn load_store(path: &Path) -> Result<RefStore> {
    match fs::read_to_string(path) {
        Ok(content) => serde_json::from_str(&content)
            .with_context(|| format!("parsing ref cache {}", path.display())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(err) => Err(err).with_context(|| format!("reading ref cache {}", path.display())),
    }
}

fn save_store(path: &Path, store: &RefStore) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating cache directory {}", parent.display()))?;
    }
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "refs.json".to_string());
    let tmp = path.with_file_name(format!(".{file_name}.tmp.{}", process::id()));
    let encoded = serde_json::to_string_pretty(store)?;
    fs::write(&tmp, encoded).with_context(|| format!("writing cache {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("replacing cache {}", path.display()))
}

fn refs_to_store(_device: &str, refs: &[(u32, crate::driver::Rect)]) -> Vec<StoredRef> {
    let mut entries: Vec<StoredRef> = refs
        .iter()
        .map(|(ref_id, rect)| StoredRef {
            ref_id: *ref_id,
            x1: rect.x1,
            y1: rect.y1,
            x2: rect.x2,
            y2: rect.y2,
        })
        .collect();
    entries.sort_by_key(|entry| entry.ref_id);
    entries
}

fn store_to_refs(device: &str, store: &RefStore) -> Option<Vec<(u32, crate::driver::Rect)>> {
    store.get(device).map(|entries| {
        entries
            .iter()
            .map(|entry| {
                (
                    entry.ref_id,
                    crate::driver::Rect {
                        x1: entry.x1,
                        y1: entry.y1,
                        x2: entry.x2,
                        y2: entry.y2,
                    },
                )
            })
            .collect()
    })
}

fn home_dir() -> Result<PathBuf> {
    if let Some(home) = std::env::var_os("HOME") {
        if !home.is_empty() {
            return Ok(PathBuf::from(home));
        }
    }
    directories_home().ok_or_else(|| anyhow!("cannot determine home directory; set HOME"))
}

fn directories_home() -> Option<PathBuf> {
    dirs::home_dir()
}
