use crate::config::Config;
use crate::driver::DeviceInfo;
use crate::mcp::tools::{ToolContent, ToolExecutor, ToolResult};
use crate::state::stats::StatsStore;
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use serde_json::{json, Value};
use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use tracing_subscriber::EnvFilter;

use super::config_cmd;
use super::output::{
    emit_result, error_envelope, error_text, fail_json, print_text, reject_json_for_binary,
    render_devices_table, render_refs_summary, result_text, success_envelope,
};
use super::refs;
use super::AppActionCmd;
use super::ConfigCmd;
use super::KeyName;
use super::OnOff;
use super::RefsCmd;
use super::Shell;
use super::SwipeDir;
use super::WaitForState;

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

pub async fn cmd_doctor(json: bool) -> Result<()> {
    let (config, config_source) = Config::load_with_source()?;
    let mut healthy = true;
    let mut tool_checks: Vec<(String, bool, String)> = Vec::new();

    // adb: presence plus parsed version.
    let adb_result = std::process::Command::new("adb").args(["version"]).output();
    let (adb_ok, adb_detail) = match adb_result {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            let version = parse_adb_version(&text);
            (true, format!("ok ({version})"))
        }
        Ok(out) => {
            healthy = false;
            (false, format!("failed (exit status {})", out.status))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            healthy = false;
            (false, "failed (not found)".to_string())
        }
        Err(e) => {
            healthy = false;
            (false, format!("failed ({e})"))
        }
    };
    tool_checks.push(("adb".to_string(), adb_ok, adb_detail));

    for (label, program, args) in [
        ("simctl", "xcrun", &["simctl", "help"][..]),
        ("idb", "idb", &["--version"][..]),
    ] {
        match check_tool(program, args) {
            Ok(()) => tool_checks.push((label.to_string(), true, "ok".to_string())),
            Err(reason) => {
                healthy = false;
                tool_checks.push((label.to_string(), false, format!("failed ({reason})")));
            }
        }
    }

    // Config health: source, ranges, glob validity.
    let config_healthy = config.validate().is_ok();
    if !config_healthy {
        healthy = false;
    }
    let config_summary = format!(
        "settle_ms={}ms allow_packages=[{}] deny_packages=[{}] confirm_keywords=[{}]",
        config.settle_ms,
        config.allow_packages.join(","),
        config.deny_packages.join(","),
        config.confirm_keywords.join(",")
    );

    // Device health: id + authorization state.
    let device_report = list_device_report(&config).await.unwrap_or_default();
    let daemon_status = check_daemon_status(&config, &device_report).await;

    if json {
        let mut devices_json = Vec::new();
        for d in &device_report {
            devices_json.push(json!({
                "device_id": d.device_id,
                "platform": d.platform,
                "state": d.state,
                "authorized": d.state == "device",
            }));
        }
        let daemon_json: Vec<_> = daemon_status
            .iter()
            .map(|d| {
                json!({
                    "device_id": d.device_id,
                    "reachable": d.reachable,
                    "has_ui_automation": d.has_ui_automation,
                    "detail": d.detail,
                })
            })
            .collect();
        let report = json!({
            "healthy": healthy,
            "config": {
                "source": config_source.map(|p| p.to_string_lossy().to_string()),
                "settle_ms": config.settle_ms,
                "allow_packages": config.allow_packages,
                "deny_packages": config.deny_packages,
                "confirm_keywords": config.confirm_keywords,
                "glob_valid": config_healthy,
            },
            "tools": tool_checks
                .iter()
                .map(|(name, ok, detail)| {
                    json!({ "name": name, "ok": ok, "detail": detail })
                })
                .collect::<Vec<_>>(),
            "devices": devices_json,
            "daemon": daemon_json,
        });
        println!(
            "{}",
            serde_json::to_string(&success_envelope(&report.to_string()))
                .expect("envelope serializes")
        );
        if healthy {
            return Ok(());
        }
        bail!("doctor: one or more checks failed")
    }

    let source_line = config_source
        .map(|p| format!(" (source: {})", p.display()))
        .unwrap_or_else(|| " (source: built-in defaults)".to_string());
    println!("config: ok{source_line}");
    println!("config: {config_summary}");
    println!(
        "config: glob validation {}",
        if config_healthy { "ok" } else { "failed" }
    );
    for (name, _ok, detail) in &tool_checks {
        println!("{name}: {detail}");
    }
    match device_report.len() {
        0 => println!("devices: none connected"),
        1 => println!("devices: 1 connected"),
        n => println!("devices: {n} connected"),
    }
    for d in &device_report {
        println!("  {} ({}): {}", d.device_id, d.platform, d.state);
    }
    for d in &daemon_status {
        let ui = match d.has_ui_automation {
            Some(true) => "available",
            Some(false) => "unavailable",
            None => "unknown",
        };
        println!(
            "  daemon {}: ui_automation: {} ({})",
            d.device_id,
            ui,
            if d.reachable {
                "reachable"
            } else {
                "unreachable"
            }
        );
    }
    if healthy {
        println!("doctor: healthy");
        Ok(())
    } else {
        bail!("doctor: one or more checks failed")
    }
}

fn parse_adb_version(text: &str) -> String {
    // `adb version` prints e.g. "Android Debug Bridge version 1.0.41\n...".
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Android Debug Bridge version ") {
            return rest.trim().to_string();
        }
    }
    "unknown".to_string()
}

struct DeviceHealth {
    device_id: String,
    platform: String,
    state: String,
}

async fn list_device_report(config: &Config) -> Option<Vec<DeviceHealth>> {
    let tools = ToolExecutor::new(config.clone());
    let result = tools.call("mobile_list_devices", json!({})).await?;
    if result.is_error {
        return None;
    }
    let text = result.content.iter().find_map(|c| match c {
        ToolContent::Text { text } => Some(text.as_str()),
        _ => None,
    })?;
    let devices: Vec<DeviceInfo> = serde_json::from_str(text).ok()?;
    Some(
        devices
            .into_iter()
            .map(|d| DeviceHealth {
                device_id: d.device_id,
                platform: format!("{:?}", d.platform),
                state: d.state,
            })
            .collect(),
    )
}

#[derive(Debug, Clone, serde::Serialize)]
struct DaemonHealth {
    device_id: String,
    reachable: bool,
    has_ui_automation: Option<bool>,
    detail: String,
}

async fn check_daemon_status(config: &Config, devices: &[DeviceHealth]) -> Vec<DaemonHealth> {
    let mut out = Vec::new();
    let client = match crate::driver::adb_client::AdbClient::from_host_port(
        &config.adb_host,
        config.adb_port,
    ) {
        Ok(c) => std::sync::Arc::new(c),
        Err(e) => {
            for d in devices.iter().filter(|d| d.platform == "Android") {
                out.push(DaemonHealth {
                    device_id: d.device_id.clone(),
                    reachable: false,
                    has_ui_automation: None,
                    detail: format!("adb socket unavailable: {e}"),
                });
            }
            return out;
        }
    };
    let daemon = crate::driver::android_daemon::DaemonManager::new(
        client,
        crate::driver::android_daemon::DaemonConfig {
            enabled: config.android_daemon,
            device_port: config.android_daemon_port,
            quiet_ms: config.android_daemon_quiet_ms,
            startup_timeout_ms: 1500,
        },
    );
    for d in devices
        .iter()
        .filter(|d| d.platform == "Android" && d.state == "device")
    {
        match daemon.ping_info(&d.device_id).await {
            Ok(resp) => out.push(DaemonHealth {
                device_id: d.device_id.clone(),
                reachable: true,
                has_ui_automation: resp.has_ui_automation,
                detail: "ok".to_string(),
            }),
            Err(e) => out.push(DaemonHealth {
                device_id: d.device_id.clone(),
                reachable: false,
                has_ui_automation: None,
                detail: format!("{e:#}"),
            }),
        }
    }
    out
}

fn check_tool(program: &str, args: &[&str]) -> Result<(), String> {
    match std::process::Command::new(program).args(args).output() {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(format!("exit status {}", out.status)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err("not found".to_string()),
        Err(e) => Err(e.to_string()),
    }
}

pub async fn cmd_devices(json: bool) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let result = call_tool(&tools, "mobile_list_devices", json!({})).await?;
    if json {
        if result.is_error {
            return fail_json(true, &error_text(&result));
        }
        return print_text(&result);
    }
    let text = result_text(&result)?;
    let devices: Vec<DeviceInfo> =
        serde_json::from_str(text).context("parsing mobile_list_devices output")?;
    println!("{}", render_devices_table(&devices));
    Ok(())
}

pub async fn cmd_completions(shell: Shell) -> Result<()> {
    print!("{}", super::completions::generate(shell));
    Ok(())
}

pub async fn cmd_swipe(
    device: Option<&str>,
    direction: SwipeDir,
    tree: bool,
    settle_ms: Option<u64>,
    json: bool,
) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolved_device(&tools, device, json).await?;
    let args = with_action_flags(
        json!({"device_id": device, "direction": direction.as_arg()}),
        tree,
        settle_ms,
    );
    let result = call_tool(&tools, "mobile_swipe_or_key", args).await?;
    emit_result(&result, json)
}

pub async fn cmd_key(
    device: Option<&str>,
    key: KeyName,
    tree: bool,
    settle_ms: Option<u64>,
    json: bool,
) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolved_device(&tools, device, json).await?;
    let args = with_action_flags(
        json!({"device_id": device, "key": key.as_arg()}),
        tree,
        settle_ms,
    );
    let result = call_tool(&tools, "mobile_swipe_or_key", args).await?;
    emit_result(&result, json)
}

pub async fn cmd_scroll_to(
    device: Option<&str>,
    text: Option<String>,
    resource_id: Option<String>,
    direction: SwipeDir,
    max_swipes: u32,
    settle_ms: Option<u64>,
    json: bool,
) -> Result<()> {
    if text.is_none() == resource_id.is_none() {
        return fail_json(json, "provide exactly one of --text or --resource-id");
    }
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolved_device(&tools, device, json).await?;
    let result = call_tool(
        &tools,
        "mobile_scroll_to",
        json!({
            "device_id": device,
            "text": text,
            "resource_id": resource_id,
            "direction": direction.as_arg(),
            "max_swipes": max_swipes.clamp(0, 15),
            "settle_ms": settle_ms,
        }),
    )
    .await?;
    emit_result(&result, json)
}

pub struct WaitForRequest {
    pub text: Option<String>,
    pub resource_id: Option<String>,
    pub state: WaitForState,
    pub timeout_ms: u64,
    pub poll_interval_ms: u64,
    pub no_tree: bool,
}

pub async fn cmd_wait_for(device: Option<&str>, request: WaitForRequest, json: bool) -> Result<()> {
    if request.text.is_none() == request.resource_id.is_none() {
        return fail_json(json, "provide exactly one of --text or --resource-id");
    }
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolved_device(&tools, device, json).await?;
    let result = call_tool(
        &tools,
        "mobile_wait_for",
        json!({
            "device_id": device,
            "text": request.text,
            "resource_id": request.resource_id,
            "state": request.state.as_arg(),
            "timeout_ms": request.timeout_ms.clamp(0, 30_000),
            "poll_interval_ms": request.poll_interval_ms.clamp(0, 60_000),
            "return_tree": !request.no_tree,
        }),
    )
    .await?;
    emit_result(&result, json)
}

pub struct BatchRequest {
    pub steps_json: Option<String>,
    pub step: Vec<String>,
    pub settle_ms: Option<u64>,
    pub dry_run: bool,
    pub confirm: bool,
    pub no_dry_run: bool,
    pub no_tree: bool,
    pub no_diff: bool,
}

fn load_batch_steps(request: &BatchRequest, json: bool) -> Result<Vec<Value>> {
    let mut steps = Vec::new();
    if let Some(source) = &request.steps_json {
        let raw = if source == "-" {
            let mut buffer = String::new();
            io::stdin()
                .read_to_string(&mut buffer)
                .context("failed to read steps from stdin")?;
            buffer
        } else {
            fs::read_to_string(source)
                .with_context(|| format!("failed to read steps from {source}"))?
        };
        let value: Value = serde_json::from_str(&raw)
            .with_context(|| format!("invalid steps JSON in {source}"))?;
        match value {
            Value::Array(items) => steps.extend(items),
            Value::Object(mut object) => match object.remove("steps") {
                Some(Value::Array(items)) => steps.extend(items),
                _ => {
                    fail_json(json, "steps JSON must contain a steps array")?;
                    unreachable!("fail_json always returns Err")
                }
            },
            _ => {
                fail_json(
                    json,
                    "steps JSON must be an array or an object with a steps array",
                )?;
                unreachable!("fail_json always returns Err")
            }
        }
    }
    for (index, inline) in request.step.iter().enumerate() {
        let step: Value = serde_json::from_str(inline)
            .with_context(|| format!("invalid --step #{index} JSON"))?;
        steps.push(step);
    }
    Ok(steps)
}

pub async fn cmd_batch(device: Option<&str>, request: BatchRequest, json: bool) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolved_device(&tools, device, json).await?;
    let steps = load_batch_steps(&request, json)?;
    let dry_run = if request.no_dry_run {
        Some(false)
    } else if request.dry_run {
        Some(true)
    } else {
        None
    };
    let result = call_tool(
        &tools,
        "mobile_batch_actions",
        json!({
            "device_id": device,
            "steps": steps,
            "settle_ms": request.settle_ms,
            "dry_run": dry_run,
            "confirm": request.confirm,
            "return_tree": !request.no_tree,
            "return_diff": !request.no_diff,
        }),
    )
    .await?;
    emit_result(&result, json)
}

pub async fn cmd_stats(json: bool) -> Result<()> {
    let stats = StatsStore::new().snapshot();
    if json {
        let output = serde_json::to_string(&stats).expect("stats serializes");
        println!(
            "{}",
            serde_json::to_string(&success_envelope(&output)).expect("envelope serializes")
        );
        return Ok(());
    }
    let mut lines = Vec::new();
    lines.push(format!("phonecut stats (schema v{})", stats.schema_version));
    lines.push(format!("raw bytes:      {}", stats.raw_bytes));
    lines.push(format!("pruned bytes:   {}", stats.pruned_bytes));
    lines.push(format!("tokens saved:   ~{}", stats.tokens_saved));
    lines.push(format!("average settle: {}ms", stats.settle_avg_ms));
    if let Some(secs) = stats.last_updated {
        lines.push(format!("last updated:   {secs} (unix seconds)"));
    } else {
        lines.push("last updated:   never".to_string());
    }
    if !stats.tool_counts.is_empty() {
        lines.push("tool calls:".to_string());
        for (name, count) in &stats.tool_counts {
            lines.push(format!("  {name}: {count}"));
        }
    } else {
        lines.push("tool calls:   (none)".to_string());
    }
    println!("{}", lines.join("\n"));
    Ok(())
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

pub async fn cmd_refs(command: RefsCmd, json: bool) -> Result<()> {
    let path = refs::cache_path()?;
    let store_result = refs::load_store(&path);
    let mut store = match store_result {
        Ok(store) => store,
        Err(err) => {
            if json {
                let message = format!("{err:#}");
                println!(
                    "{}",
                    serde_json::to_string(&super::output::error_envelope(&message))
                        .expect("error envelope serializes")
                );
                return Err(err);
            }
            return Err(err);
        }
    };
    match command {
        RefsCmd::List => {
            if json {
                let value = refs::list_json(&store, &path);
                println!(
                    "{}",
                    serde_json::to_string(&value).expect("list JSON serializes")
                );
            } else {
                println!("{}", refs::render_list(&store));
            }
        }
        RefsCmd::Clear { device } => {
            let cleared = refs::clear(&mut store, device.as_deref());
            if cleared > 0 {
                refs::save_store(&path, &store)?;
            }
            if json {
                let value = serde_json::json!({
                    "ok": true,
                    "cleared": cleared,
                    "device": device.as_deref().map(|id| id.to_string()),
                });
                println!(
                    "{}",
                    serde_json::to_string(&value).expect("clear JSON serializes")
                );
            } else if cleared > 0 {
                match device {
                    Some(id) => println!("cleared ref cache for {id}"),
                    None => println!("cleared ref cache"),
                }
            } else {
                println!("no cached refs");
            }
        }
    }
    Ok(())
}

pub async fn cmd_shell(device: Option<String>) -> Result<()> {
    super::shell::run(device).await
}

pub async fn cmd_tree(
    device: Option<&str>,
    include_non_interactive: bool,
    json: bool,
    show_refs: bool,
    diff: bool,
) -> Result<()> {
    let tools = ToolExecutor::with_snapshot_path(Config::from_env()?, refs::snapshot_path()?);
    let device = resolved_device(&tools, device, json).await?;
    let result = call_tool(
        &tools,
        "mobile_get_ui_tree",
        json!({
            "device_id": device,
            "include_non_interactive": include_non_interactive,
            "diff_only": diff,
        }),
    )
    .await?;
    if json {
        let text = match result_text(&result) {
            Ok(text) => text,
            Err(err) => return fail_json(true, &format!("{err:#}")),
        };
        let refs = tools.ref_cache().refs(&device);
        let value = serde_json::json!({
            "markdown": text,
            "refs": refs
                .iter()
                .map(|(id, rect)| {
                    vec![
                        *id as i64,
                        rect.x1 as i64,
                        rect.y1 as i64,
                        rect.x2 as i64,
                        rect.y2 as i64,
                    ]
                })
                .collect::<Vec<_>>(),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&value).expect("tree JSON serializes")
        );
    } else {
        print_text(&result)?;
        if show_refs {
            let refs = tools.ref_cache().refs(&device);
            println!();
            println!("{}", render_refs_summary(&refs));
        }
    }

    let path = refs::cache_path()?;
    let mut store = refs::load_store(&path)?;
    let cached = tools.ref_cache().refs(&device);
    store.insert(device.clone(), refs::refs_to_store(&device, &cached));
    refs::save_store(&path, &store)
}

/// Coordinate/long-press parity with MCP keeps the CLI handlers broad; the
/// extra args are all optional forwards into the MCP tool args.
#[allow(clippy::too_many_arguments)]
pub async fn cmd_tap(
    device: Option<&str>,
    ref_id: u32,
    x: Option<i32>,
    y: Option<i32>,
    long_press: bool,
    tree: bool,
    settle_ms: Option<u64>,
    json: bool,
) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolved_device(&tools, device, json).await?;
    let mut args = json!({"device_id": device, "ref_id": ref_id, "long_press": long_press});
    if let (Some(x), Some(y)) = (x, y) {
        args["x"] = json!(x);
        args["y"] = json!(y);
    }
    let path = refs::cache_path()?;
    let store = refs::load_store(&path)?;
    let refs = match refs::store_to_refs(&device, &store) {
        Some(refs) if !refs.is_empty() => refs,
        _ => {
            return fail_json(
                json,
                &format!("no cached refs for {device}; run `phonecut tree` first"),
            )
        }
    };
    tools.load_refs(&device, &refs);
    let args = with_action_flags(args, tree, settle_ms);
    let result = call_tool(&tools, "mobile_tap", args).await?;
    emit_result(&result, json)
}

/// Coordinate/long-press parity with MCP keeps the CLI handlers broad; the
/// extra args are all optional forwards into the MCP tool args.
#[allow(clippy::too_many_arguments)]
pub async fn cmd_type(
    device: Option<&str>,
    ref_id: u32,
    text: &str,
    x: Option<i32>,
    y: Option<i32>,
    submit: bool,
    tree: bool,
    settle_ms: Option<u64>,
    json: bool,
) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolved_device(&tools, device, json).await?;
    let mut args = json!({"device_id": device, "ref_id": ref_id, "text": text, "submit": submit});
    if let (Some(x), Some(y)) = (x, y) {
        args["x"] = json!(x);
        args["y"] = json!(y);
    }
    let path = refs::cache_path()?;
    let store = refs::load_store(&path)?;
    let refs = match refs::store_to_refs(&device, &store) {
        Some(refs) if !refs.is_empty() => refs,
        _ => {
            return fail_json(
                json,
                &format!("no cached refs for {device}; run `phonecut tree` first"),
            )
        }
    };
    tools.load_refs(&device, &refs);
    let args = with_action_flags(args, tree, settle_ms);
    let result = call_tool(&tools, "mobile_input_text", args).await?;
    emit_result(&result, json)
}

pub async fn cmd_app(device: Option<&str>, action: AppActionCmd, json: bool) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolved_device(&tools, device, json).await?;
    let (tool, args) = match action {
        AppActionCmd::Launch { target } => (
            "mobile_app_control",
            json!({"device_id": device, "action": "launch", "target": target}),
        ),
        AppActionCmd::Stop { target } => (
            "mobile_app_control",
            json!({"device_id": device, "action": "stop", "target": target}),
        ),
        AppActionCmd::Clear { target } => (
            "mobile_app_control",
            json!({"device_id": device, "action": "clear_data", "target": target}),
        ),
        AppActionCmd::Deeplink { target } => (
            "mobile_app_control",
            json!({"device_id": device, "action": "open_deeplink", "target": target}),
        ),
        AppActionCmd::StayAwake { state } => (
            "mobile_stay_awake",
            json!({"device_id": device, "enabled": state == OnOff::On}),
        ),
    };
    let result = call_tool(&tools, tool, args).await?;
    emit_result(&result, json)
}

pub async fn cmd_install_apk(
    device: Option<&str>,
    path: &std::path::Path,
    replace: bool,
    json: bool,
) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolved_device(&tools, device, json).await?;
    let args = json!({"device_id": device, "local_path": path, "replace": replace});
    let result = call_tool(&tools, "mobile_install_apk", args).await?;
    emit_result(&result, json)
}

pub async fn cmd_uninstall_apk(device: Option<&str>, package: &str, json: bool) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolved_device(&tools, device, json).await?;
    let args = json!({"device_id": device, "package": package});
    let result = call_tool(&tools, "mobile_uninstall_apk", args).await?;
    emit_result(&result, json)
}

pub async fn cmd_screenshot(
    device: Option<&str>,
    output: Option<PathBuf>,
    max_dimension: u32,
    annotate_refs: bool,
    json: bool,
) -> Result<()> {
    reject_json_for_binary(json, "screenshot")?;
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolved_device(&tools, device, json).await?;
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

pub async fn cmd_frames(
    device: Option<&str>,
    seconds: u32,
    fps: u32,
    output: Option<PathBuf>,
    max_dimension: u32,
    json: bool,
) -> Result<()> {
    reject_json_for_binary(json, "frames")?;
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolved_device(&tools, device, json).await?;
    let result = call_tool(
        &tools,
        "mobile_capture_frames",
        json!({
            "device_id": device,
            "duration_seconds": seconds,
            "fps": fps,
            "max_dimension": max_dimension,
        }),
    )
    .await?;
    if result.is_error {
        bail!("{}", error_text(&result));
    }
    let dir = output.unwrap_or_else(|| PathBuf::from("frames"));
    fs::create_dir_all(&dir)
        .with_context(|| format!("creating frames directory {}", dir.display()))?;
    let mut written = 0_usize;
    for content in &result.content {
        let ToolContent::Image { data, mime_type } = content else {
            continue;
        };
        if mime_type != "image/png" {
            continue;
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .context("decoding frame PNG")?;
        written += 1;
        let path = dir.join(format!("frame_{written:03}.png"));
        fs::write(&path, bytes).with_context(|| format!("writing frame to {}", path.display()))?;
        println!("saved: {}", path.display());
    }
    if written == 0 {
        bail!("frames capture did not return any PNG frames");
    }
    Ok(())
}

pub async fn cmd_logs(
    device: Option<&str>,
    package: Option<&str>,
    level: &str,
    tail: usize,
    json: bool,
) -> Result<()> {
    let tools = ToolExecutor::new(Config::from_env()?);
    let device = resolved_device(&tools, device, json).await?;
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
    emit_result(&result, json)
}

fn with_action_flags(mut args: Value, tree: bool, settle_ms: Option<u64>) -> Value {
    if tree {
        args["return_tree"] = json!(true);
    }
    if let Some(ms) = settle_ms {
        args["settle_ms"] = json!(ms);
    }
    args
}

async fn call_tool(tools: &ToolExecutor, name: &str, args: Value) -> Result<ToolResult> {
    tools
        .call(name, args)
        .await
        .ok_or_else(|| anyhow!("unknown tool: {name}"))
}

fn resolve_error_envelope(err: &crate::driver::ResolutionError) -> serde_json::Value {
    match &err.onboarding {
        Some(onboarding) => serde_json::json!({
            "ok": false,
            "error": err.message,
            "onboarding": onboarding,
        }),
        None => error_envelope(&err.message),
    }
}

async fn resolved_device(tools: &ToolExecutor, device: Option<&str>, json: bool) -> Result<String> {
    match tools.resolve_device(device).await {
        Ok(device) => Ok(device),
        Err(err) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string(&resolve_error_envelope(&err))
                        .expect("envelope serializes")
                );
            }
            bail!("{}", err.text())
        }
    }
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
    use super::resolve_error_envelope;

    #[test]
    fn cli_resolve_error_json_includes_onboarding() {
        let err = crate::driver::resolve_devices(vec![], None).unwrap_err();
        let envelope = resolve_error_envelope(&err);
        assert_eq!(envelope["ok"], false);
        assert!(envelope["onboarding"]["steps"].is_array());
        assert!(envelope["onboarding"]["steps"].as_array().unwrap().len() >= 2);
    }
}
