# `phonecut` — Master Engineering & Architecture Specification

## 1. Overview & Product Vision
`phonecut` is a fast, zero-dependency, single-binary **Model Context Protocol (MCP) server & CLI** written in Rust that enables AI coding agents (OpenCode, Cursor, Claude Code) to inspect, drive, and debug **Android devices/emulators** and **iOS Simulators**.

Instead of relying on slow, token-expensive raw screenshot loops, `phonecut` dumps native accessibility hierarchies (`uiautomator` on Android, `idb` on iOS), slices away ~85–93% of non-interactive layout bloat, assigns deterministic numeric `[ref_id]` aliases to interactive elements, and executes sub-second actions via MCP `stdio` tools or direct CLI commands.

---

## 2. Tech Stack & Crate Selection
* **Language:** Rust (Edition 2021, MSRV 1.80+)
* **Async Runtime:** `tokio` (`full` features) for async subprocess execution (`adb`, `xcrun`, `idb`) and stdio JSON-RPC transport.
* **MCP Transport & Protocol:** JSON-RPC 2.0 over `tokio::io::{stdin, stdout}` implementing the Model Context Protocol (`initialize`, `notifications/initialized`, `tools/list`, `tools/call`) with `schemars` for strict JSON Schema generation.
* **CLI Framework:** `clap` (`derive` + `env` features) supporting both MCP server mode (`phonecut serve`) and direct agent CLI commands (`phonecut devices`, `phonecut tree`, `phonecut tap`, etc.).
* **XML Parsing:** `quick-xml` for zero-allocation, high-speed parsing of Android `uiautomator` dumps.
* **Image Processing (Set-of-Mark):** `image` + `imageproc` + `ab_glyph` + `base64` (with an embedded minimal TTF font via `include_bytes!`) for downscaling screenshots and drawing `[ref_id]` bounding boxes.
* **Guardrails & Logging:** `globset`, `dirs`, `regex`, `anyhow`, `thiserror`, and `tracing` (configured strictly to write to `stderr` so `stdout` remains 100% clean for MCP JSON-RPC frames and CLI output).

---

## 3. Repository & Module Structure
```text
phonecut/
├── Cargo.toml
├── README.md
├── SPEC.md
├── LICENSE
├── assets/
│   └── JetBrainsMono-Regular.ttf       # Minimal embedded font for Set-of-Mark overlays
├── tests/
│   └── fixtures/
│       ├── android_login_noisy.xml     # Android uiautomator XML test fixture
│       ├── ios_login_noisy.json        # iOS idb describe-all JSON test fixture
│       └── sample_ui.xml               # Shared pruner fixture
└── src/
    ├── main.rs                         # CLI entrypoint (`serve`, `install`, `doctor`, plus direct action commands)
    ├── config.rs                       # Guardrails, package allow/denylists, settle delays
    ├── mcp/
    │   ├── mod.rs                      # JSON-RPC 2.0 stdio transport loop & handshake
    │   └── tools.rs                    # 8 MCP tool definitions, JSON schemas & shared execution handlers
    ├── driver/
    │   ├── mod.rs                      # `DeviceDriver` trait, `DriverManager` auto-router, unified types
    │   ├── android.rs                  # `adb` backend (`uiautomator`, `input`, `am`, `logcat`, `screencap`)
    │   └── ios.rs                      # `xcrun simctl` + `idb` backend
    ├── pruner/
    │   ├── mod.rs                      # 4-stage UI tree pruning pipeline & Markdown serializer
    │   ├── android_xml.rs              # `quick-xml` parser for Android hierarchy
    │   └── ios_json.rs                 # `serde_json` parser for `idb ui describe-all`
    ├── state/
    │   └── ref_cache.rs                # In-memory + `/tmp/phonecut-refs-<device_id>.json` bounding box cache
    ├── vision/
    │   └── annotator.rs                # Screenshot downscaling & Set-of-Mark `[ref_id]` box renderer
    └── installer/
        └── mod.rs                      # Auto-configures OpenCode, Cursor, and Claude Code MCP JSONs
```

---

## 4. Core Abstractions (`src/driver/mod.rs`)

```rust
use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Android,
    Ios,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub device_id: String,
    pub platform: Platform,
    pub name: String,
    pub state: String,
    pub os_version: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Rect {
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
}

impl Rect {
    pub fn center(&self) -> (i32, i32) {
        ((self.x1 + self.x2) / 2, (self.y1 + self.y2) / 2)
    }

    pub fn width(&self) -> i32 {
        self.x2 - self.x1
    }

    pub fn height(&self) -> i32 {
        self.y2 - self.y1
    }

    pub fn is_valid(&self, screen_w: i32, screen_h: i32) -> bool {
        self.x2 > self.x1
            && self.y2 > self.y1
            && self.x2 > 0
            && self.y2 > 0
            && self.x1 < screen_w
            && self.y1 < screen_h
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RawUiNode {
    pub class_name: String,       // Short class name, e.g., "EditText", "Button", "ViewGroup"
    pub resource_id: Option<String>, // Normalized resource identifier, e.g., "email_input"
    pub text: Option<String>,
    pub content_desc: Option<String>,
    pub clickable: bool,
    pub enabled: bool,
    pub focused: bool,
    pub checked: Option<bool>,
    pub password: bool,           // Secure/password field (e.g., password="true" / secure text entry)
    pub visible: bool,
    pub bounds: Rect,
    pub children: Vec<RawUiNode>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SwipeDirection {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum DeviceKey {
    Back,
    Home,
    Enter,
}

impl DeviceKey {
    pub fn keycode(self) -> i32 {
        match self {
            DeviceKey::Back => 4,
            DeviceKey::Home => 3,
            DeviceKey::Enter => 66,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AppAction {
    Launch,
    Stop,
    ClearData,
    OpenDeeplink,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
}

impl LogLevel {
    pub fn rank(self) -> u8 {
        match self {
            LogLevel::Error => 3,
            LogLevel::Warn => 2,
            LogLevel::Info => 1,
        }
    }
}

#[async_trait]
pub trait DeviceDriver: Send + Sync {
    async fn list_devices(&self) -> Result<Vec<DeviceInfo>>;
    async fn screen_size(&self, device_id: &str) -> Result<(i32, i32)>;
    async fn foreground_package(&self, device_id: &str) -> Result<String>;
    async fn dump_ui_tree(&self, device_id: &str) -> Result<(String, RawUiNode)>;
    async fn tap(&self, device_id: &str, x: i32, y: i32, long_press: bool) -> Result<()>;
    async fn input_text(&self, device_id: &str, text: &str, submit: bool) -> Result<()>;
    async fn swipe(&self, device_id: &str, direction: SwipeDirection) -> Result<()>;
    async fn press_key(&self, device_id: &str, key: DeviceKey) -> Result<()>;
    async fn app_control(&self, device_id: &str, action: AppAction, target: &str) -> Result<String>;
    async fn screenshot_png(&self, device_id: &str) -> Result<Vec<u8>>;
    async fn get_logs(&self, device_id: &str, filter: Option<&str>, level: LogLevel, tail: usize) -> Result<String>;
}
```

### Device Auto-Resolution (`DriverManager`)
* When `device_id` is `None` or omitted in any MCP tool or CLI call:
  * Query both `AndroidDriver` and `IosDriver`.
  * If **exactly 1** device/simulator is connected/booted, automatically select it.
  * If **0** are connected, return a clear error: `"No active Android devices or booted iOS Simulators found. Run 'phonecut doctor' to check your setup."`
  * If **>1** are connected, return a clear error listing the available `device_id`s and asking the caller to specify `device_id`.

An explicit `device_id` is passed through to the backend selected by ID shape (36-char hyphenated UUID → iOS; anything else → Android).

---

## 5. Exact MCP Tools Specification (18 Tools)
Both the MCP server (`tools/call`) and CLI subcommands delegate to a unified `ToolExecutor` struct. Any state-mutating action (`tap`, `input_text`, `swipe_or_key`, `app_control`) sleeps `config.settle_ms` (default `400ms`) after execution before returning; `mobile_tap`, `mobile_input_text`, and `mobile_swipe_or_key` also accept a per-action `settle_ms` (default `350ms`, clamped `0..=5000`) that overrides that delay. `device_id` is optional on every tool and auto-resolved via `DriverManager`. Batches may be previewed with `dry_run` and can block destructive taps using `confirm_keywords` (default `pay`, `purchase`, `delete`, `transfer`, `send`) and `confirm_resource_ids` globs from config.

### Tool 1: `mobile_list_devices`
* **Description:** `List all connected Android devices/emulators and booted iOS Simulators.`
* **Parameters:** `{}`
* **Output:** JSON array of `DeviceInfo` objects.

### Tool 2: `mobile_app_control`
* **Description:** `Launch, force-stop, clear data, or open a deep link URI on a mobile app.`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
  * `action`: `"launch" | "stop" | "clear_data" | "open_deeplink"` (required)
  * `target`: `string` (required — package name, bundle ID, or deep link URI)
* **Guardrail:** Checks `config.check_package_allowed(&target)` before executing.
* **Platform Commands:**
  * **Android:**
    * `launch`: `adb -s <id> shell monkey -p <target> -c android.intent.category.LAUNCHER 1`
    * `stop`: `adb -s <id> shell am force-stop <target>`
    * `clear_data`: `adb -s <id> shell pm clear <target>`
    * `open_deeplink`: `adb -s <id> shell am start -W -a android.intent.action.VIEW -d "<target>"`
  * **iOS:**
    * `launch`: `xcrun simctl launch <id> <target>`
    * `stop`: `xcrun simctl terminate <id> <target>`
    * `clear_data`: `xcrun simctl terminate <id> <target>` followed by wiping the container returned by `xcrun simctl get_app_container <id> <target> data` (recreating `Documents`, `Library`, `tmp`).
    * `open_deeplink`: `xcrun simctl openurl <id> "<target>"`

### Tool 3: `mobile_get_ui_tree`
* **Description:** `Dump and prune the current screen's accessibility hierarchy into a token-efficient interactive element list with [ref_id] tags.`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
  * `include_non_interactive`: `bool` (optional, default `false`)
  * `diff_only`: `bool` (optional, default `false`) — when true, compare the fresh pruned tree against the per-device previous snapshot and return only nodes that were added, removed, or modified, matched by `(role, resource_id, text, content_desc)`. The diff header reports counts; if there is no previous snapshot, the tree changed by more than 70% of nodes, or the tree is empty, the full tree is returned with a `[Diff: full tree fallback ...]` header. Snapshots are persisted (default `snapshots.json` beside the ref cache, override with `PHONECUT_SNAPSHOT_PATH`) and replaced by every fresh full or diff tree.
* **Platform Commands:**
  * **Android:** `adb -s <id> exec-out uiautomator dump /dev/tty` (strip trailing `UI hierchary dumped to: /dev/tty` text if present) + foreground activity via `adb -s <id> shell dumpsys window | grep -E 'mCurrentFocus|mFocusedApp'`.
    * Must be `exec-out`, not `shell`: `uiautomator` writes the XML to `/dev/tty`, and through `adb shell` the device has no tty, so the dump is silently lost (only the status line comes back). See `docs/android-ui-dump.md`.
  * **iOS:** `idb ui describe-all --udid <id> --json`.

### Tool 4: `mobile_screenshot`
* **Description:** `Capture a device screenshot as PNG, optionally annotated with ref labels.`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
  * `max_dimension`: `u32` (default `1024`)
  * `annotate_refs`: `bool` (default `true`)
* **Behavior:** Captures PNG (`adb exec-out screencap -p` or `xcrun simctl io <id> screenshot --type=png -`), scales proportionally so `max(w, h) <= max_dimension`, and if `annotate_refs == true`, draws colored bounding boxes + `[ref_id]` tags from `RefCache`. Returns base64 PNG image content.

### Tool 5: `mobile_get_logs`
* **Description:** `Read recent device logs, optionally filtered by package and level.`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
  * `package_filter`: `string?`
  * `level`: `"error" | "warn" | "info"` (default `"error"`)
  * `tail_lines`: `usize` (default `50`)
* **Behavior:** Fetches recent `adb logcat -d` or `xcrun simctl spawn <id> log show --last 30s` filtered by level and process/package name.

### Tool 6: `mobile_tap`
* **Description:** `Tap a cached ref or explicit coordinates on a device.`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
  * `ref_id`: `u32?`
  * `x`: `i32?`
  * `y`: `i32?`
  * `long_press`: `bool` (default `false`)
  * `return_tree`: `bool` (optional, default `false`) — after the tap, capture and append the fresh pruned tree (refreshing `[ref_id]`s) to the result.
  * `settle_ms`: `u64?` (optional, default `350`, clamped `0..=5000`) — per-action wait after the tap before returning/capturing.
* **Behavior:** Resolves `(x, y)` from `RefCache.get(device_id, ref_id).center()` (or uses explicit `x, y` fallback). Executes tap (`adb shell input tap x y` or `swipe x y x y 800` for long press; `idb ui tap --udid <id> x y`). Requires exactly one of `ref_id` or both `x`/`y`. When `return_tree` is true, a tree-capture failure is appended as a `warning: ...` line instead of failing the action.

### Tool 7: `mobile_input_text`
* **Description:** `Type text into a device, optionally focusing a ref first.`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
  * `ref_id`: `u32?`
  * `text`: `string` (required)
  * `submit`: `bool` (default `false`)
  * `return_tree`: `bool` (optional, default `false`) — after typing, capture and append the fresh pruned tree (refreshing `[ref_id]`s) to the result.
  * `settle_ms`: `u64?` (optional, default `350`, clamped `0..=5000`) — per-action wait before returning/capturing.
* **Behavior:** If `ref_id` is provided, taps it first and sleeps `config.focus_ms` (default `100ms`) to ensure keyboard focus. Escapes shell characters cleanly (`%s` for spaces on Android `input text`), types text, and optionally sends `KEYCODE_ENTER` (`66`). With `return_tree`, a tree-capture failure is appended as a `warning: ...` line instead of failing the action.

### Tool 8: `mobile_swipe_or_key`
* **Description:** `Swipe in a direction or press a hardware key.`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
  * `direction`: `"up" | "down" | "left" | "right"?`
  * `key`: `"back" | "home" | "enter"?`
  * `return_tree`: `bool` (optional, default `false`) — after the action, capture and append the fresh pruned tree (refreshing `[ref_id]`s) to the result.
  * `settle_ms`: `u64?` (optional, default `350`, clamped `0..=5000`) — per-action wait before returning/capturing.
* **Behavior:** Computes percentage-based swipe coordinates (20% -> 80% along screen axis, duration determined by `config.swipe_ms`, default `200ms`) or dispatches hardware key events. Requires exactly one of `direction` or `key`. With `return_tree`, a tree-capture failure is appended as a `warning: ...` line instead of failing the action.

### Tool 9: `mobile_stay_awake`
* **Description:** `Keep the device screen awake while it is powered, or restore normal sleep.`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
  * `enabled`: `bool`
* **Platform Commands:**
  * **Android:** `adb -s <id> shell svc power stayon true|false` (CLI: `phonecut app stay-awake on|off`).
  * **iOS:** Unsupported (`idb` has no equivalent); returns an error.

### Tool 10: `mobile_capture_frames`
* **Description:** `Capture a short burst of screenshots as a frame sequence (poor man's video for display-only content).`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
  * `duration_seconds`: `u32` (default `3`)
  * `fps`: `u32` (default `2`, clamped to 1..=10; max 60 frames)
  * `max_dimension`: `u32` (default `1024`)
* **Behavior:** Repeatedly captures `screencap` frames for the requested duration and returns each as an MCP image content block. Intended for content the accessibility tree cannot express (canvas, video, images). `adb shell screenrecord` is not used because it is unavailable or unreliable on many devices; frames can be assembled into a video on the host with `ffmpeg`. Secure (FLAG_SECURE) windows capture as black by design. CLI: `phonecut frames --seconds 2 --fps 2 -o <dir>`.

### Tool 11: `mobile_scroll_to`
* **Description:** `Swipe until a text label or resource id appears, bounded by max_swipes.`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
  * `text`: `string?` — case-insensitive exact match against `text` or `content_desc`.
  * `resource_id`: `string?` — exact match against `resource_id`.
  * `direction`: `"up" | "down" | "left" | "right"` (optional, default `"down"`)
  * `max_swipes`: `u32` (optional, default `5`, clamped `0..=15`)
  * `settle_ms`: `u64?` (optional, default `350`, clamped `0..=5000`) — wait after each swipe.
* **Behavior:** Requires exactly one of `text` or `resource_id`. Captures and prunes the tree, searches for the target, and when absent swipes in `direction` (duration from `config.swipe_ms`), waits `settle_ms`, and repeats. On a hit, returns a `Found ... after N swipe(s).` line with the matched node's class/text/resource-id/bounds/ref (when clickable) followed by the full pruned tree. On exhausting `max_swipes`, returns a `NotFound: ... after N swipe(s) in <direction> (max_swipes=M).` line with the final tree. CLI: `phonecut scroll-to --text "Save" [--resource-id ...] [--direction down] [--max-swipes 5] [--settle-ms 350]`.

### Tool 12: `mobile_wait_for`
* **Description:** `Wait until a text label or resource id appears (or disappears), bounded by timeout_ms.`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
  * `text`: `string?` — case-insensitive substring against `text` and `content_desc`.
  * `resource_id`: `string?` — exact match against `resource_id`. Requires exactly one of `text` or `resource_id`.
  * `state`: `"visible" | "gone"` (optional, default `"visible"`)
  * `timeout_ms`: `u32` (optional, default `5000`, clamped `0..=30000`)
  * `poll_interval_ms`: `u64` (optional, default `250`, clamped `0..=60000`)
  * `return_tree`: `bool` (optional, default `true`)
* **Behavior:** Polls the pruned UI tree (including non-interactive nodes) at the poll interval, refreshing refs each time. On success returns `Found/Gone <query> after <elapsed>ms.` followed by the pruned tree when `return_tree` is true. On timeout returns a tool error containing `Timeout: ...`, the foreground package/activity, elapsed time, and the final pruned tree. CLI: `phonecut wait-for --text "Save" [--state gone] [--timeout-ms 5000] [--poll-interval-ms 250] [--no-tree]`.

### Tool 13: `mobile_batch_actions`
* **Description:** `Run up to 10 ordered actions, aborting on failure, with optional dry-run and destructive-action guardrails.`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
  * `steps`: array of 1..=10 step objects. Each step has an `action` tag:
    * `tap`: `ref_id?` or `x` + `y`, `long_press?`, `settle_ms?`
    * `input_text`: `text` (required), `ref_id?` or `x` + `y`, `submit?`, `settle_ms?`
    * `swipe_or_key`: exactly one of `direction` (`up`/`down`/`left`/`right`) or `key` (`back`/`home`/`enter`), `settle_ms?`
    * `wait_for`: exactly one of `text` or `resource_id`, `state?`, `timeout_ms?`, `poll_interval_ms?`
    * Every step's `settle_ms` overrides the batch-level `settle_ms` (default `350`, clamped `0..=5000`) for non-wait steps.
  * `settle_ms`: `u64?` (batch default for non-wait steps, default `350`, clamped `0..=5000`)
  * `dry_run`: `bool?` (default: config `dry_run`, else `false`). Previews steps without touching the device and reports planned/blocked steps.
  * `confirm`: `bool?` (default `false`) — execute even when a destructive-action rule would block a tap.
  * `return_tree`: `bool?` (default `true`) — include the final pruned tree.
  * `return_diff`: `bool?` (default `true`) — include a diff against the pre-batch tree.
* **Guardrails:** Before a ref-based tap, the target node is inspected. A block is raised when its `text` or `content_desc` contains a case-insensitive `confirm_keywords` substring, or its `resource_id` matches a configured `confirm_resource_ids` glob. A blocked step reports the rule and the target's ref, class, text, content-desc, resource id, and bounds. Coordinate taps cannot be inspected and are allowed. Set `confirm_keywords: []` in config to disable keyword blocking.
* **Behavior:** Validates all steps before execution, refreshes refs before every ref-based step, and executes steps in order. On success returns `Batch completed: N/N steps in <elapsed>.`, concise per-step summaries, the final pruned tree, and the diff. On failure returns a tool error containing `Batch aborted at step I/N: <error>`, the latest tree, and the diff; later steps are not executed. CLI: `phonecut batch --steps-json steps.json [--step '{"action":"tap","ref_id":1}'] [--device ID] [--settle-ms 350] [--dry-run] [--no-dry-run] [--confirm] [--no-tree] [--no-diff]`.

### Tool 14: `mobile_install_apk`
* **Description:** `Install an APK on a device; pass `--replace` when re-installing an already-installed package.`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
  * `local_path`: `string` (required) — host path to the `.apk` file to install
  * `replace`: `bool` (optional, default `false`) — pass `true` to re-install over an existing package (`adb install -r`)
* **Platform Commands:**
  * **Android:** `adb -s <id> install <local_path>` (or `adb -s <id> install -r <local_path>` when `replace` is true) — host-side `adb install` via process runner so non-zero exit codes surface and host paths work.
  * **iOS:** Unsupported (`.apk` is Android-only); returns an error.
* **CLI:** `phonecut install-apk <path> [--replace]`.

### Tool 15: `mobile_uninstall_apk`
* **Description:** `Uninstall a package from a device.`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
  * `package`: `string` (required) — package name to uninstall
* **Guardrail:** Checks `config.check_package(&package)` against `allow_packages`/`deny_packages` before executing.
* **Platform Commands:**
  * **Android:** `adb -s <id> uninstall <package>` — host-side `adb uninstall` via process runner so non-zero exit codes surface.
  * **iOS:** Unsupported (package names are Android-only); returns an error.
* **CLI:** `phonecut uninstall-apk <package>`.

### Tool 16: `mobile_push_file`
* **Description:** `Push a local host file to a path on the device.`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
  * `local_path`: `string` (required) — host path of the file to push
  * `device_path`: `string` (required) — destination path on the device
* **Platform Commands:**
  * **Android:** `adb -s <id> push <local_path> <device_path>` — host-side `adb push` via process runner; `adb` reports a clear error if the host file is missing or the device parent directory does not exist.
  * **iOS:** Unsupported; returns an error.
* **CLI:** None (MCP-only).

### Tool 17: `mobile_pull_file`
* **Description:** `Pull a file from the device to a local host path.`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
  * `device_path`: `string` (required) — path of the file on the device
  * `local_path`: `string` (required) — host destination path
* **Platform Commands:**
  * **Android:** `adb -s <id> pull <device_path> <local_path>` — host-side `adb pull` via process runner; `adb` reports a clear error if the device file does not exist.
  * **iOS:** Unsupported; returns an error.
* **CLI:** None (MCP-only).

### Tool 18: `mobile_onboarding`
* **Description:** `Report whether a device is ready and, when not, onboarding steps for wireless or USB debugging.`
* **Parameters:**
  * `device_id`: `string?` (auto-resolved when omitted)
* **Behavior:** Verifies adb/simctl/idb connectivity, per-device authorization state, and Android daemon/`ui_automation` reachability; returns readiness plus onboarding steps when not ready.

---

## 6. The 4-Stage UI-Tree Pruning Pipeline (`src/pruner/mod.rs`)
Raw `uiautomator` dumps often exceed 20,000 tokens. Apply these 4 deterministic passes:

1. **Stage 1 — Viewport & Visibility Culling:**
   * Drop nodes where `!node.visible` or `!node.bounds.is_valid(screen_w, screen_h)`.
2. **Stage 2 — Label & Text Hoisting:**
   * If a node has `clickable == true` and lacks direct `text` / `content_desc`, recursively gather text/descriptions from non-clickable descendants, join with `" | "`, and assign to the clickable parent. Mark those consumed children so they are not duplicated.
3. **Stage 3 — Structural Container Flattening:**
   * Recursively unwrap wrapper nodes (`FrameLayout`, `LinearLayout`, `RelativeLayout`, `ViewGroup`, `ScrollView`, `XCUIElementTypeOther`) that have `clickable == false`, no `text`, no `content_desc`, and no meaningful `resource_id`.
4. **Stage 4 — Ref Assignment & Compact Serialization:**
   * Assign contiguous `[ref_id]` values `1..=N` in DFS pre-order to clickable nodes only; non-clickable nodes receive no ref.
   * Serialize a compact Markdown tree: one line per node, indented two spaces per depth with a `- ` marker, prefixed with `[ref_id] ` when clickable, then `class_name` and optional `text=...` / `content-desc=...` / `res=...` fields (JSON-escaped, omitted when empty or absent), `bounds="x1,y1,x2,y2"`, and the flags ` clickable`, ` enabled`, ` focused`, and ` checked=true|false` when set.
   * Emit the resulting `PrunedTree { root, refs, markdown }`; `refs` maps each ref id to its `Rect` for action resolution.

## 7. Telemetry (`phonecut stats`)

Every UI-tree dump and tool invocation is aggregated in `StatsStore` and
persisted atomically to `$XDG_STATE_HOME/phonecut/stats.json` (schema version
1). The store records:

* `raw_bytes` / `pruned_bytes`: bytes of the raw XML/JSON dump vs the pruned
  Markdown tree, summed across all dumps.
* `tokens_saved`: `(raw_bytes - pruned_bytes) / 4` (4 chars/token heuristic).
* `tool_counts`: invocation count per MCP tool name.
* `settle_avg_ms`: mean settle delay actually slept across actions.
* `last_updated`: unix seconds of the most recent record.

`phonecut stats` prints a human summary; `phonecut stats --json` emits the
`{"ok": true, "output": {...}}` envelope with the same fields.

## 8. Doctor (`phonecut doctor`)

`phonecut doctor` verifies the runtime environment and configuration:

* `config: ok` plus the config source (file path or built-in defaults).
* Config health: `settle_ms`, `allow_packages`, `deny_packages`,
  `confirm_keywords` ranges, and deny/allow glob validity (`config validate`).
* `adb`: presence and parsed version (`adb version`).
* `simctl` / `idb`: presence on macOS.
* `devices`: count and per-device platform + authorization state
  (`device`/`offline`/`unauthorized`); `authorized` is true only for `device`.

Human output is line-oriented; `phonecut doctor --json` emits the
`{"ok": true, "output": {...}}` envelope with structured `config`, `tools`,
and `devices` fields. The command exits nonzero when any required tool is
missing or config validation fails.

## 9. Settle profiles and idle detection

Platform settle profiles replace the flat 350ms action delay:

| Profile | Delay |
|---|---|
| `ios_simulator` | 150ms |
| `android_usb` | 300ms |
| `android_emulator` | 300ms |
| `android_wireless` | 450ms |

An explicit per-call `settle_ms` always wins. Config `settle_profile` may pin
one of the four names or `config` (use `settle_ms` verbatim). The profile is
otherwise detected from the device id: a 36-char UUID is iOS, `emulator-*` is
an emulator, `host:port` is wireless adb, and everything else is USB.

With `idle_detection` (default true), after the profile floor the executor
polls pruned-tree hashes every 100ms until two consecutive hashes match, or
`max_settle_ms` (default 3000) elapses. Set `idle_detection: false` to use only
the floor delay.

## 10. Token-budget CI gate

`tests/fixtures` holds a 10-dump corpus (dense feeds, settings, forms, modals,
webviews; Android XML + iOS JSON) and a `budget.json` manifest with per-fixture
pruned-byte ceilings and a 70% mean-reduction target. `cargo test --test
token_budget` verifies deterministic markdown/refs, per-fixture ceilings, and
mean reduction; it is a required check in CI on stable and MSRV.