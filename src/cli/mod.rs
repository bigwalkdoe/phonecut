pub mod commands;
pub mod completions;
pub mod output;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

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
    Completions {
        shell: Shell,
    },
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
pub enum AppActionCmd {
    Launch { target: String },
    Stop { target: String },
    Clear { target: String },
    Deeplink { target: String },
}

#[derive(Debug, Clone, Copy, PartialEq, clap::ValueEnum)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
    #[value(name = "powershell")]
    PowerShell,
    Elvish,
}

pub async fn run() -> Result<()> {
    let Cli { device, command } = Cli::parse();
    match command {
        Commands::Serve => commands::cmd_serve().await,
        Commands::Install => commands::cmd_install(),
        Commands::Doctor => commands::cmd_doctor().await,
        Commands::Devices => commands::cmd_devices().await,
        Commands::Completions { shell } => commands::cmd_completions(shell).await,
        Commands::Tree {
            include_non_interactive,
        } => commands::cmd_tree(device.as_deref(), include_non_interactive).await,
        Commands::Tap { ref_id } => commands::cmd_tap(device.as_deref(), ref_id).await,
        Commands::Type {
            ref_id,
            text,
            submit,
        } => commands::cmd_type(device.as_deref(), ref_id, &text, submit).await,
        Commands::App { action } => commands::cmd_app(device.as_deref(), action).await,
        Commands::Screenshot {
            output,
            max_dimension,
            no_annotate,
        } => commands::cmd_screenshot(device.as_deref(), output, max_dimension, !no_annotate).await,
        Commands::Logs {
            package,
            level,
            tail,
        } => commands::cmd_logs(device.as_deref(), package.as_deref(), &level, tail).await,
    }
}

#[cfg(test)]
mod tests {
    use super::{AppActionCmd, Cli, Commands, Shell};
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

    #[test]
    fn cli_parses_completions_shell() {
        assert_eq!(
            Cli::try_parse_from(["phonecut", "completions", "bash"])
                .unwrap()
                .command,
            Commands::Completions { shell: Shell::Bash }
        );
    }
}
