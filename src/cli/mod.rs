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
    /// Install an APK on a device.
    InstallApk {
        /// Path to the APK on the host.
        path: PathBuf,
        /// Target device id (resolved via onboarding if omitted).
        #[arg(long)]
        device: Option<String>,
        /// Reinstall over an existing installation.
        #[arg(long)]
        replace: bool,
    },
    /// Uninstall a package from a device.
    UninstallApk {
        /// Package name to uninstall.
        package: String,
        /// Target device id (resolved via onboarding if omitted).
        #[arg(long)]
        device: Option<String>,
    },
    Doctor,
    Devices,
    Completions {
        shell: Shell,
    },
    Swipe {
        #[arg(value_enum)]
        direction: SwipeDir,
        /// Append the fresh UI tree after the swipe.
        #[arg(long)]
        tree: bool,
        /// Per-action settle delay in milliseconds (default 350, clamped 0..=5000).
        #[arg(long)]
        settle_ms: Option<u64>,
    },
    Key {
        #[arg(value_enum)]
        key: KeyName,
        /// Append the fresh UI tree after the key press.
        #[arg(long)]
        tree: bool,
        /// Per-action settle delay in milliseconds (default 350, clamped 0..=5000).
        #[arg(long)]
        settle_ms: Option<u64>,
    },
    #[command(name = "scroll-to")]
    ScrollTo {
        /// Text to find (case-insensitive exact match).
        #[arg(long)]
        text: Option<String>,
        /// Resource id to find (exact match).
        #[arg(long)]
        resource_id: Option<String>,
        /// Direction to swipe when the target is not visible.
        #[arg(value_enum, default_value = "down")]
        direction: SwipeDir,
        /// Maximum swipes before giving up (default 5, max 15).
        #[arg(long, default_value_t = 5)]
        max_swipes: u32,
        /// Settle delay after each swipe in milliseconds.
        #[arg(long)]
        settle_ms: Option<u64>,
    },
    #[command(name = "wait-for")]
    WaitFor {
        /// Text to wait for (case-insensitive substring).
        #[arg(long)]
        text: Option<String>,
        /// Resource id to wait for (exact match).
        #[arg(long)]
        resource_id: Option<String>,
        /// Wait until visible (default) or gone.
        #[arg(long, value_enum, default_value = "visible")]
        state: WaitForState,
        /// Maximum wait in milliseconds (default 5000, max 30000).
        #[arg(long, default_value_t = 5000)]
        timeout_ms: u64,
        /// Poll interval in milliseconds (default 250).
        #[arg(long, default_value_t = 250)]
        poll_interval_ms: u64,
        /// Do not append the final tree.
        #[arg(long)]
        no_tree: bool,
    },
    #[command(name = "batch")]
    Batch {
        /// JSON file (or "-" for stdin) with {"steps":[...]} or a steps array.
        #[arg(long)]
        steps_json: Option<String>,
        /// Inline JSON step object; repeatable and appended to --steps-json.
        #[arg(long = "step", value_name = "JSON")]
        step: Vec<String>,
        /// Default settle delay for non-wait steps (default 350, clamped 0..=5000).
        #[arg(long)]
        settle_ms: Option<u64>,
        /// Preview without executing; report planned/blocked steps.
        #[arg(long)]
        dry_run: bool,
        /// Execute even when a destructive-action rule would block a tap.
        #[arg(long)]
        confirm: bool,
        /// Override `dry_run` in config and execute.
        #[arg(long)]
        no_dry_run: bool,
        /// Omit the final tree from the output.
        #[arg(long)]
        no_tree: bool,
        /// Omit the diff against the pre-batch tree.
        #[arg(long)]
        no_diff: bool,
    },
    Config {
        #[command(subcommand)]
        command: ConfigCmd,
    },
    Stats,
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
        /// Print only nodes changed since the previous tree for this device.
        #[arg(long)]
        diff: bool,
    },
    Tap {
        ref_id: u32,
        /// Coordinate tap (takes precedence over ref_id when both are given).
        #[arg(long)]
        x: Option<i32>,
        /// Coordinate tap (takes precedence over ref_id when both are given).
        #[arg(long)]
        y: Option<i32>,
        /// Long press instead of a quick tap.
        #[arg(long)]
        long_press: bool,
        /// Append the fresh UI tree after the tap.
        #[arg(long)]
        tree: bool,
        /// Per-action settle delay in milliseconds (default 350, clamped 0..=5000).
        #[arg(long)]
        settle_ms: Option<u64>,
    },
    #[command(name = "type")]
    Type {
        ref_id: u32,
        text: String,
        /// Coordinate tap to focus before typing (takes precedence over ref_id).
        #[arg(long)]
        x: Option<i32>,
        /// Coordinate tap to focus before typing (takes precedence over ref_id).
        #[arg(long)]
        y: Option<i32>,
        #[arg(long)]
        submit: bool,
        /// Append the fresh UI tree after typing.
        #[arg(long)]
        tree: bool,
        /// Per-action settle delay in milliseconds (default 350, clamped 0..=5000).
        #[arg(long)]
        settle_ms: Option<u64>,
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
pub enum WaitForState {
    Visible,
    Gone,
}

impl WaitForState {
    pub fn as_arg(self) -> &'static str {
        match self {
            Self::Visible => "visible",
            Self::Gone => "gone",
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
        Commands::InstallApk {
            path,
            device,
            replace,
        } => commands::cmd_install_apk(device.as_deref(), &path, replace, json).await,
        Commands::UninstallApk { package, device } => {
            commands::cmd_uninstall_apk(device.as_deref(), &package, json).await
        }
        Commands::Doctor => commands::cmd_doctor(json).await,
        Commands::Devices => commands::cmd_devices(json).await,
        Commands::Completions { shell } => commands::cmd_completions(shell).await,
        Commands::Swipe {
            direction,
            tree,
            settle_ms,
        } => commands::cmd_swipe(device.as_deref(), direction, tree, settle_ms, json).await,
        Commands::Key {
            key,
            tree,
            settle_ms,
        } => commands::cmd_key(device.as_deref(), key, tree, settle_ms, json).await,
        Commands::ScrollTo {
            text,
            resource_id,
            direction,
            max_swipes,
            settle_ms,
        } => {
            commands::cmd_scroll_to(
                device.as_deref(),
                text,
                resource_id,
                direction,
                max_swipes,
                settle_ms,
                json,
            )
            .await
        }
        Commands::WaitFor {
            text,
            resource_id,
            state,
            timeout_ms,
            poll_interval_ms,
            no_tree,
        } => {
            commands::cmd_wait_for(
                device.as_deref(),
                commands::WaitForRequest {
                    text,
                    resource_id,
                    state,
                    timeout_ms,
                    poll_interval_ms,
                    no_tree,
                },
                json,
            )
            .await
        }
        Commands::Batch {
            steps_json,
            step,
            settle_ms,
            dry_run,
            confirm,
            no_dry_run,
            no_tree,
            no_diff,
        } => {
            commands::cmd_batch(
                device.as_deref(),
                commands::BatchRequest {
                    steps_json,
                    step,
                    settle_ms,
                    dry_run,
                    confirm,
                    no_dry_run,
                    no_tree,
                    no_diff,
                },
                json,
            )
            .await
        }
        Commands::Config { command } => commands::cmd_config(command).await,
        Commands::Stats => commands::cmd_stats(json).await,
        Commands::Refs { command } => commands::cmd_refs(command, json).await,
        Commands::Shell { device } => commands::cmd_shell(device).await,
        Commands::Tree {
            include_non_interactive,
            refs,
            diff,
        } => commands::cmd_tree(device.as_deref(), include_non_interactive, json, refs, diff).await,
        Commands::Tap {
            ref_id,
            x,
            y,
            long_press,
            tree,
            settle_ms,
        } => {
            commands::cmd_tap(
                device.as_deref(),
                ref_id,
                x,
                y,
                long_press,
                tree,
                settle_ms,
                json,
            )
            .await
        }
        Commands::Type {
            ref_id,
            text,
            x,
            y,
            submit,
            tree,
            settle_ms,
        } => {
            commands::cmd_type(
                device.as_deref(),
                ref_id,
                &text,
                x,
                y,
                submit,
                tree,
                settle_ms,
                json,
            )
            .await
        }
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
    use super::{
        AppActionCmd, Cli, Commands, ConfigCmd, KeyName, OnOff, RefsCmd, Shell, SwipeDir,
        WaitForState,
    };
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
                refs: false,
                diff: false
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "tap", "3"])
                .unwrap()
                .command,
            Commands::Tap {
                ref_id: 3,
                x: None,
                y: None,
                long_press: false,
                tree: false,
                settle_ms: None
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "type", "3", "hello", "--submit"])
                .unwrap()
                .command,
            Commands::Type {
                ref_id: 3,
                text: "hello".to_string(),
                x: None,
                y: None,
                submit: true,
                tree: false,
                settle_ms: None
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
                direction: SwipeDir::Up,
                tree: false,
                settle_ms: None
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "key", "back"])
                .unwrap()
                .command,
            Commands::Key {
                key: KeyName::Back,
                tree: false,
                settle_ms: None
            }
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
    fn cli_parses_tree_refs_and_diff_flags() {
        assert_eq!(
            Cli::try_parse_from(["phonecut", "tree", "--refs"])
                .unwrap()
                .command,
            Commands::Tree {
                include_non_interactive: false,
                refs: true,
                diff: false
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "tree", "--diff"])
                .unwrap()
                .command,
            Commands::Tree {
                include_non_interactive: false,
                refs: false,
                diff: true
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "tree"]).unwrap().command,
            Commands::Tree {
                include_non_interactive: false,
                refs: false,
                diff: false
            }
        );
    }

    #[test]
    fn cli_parses_action_tree_and_settle_flags() {
        assert_eq!(
            Cli::try_parse_from(["phonecut", "tap", "3", "--tree", "--settle-ms", "100"])
                .unwrap()
                .command,
            Commands::Tap {
                ref_id: 3,
                x: None,
                y: None,
                long_press: false,
                tree: true,
                settle_ms: Some(100)
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "type", "3", "hi", "--tree", "--settle-ms", "0"])
                .unwrap()
                .command,
            Commands::Type {
                ref_id: 3,
                text: "hi".to_string(),
                x: None,
                y: None,
                submit: false,
                tree: true,
                settle_ms: Some(0)
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "swipe", "up", "--tree"])
                .unwrap()
                .command,
            Commands::Swipe {
                direction: SwipeDir::Up,
                tree: true,
                settle_ms: None
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "key", "back", "--settle-ms", "250"])
                .unwrap()
                .command,
            Commands::Key {
                key: KeyName::Back,
                tree: false,
                settle_ms: Some(250)
            }
        );
    }

    #[test]
    fn cli_parses_install_apk() {
        assert_eq!(
            Cli::try_parse_from(["phonecut", "install-apk", "app.apk", "--replace"])
                .unwrap()
                .command,
            Commands::InstallApk {
                path: PathBuf::from("app.apk"),
                device: None,
                replace: true,
            }
        );
        assert_eq!(
            Cli::try_parse_from([
                "phonecut",
                "install-apk",
                "app.apk",
                "--device",
                "emulator-5554"
            ])
            .unwrap()
            .command,
            Commands::InstallApk {
                path: PathBuf::from("app.apk"),
                device: Some("emulator-5554".to_string()),
                replace: false,
            }
        );
    }

    #[test]
    fn cli_parses_uninstall_apk() {
        assert_eq!(
            Cli::try_parse_from(["phonecut", "uninstall-apk", "com.example.app"])
                .unwrap()
                .command,
            Commands::UninstallApk {
                package: "com.example.app".to_string(),
                device: None,
            }
        );
        assert_eq!(
            Cli::try_parse_from([
                "phonecut",
                "uninstall-apk",
                "com.example.app",
                "--device",
                "emulator-5554"
            ])
            .unwrap()
            .command,
            Commands::UninstallApk {
                package: "com.example.app".to_string(),
                device: Some("emulator-5554".to_string()),
            }
        );
    }

    #[test]
    fn cli_parses_tap_and_type_with_coordinates() {
        assert_eq!(
            Cli::try_parse_from([
                "phonecut",
                "tap",
                "3",
                "--x",
                "100",
                "--y",
                "200",
                "--long-press"
            ])
            .unwrap()
            .command,
            Commands::Tap {
                ref_id: 3,
                x: Some(100),
                y: Some(200),
                long_press: true,
                tree: false,
                settle_ms: None,
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "tap", "3", "--x", "100", "--y", "200"])
                .unwrap()
                .command,
            Commands::Tap {
                ref_id: 3,
                x: Some(100),
                y: Some(200),
                long_press: false,
                tree: false,
                settle_ms: None,
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "type", "3", "hello", "--x", "50", "--y", "75"])
                .unwrap()
                .command,
            Commands::Type {
                ref_id: 3,
                text: "hello".to_string(),
                x: Some(50),
                y: Some(75),
                submit: false,
                tree: false,
                settle_ms: None,
            }
        );
    }

    #[test]
    fn cli_parses_scroll_to() {
        assert_eq!(
            Cli::try_parse_from([
                "phonecut",
                "scroll-to",
                "--text",
                "Save",
                "--max-swipes",
                "3",
                "--settle-ms",
                "0"
            ])
            .unwrap()
            .command,
            Commands::ScrollTo {
                text: Some("Save".to_string()),
                resource_id: None,
                direction: SwipeDir::Down,
                max_swipes: 3,
                settle_ms: Some(0)
            }
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "scroll-to", "--resource-id", "com.example:save"])
                .unwrap()
                .command,
            Commands::ScrollTo {
                text: None,
                resource_id: Some("com.example:save".to_string()),
                direction: SwipeDir::Down,
                max_swipes: 5,
                settle_ms: None
            }
        );
    }

    #[test]
    fn cli_parses_wait_for() {
        assert_eq!(
            Cli::try_parse_from([
                "phonecut",
                "wait-for",
                "--text",
                "Save",
                "--timeout-ms",
                "1000",
                "--poll-interval-ms",
                "50"
            ])
            .unwrap()
            .command,
            Commands::WaitFor {
                text: Some("Save".to_string()),
                resource_id: None,
                state: WaitForState::Visible,
                timeout_ms: 1000,
                poll_interval_ms: 50,
                no_tree: false
            }
        );
        assert_eq!(
            Cli::try_parse_from([
                "phonecut",
                "wait-for",
                "--resource-id",
                "com.example:save",
                "--state",
                "gone",
                "--no-tree"
            ])
            .unwrap()
            .command,
            Commands::WaitFor {
                text: None,
                resource_id: Some("com.example:save".to_string()),
                state: WaitForState::Gone,
                timeout_ms: 5000,
                poll_interval_ms: 250,
                no_tree: true
            }
        );
    }

    #[test]
    fn cli_parses_batch() {
        assert_eq!(
            Cli::try_parse_from([
                "phonecut",
                "batch",
                "--steps-json",
                "steps.json",
                "--step",
                r#"{"action":"tap","ref_id":1}"#,
                "--settle-ms",
                "0",
                "--dry-run",
                "--confirm",
                "--no-diff",
            ])
            .unwrap()
            .command,
            Commands::Batch {
                steps_json: Some("steps.json".to_string()),
                step: vec![r#"{"action":"tap","ref_id":1}"#.to_string()],
                settle_ms: Some(0),
                dry_run: true,
                confirm: true,
                no_dry_run: false,
                no_tree: false,
                no_diff: true,
            }
        );
    }

    #[test]
    fn cli_parses_stats() {
        assert_eq!(
            Cli::try_parse_from(["phonecut", "stats"]).unwrap().command,
            Commands::Stats
        );
        assert_eq!(
            Cli::try_parse_from(["phonecut", "stats", "--json"])
                .unwrap()
                .command,
            Commands::Stats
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
