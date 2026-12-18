# `phonecut`

**Token-efficient mobile control for AI coding agents.**

`phonecut` is a single-binary **Model Context Protocol (MCP) server and CLI** written in Rust that lets AI agents (OpenCode, Cursor, Claude Code) inspect, drive, and debug **Android devices/emulators** and **iOS Simulators**.

Instead of burning tokens and seconds on raw screenshot loops, `phonecut` dumps native accessibility trees (`uiautomator` on Android, `idb` on iOS), slices away ~85% of layout bloat, assigns deterministic numeric `[ref_id]` aliases to interactive elements, and executes sub-second actions.

---

## Key Features
* **4-Stage UI Tree Pruner:** Collapses deeply nested Android `ViewGroup` / `FrameLayout` hierarchies and hoists child text labels into clickable parent controls (~20k tokens -> ~400 tokens).
* **Dual Mode (MCP + Direct CLI):** Runs as an MCP `stdio` server (`phonecut serve`) or via direct bash commands (`phonecut tree`, `phonecut tap 3`, `phonecut logs`).
* **Set-of-Mark Screenshots:** Captures downscaled PNGs overlaid with `[ref_id]` bounding boxes when agents need visual context for custom canvases or WebViews.
* **Built-In Package Guardrails:** Blocks agents from interacting with settings, wallets, or banking apps (`PHONECUT_DENY_PACKAGES`) when tethered to a physical phone.
* **Zero Runtime Dependencies:** Single static binary (~5 MB) with zero telemetry and no on-device APK/IPA installation required.

---

## Prerequisites
* **Android:** `adb` installed and on your `PATH`, with USB/Wireless Debugging enabled or an emulator running.
* **iOS Simulator (macOS):** Xcode Command Line Tools (`xcrun simctl`) and Meta's [`idb`](https://fbidb.io) (`brew tap facebook/fb && brew install idb-companion && pipx install fb-idb`).

---

## Installation

### Build from Source
```bash
git clone https://github.com/bigwalkdoe/phonecut.git
cd phonecut
cargo install --path .
```

### Verify Environment & Auto-Configure Agents
```bash
# Check adb / xcrun / idb availability and connected devices
phonecut doctor

# Automatically register phonecut into OpenCode, Cursor, and Claude Code
phonecut install
```

---

## MCP Configuration
If you prefer manual configuration, add `phonecut` to your agent's MCP config:

**OpenCode (`~/.config/opencode/opencode.json`)**
```json
{
  "$schema": "https://opencode.ai",
  "mcp": {
    "phonecut": {
      "type": "local",
      "command": ["phonecut", "serve"],
      "enabled": true
    }
  }
}
```

**Cursor / Claude Code (`~/.cursor/mcp.json`)**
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

---

## Direct CLI Usage
When a single device or simulator is connected, `--device` can be omitted:

```bash
# List connected devices (table; add --json for the raw array)
phonecut devices

# Dump pruned interactive UI tree with [ref_id] tags
# (resource IDs are emitted without package prefixes, e.g. res="email_input")
phonecut tree
phonecut tree --refs          # append a ref summary table
phonecut --json tree          # {"markdown":..., "refs":[[id,x1,y1,x2,y2],...]}

# Tap element [3] or type text into element [1] and submit
phonecut tap 3
phonecut type 1 "dev@acme.com" --submit

# Swipe / press hardware keys
phonecut swipe down
phonecut key back

# Launch app, open deep link, or clear app data
phonecut app launch com.acme.app
phonecut app deeplink "myapp://checkout/error"
phonecut app clear com.acme.app

# Capture Set-of-Mark annotated screenshot or tail error logs
phonecut screenshot -o screen.png
phonecut logs --package com.acme.app --level error --tail 50

# Config and ref cache
phonecut config show
phonecut config validate
phonecut refs list            # table; --json for {"path":..., "refs":[...]}
phonecut refs clear           # all devices; --device <id> for one; --json for count

# Shell completions (redirect or install as appropriate)
phonecut completions bash > ~/.local/share/bash-completion/completions/phonecut

# Interactive shell: command-name tab completion, persistent history at
# $XDG_STATE_HOME/phonecut/history (falling back to session-only history).
# Per-line errors keep it open; exit to quit.
phonecut shell
```

All action commands accept `--json` (global, before or after the subcommand) for scriptable `{"ok":true,"output":...}` / `{"ok":false,"error":...}` output. `screenshot` stays binary and rejects `--json`.

The interactive shell provides tab completion for command names and persists history to `$XDG_STATE_HOME/phonecut/history` (falling back to `~/.local/state/phonecut/history`, or session-only history when neither is available).

---

## Exposed MCP Tools

| Tool | Description |
| :--- | :--- |
| `mobile_list_devices` | Lists connected Android devices/emulators and booted iOS Simulators. |
| `mobile_app_control` | Launches, force-stops, clears data, or opens deep links on an app. |
| `mobile_get_ui_tree` | Returns the 4-stage pruned Markdown UI hierarchy with `[ref_id]` tags. |
| `mobile_screenshot` | Captures a downscaled PNG screenshot with optional `[ref_id]` overlays. |
| `mobile_get_logs` | Streams filtered `adb logcat` or `simctl` crash/error logs. |
| `mobile_tap` | Taps (or long-presses) a cached `[ref_id]` or explicit `(x, y)` coordinate. |
| `mobile_input_text` | Focuses a `[ref_id]`, inputs escaped text, and optionally submits. |
| `mobile_swipe_or_key` | Performs directional swipes (`up`, `down`, `left`, `right`) or hardware keys (`back`, `home`, `enter`). |

---

## Guardrails & Configuration
Create `.phonecut.json` in your project root or `~/.config/phonecut/config.json`:

```json
{
  "deny_packages": [
    "com.android.settings",
    "com.google.android.gms",
    "*bank*",
    "*wallet*",
    "*1password*",
    "*bitwarden*"
  ],
  "settle_ms": 400
}
```
You can also override via environment variables: `PHONECUT_DENY_PACKAGES`, `PHONECUT_ALLOW_PACKAGES`, and `PHONECUT_SETTLE_MS`.

---

## License
Apache-2.0