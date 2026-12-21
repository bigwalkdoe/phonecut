---
name: phonecut
description: Drive and inspect a real Android phone (or iOS simulator) through phonecut - dump a pruned UI tree, tap or type by [ref_id], read logs, take screenshots. Use when a task needs real device interaction, mobile app debugging, or verifying UI on a phone.
---

# phonecut

Token-efficient mobile control for AI agents. Two ways in:

- **CLI** (any shell): `phonecut <command>`
- **MCP** (`stdio` server): `phonecut serve` exposes the `mobile_*` tools

## When to use it

- The user asks you to look at, tap, type on, or inspect their phone.
- You are debugging a mobile app and need the real UI hierarchy or logcat.
- You need a screenshot of an actual device.

Don't use it for emulator-free UI review of a web app - use a browser tool for that.

## Quick start

```bash
curl -fsSL https://raw.githubusercontent.com/bigwalkdoe/phonecut/main/install.sh | sh   # or: brew install bigwalkdoe/tap/phonecut / cargo install phonecut
phonecut doctor      # verifies adb/simctl/idb, device authorization, and config
phonecut install     # wires the MCP server into your agent automatically
```

- Prerequisites: Android needs `adb` on `PATH`; the default device path is
  Internet/Wireless debugging (Android 11+ Developer options > Wireless
  debugging: pair with the pairing code shown, then `adb connect <ip>:<port>`).
  The alternative is USB debugging plus a cable and accepting the RSA prompt.
  iOS Simulator (macOS) needs `xcrun simctl` and `idb`.
- Config: `phonecut config show` / `phonecut config validate`.
- Guardrail: `PHONECUT_DENY_PACKAGES` blocks settings, wallet and banking apps.

## The optimal loop

1. **Find the device** - `phonecut devices` (skip when exactly one is connected; commands auto-resolve it).
2. **Dump the tree first** - `phonecut tree`. This is cheap and gives you `[ref_id]`s.
3. **Act by ref, never by guessed coordinates** - `phonecut tap <ref>` / `phonecut type <ref> "<text>" [--submit]`.
4. **Re-dump after every action** - refs are only valid for the latest dump of that device. Refs from an older dump will be rejected or point at the wrong element. Use `phonecut tree --diff` or `mobile_get_ui_tree` with `diff_only` to get only what changed. Actions can return the fresh tree directly: `phonecut tap <ref> --tree` or `mobile_tap` with `return_tree: true` (plus `settle_ms`, default 350, clamped 0..=5000).
5. **On failure, read the logs** - `phonecut logs --package <pkg> --level error --tail 50`.
6. **Screenshot only when stuck** - `phonecut screenshot -o /tmp/screen.png` costs far more than a tree dump; use it to see what the tree cannot express (images, canvas, layout issues).

## Rules of thumb

- One action, one fresh dump. Never chain taps on stale refs.
- Prefer `tree` over `screenshot`; prefer `ref_id` over `x/y`.
- If a device is `unauthorized`, ask the user to enable USB debugging and accept the RSA prompt, or prefer Internet/Wireless debugging (pair, then `adb connect <ip>:<port>`); do not retry blindly.
- Keep the screen awake during long sessions: `phonecut app stay-awake on` (Android; restore with `off`).
- If two devices are connected (e.g. USB + Wi-Fi), pass `--device <id>` (CLI) or `device_id` (MCP).

## Command map

| Goal | CLI | MCP tool |
|---|---|---|
| List devices | `phonecut devices` | `mobile_list_devices` |
| Dump pruned tree | `phonecut tree [--refs] [--diff]` | `mobile_get_ui_tree` (`diff_only`) |
| Scroll until found | `phonecut scroll-to --text "Save" [--max-swipes 5]` | `mobile_scroll_to` |
| Wait for condition | `phonecut wait-for --text "Save" [--state gone] [--timeout-ms 5000]` | `mobile_wait_for` |
| Run an ordered batch | `phonecut batch --steps-json steps.json [--step '{"action":"tap","ref_id":1}'] [--dry-run] [--confirm]` | `mobile_batch_actions` |
| Tap by ref/coords | `phonecut tap <ref> [--tree] [--settle-ms 350]` | `mobile_tap` (`return_tree`, `settle_ms`) |
| Type text | `phonecut type <ref> "text" [--submit]` | `mobile_input_text` |
| Swipe / key | `phonecut swipe up` / `phonecut key back` | `mobile_swipe_or_key` |
| Logs | `phonecut logs --level error --tail 50` | `mobile_get_logs` |
| Screenshot | `phonecut screenshot -o out.png` | `mobile_screenshot` |
| Frame burst | `phonecut frames --seconds 2 -o dir/` | `mobile_capture_frames` |
| App control | `phonecut app launch <pkg>` | `mobile_app_control` |
| Stay awake | `phonecut app stay-awake on` | `mobile_stay_awake` |
| Telemetry | `phonecut stats [--json]` | - |
| Environment check | `phonecut doctor [--json]` | - |

## Troubleshooting

- **Device shows `unauthorized`** - the RSA prompt was not accepted; ask the user to enable USB debugging and accept it, or prefer Internet/Wireless debugging (pair with the pairing code, then `adb connect <ip>:<port>`), then re-run `phonecut devices`.
- **`adb` not found** - install Android platform-tools and put `adb` on `PATH`; `phonecut doctor` names what is missing.
- **iOS tools missing** - install Xcode Command Line Tools plus `idb` (`brew install idb-companion && pipx install fb-idb`).
- **A tap is blocked as destructive** - the target matched `confirm_keywords` (pay/purchase/delete/...); inspect the target details and only use `confirm` deliberately.
- **Refs rejected or point at the wrong element** - the tree is stale; re-dump with `phonecut tree` before acting.
- **Config errors** - run `phonecut config validate` and fix what it reports.

## For other agents

- **Cursor** (`.cursorrules`): paste the "optimal loop" and "rules of thumb" sections above.
- **Claude Code** (`CLAUDE.md`): same, plus `phonecut install` to wire the MCP config automatically.
- **OpenCode**: `phonecut install` writes the MCP entry; this file itself is a valid skill.
