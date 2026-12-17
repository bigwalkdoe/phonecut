# phonecut CLI Polish Design

## Intent

Phase 5 is merged and the MCP/CLI surface is complete. The next phase polishes
the standalone `phonecut` binary so it is pleasant to drive directly from a
shell, not only through MCP. Six areas were chosen: shell completions, output
formatting, config validation/defaults, `swipe`/`key` commands, ref-cache
ergonomics, and an optional interactive shell.

## Goals

- `phonecut completions <shell>` writes bash/zsh/fish/powershell/elvish
  completions to stdout for redirection or installation.
- `phonecut swipe <up|down|left|right>` and `phonecut key <back|home|enter>`
  expose the MCP `mobile_swipe_or_key` actions from the CLI.
- `phonecut config show` prints the effective configuration and its source;
  `phonecut config validate` checks it and exits nonzero on errors.
- `phonecut refs list` and `phonecut refs clear` inspect or clear the per-device
  ref cache.
- `--json` gives scriptable output where a text result exists; `devices`
  defaults to a table with `--json` for raw JSON; `tree` can print a ref summary.
- `phonecut shell` is an opt-in interactive mode (history, completion, a
  command subset) that reuses the same tool execution and ref cache.

## Non-Goals / Anti-Goals

- No changes to the MCP protocol, tools, or `serve` behavior.
- No config format change: JSON stays (`.phonecut.json`, user config,
  `PHONECUT_CONFIG`, env overrides).
- No new device-control features (drag, scroll, gestures, shell access).
- No full-screen TUI; the shell is line-based.
- No Windows-specific behavior or platform-specific packaging.
- The `devices` default output changes from JSON to a table; `--json` restores
  the old raw array. This is a deliberate, documented CLI change.

## Constraints

- Keep `rust-version = "1.80"` and the existing dependency budget.
- Add `clap_complete` (clap 4.5-compatible) for completions. Add `rustyline`
  only if it supports MSRV 1.80; otherwise the shell uses a minimal line reader
  without history/completion. Do not add a table crate: render tables inline.
- Keep stdout clean and errors on stderr; exit nonzero on failure (existing
  convention). `serve` must remain unchanged.
- Preserve existing tests; extend CLI parse/format/unit tests. Each PR must be
  independently shippable with green CI.

## Approaches

1. **Phased PRs with a light module split (chosen):** PR 1 refactors `main.rs`
   into `src/cli/` with no behavior change and adds completions, `swipe`/`key`,
   `config show|validate`, and `refs list|clear`. PR 2 adds `--json`, the
   `devices` table, and `tree --refs`. PR 3 adds the `shell` REPL. Chosen
   because every PR is reviewable and shippable, the refactor is covered by the
   existing CLI parse tests, and the REPL can slip without blocking the rest.
2. **Single PR with everything:** fastest one merge, but a very large diff
   across six areas including a REPL; review/regression risk is high and a
   REPL problem can block the simple wins.
3. **Refactor-only first, then a separate feature phase:** cleanest diff and an
   extra merge, but delays all visible features.

## Decisions

- **Completions:** `clap_complete`, printed to stdout; shells
  `bash|zsh|fish|powershell|elvish`. No install logic; users redirect or install.
- **Swipe/key:** delegate to `mobile_swipe_or_key` with the global `--device`;
  the tool's settle delay applies. No new tool calls.
- **Config:** `config show` prints effective JSON to stdout and the resolved
  source path to stderr. `config validate` reuses loading/validation, reports
  invalid globs or bad `settle_ms`, prints `ok` on success, exits 1 on error.
- **Refs:** cache is already keyed by device at the XDG/HOME path
  (`PHONECUT_CACHE_PATH` overrides). `refs list` prints a table
  (device, ref id, bounds); `refs clear` clears all by default and
  `--device <id>` clears one device. No labels are stored in the cache, so the
  table shows ids and rectangles only.
- **Formatting:** `--json` is a root-level global flag. `devices` defaults to a
  table (Device ID, Platform, Name, State, OS Version) and `--json` prints the
  raw array. `tree` defaults to the pruned Markdown and `--json` emits
  `{"markdown": ..., "refs": [[id, x1, y1, x2, y2], ...]}`; `tree --refs`
  appends a ref summary table (id, label/bounds). Action/log commands under
  `--json` emit a stable envelope (`{"ok": true, "output": ...}` or an error
  envelope); `screenshot` keeps its binary/file behavior and rejects `--json`.
- **Shell:** `phonecut shell [--device ID]`; commands: `devices`, `tree [--all]`,
  `tap <ref>`, `type <ref> <text> [--submit]`, `swipe <dir>`, `key <key>`,
  `app <action> <target>`, `screenshot [path]`, `logs [package]`, `refs`,
  `device <id>`, `help`, `exit|quit`. Per-line errors do not exit; Ctrl-D exits.
  History/completion via `rustyline` when MSRV-compatible, else a minimal
  reader.

## What Is Left to the Builder

- Implement PR 1–3 per the plan: module split, new commands/flags, formatting,
  and the shell.
- Verify `rustyline` MSRV compatibility and choose the minimal-reader fallback
  if needed; finalize the `--json` envelope shape per command.
- Extend unit/parse tests (new subcommands, completion output, config validate,
  refs commands, JSON envelopes) and update the README CLI section with examples
  and the `devices` output change.
- Run `cargo fmt`, `clippy --all-targets -- -D warnings`, `cargo test
  --all-targets`, and CI on each PR.