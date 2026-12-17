use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use clap::{Parser, Subcommand};
use phonecut::config::Config;
use phonecut::driver::DeviceInfo;
use phonecut::mcp::tools::{ToolContent, ToolExecutor, ToolResult};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "phonecut", version = env!("CARGO_PKG_VERSION"))]
struct Cli {
    /// Device/simulator id; auto-selects when exactly one is connected.
    #[arg(long, global = true, value_name = "ID")]
    device: Option<String>,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, PartialEq, Subcommand)]
enum Commands {
    Serve,
    Install,
    Doctor,
    Devices,
    Tree {
        #[arg(long)]
        include_non_interactive: bool,
    },
    Tap {
        ref_id: u32,
    },
    #[command(name = "type")]
    Type {
        ref_id: u32,
        text: String,
        #[arg(long)]
        submit: bool,
    },
    App {
        #[command(subcommand)]
        action: AppActionCmd,
    },
    Screenshot {
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long, default_value_t = 1024)]
        max_dimension: u32,
        #[arg(long)]
        no_annotate: bool,
    },
    Logs {
        #[arg(long)]
        package: Option<String>,
        #[arg(long, default_value = "error")]
        level: String,
        #[arg(long, default_value_t = 50)]
        tail: usize,
    },
}

#[derive(Debug, PartialEq, Subcommand)]
enum AppActionCmd {
    Launch { target: String },
    Stop { target: String },
    Clear { target: String },
    Deeplink { target: String },
}

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("error: {err:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let Cli { device, command } = Cli::parse();
    match command {
        Commands::Serve => cmd_serve().await,
        Commands::Install => cmd_install(),
        Commands::Doctor => cmd_doctor().await,
        Commands::Devices => cmd_devices().await,
        Commands::Tree {
            include_non_interactive,
        } => cmd_tree(device.as_deref(), include_non_interactive).await,
        Commands::Tap { ref_id } => cmd_tap(device.as_deref(), ref_id).await,
        Commands::Type {
            ref_id,
            text,
            submit,
        } => cmd_type(device.as_deref(), ref_id, &text, submit).await,
        Commands::App { action } => cmd_app(device.as_deref(), action).await,
        Commands::Screenshot {
            output,
            max_dimension,
            no_annotate,
        } => cmd_screenshot(device.as_deref(), output, max_dimension, !no_annotate).await,
        Commands::Logs {
            package,
            level,
            tail,
        } => cmd_logs(device.as_deref(), package.as_deref(), &level, tail).await,
    }
}

fn init_tracing() {
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .try_init();
}

async fn cmd_serve() -> Result<()> {
    init_tracing();
    let config = Config::from_env()?;
    let tools = ToolExecutor::new(config);
    phonecut::mcp::run_stdio(tools).await
}

fn cmd_install() -> Result<()> {
    let home = home_dir()?;
    let binary = std::env::current_exe().context("failed to determine current executable path")?;
    let outcomes = phonecut::installer::install_all(&home, &binary)?;
    for outcome in outcomes {
        let status = match outcome.status {
            phonecut::installer::InstallStatus::Created => "created",
            phonecut::installer::InstallStatus::Updated => "updated",
            phonecut::installer::InstallStatus::Unchanged => "unchanged",
        };
        println!("{}: {}", status, outcome.path.display());
    }
    Ok(())
}

async fn cmd_doctor() -> Result<()> {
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

async fn cmd_devices() -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let result = call_tool(&tools, "mobile_list_devices", json!({})).await?;
    print_text(&result)
}

async fn cmd_tree(device: Option<&str>, include_non_interactive: bool) -> Result<()> {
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

async fn cmd_tap(device: Option<&str>, ref_id: u32) -> Result<()> {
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

async fn cmd_type(device: Option<&str>, ref_id: u32, text: &str, submit: bool) -> Result<()> {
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

async fn cmd_app(device: Option<&str>, action: AppActionCmd) -> Result<()> {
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

async fn cmd_screenshot(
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

async fn cmd_logs(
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

fn error_text(result: &ToolResult) -> String {
    result
        .content
        .iter()
        .find_map(|content| match content {
            ToolContent::Text { text } => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_else(|| "tool failed".to_string())
}

fn print_text(result: &ToolResult) -> Result<()> {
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

fn refs_to_store(_device: &str, refs: &[(u32, phonecut::driver::Rect)]) -> Vec<StoredRef> {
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

fn store_to_refs(device: &str, store: &RefStore) -> Option<Vec<(u32, phonecut::driver::Rect)>> {
    store.get(device).map(|entries| {
        entries
            .iter()
            .map(|entry| {
                (
                    entry.ref_id,
                    phonecut::driver::Rect {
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

#[cfg(test)]
mod tests {
    use super::{AppActionCmd, Cli, Commands};
    use clap::Parser;
    use std::path::PathBuf;

    #[test]
    fn cli_parses_all_subcommands() {
        assert_eq!(
            Cli::try_parse_from(["phonecut", "serve"]).unwrap().command,
            Commands::Serve
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "install"])
                .unwrap()
                .command,
            Commands::Install
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "doctor"]).unwrap().command,
            Commands::Doctor
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "devices"])
                .unwrap()
                .command,
            Commands::Devices
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "tree"]).unwrap().command,
            Commands::Tree {
                include_non_interactive: false
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "tap", "3"])
                .unwrap()
                .command,
            Commands::Tap { ref_id: 3 }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "type", "3", "hello", "--submit"])
                .unwrap()
                .command,
            Commands::Type {
                ref_id: 3,
                text: "hello".to_string(),
                submit: true
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "app", "launch", "com.example.app"])
                .unwrap()
                .command,
            Commands::App {
                action: AppActionCmd::Launch {
                    target: "com.example.app".to_string()
                }
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "screenshot", "-o", "screen.png"])
                .unwrap()
                .command,
            Commands::Screenshot {
                output: Some(PathBuf::from("screen.png")),
                max_dimension: 1024,
                no_annotate: false
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "logs", "--level", "warn", "--tail", "10"])
                .unwrap()
                .command,
            Commands::Logs {
                package: None,
                level: "warn".to_string(),
                tail: 10
            }
        );
    }

    #[test]
    fn cli_accepts_global_device_before_and_after_subcommand() {
        let before =
            Cli::try_parse_from(["phonecut", "--device", "emulator-5554", "tap", "3"]).unwrap();
        assert_eq!(before.device.as_deref(), Some("emulator-5554"));
        let after =
            Cli::try_parse_from(["phonecut", "tap", "3", "--device", "emulator-5554"]).unwrap();
        assert_eq!(after.device.as_deref(), Some("emulator-5554"));
    }

    #[test]
    fn cli_rejects_unknown_subcommand() {
        assert!(Cli::try_parse_from(["phonecut", "bogus"]).is_err());
    }
}
