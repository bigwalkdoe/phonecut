# phonecut CLI Follow-up Polish Design

## Intent

v0.2.0 shipped the six CLI polish areas. This phase addresses the remaining
gaps from that work: rustyline-based history/completion in the shell (with an
MSRV check), stripping package prefixes from `resource_id` values, and JSON
output for the `refs` commands.

## Goals

- `phonecut shell` uses rustyline for persistent history and tab completion of
  commands, with an explicit MSRV-1.80 verification job in CI.
- Parsed Android/iOS nodes carry stripped `resource_id` values (for example,
  `com.example:id/email_input` becomes `email_input`), so pruned Markdown `res=`
  fields and any consumers see the stripped form.
- `phonecut refs list --json` and `phonecut refs clear --json` emit stable JSON;
  text output is unchanged without `--json`.

## Non-Goals / Anti-Goals

- No new MCP tools or behavior changes beyond `resource_id` normalization.
- No config format change.
- No Windows support or platform-specific packaging.
- No release cut in this phase; shipping is a separate, explicit step.
- Full-text/tab-completion context (e.g., completing ref IDs from the cache) is
  out of scope; command-name completion is the target.

## Constraints

- Keep `rust-version = "1.80"` and the existing dependency budget.
- rustyline is added only if it builds on 1.80; otherwise fall back to the
  minimal reader (session history only) and document the limitation.
- Add an MSRV CI job (`dtolnay/rust-toolchain@1.80.0`,
  `cargo check --all-targets --locked`) so the floor is enforced.
- `resource_id` normalization is a visible output change (`res=...`); update
  affected tests and document it.
- Preserve existing tests, stdout/stderr/exit conventions, and green CI per PR.
- Each deliverable ships as its own PR; do not merge without explicit go-ahead.
- Implementation note (PR 1): the existing lockfile resolved crates that require
  Rust 1.85–1.88 (clap 4.6, tokio 1.54, image 0.25.10, globset 0.4.22, etc.), so
  the MSRV job requires re-resolving the lockfile to Rust-1.80-compatible
  releases without changing Cargo.toml constraints. `rustyline` 15 uses
  `#[expect]` (unstable on 1.80), so PR 1 uses 14.0.0 with default features
  disabled except `custom-bindings` and `with-file-history` (avoids the optional
  `home` crate, which requires Rust 1.81+).

## Approaches

1. **Three focused PRs (chosen):** rustyline + MSRV CI; `resource_id`
   normalization; `refs --json`. Each is independently reviewable/shippable, and
   the riskiest item (parser output change) is isolated.
2. **Single PR with all three:** one merge, but mixed concerns (dependency/MSRV,
   parser behavior, CLI output) make review and rollback harder.
3. **Defer rustyline, do the other two:** keeps the diff smaller but leaves the
   shell limitation and the `refs` JSON gap open.

### rustyline

- **Chosen:** add rustyline (15.x unless the 1.80 check requires another
  version), use an `Editor` with command-name completion and history persisted
  under the XDG state directory (falling back to session-only history when the
  path is undeterminable), and add an MSRV CI job. If 1.80 cannot build it,
  fall back to the minimal reader with session history and document it.
- Rejected: no new dependency (loses history/completion); deferring entirely
  (leaves the known limitation).

### resource_id

- **Chosen:** normalize at parse time. Android uses the node's `package`
  attribute to strip the exact `<package>:id/` prefix (falling back to a dotted
  `:id/` heuristic when no package is present); iOS applies the dotted-prefix
  heuristic. Empty remainders become `None`. Synthetic nodes constructed in
  tests are not re-normalized (normalization is a parser concern).
- Rejected: stripping only at Markdown serialization time (the data model would
  still hold package-qualified IDs, contrary to the spec); doing nothing
  (leaves the documented deviation).

### refs JSON

- **Chosen:** support `--json` on both `refs list` and `refs clear`.
  `list` prints `{"path": "<cache>", "refs": [{"device","ref_id","x1","y1","x2","y2"}]}`
  (empty array when none); `clear` prints `{"ok":true,"cleared":<n>,"device":<id|null>}`
  and `{"ok":false,"error":...}` with exit 1 on malformed JSON. Text output is
  unchanged without `--json`.
- Rejected: JSON only for `list` (leaves `clear` inconsistent); reusing the
  generic action envelope for both (less direct for cache consumers).

## What Is Left to the Builder

- Implement PR 1: rustyline integration + MSRV CI job; verify the 1.80 check
  and fall back if needed.
- Implement PR 2: `normalize_resource_id`, parser wiring, test updates
  (`xml_pruner` hidden-resource assertion, parser ID expectations), README note.
- Implement PR 3: `refs` JSON output and tests.
- Run fmt/clippy/tests/MSRV check per PR; update the design if a decision
  changes; leave the release cut for a separate explicit step.