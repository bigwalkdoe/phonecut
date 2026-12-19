# Registry submission kit

Copy-paste material for MCP directories and community posts. The demo asset is
`assets/demo.gif` (a real frame burst from an Android device driving the
calculator through phonecut).

## Short description (one-liner)

Token-efficient mobile control MCP server and CLI for AI coding agents.

## Long description

phonecut lets AI coding agents inspect, drive, and debug a real Android phone
(or a booted iOS simulator) through one small Rust binary. It dumps the native
accessibility tree, prunes it with a deterministic 4-stage pipeline, assigns
stable `[ref_id]` aliases to interactive elements, and executes taps, typing,
swipes and key presses against those refs - so the agent never has to guess
coordinates. It also captures screenshots, frame bursts and logcat, and manages
apps on the device. Runs as an MCP `stdio` server (`phonecut serve`) or as a
direct CLI.

## Tags / keywords

`mcp`, `model-context-protocol`, `android`, `ios`, `adb`, `mobile-automation`,
`ai-agents`, `rust`, `cli`, `uiautomator`, `accessibility`

## MCP client config

```json
{
  "mcpServers": {
    "phonecut": {
      "command": "phonecut",
      "args": ["serve"]
    }
  }
}
```

## Install

```bash
# one-line installer (Linux & macOS)
curl -fsSL https://raw.githubusercontent.com/bigwalkdoe/phonecut/main/install.sh | sh

# Homebrew
brew install bigwalkdoe/tap/phonecut

# cargo
cargo install phonecut
```

Requirements: `adb` on PATH with a USB or wirelessly-connected Android device
(or Xcode CLT + `idb` for iOS simulators).

## Links

- Repository: https://github.com/bigwalkdoe/phonecut
- crates.io: https://crates.io/crates/phonecut
- Docs: https://docs.rs/phonecut
- Demo: `assets/demo.gif`

## Registry-specific notes

- **Smithery** (https://smithery.ai): submit via their form with the config
  above; the server is stdio-based, no API keys needed.
- **Glama** (https://glama.ai/mcp/servers): submit the GitHub repository URL.
- **PulseMCP** (https://www.pulsemcp.com): use their "Submit a server" form.
- **awesome-mcp-servers**: open a PR adding, under the mobile/device section:
  `- [phonecut](https://github.com/bigwalkdoe/phonecut) - Token-efficient mobile control MCP server and CLI for AI coding agents (Android devices, iOS simulators).`
- **Reddit** (r/androiddev, r/FlutterDev): title idea -
  "phonecut: an MCP server that lets AI agents drive a phone without screenshot loops (~76% smaller UI dumps)"
  Body: the long description above, plus `assets/demo.gif` and the measured
  benchmark table from the README.
