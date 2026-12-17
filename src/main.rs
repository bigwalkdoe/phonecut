use anyhow::{anyhow, Context, Result};
use clap::{Parser, Subcommand};
use phonecut::config::Config;
use phonecut::driver::DeviceInfo;
use phonecut::mcp::tools::Tools;
use serde_json::json;
use std::path::PathBuf;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "phonecut")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, PartialEq, Subcommand)]
enum Commands {
    Serve,
    Install,
    Doctor,
}

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("error: {err:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Serve => cmd_serve().await,
        Commands::Install => cmd_install(),
        Commands::Doctor => cmd_doctor().await,
    }
}

fn init_tracing() {
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")))
        .try_init();
}

async fn cmd_serve() -> Result<()> {
    init_tracing();
    let config = Config::load()?;
    let tools = Tools::new(config);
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
    let config = Config::load()?;
    println!("config: ok");

    for (label, program, args) in [
        ("adb", "adb", &["version"][..]),
        ("simctl", "xcrun", &["simctl", "help"][..]),
        ("idb", "idb", &["--version"][..]),
    ] {
        match check_tool(program, args) {
            Ok(()) => println!("{label}: ok"),
            Err(reason) => println!("{label}: failed ({reason})"),
        }
    }

    let devices_line = match list_device_count(config).await {
        Some(n) => format!("devices: {n} connected"),
        None => "devices: unavailable".to_string(),
    };
    println!("{devices_line}");
    Ok(())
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
    let tools = Tools::new(config);
    let result = tools.call("mobile_list_devices", json!({})).await?;
    if result.is_error {
        return None;
    }
    let text = result.content.iter().find_map(|c| match c {
        phonecut::mcp::tools::ToolContent::Text { text } => Some(text.as_str()),
        _ => None,
    })?;
    let devices: Vec<DeviceInfo> = serde_json::from_str(text).ok()?;
    Some(devices.len())
}

fn home_dir() -> Result<PathBuf> {
    if let Some(home) = std::env::var_os("HOME") {
        if !home.is_empty() {
            return Ok(PathBuf::from(home));
        }
    }
    dirs::home_dir().ok_or_else(|| anyhow!("cannot determine home directory; set HOME"))
}

#[cfg(test)]
mod tests {
    use super::{Cli, Commands};
    use clap::Parser;

    #[test]
    fn cli_parses_all_subcommands() {
        assert_eq!(
            Cli::try_parse_from(["phonecut", "serve"]).unwrap().command,
            Commands::Serve
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "install"]).unwrap().command,
            Commands::Install
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "doctor"]).unwrap().command,
            Commands::Doctor
        );
    }

    #[test]
    fn cli_rejects_unknown_subcommand() {
        assert!(Cli::try_parse_from(["phonecut", "bogus"]).is_err());
    }
}
