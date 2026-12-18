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

## The optimal loop

1. **Find the device** - `phonecut devices` (skip when exactly one is connected; commands auto-resolve it).
2. **Dump the tree first** - `phonecut tree`. This is cheap and gives you `[ref_id]`s.
3. **Act by ref, never by guessed coordinates** - `phonecut tap <ref>` / `phonecut type <ref> "<text>" [--submit]`.
4. **Re-dump after every action** - refs are only valid for the latest dump of that device. Refs from an older dump will be rejected or point at the wrong element.
5. **On failure, read the logs** - `phonecut logs --package <pkg> --level error --tail 50`.
6. **Screenshot only when stuck** - `phonecut screenshot -o /tmp/screen.png` costs far more than a tree dump; use it to see what the tree cannot express (images, canvas, layout issues).

## Rules of thumb

- One action, one fresh dump. Never chain taps on stale refs.
- Prefer `tree` over `screenshot`; prefer `ref_id` over `x/y`.
- If a device is `unauthorized`, ask the user to enable USB debugging and accept the RSA prompt - do not retry blindly.
- Keep the screen awake during long sessions: `phonecut app stay-awake on` (Android; restore with `off`).
- If two devices are connected (e.g. USB + Wi-Fi), pass `--device <id>` (CLI) or `device_id` (MCP).

## Command map

| Goal | CLI | MCP tool |
|---|---|---|
| List devices | `phonecut devices` | `mobile_list_devices` |
| Dump pruned tree | `phonecut tree [--refs]` | `mobile_get_ui_tree` |
| Tap by ref/coords | `phonecut tap <ref>` | `mobile_tap` |
| Type text | `phonecut type <ref> "text" [--submit]` | `mobile_input_text` |
| Swipe / key | `phonecut swipe up` / `phonecut key back` | `mobile_swipe_or_key` |
| Logs | `phonecut logs --level error --tail 50` | `mobile_get_logs` |
| Screenshot | `phonecut screenshot -o out.png` | `mobile_screenshot` |
| Frame burst | `phonecut frames --seconds 2 -o dir/` | `mobile_capture_frames` |
| App control | `phonecut app launch <pkg>` | `mobile_app_control` |
| Stay awake | `phonecut app stay-awake on` | `mobile_stay_awake` |

## For other agents

- **Cursor** (`.cursorrules`): paste the "optimal loop" and "rules of thumb" sections above.
- **Claude Code** (`CLAUDE.md`): same, plus `phonecut install` to wire the MCP config automatically.
- **OpenCode**: `phonecut install` writes the MCP entry; this file itself is a valid skill.
