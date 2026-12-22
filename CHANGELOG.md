# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- `mobile_install_apk`/`mobile_uninstall_apk` MCP tools and `phonecut install-apk`/`phonecut uninstall-apk` CLI commands for APK install/uninstall. Uses host-side `adb install`/`adb uninstall` via process runner so host paths work and non-zero exit codes surface; `uninstall_apk` enforces `allow_packages`/`deny_packages`.
- `mobile_push_file`/`mobile_pull_file` MCP tools for host↔device file transfer via host-side `adb push`/`adb pull`.
- CLI parity: `tap` adds `--x/--y/--long-press`; `type` adds `--x/--y`, matching MCP behavior.
- Scroll-to demo verified end-to-end on real device (CPH2591): `mobile_scroll_to` → `mobile_tap` by returned ref.

## [1.1.0] - 2026-12-21

### Added
- Android fast path: direct ADB smart-socket client (`host:transport/shell/exec/forward`) to avoid per-command `adb` process spawns on the hot path.
- On-device instrumentation daemon (`com.phonecut.agent`, self-targeted `am instrument`) with NDJSON TCP protocol for in-memory UiAutomation hierarchy dumps and event-driven quiet-window idle wait.
- Socket-first warm connect for standalone CLI calls (skips forward/pm-path/bootstrap when daemon is already warm/reachable).
- `phonecut doctor` now reports daemon reachability and `ui_automation` availability.
- Daemon protocol smoke tests and real-device benchmark documentation.
- Agent status screen rebuilt as a dark diagnostics dashboard: live health pill, metric grid, conditional OEM hint, last-10 action history, primary/secondary actions, and copyable diagnostics JSON.
- `ping`/`stats` now expose a synchronized 10-entry ring buffer of recent actionable commands (`ts`, `method`, `duration_ms`, `ok`, newest first).

### Changed
- Android fallback dump path now tries `uiautomator dump --compressed /proc/self/fd/1` before `/dev/tty`.
- Web UI/docs updated with v1.1 progress and real Android 15 hardware benchmarks (dump 80.8ms, wait_idle 7.8ms).

## [1.0.0] - 2026-12-20

Stable GA release. All MCP tools, CLI commands, config fields, and JSON
envelopes are now covered by Semantic Versioning guarantees.

### Added

- Platform settle profiles: `ios_simulator` 150ms, `android_usb` /
  `android_emulator` 300ms, `android_wireless` 450ms. Explicit per-call
  `settle_ms` always wins; `settle_profile` in config can pin a profile or
  `config` to use `settle_ms` verbatim.
- `idle_detection` (default true) polls pruned-tree hashes every 100ms after
  the settle floor until two consecutive hashes match, capped by
  `max_settle_ms` (default 3000). Disable with `idle_detection: false`.
- Token-budget fixture corpus (`tests/fixtures`) and the `token_budget`
  integration test: mean byte reduction ≥70%, per-fixture byte ceilings, and
  deterministic refs/markdown across repeated prunes. Wired as a required CI
  check on stable and MSRV.

### Changed

- Settle delays are now profile-based by default rather than a flat 350ms;
  the published corpus mean reduction is 72.5% (measured, not estimated).

### SemVer guarantees (as of 1.0.0)

- MCP tool names, input schemas, and JSON-RPC envelopes are stable: additions
  are backwards-compatible within 1.x; breaking changes require a 2.0.
- CLI success/error envelopes (`{"ok":true,"output":...}` /
  `{"ok":false,"error":...}`) are stable.
- Config keys and defaults are stable; new keys are additive with defaults.
- Pruned-tree markdown format and `[ref_id]` assignment are stable.

## [0.9.0] - 2026-12-20

### Added

- `phonecut stats` CLI command and telemetry: raw vs pruned bytes, estimated
  tokens saved (4 chars/token), per-tool invocation counts, and average settle
  latency persisted to `$XDG_STATE_HOME/phonecut/stats.json` with `--json` and
  human summaries.
- `phonecut doctor --json` enhancements: parsed `adb` version, per-device
  authorization state (`device`/`offline`/`unauthorized`), `idb` reachability,
  config source/path, settle/allow/deny/confirm-keyword ranges, and deny/allow
  glob validity. Human output keeps the previous `tool: ok|failed` lines.

### Changed

- Internal `dump_ui_tree` contract now returns the raw dump byte count alongside
  the foreground and pruned tree, enabling telemetry and token-budget
  accounting. Public MCP/JSON output is unchanged.

## [0.8.0] - 2026-12-20

### Added

- `mobile_batch_actions` MCP tool and `phonecut batch` CLI command: run up to 10
  ordered `tap` / `input_text` / `swipe_or_key` / `wait_for` steps with per-step
  `settle_ms`, abort on the first failure with step index, error, latest tree,
  and a diff against the pre-batch tree, and a single consolidated final tree.
  Refs are refreshed before ref-based steps. Steps can be supplied as a JSON
  file (`--steps-json`, `-` for stdin) and/or repeatable `--step` flags.
- Destructive-action guardrails: `confirm_keywords` (default `pay`, `purchase`,
  `delete`, `transfer`, `send`) and optional `confirm_resource_ids` globs in
  config block matching taps in batches. Batches accept `dry_run: Option<bool>`
  (falling back to config `dry_run`) to preview planned/blocked steps without
  touching the device, and `confirm` to bypass a block deliberately. Blocked
  steps report the target ref, class, text, content-desc, resource id, bounds,
  and the matched rule.

## [0.7.0] - 2026-12-20

### Added

- `mobile_wait_for` MCP tool and `phonecut wait-for` CLI command: poll the pruned
  UI tree until a case-insensitive text substring or exact resource id becomes
  visible or disappears, with a bounded timeout and poll interval. Returns the
  elapsed time and a fresh tree/refs on success; on timeout returns an error
  with the foreground package/activity and the final tree. `return_tree`
  defaults to true.

## [0.6.0] - 2026-12-20

### Added

- Semantic diff mode for UI trees: `phonecut tree --diff` and
  `mobile_get_ui_tree` with `diff_only` compare against a per-device snapshot
  and return only added/removed/modified nodes (matched by role, resource id,
  text, and content description), falling back to the full tree when there is
  no snapshot or more than 70% of nodes changed. Snapshots persist to
  `snapshots.json` beside the ref cache (override with `PHONECUT_SNAPSHOT_PATH`).
- `mobile_scroll_to` / `phonecut scroll-to`: swipe until a `text` or
  `resource_id` appears, bounded by `max_swipes` (default 5, max 15), with a
  structured not-found result that includes the final tree.
- `return_tree` and `settle_ms` on `mobile_tap`, `mobile_input_text`, and
  `mobile_swipe_or_key`: after the action, optionally capture and append a
  fresh tree (refreshing refs) and wait a per-action delay (default 350ms,
  clamped 0..=5000). A tree-capture failure is reported as a warning and does
  not fail the action.
- CLI parity: `--tree` and `--settle-ms <MS>` for `tap`/`type`/`swipe`/`key`,
  and `--diff` for `tree`.

## [0.5.0] - 2026-12-19

### Added

- `mobile_capture_frames` MCP tool and `phonecut frames` CLI command: a timed
  screencap burst returned as image content, for content the UI tree can't
  express (video, images, canvas). Frames can be assembled into a video with
  ffmpeg on the host.

## [0.4.0] - 2026-12-19

### Added

- `mobile_stay_awake` MCP tool and `phonecut app stay-awake on|off` (also in
  the interactive shell) to keep the Android screen awake while powered.
  Unsupported on iOS simulators.

### Fixed

- Android UI-tree dumps now run `uiautomator dump` through `adb exec-out`
  instead of `adb shell`. Through `shell` the device has no tty, so the XML
  written to `/dev/tty` was silently lost and `phonecut tree` failed with
  `no <node> found in uiautomator dump`. See `docs/android-ui-dump.md`.
- Device resolution now rejects Android devices that adb lists but cannot
  drive (`unauthorized`, `offline`) with a hint to enable USB debugging and
  accept the RSA prompt, instead of failing later inside adb.
- `phonecut logs` now reads the logcat priority from its field in standard
  `threadtime` lines instead of the first character of the line, which made
  every real log line rank 0 and filtered all output away.

## [0.3.0]

- Previous released version.
