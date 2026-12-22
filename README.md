<p align="center"><img src="assets/logo.svg" width="96" height="96" alt="phonecut logo" /></p>
<h1 align="center">`phonecut`</h1>

<p align="center">
  <strong>Token efficient mobile control for AI coding agents.</strong>
</p>

<p align="center">
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/License-Apache--2.0-2e8a1e?style=for-the-badge"></a>
  <a href="Cargo.toml"><img alt="Version" src="https://img.shields.io/badge/Version-1.1.0-0ea5e9?style=for-the-badge"></a>
</p>

<p align="center">
  <a href="https://github.com/bigwalkdoe/phonecut/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/bigwalkdoe/phonecut/ci.yml?branch=main&style=flat-square&label=ci"></a>
</p>

[Efficiency](#4-stage-pruning--label-hoisting) · [Capabilities](#built-for-live-agentic-workflows) · [Agent Setup](#30-second-agent-setup) · [1.0 Stability](#v100-semantic-versioning-contract)

## Drive Android & iOS with AI Agents at **72.5% Fewer Bytes**

A single-binary Rust CLI and Model Context Protocol (MCP) control plane. Replace slow, token-heavy screenshot loops with pruned accessibility trees, deterministic `[ref_id]` actions, and sub-second round-trips.

- [View on GitHub](https://github.com/bigwalkdoe/phonecut)
- [Read SPEC.md](https://github.com/bigwalkdoe/phonecut/blob/main/SPEC.md)

### Metrics

| Metric | Detail |
| --- | --- |
| **72.5%** | Mean byte reduction enforced by CI fixture suite |
| **18 Tools** | Unified MCP stdio & scriptable JSON CLI surface |
| **1 Binary** | Zero Node/Python runtime overhead; fast startup |
| **SemVer 1.0** | Locked MCP schemas, CLI envelopes & ref ordering |

## 4-Stage Pruning + Label Hoisting

Raw Android `uiautomator` and iOS `idb` dumps bury interactive controls inside nested layout wrappers. Phonecut flattens containers and hoists labels directly onto clickable `[ref_id]` targets.

### Raw uiautomator XML (50.0 KB · ~12.5k tokens)

```xml
<node index="0" class="android.widget.FrameLayout" bounds="[0,0][1080,2400]">
  <node index="0" class="android.widget.LinearLayout" clickable="false">
    <node index="1" class="android.view.ViewGroup" clickable="true"
          resource-id="com.app:id/composer_cta" bounds="[890,2050][1036,2196]">
      <node index="0" class="android.widget.ImageView" content-desc="New post"/>
    </node>
  </node>
</node>
<!-- +147 nested wrapper nodes omitted -->
```

### phonecut tree (4-Stage Pruned) (12.2 KB · ~3.0k tokens (-76%))

```text
[1] Button "Search" res="search_tab"
[2] Button "Notifications" res="notifications_tab"
[3] Button "New post" res="composer_cta"
[4] Input "What is happening?" res="draft_text"
[5] Button "Post" res="submit_post"

# Next action requires zero coordinates:
$ phonecut tap 3 --tree
```

### Measured token efficiency

Real dumps from an Android 15 device (CPH2591), token counts approximated at 4 bytes/token:

| Screen | Raw `uiautomator` XML | `phonecut tree` | Reduction |
|---|---|---|---|
| Calculator | 25.8 KB · 72 nodes · ~6.4k tokens | 5.9 KB · 50 nodes · ~1.5k tokens | 77% |
| X timeline | 50.0 KB · 152 nodes · ~12.5k tokens | 12.2 KB · 111 nodes · ~3.0k tokens | 76% |

The win is not only bytes: structural wrappers are flattened, labels are hoisted into
their clickable parents, and every interactive element gets a stable `[ref_id]` that
`phonecut tap` / `phonecut type` can target without coordinates.

The GA fixture corpus (`tests/fixtures`, 10 Android/iOS dumps) is measured in CI by
`cargo test --test token_budget`: 151,564 raw bytes → 41,613 pruned bytes, a **72.5%
mean byte reduction**, with per-fixture ceilings and deterministic refs. Token counts
use the documented 4-bytes/token heuristic.

## Built for Live Agentic Workflows

Every primitive is designed to minimize LLM turns, prevent runaway loops, and protect sensitive apps.

- **Fewer LLM Round-Trips** — Attach `return_tree` to taps, swipes, and text input; stream only changed nodes with `diff_only`; or run up to 10 ordered steps in one call via `mobile_batch_actions`.
- **Bounded Navigation & Waits** — Replace multi-turn polling with `mobile_scroll_to` and `mobile_wait_for`, backed by platform-adaptive settle profiles and consecutive tree-hash UI-idle detection.
- **Guardrails & Vision Fallbacks** — Block banking/wallet apps via package deny-lists, intercept risky taps (pay, delete, send) with `--dry-run` previews, and inspect canvas UIs with Set-of-Mark overlays or frame bursts.

`phonecut` is a single binary **Model Context Protocol (MCP) server and CLI** written in Rust that lets AI agents (OpenCode, Cursor, Claude Code) inspect, drive, and debug **Android devices/emulators** and **iOS Simulators**.

Instead of burning tokens and seconds on raw screenshot loops, `phonecut` dumps native accessibility trees (`uiautomator` on Android, `idb` on iOS), slices away ~85% of layout bloat, assigns deterministic numeric `[ref_id]` aliases to interactive elements, and executes sub-second actions via MCP `stdio` tools or direct CLI commands.

The MCP server exposes 18 tools:

| Tool | Description |
| :--- | :--- |
| `mobile_list_devices` | Lists connected Android devices/emulators and booted iOS Simulators. |
| `mobile_app_control` | Launches, stops, clears data, or opens deep links on an app. |
| `mobile_get_ui_tree` | Returns the 4 Stage pruned Markdown UI hierarchy with `[ref_id]` tags. |
| `mobile_screenshot` | Captures a downscaled PNG screenshot with optional `[ref_id]` overlays. |
| `mobile_get_logs` | Streams filtered `adb logcat` or `simctl` crash/error logs. |
| `mobile_tap` | Taps (or long presses) a cached `[ref_id]` or explicit `(x, y)` coordinate. |
| `mobile_input_text` | Focuses a `[ref_id]`, inputs escaped text, and optionally submits. |
| `mobile_swipe_or_key` | Performs directional swipes (`up`, `down`, `left`, `right`) or hardware keys (`back`, `home`, `enter`). |
| `mobile_scroll_to` | Swipes until a `text` or `resource_id` appears, bounded by `max_swipes` (default 5, max 15). |
| `mobile_wait_for` | Waits until a text substring or `resource_id` appears/disappears, bounded by `timeout_ms` (default 5000, max 30000). |
| `mobile_batch_actions` | Runs up to 10 ordered actions with per-step settle, destructive-tap guardrails, dry-run, and a consolidated final tree/diff. |
| `mobile_capture_frames` | Captures short screencap bursts as image sequences (`phonecut frames`, `mobile_capture_frames`). |
| `mobile_stay_awake` | Keeps the device screen awake while powered (`phonecut app stay-awake on\|off`, `mobile_stay_awake`). |
| `mobile_install_apk` | Install an APK on a device (pass `--replace` when re-installing); CLI: `phonecut install-apk`. |
| `mobile_uninstall_apk` | Uninstall a package from a device; CLI: `phonecut uninstall-apk`. |
| `mobile_push_file` | Push a local host file to a path on the device. |
| `mobile_pull_file` | Pull a file from the device to a local host path. |
| `mobile_onboarding` | Report whether a device is ready and, when not, onboarding steps for wireless or USB debugging. |

### Feature map

| Area | What it covers |
|---|---|
| **Core** | Four Stage UI tree pruning; hoists child text labels into clickable parent controls (20k tokens to ~400 tokens). |
| **Dual Mode** | Runs as an MCP `stdio` server (`phonecut serve`) or via direct CLI commands (`phonecut tree`, `phonecut tap`, etc.). |
| **Set of Mark Screenshots** | Captures downscaled PNGs overlaid with `[ref_id]` bounding boxes. |
| **Guardrails** | Blocks agents from interacting with settings, wallets, or banking apps (`PHONECUT_DENY_PACKAGES`). |
| **Stay Awake** | Keeps the screen on while the device is powered (`phonecut app stay-awake on\|off`, `mobile_stay_awake`) so long agent runs don't hit the lock screen. |
| **Frame Capture** | Short screencap bursts as image sequences (`phonecut frames`, `mobile_capture_frames`) for video/images the UI tree can't express; assemble with ffmpeg. |
| **Shell** | rustyline based shell with persistent history and command name tab completion; MSRV CI job; gitleaks secret scanning. |
| **Tree Diff & Action Follow-ups** | `phonecut tree --diff` / `mobile_get_ui_tree` with `diff_only` return only nodes changed since the last per-device snapshot (full-tree fallback on missing snapshots or >70% changes); `tap`/`type`/`swipe`/`key` accept `--tree` / `return_tree` to append a fresh tree after the action and `--settle-ms` to tune the wait (default 350, clamped 0..=5000). |
| **Deterministic Waits** | `phonecut wait-for` / `mobile_wait_for` poll pruned trees until a text substring or resource id appears/disappears, with bounded timeouts and structured timeout diagnostics (foreground + final tree). |
| **Batches & Guardrails** | `phonecut batch` / `mobile_batch_actions` run up to 10 ordered actions with per-step settle, abort on first failure, and one final tree/diff. Destructive taps (config `confirm_keywords`, default `pay`/`purchase`/`delete`/`transfer`/`send`, and optional `confirm_resource_ids` globs) are blocked with target details; `--dry-run` previews without touching the device and `confirm` bypasses a block deliberately. |
| **Telemetry** | `phonecut stats` reports raw vs pruned bytes, estimated tokens saved, per-tool invocation counts, and average settle latency from `$XDG_STATE_HOME/phonecut/stats.json` (`--json` supported). |
| **Doctor** | `phonecut doctor [--json]` verifies adb/simctl/idb, parsed adb version, per-device authorization state, config source, package allow/deny/confirm-keyword ranges, deny/allow glob validity, and Android daemon reachability / `ui_automation` availability. |
| **Android Fast Path (v1.1)** | Direct ADB smart-socket client (no per-command `adb` spawn) + on-device instrumentation agent (`com.phonecut.agent`, `am instrument`, self-targeted) with NDJSON daemon, in-memory UiAutomation dump, and event-driven idle wait; automatic fallback to legacy `adb`/`uiautomator` when unavailable. |

## v1.1 Android fast path (progress)

Android control now has an opt-in-fast/automatic path:

- **Direct ADB transport**: smart-socket client (`host:devices/transport/shell/exec/forward`) instead of spawning `adb` per command.
- **On-device agent**: `android-daemon/phonecut-agent.apk` (`com.phonecut.agent`, self-targeted instrumentation started via `am instrument`) serves NDJSON commands over forwarded TCP (`ping/dump/tap/swipe/key/input_text/wait_idle`).
- **In-memory UI dump**: UiAutomation `getRootInActiveWindow()` serialized to XML (no `/sdcard` file I/O, no `waitForIdle()`).
- **Safe fallback**: falls back to legacy `adb`/`uiautomator dump` when daemon/UiAutomation is unavailable.

**Measured (real device, CPH2591 / Android 15, X timeline):** daemon `ping` 22.4ms, in-memory `dump` 80.8–98.6ms (~47KB XML), `wait_idle` 7.8ms, `phonecut doctor` reports `ui_automation: available (reachable)`. Warm standalone CLI `tree --json` end-to-end ~0.294–0.539s (socket-first, no forward/pm-path/bootstrap; vs ~6s on fallback path).

## 30-Second Agent Setup

Run `phonecut doctor` to verify ADB/IDB connectivity, then `phonecut install` or paste the MCP block below.

### Prerequisites
* **Android:** `adb` installed and on your `PATH`, with USB or Wireless Debugging enabled or an emulator running.
* **iOS Simulator (macOS):** Xcode Command Line Tools (`xcrun simctl`) and Meta's [`idb`](https://fbidb.io) (`brew tap facebook/fb && brew install idb-companion && pipx install fb-idb`).

### Install (Linux & macOS)
```bash
curl -fsSL https://raw.githubusercontent.com/bigwalkdoe/phonecut/main/install.sh | sh
```
Installs the latest release binary to `~/.local/bin`. Override with
`PHONECUT_INSTALL_DIR`, or pin a version with `PHONECUT_VERSION=v1.1.0`.

Or with Homebrew:
```bash
brew install bigwalkdoe/tap/phonecut
```

Or with cargo:
```bash
cargo install phonecut
```

### Build from source
```bash
git clone https://github.com/bigwalkdoe/phonecut.git
cd phonecut
cargo install --path .
```

### Verify environment and auto-configure agents
```bash
phonecut doctor
phonecut install
```

### Usage highlights
```bash
phonecut devices

# Dump pruned interactive UI tree with [ref_id] tags
# (resource IDs are emitted without package prefixes, e.g. res="email_input")
phonecut tree
phonecut tree --refs
phonecut --json tree
phonecut tap 3
phonecut type 1 "dev@acme.com" --submit
phonecut swipe down
phonecut key back
phonecut app launch com.acme.app
phonecut app deeplink "myapp://checkout/error"
phonecut app clear com.acme.app
phonecut app stay-awake on     # keep the screen on while powered (off to restore)
phonecut screenshot -o screen.png
phonecut logs --package com.acme.app --level error --tail 50
phonecut config show
phonecut config validate
phonecut refs list            # table; --json for {"path":..., "refs":[...]}
phonecut refs clear           # all devices; --device <id> for one; --json for count

# Shell completions (redirect or install as appropriate)
phonecut completions bash > ~/.local/share/bash-completion/completions/phonecut

# Interactive shell: command name tab completion, persistent history at
# $XDG_STATE_HOME/phonecut/history (falling back to session only history).
# Per line errors keep it open; exit to quit.
phonecut shell
```

All action commands accept `--json` (global, before or after the subcommand) for scriptable `{"ok":true,"output":...}` / `{"ok":false,"error":...}` output. `screenshot` stays binary and rejects `--json`.

The interactive shell provides tab completion for command names and persists history to `$XDG_STATE_HOME/phonecut/history` (falling back to `~/.local/state/phonecut/history`, or session only history when neither is available).

### Agent configuration

**opencode.json**

```json
{
  "$schema": "https://opencode.ai",
  "mcp": {
    "phonecut": {
      "type": "local",
      "command": ["phonecut", "serve"]
    }
  }
}
```

**Claude Code (.mcp.json)**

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

**Cursor (.cursor/mcp.json)**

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

## Semantic Versioning Contract (since v1.0.0)

As of 1.0.0 the following are stable under [Semantic Versioning](https://semver.org/):

* MCP Surface: All 18 tool names, input schemas, and JSON-RPC envelopes remain backward-compatible across `1.x`.
* CLI Scripting Envelope: Standard `{"ok":true,"output":...}` and `{"ok":false,"error":...}` contracts across global `--json` commands.
* Deterministic Output & CI Budget Gate: Pruned Markdown format, `[ref_id]` ordering, and `cargo test --test token_budget` regression ceilings are enforced on every commit.
* Config keys and defaults — new keys are additive with safe defaults.

## Architecture

```text
phonecut/
├── Cargo.toml
├── README.md
├── SPEC.md
├── LICENSE
├── assets/
│   └── JetBrainsMono-Regular.ttf
├── tests/
│   └── fixtures/
└── src/
    ├── main.rs
    ├── config.rs
    ├── mcp/
    ├── driver/
    ├── pruner/
    ├── state/
    ├── vision/
    └── installer/
```

## License

Apache 2.0 (see [LICENSE](LICENSE))
