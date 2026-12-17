# phonecut Release Readiness Design

## Intent

Phase 4 is merged and `phonecut` has the full product surface described by
`SPEC.md` and `README.md`. Before cutting a release, the repository should be
clean under standard Rust quality gates, carry the license its README claims,
and have automated CI and tagged binary releases.

## Goals

- `cargo fmt --all -- --check` and `cargo clippy --all-targets -- -D warnings`
  pass with no warnings.
- A standard Apache-2.0 `LICENSE` file exists and `Cargo.toml` declares the
  matching license and package metadata.
- GitHub Actions runs formatting, clippy, and the full test suite on pushes and
  pull requests.
- A tag-driven GitHub Actions workflow builds and publishes release archives for
  Linux x86_64/aarch64 and macOS x86_64/aarch64 with checksums.

## Non-Goals

- No new runtime features, MCP tools, or CLI commands.
- No crates.io publishing or package-manager manifests (Homebrew, apt, etc.).
- No Windows release artifacts in this pass.
- No changes to the existing Phase 1–4 public behavior.

## Constraints

- Keep the existing MSRV (`rust-version = "1.80"`) and current dependency set.
- Preserve all existing tests and behavior; only formatting and lint-clean
  refactors are allowed in source files.
- Workflows use only first-party GitHub actions plus `dtolnay/rust-toolchain`;
  releases use the preinstalled `gh` CLI and `GITHUB_TOKEN`.
- Release artifacts are `tar.gz` archives containing the `phonecut` binary,
  `README.md`, and `LICENSE`, plus a `SHA256SUMS` file.

## Approaches

1. **Release readiness (chosen):** fix formatting/clippy, add license and
   package metadata, add CI and tag-driven binary release workflows. Lowest
   risk, makes the repository immediately releasable.
2. **Feature expansion first:** add more tools/CLI features before release
   hygiene. Rejected because no feature request exists and release quality gates
   would remain red.
3. **Full distribution packaging:** add install scripts, Homebrew formula, and
   Windows builds. Deferred; more moving parts and not needed for the first
   tagged release.

## What Is Left to the Builder

- Fix the ten current clippy lints without changing behavior, and format the
  tree.
- Add `LICENSE`, license/package metadata, and workflow files exactly as pinned
  in the implementation plan.
- Validate with `cargo fmt`, `cargo clippy`, `cargo test --all-targets`,
  `cargo build --release --locked`, and `actionlint`.
