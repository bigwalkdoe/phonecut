# phonecut Phase 4 — MCP Server, Config, Installer, CLI Design

**Date:** 2026-12-17
**Status:** approved (short design)

## Intent

Finish `phonecut` as a usable single binary. Phases 1–3 delivered the pruner, Android/iOS drivers, `RefCache`, and screenshot annotator (78 tests green). Phase 4 adds what SPEC.md sections 3 and 5 describe: the 8 MCP tools over a stdio JSON-RPC 2.0 server, guardrail/settle configuration, MCP config installation for OpenCode, Cursor, and Claude Code, and the `phonecut serve | install | doctor` CLI.

## Goals

- A stdio MCP server (`phonecut serve`) speaking JSON-RPC 2.0: `initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call`; one JSON message per line on stdin/stdout; logs strictly on stderr.
- The 8 SPEC section 5 tools with `schemars`-generated input schemas: `mobile_list_devices`, `mobile_app_control`, `mobile_get_ui_tree`, `mobile_screenshot`, `mobile_get_logs`, `mobile_tap`, `mobile_input_text`, `mobile_swipe_or_key`.
- `Config` guardrails: `settle_ms` (default 400), `allow_packages`/`deny_packages` glob lists, loaded from `$PHONECUT_CONFIG` or `~/.config/phonecut/config.json` with defaults when absent.
- `phonecut install` merges a `phonecut` MCP entry into OpenCode (`~/.config/opencode/opencode.json`, `mcp.phonecut`), Cursor (`~/.cursor/mcp.json`, `mcpServers.phonecut`), and Claude Code (`~/.claude.json`, `mcpServers.phonecut`) without disturbing existing content.
- `phonecut doctor` reports config validity, tool availability (`adb`, `simctl`, `idb`), and discovered devices.

## Non-goals

- Live devices or emulators in tests (fake executables and mocked `DeviceDriver`s only).
- `rmcp` (not in the approved manifest); resources/prompts/notifications beyond `initialize`/`tools`.
- Changing Phase 1–3 signatures or behavior except additive helpers.

## Approaches

1. **MCP transport:** custom `serde_json` JSON-RPC 2.0 loop over `tokio::io::{stdin, stdout}`. The approved manifest has no `rmcp`; `schemars` supplies the tool schemas. Rejected `rmcp` because adding it contradicts the supplied manifest.
2. **Driver dispatch:** add an object-safe `async_trait` adapter `DynDeviceDriver`, implemented for `AndroidDriver`, `IosDriver`, and test mocks, so `Tools` holds `Arc<dyn DynDeviceDriver>` and tests can inject mocks; route by `device_id` (iOS simulator UUID heuristic, else Android). Rejected enum dispatch because mock injection for every tool test would require building fake executables, rejected a blanket impl because AFIT future `Send` is not guaranteed for generic `T`, and rejected changing the Phase 3 AFIT trait.
3. **Tool surface:** one `Tools` struct owning `Config`, `RefCache`, and both drivers, exposing `list_tools()` and `call(name, args) -> Option<ToolResult>`. Handler failures and argument errors are MCP tool results with `isError: true`; only unknown tool names are JSON-RPC `-32602`.

## Decisions

- **Manifest:** apply the supplied manifest (metadata, `[[bin]]`, deps) with two version reconciliations: keep `quick-xml = "0.41"` (existing parser uses `XmlVersion`, absent in 0.37) and `imageproc = "0.24.1"` (proven with `image 0.25`; 0.25 unproven and uncached). Everything else (including `schemars 0.8`, `dirs 5.0`, `clap 4.5`, `base64 0.22`, `globset 0.4`, `async-trait 0.1`) is taken as pasted.
- **Guardrail scope:** `deny_packages` applies to every app-control action; `allow_packages`, when non-empty, applies only to package actions (`launch`, `stop`, `clear_data`), not `open_deeplink` (URLs are not packages).
- **`include_non_interactive`:** when true, `mobile_get_ui_tree` still culls invisible/off-screen nodes (Stage 1) and still assigns refs, but skips label hoisting (Stage 2) and container flattening (Stage 3), keeping wrappers and label nodes in the Markdown. Implemented as additive `pruner::prune_tree_opts(..., include_non_interactive)`.
- **Screenshot refs:** add `RefCache::refs(device_id) -> Vec<(u32, Rect)>` sorted by ref id so annotation is deterministic.
- **Foreground header:** `mobile_get_ui_tree` prefixes `Foreground: <activity-or-bundle>` when the driver reports one.
- **Best-effort platform discovery:** `mobile_list_devices` queries both drivers concurrently; if one fails and the other succeeds, return the successful list; if both fail, return a tool error.
- **Tool result errors:** argument parsing, validation (missing `ref_id`/`x,y`, both/neither direction+key), guardrail rejection, and driver failures return `content: [{type:"text", text:"..."}]` with `isError: true`. Success text results use one `text` block; screenshot uses one `image` block (`mimeType: "image/png"`, standard base64).
- **Settle delays:** UI-modifying tools (`mobile_app_control`, `mobile_tap`, `mobile_input_text`, `mobile_swipe_or_key`) sleep `config.settle_ms` after the action resolves; `mobile_input_text` taps a ref then waits a fixed 150 ms before typing.
- **Installer merge:** read and validate all existing JSON first (error on malformed JSON or non-object roots/target keys, never overwrite or partially update), preserve all unrelated keys/servers and existing file permissions, set the `phonecut` entry, write pretty JSON + newline via sibling temp file + rename; create parent dirs; new files mode `0600` on Unix; report `Created`/`Updated`/`Unchanged` per target. Paths derive from the home directory; tests inject `home` + `binary`.
- **iOS default tool invocation:** `IosDriver::new()` invokes `xcrun` with a `simctl` argument prefix (matching SPEC section 5), while `IosDriver::with_tools` continues invoking injected tool paths directly with no prefix so existing Phase 3 tests are unaffected.
- **CLI:** `serve` is the only mode that owns stdout for protocol; `install`/`doctor` print human output to stdout. Tracing writes only to stderr, default `warn`, `RUST_LOG`-overridable. `doctor` exits 0 with missing optional tools, nonzero only when the config file is malformed.
- **Protocol:** support `2024-11-05` (default) and `2025-03-26`; echo a supported client `protocolVersion`, otherwise respond with the default. Notifications get no response; parse errors reply `-32700` with `id: null`; invalid requests `-32600`; unknown methods `-32601`; unknown tools `-32602`. No batch arrays.

## What's left to the builder

The exact file breakdown, interfaces, test assertions, and step order are in `docs/superpowers/plans/2026-12-17-phonecut-phase4-mcp-cli-installer.md`. SPEC.md sections 3 and 5 remain the authority for tool inputs, mappings, and config semantics.
