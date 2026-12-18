pub mod commands;
pub mod completions;
pub mod config_cmd;
pub mod output;
pub mod refs;
pub mod shell;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(name = "phonecut", version = env!("CARGO_PKG_VERSION"))]
struct Cli {
    /// Device/simulator id; auto-selects when exactly one is connected.
    #[arg(long, global = true, value_name = "ID")]
    device: Option<String>,
    /// Emit machine-readable JSON output where supported.
    #[arg(long, global = true)]
    json: bool,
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
    Swipe {
        #[arg(value_enum)]
        direction: SwipeDir,
    },
    Key {
        #[arg(value_enum)]
        key: KeyName,
    },
    Config {
        #[command(subcommand)]
        command: ConfigCmd,
    },
    Refs {
        #[command(subcommand)]
        command: RefsCmd,
    },
    Shell {
        #[arg(long)]
        device: Option<String>,
    },
    Tree {
        #[arg(long)]
        include_non_interactive: bool,
        #[arg(long)]
        refs: bool,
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
    Frames {
        /// Seconds to capture.
        #[arg(long, default_value_t = 3)]
        seconds: u32,
        /// Frames per second (clamped to 1-10).
        #[arg(long, default_value_t = 2)]
        fps: u32,
        /// Directory for frame_XXX.png files (default: ./frames).
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long, default_value_t = 1024)]
        max_dimension: u32,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum OnOff {
    On,
    Off,
}

#[derive(Debug, Clone, PartialEq, Subcommand)]
pub enum AppActionCmd {
    Launch { target: String },
    Stop { target: String },
    Clear { target: String },
    Deeplink { target: String },
    StayAwake { state: OnOff },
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

#[derive(Debug, Clone, Copy, PartialEq, clap::ValueEnum)]
pub enum SwipeDir {
    Up,
    Down,
    Left,
    Right,
}

impl SwipeDir {
    pub fn as_arg(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, clap::ValueEnum)]
pub enum KeyName {
    Back,
    Home,
    Enter,
}

impl KeyName {
    pub fn as_arg(self) -> &'static str {
        match self {
            Self::Back => "back",
            Self::Home => "home",
            Self::Enter => "enter",
        }
    }
}

#[derive(Debug, PartialEq, Subcommand)]
pub enum ConfigCmd {
    Show,
    Validate,
}

#[derive(Debug, PartialEq, Subcommand)]
pub enum RefsCmd {
    List,
    Clear {
        #[arg(long)]
        device: Option<String>,
    },
}

pub async fn run() -> Result<()> {
    let Cli {
        device,
        json,
        command,
    } = Cli::parse();
    match command {
        Commands::Serve => commands::cmd_serve().await,
        Commands::Install => commands::cmd_install(),
        Commands::Doctor => commands::cmd_doctor().await,
        Commands::Devices => commands::cmd_devices(json).await,
        Commands::Completions { shell } => commands::cmd_completions(shell).await,
        Commands::Swipe { direction } => {
            commands::cmd_swipe(device.as_deref(), direction, json).await
        }
        Commands::Key { key } => commands::cmd_key(device.as_deref(), key, json).await,
        Commands::Config { command } => commands::cmd_config(command).await,
        Commands::Refs { command } => commands::cmd_refs(command, json).await,
        Commands::Shell { device } => commands::cmd_shell(device).await,
        Commands::Tree {
            include_non_interactive,
            refs,
        } => commands::cmd_tree(device.as_deref(), include_non_interactive, json, refs).await,
        Commands::Tap { ref_id } => commands::cmd_tap(device.as_deref(), ref_id, json).await,
        Commands::Type {
            ref_id,
            text,
            submit,
        } => commands::cmd_type(device.as_deref(), ref_id, &text, submit, json).await,
        Commands::App { action } => commands::cmd_app(device.as_deref(), action, json).await,
        Commands::Screenshot {
            output,
            max_dimension,
            no_annotate,
        } => {
            commands::cmd_screenshot(device.as_deref(), output, max_dimension, !no_annotate, json)
                .await
        }
        Commands::Frames {
            seconds,
            fps,
            output,
            max_dimension,
        } => {
            commands::cmd_frames(device.as_deref(), seconds, fps, output, max_dimension, json).await
        }
        Commands::Logs {
            package,
            level,
            tail,
        } => commands::cmd_logs(device.as_deref(), package.as_deref(), &level, tail, json).await,
    }
}

#[cfg(test)]
mod tests {
    use super::{AppActionCmd, Cli, Commands, ConfigCmd, KeyName, OnOff, RefsCmd, Shell, SwipeDir};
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
                include_non_interactive: false,
                refs: false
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
            Cli::try_parse_from(["phonecut", "app", "stay-awake", "on"])
                .unwrap()
                .command,
            Commands::App {
                action: AppActionCmd::StayAwake { state: OnOff::On }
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
            Cli::try_parse_from(["phonecut", "frames", "--seconds", "2", "--fps", "4"])
                .unwrap()
                .command,
            Commands::Frames {
                seconds: 2,
                fps: 4,
                output: None,
                max_dimension: 1024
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

    #[test]
    fn cli_parses_swipe_and_key() {
        assert_eq!(
            Cli::try_parse_from(["phonecut", "swipe", "up"])
                .unwrap()
                .command,
            Commands::Swipe {
                direction: SwipeDir::Up
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "key", "back"])
                .unwrap()
                .command,
            Commands::Key { key: KeyName::Back }
        );
    }

    #[test]
    fn swipe_and_key_map_to_tool_arguments() {
        assert_eq!(SwipeDir::Up.as_arg(), "up");
        assert_eq!(SwipeDir::Down.as_arg(), "down");
        assert_eq!(SwipeDir::Left.as_arg(), "left");
        assert_eq!(SwipeDir::Right.as_arg(), "right");
        assert_eq!(KeyName::Back.as_arg(), "back");
        assert_eq!(KeyName::Home.as_arg(), "home");
        assert_eq!(KeyName::Enter.as_arg(), "enter");
    }

    #[test]
    fn cli_parses_refs_subcommands() {
        assert_eq!(
            Cli::try_parse_from(["phonecut", "refs", "list"])
                .unwrap()
                .command,
            Commands::Refs {
                command: RefsCmd::List
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "refs", "clear", "--device", "emulator-5554"])
                .unwrap()
                .command,
            Commands::Refs {
                command: RefsCmd::Clear {
                    device: Some("emulator-5554".to_string())
                }
            }
        );
    }

    #[test]
    fn cli_parses_json_flag_before_and_after() {
        assert!(
            Cli::try_parse_from(["phonecut", "--json", "devices"])
                .unwrap()
                .json
        );
        assert!(
            Cli::try_parse_from(["phonecut", "devices", "--json"])
                .unwrap()
                .json
        );
    }

    #[test]
    fn cli_parses_tree_refs_flag() {
        assert_eq!(
            Cli::try_parse_from(["phonecut", "tree", "--refs"])
                .unwrap()
                .command,
            Commands::Tree {
                include_non_interactive: false,
                refs: true
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "tree"]).unwrap().command,
            Commands::Tree {
                include_non_interactive: false,
                refs: false
            }
        );
    }

    #[test]
    fn cli_parses_shell_command() {
        assert_eq!(
            Cli::try_parse_from(["phonecut", "shell"]).unwrap().command,
            Commands::Shell { device: None }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "shell", "--device", "emulator-5554"])
                .unwrap()
                .command,
            Commands::Shell {
                device: Some("emulator-5554".to_string())
            }
        );
    }

    #[test]
    fn cli_parses_config_subcommands() {
        assert_eq!(
            Cli::try_parse_from(["phonecut", "config", "show"])
                .unwrap()
                .command,
            Commands::Config {
                command: ConfigCmd::Show
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "config", "validate"])
                .unwrap()
                .command,
            Commands::Config {
                command: ConfigCmd::Validate
            }
        );
    }
}
