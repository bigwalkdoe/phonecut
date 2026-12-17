# `phonecut` — Master Engineering & Architecture Blueprint

## 1. Overview & Product Vision
`phonecut` is a fast, zero-dependency, single-binary **Model Context Protocol (MCP) server** written in Rust that enables AI coding agents (OpenCode, Cursor, Claude Code) to inspect, drive, and debug **Android devices/emulators** and **iOS Simulators**.

Instead of relying on slow, token-expensive raw screenshot loops, `phonecut` dumps native accessibility hierarchies (`uiautomator` on Android, `idb` on iOS), prunes non-interactive layout bloat by ~85%, assigns deterministic numeric `[ref_id]` aliases to interactive elements, and executes sub-second actions.

---

## 2. Tech Stack & Crate Selection
* **Language:** Rust (Edition 2021, MSRV 1.80+)
* **Async Runtime:** `tokio` (`full` features) for async subprocess execution (`adb`, `xcrun`, `idb`) and stdio JSON-RPC transport.
* **MCP Transport & Protocol:** `rmcp` (official Rust MCP SDK) or lightweight custom `serde_json` JSON-RPC 2.0 over `tokio::io::{stdin, stdout}` (prefer `rmcp` if available, fallback to clean JSON-RPC 2.0 `stdio` handler with `schemars` for tool schemas).
* **CLI Framework:** `clap` (`derive` feature) for `phonecut serve`, `phonecut install`, and `phonecut doctor`.
* **XML Parsing:** `quick-xml` for zero-allocation, high-speed parsing of Android `uiautomator` dumps.
* **Image Processing (Set-of-Mark):** `image` + `imageproc` + `ab_glyph` (with an embedded minimal TTF font via `include_bytes!`) for downscaling screenshots and drawing `[ref_id]` bounding boxes.
* **Error Handling & Logging:** `anyhow`, `thiserror`, and `tracing` (configured strictly to write to `stderr` so `stdout` remains clean for MCP JSON-RPC frames).

---

## 3. Repository & Module Structure
```text
phonecut/
├── Cargo.toml
├── SPEC.md
├── assets/
│   └── JetBrainsMono-Regular.ttf   # Minimal embedded font for Set-of-Mark overlays
└── src/
    ├── main.rs                     # CLI entrypoint (`serve`, `install`, `doctor`)
    ├── config.rs                   # Guardrails, package allow/denylists, settle delays
    ├── mcp/
    │   ├── mod.rs                  # MCP server initialization & stdio loop
    │   └── tools.rs                # 8 MCP tool definitions, JSON schemas & handlers
    ├── driver/
    │   ├── mod.rs                  # `DeviceDriver` trait + unified types (`UiNode`, `Rect`, `DeviceInfo`)
    │   ├── android.rs              # `adb` backend (`uiautomator`, `input`, `am`, `logcat`, `screencap`)
    │   └── ios.rs                  # `xcrun simctl` + `idb` backend
    ├── pruner/
    │   ├── mod.rs                  # 4-stage UI tree pruning pipeline & Markdown serializer
    │   ├── android_xml.rs          # `quick-xml` parser for Android hierarchy
    │   └── ios_json.rs             # `serde_json` parser for `idb ui describe-all`
    ├── state/
    │   └── ref_cache.rs            # Per-device stateful `[ref_id] -> Rect` bounding box cache
    ├── vision/
    │   └── annotator.rs            # Screenshot downscaling & Set-of-Mark `[ref_id]` box renderer
    └── installer/
        └── mod.rs                  # Auto-configures OpenCode, Cursor, and Claude Code MCP JSONs
```

---

## 4. Core Abstractions (`src/driver/mod.rs`)

```rust
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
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

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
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
    pub fn is_valid(&self, screen_w: i32, screen_h: i32) -> bool {
        self.x2 > self.x1
            && self.y2 > self.y1
            && self.x2 > 0
            && self.y2 > 0
            && self.x1 < screen_w
            && self.y1 < screen_h
    }
}

#[derive(Debug, Clone)]
pub struct RawUiNode {
    pub class_name: String,
    pub resource_id: Option<String>,
    pub text: Option<String>,
    pub content_desc: Option<String>,
    pub clickable: bool,
    pub enabled: bool,
    pub focused: bool,
    pub checked: Option<bool>,
    pub visible: bool,
    pub bounds: Rect,
    pub children: Vec<RawUiNode>,
}
```

### `DeviceDriver` Trait
Every platform backend must implement:
* `async fn list_devices(&self) -> Result<Vec<DeviceInfo>>`
* `async fn screen_size(&self, device_id: &str) -> Result<(i32, i32)>`
* `async fn dump_ui_tree(&self, device_id: &str) -> Result<(String, RawUiNode)>` *(returns `(foreground_activity_or_bundle, root_node)`)*
* `async fn tap(&self, device_id: &str, x: i32, y: i32, long_press: bool) -> Result<()>`
* `async fn input_text(&self, device_id: &str, text: &str, submit: bool) -> Result<()>`
* `async fn swipe(&self, device_id: &str, direction: SwipeDirection) -> Result<()>`
* `async fn press_key(&self, device_id: &str, key: DeviceKey) -> Result<()>`
* `async fn app_control(&self, device_id: &str, action: AppAction, target: &str) -> Result<String>`
* `async fn screenshot_png(&self, device_id: &str) -> Result<Vec<u8>>`
* `async fn get_logs(&self, device_id: &str, filter: Option<&str>, level: LogLevel, tail: usize) -> Result<String>`

---

## 5. Exact MCP Tools Specification (8 Tools)
All tools return structured MCP text content. Any action modifying UI state waits `config.settle_ms` (default `400ms`) before resolving.

1. **`mobile_list_devices`**
   * **Input:** `{}`
   * **Behavior:** Queries `adb devices -l` and `xcrun simctl list devices booted --json` concurrently, returning a combined list of active targets.
2. **`mobile_app_control`**
   * **Input:** `{ "device_id": string, "action": "launch" | "stop" | "clear_data" | "open_deeplink", "target": string }`
   * **Guardrail Check:** Rejects if `target` matches `deny_packages` (or is absent from `allow_packages` when configured).
   * **Android Mapping:**
     * `launch`: `adb -s <id> shell monkey -p <target> -c android.intent.category.LAUNCHER 1`
     * `stop`: `adb -s <id> shell am force-stop <target>`
     * `clear_data`: `adb -s <id> shell pm clear <target>`
     * `open_deeplink`: `adb -s <id> shell am start -W -a android.intent.action.VIEW -d "<target>"`
   * **iOS Mapping:**
     * `launch`: `xcrun simctl launch <id> <target>`
     * `stop`: `xcrun simctl terminate <id> <target>`
     * `clear_data`: Uninstall + reinstall or reset app container via `simctl get_app_container <id> <target> data`
     * `open_deeplink`: `xcrun simctl openurl <id> "<target>"`
3. **`mobile_get_ui_tree`**
   * **Input:** `{ "device_id": string, "include_non_interactive": bool (default false) }`
   * **Behavior:** Dumps raw hierarchy, runs the 4-stage pruner, populates `RefCache` for `device_id`, and returns compact Markdown.
4. **`mobile_screenshot`**
   * **Input:** `{ "device_id": string, "max_dimension": u32 (default 1024), "annotate_refs": bool (default true) }`
   * **Behavior:** Captures PNG (`adb exec-out screencap -p` or `xcrun simctl io <id> screenshot --type=png -`), scales proportionally so `max(w, h) <= max_dimension`, and if `annotate_refs == true`, draws colored bounding boxes + `[ref_id]` tags from `RefCache`. Returns base64 PNG image content.
5. **`mobile_get_logs`**
   * **Input:** `{ "device_id": string, "package_filter": string?, "level": "error" | "warn" | "info" (default "error"), "tail_lines": usize (default 50) }`
   * **Behavior:** Fetches recent `adb logcat -d` or `xcrun simctl spawn <id> log show --last 30s` filtered by level and process/package name.
6. **`mobile_tap`**
   * **Input:** `{ "device_id": string, "ref_id": u32?, "x": i32?, "y": i32?, "long_press": bool (default false) }`
   * **Behavior:** Resolves `(x, y)` from `RefCache.get(device_id, ref_id).center()` (or uses explicit `x, y` fallback). Executes tap (`adb shell input tap x y` or `swipe x y x y 800` for long press; `idb ui tap --udid <id> x y`).
7. **`mobile_input_text`**
   * **Input:** `{ "device_id": string, "ref_id": u32?, "text": string, "submit": bool (default false) }`
   * **Behavior:** If `ref_id` is provided, taps it first and sleeps `150ms` to ensure keyboard focus. Escapes shell characters cleanly (`%s` for spaces on Android `input text`), types text, and optionally sends `KEYCODE_ENTER` (`66`).
8. **`mobile_swipe_or_key`**
   * **Input:** `{ "device_id": string, "direction": "up" | "down" | "left" | "right"?, "key": "back" | "home" | "enter"? }`
   * **Behavior:** Computes percentage-based swipe coordinates (20% -> 80% along screen axis, 300ms duration) or dispatches hardware key events.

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
