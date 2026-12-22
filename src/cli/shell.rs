use std::path::PathBuf;

use super::commands;
use super::{AppActionCmd, KeyName, OnOff, RefsCmd, SwipeDir};
use anyhow::Result;
use rustyline::completion::{Completer, Pair};
use rustyline::error::ReadlineError;
use rustyline::highlight::Highlighter;
use rustyline::hint::Hinter;
use rustyline::history::DefaultHistory;
use rustyline::validate::Validator;
use rustyline::{Context, Editor, Helper};

#[derive(Debug, PartialEq)]
pub enum ShellCmd {
    Devices,
    Tree {
        all: bool,
    },
    Tap {
        ref_id: u32,
    },
    Type {
        ref_id: u32,
        text: String,
        submit: bool,
    },
    Swipe(SwipeDir),
    Key(KeyName),
    App(AppActionCmd),
    Screenshot(Option<PathBuf>),
    Logs {
        package: Option<String>,
    },
    Refs,
    Device(String),
    Help,
    Exit,
}

pub fn parse(line: &str) -> Result<ShellCmd, String> {
    let line = line.trim();
    if line.is_empty() {
        return Err("empty command".to_string());
    }
    let (command, rest) = split_first(line);
    let command = command.to_ascii_lowercase();
    match command.as_str() {
        "exit" | "quit" | "q" => Ok(ShellCmd::Exit),
        "help" | "?" => Ok(ShellCmd::Help),
        "devices" => Ok(ShellCmd::Devices),
        "tree" => Ok(ShellCmd::Tree {
            all: rest.split_whitespace().any(|token| token == "--all"),
        }),
        "tap" => {
            let (id, _) = take_token(rest)?;
            let ref_id = id.parse().map_err(|_| format!("invalid ref_id: {id}"))?;
            Ok(ShellCmd::Tap { ref_id })
        }
        "type" => {
            let (id, remainder) = take_token(rest)?;
            let ref_id = id.parse().map_err(|_| format!("invalid ref_id: {id}"))?;
            let (text, submit) = split_type(remainder);
            if text.trim().is_empty() {
                return Err("type requires text".to_string());
            }
            Ok(ShellCmd::Type {
                ref_id,
                text,
                submit,
            })
        }
        "swipe" => {
            let (value, _) = take_token(rest)?;
            Ok(ShellCmd::Swipe(parse_swipe(value)?))
        }
        "key" => {
            let (value, _) = take_token(rest)?;
            Ok(ShellCmd::Key(parse_key(value)?))
        }
        "app" => parse_app(rest),
        "screenshot" => {
            let path = rest.trim();
            Ok(ShellCmd::Screenshot(if path.is_empty() {
                None
            } else {
                Some(PathBuf::from(path))
            }))
        }
        "logs" => {
            let package = rest.trim();
            Ok(ShellCmd::Logs {
                package: if package.is_empty() {
                    None
                } else {
                    Some(package.to_string())
                },
            })
        }
        "refs" => Ok(ShellCmd::Refs),
        "device" => {
            let (id, _) = take_token(rest)?;
            Ok(ShellCmd::Device(id.to_string()))
        }
        other => Err(format!("unknown command: {other}")),
    }
}

fn split_first(line: &str) -> (&str, &str) {
    match line.find(char::is_whitespace) {
        Some(index) => (&line[..index], line[index..].trim_start()),
        None => (line, ""),
    }
}

fn take_token(rest: &str) -> Result<(&str, &str), String> {
    let (token, remainder) = split_first(rest);
    if token.is_empty() {
        Err("missing argument".to_string())
    } else {
        Ok((token, remainder))
    }
}

fn split_type(rest: &str) -> (String, bool) {
    let trimmed = rest.trim();
    if trimmed.split_whitespace().last() == Some("--submit") {
        let cut = trimmed
            .rfind("--submit")
            .expect("checked the last token above");
        (trimmed[..cut].trim_end().to_string(), true)
    } else {
        (trimmed.to_string(), false)
    }
}

fn parse_swipe(value: &str) -> Result<SwipeDir, String> {
    match value.to_ascii_lowercase().as_str() {
        "up" => Ok(SwipeDir::Up),
        "down" => Ok(SwipeDir::Down),
        "left" => Ok(SwipeDir::Left),
        "right" => Ok(SwipeDir::Right),
        other => Err(format!(
            "invalid swipe direction: {other} (up, down, left, right)"
        )),
    }
}

fn parse_key(value: &str) -> Result<KeyName, String> {
    match value.to_ascii_lowercase().as_str() {
        "back" => Ok(KeyName::Back),
        "home" => Ok(KeyName::Home),
        "enter" => Ok(KeyName::Enter),
        other => Err(format!("invalid key: {other} (back, home, enter)")),
    }
}

fn parse_app(rest: &str) -> Result<ShellCmd, String> {
    let (action, target) = split_first(rest);
    let action = action.to_ascii_lowercase();
    if action == "stay-awake" {
        let state = match target.to_ascii_lowercase().as_str() {
            "on" => OnOff::On,
            "off" => OnOff::Off,
            "" => return Err("stay-awake requires on|off".to_string()),
            other => return Err(format!("stay-awake expects on|off, got: {other}")),
        };
        return Ok(ShellCmd::App(AppActionCmd::StayAwake { state }));
    }
    if target.is_empty() {
        return Err("app action requires a target".to_string());
    }
    let action = match action.as_str() {
        "launch" => AppActionCmd::Launch {
            target: target.to_string(),
        },
        "stop" => AppActionCmd::Stop {
            target: target.to_string(),
        },
        "clear" => AppActionCmd::Clear {
            target: target.to_string(),
        },
        "deeplink" => AppActionCmd::Deeplink {
            target: target.to_string(),
        },
        other => {
            return Err(format!(
                "unknown app action: {other} (launch, stop, clear, deeplink, stay-awake)"
            ))
        }
    };
    Ok(ShellCmd::App(action))
}

fn print_help() {
    println!(
        "Commands:
  devices
  tree [--all]
  tap <ref_id>
  type <ref_id> <text> [--submit]
  swipe <up|down|left|right>
  key <back|home|enter>
  app <launch|stop|clear|deeplink> <target>
  app stay-awake <on|off>
  screenshot [path]
  logs [package]
  refs
  device <id>
  help
  exit|quit"
    );
}

const SHELL_COMMANDS: &[&str] = &[
    "devices",
    "tree",
    "tap",
    "type",
    "swipe",
    "key",
    "app",
    "screenshot",
    "logs",
    "refs",
    "device",
    "help",
    "exit",
    "quit",
    "q",
    "?",
];

pub fn history_path_from(state_home: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    if let Some(state_home) = state_home.filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(state_home).join("phonecut").join("history"));
    }
    home.filter(|value| !value.is_empty()).map(|home| {
        PathBuf::from(home)
            .join(".local")
            .join("state")
            .join("phonecut")
            .join("history")
    })
}

pub fn completion_suggestions(line: &str) -> Vec<String> {
    let prefix = line
        .rsplit_once(char::is_whitespace)
        .map_or(line, |(_, tail)| tail);
    let mut suggestions = Vec::new();
    for command in SHELL_COMMANDS {
        if command.starts_with(prefix)
            && !suggestions
                .iter()
                .any(|item: &String| item.as_str() == *command)
        {
            suggestions.push((*command).to_string());
        }
    }
    suggestions
}

struct ShellHelper;

impl Completer for ShellHelper {
    type Candidate = Pair;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        _ctx: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Pair>)> {
        let before = line.get(..pos).unwrap_or(line);
        let (head, prefix) = before
            .rsplit_once(char::is_whitespace)
            .unwrap_or(("", before));
        let start = before.len() - prefix.len();
        if !head.trim().is_empty() {
            return Ok((start, Vec::new()));
        }
        let candidates = completion_suggestions(prefix)
            .into_iter()
            .map(|value| Pair {
                display: value.clone(),
                replacement: value,
            })
            .collect();
        Ok((start, candidates))
    }
}

impl Hinter for ShellHelper {
    type Hint = String;
}

impl Highlighter for ShellHelper {}

impl Validator for ShellHelper {}

impl Helper for ShellHelper {}

async fn execute(cmd: &ShellCmd, device: Option<&str>) -> Result<()> {
    match cmd {
        ShellCmd::Devices => commands::cmd_devices(false).await,
        ShellCmd::Tree { all } => commands::cmd_tree(device, *all, false, false, false).await,
        ShellCmd::Tap { ref_id } => {
            commands::cmd_tap(device, *ref_id, None, None, false, false, None, false).await
        }
        ShellCmd::Type {
            ref_id,
            text,
            submit,
        } => {
            commands::cmd_type(
                device, *ref_id, text, None, None, *submit, false, None, false,
            )
            .await
        }
        ShellCmd::Swipe(direction) => {
            commands::cmd_swipe(device, *direction, false, None, false).await
        }
        ShellCmd::Key(key) => commands::cmd_key(device, *key, false, None, false).await,
        ShellCmd::App(action) => commands::cmd_app(device, action.clone(), false).await,
        ShellCmd::Screenshot(path) => {
            commands::cmd_screenshot(device, path.clone(), 1024, true, false).await
        }
        ShellCmd::Logs { package } => {
            commands::cmd_logs(device, package.as_deref(), "error", 50, false).await
        }
        ShellCmd::Refs => commands::cmd_refs(RefsCmd::List, false).await,
        ShellCmd::Device(_) | ShellCmd::Help | ShellCmd::Exit => Ok(()),
    }
}

pub async fn run(initial_device: Option<String>) -> Result<()> {
    let mut device = initial_device;
    println!("phonecut shell — type help for commands, exit to quit");
    let state_home = std::env::var("XDG_STATE_HOME").ok();
    let home = std::env::var("HOME").ok();
    let history_path = history_path_from(state_home.as_deref(), home.as_deref());
    let mut editor: Editor<ShellHelper, DefaultHistory> = Editor::new()?;
    editor.set_helper(Some(ShellHelper));
    if let Some(path) = &history_path {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = editor.load_history(path);
    }
    loop {
        let line = match editor.readline("phonecut> ") {
            Ok(line) => line,
            Err(ReadlineError::Interrupted | ReadlineError::Eof) => break,
            Err(err) => {
                eprintln!("error: {err}");
                break;
            }
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let _ = editor.add_history_entry(line);
        match parse(line) {
            Ok(ShellCmd::Exit) => break,
            Ok(ShellCmd::Help) => print_help(),
            Ok(ShellCmd::Device(id)) => {
                device = Some(id.clone());
                println!("device: {id}");
            }
            Ok(cmd) => {
                if let Err(err) = execute(&cmd, device.as_deref()).await {
                    eprintln!("error: {err:#}");
                }
            }
            Err(err) => eprintln!("error: {err} (type help)"),
        }
    }
    if let Some(path) = &history_path {
        let _ = editor.save_history(path);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_shell_commands() {
        assert_eq!(parse("devices").unwrap(), ShellCmd::Devices);
        assert_eq!(parse("tree --all").unwrap(), ShellCmd::Tree { all: true });
        assert_eq!(parse("tree").unwrap(), ShellCmd::Tree { all: false });
        assert_eq!(parse("tap 3").unwrap(), ShellCmd::Tap { ref_id: 3 });
        assert_eq!(
            parse("type 3 hello world").unwrap(),
            ShellCmd::Type {
                ref_id: 3,
                text: "hello world".to_string(),
                submit: false
            }
        );
        assert_eq!(
            parse("type 3 hello --submit").unwrap(),
            ShellCmd::Type {
                ref_id: 3,
                text: "hello".to_string(),
                submit: true
            }
        );
        assert_eq!(parse("swipe up").unwrap(), ShellCmd::Swipe(SwipeDir::Up));
        assert_eq!(parse("key back").unwrap(), ShellCmd::Key(KeyName::Back));
        assert_eq!(
            parse("app launch com.example.app").unwrap(),
            ShellCmd::App(AppActionCmd::Launch {
                target: "com.example.app".to_string()
            })
        );
        assert_eq!(
            parse("app stay-awake on").unwrap(),
            ShellCmd::App(AppActionCmd::StayAwake { state: OnOff::On })
        );
        assert_eq!(
            parse("app stay-awake off").unwrap(),
            ShellCmd::App(AppActionCmd::StayAwake { state: OnOff::Off })
        );
        assert!(parse("app stay-awake").is_err());
        assert!(parse("app stay-awake maybe").is_err());
        assert_eq!(
            parse("screenshot /tmp/a.png").unwrap(),
            ShellCmd::Screenshot(Some(PathBuf::from("/tmp/a.png")))
        );
        assert_eq!(parse("screenshot").unwrap(), ShellCmd::Screenshot(None));
        assert_eq!(
            parse("logs com.example").unwrap(),
            ShellCmd::Logs {
                package: Some("com.example".to_string())
            }
        );
        assert_eq!(parse("logs").unwrap(), ShellCmd::Logs { package: None });
        assert_eq!(parse("refs").unwrap(), ShellCmd::Refs);
        assert_eq!(
            parse("device emulator-5554").unwrap(),
            ShellCmd::Device("emulator-5554".to_string())
        );
        assert_eq!(parse("help").unwrap(), ShellCmd::Help);
        assert_eq!(parse("exit").unwrap(), ShellCmd::Exit);
        assert_eq!(parse("QUIT").unwrap(), ShellCmd::Exit);
    }

    #[test]
    fn rejects_invalid_shell_commands() {
        assert!(parse("frobnicate").is_err());
        assert!(parse("tap abc").is_err());
        assert!(parse("tap").is_err());
        assert!(parse("type 3").is_err());
        assert!(parse("swipe sideways").is_err());
        assert!(parse("key").is_err());
        assert!(parse("app").is_err());
        assert!(parse("app launch").is_err());
    }

    #[test]
    fn resolves_history_path_from_xdg_state_and_home() {
        assert_eq!(
            history_path_from(Some("/tmp/state"), Some("/home/deon")),
            Some(PathBuf::from("/tmp/state/phonecut/history"))
        );
        assert_eq!(
            history_path_from(None, Some("/home/deon")),
            Some(PathBuf::from("/home/deon/.local/state/phonecut/history"))
        );
        assert_eq!(
            history_path_from(Some(""), Some("/home/deon")),
            Some(PathBuf::from("/home/deon/.local/state/phonecut/history"))
        );
        assert_eq!(history_path_from(None, None), None);
        assert_eq!(history_path_from(Some(""), Some("")), None);
    }

    #[test]
    fn completes_all_shell_commands_for_empty_prefix() {
        let all = completion_suggestions("");
        for cmd in [
            "devices",
            "tree",
            "tap",
            "type",
            "swipe",
            "key",
            "app",
            "screenshot",
            "logs",
            "refs",
            "device",
            "help",
            "exit",
            "quit",
            "q",
            "?",
        ] {
            assert!(all.iter().any(|item| item == cmd), "missing command {cmd}");
        }
        assert_eq!(all.len(), 16);
        let mut unique = all.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), all.len());
    }

    #[test]
    fn completes_command_names_matching_prefix_or_last_token() {
        assert_eq!(completion_suggestions("sw"), vec!["swipe".to_string()]);
        assert_eq!(
            completion_suggestions("app launch sw"),
            vec!["swipe".to_string()]
        );
        assert!(completion_suggestions("tree --").is_empty());
        let mut dev = completion_suggestions("dev");
        dev.sort();
        assert_eq!(dev, vec!["device".to_string(), "devices".to_string()]);
        assert_eq!(completion_suggestions("   ").len(), 16);
    }
}
