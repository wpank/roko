+++
id = "gap-02ec9c"
kind = "gap"
title = "CI's Layer Check builds all of roko-cli (11-21 minutes, a 712 MB cache per ref) to run the layer checker through the deprecated roko layer-check, whose deprecation points at roko doctor, which never runs it; the checker's source sits in scripts/ and roko-cli compiles it twice"
status = "done"
triage = "verified"
severity = "p2"
goal = "release"
size = "S"
subsystem = ["ci", "roko-layer-check"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "ffd3a77d7"
source = "refactor round 2026-12-09, worker NB1 (repo audit REPO-02, REPO-03)"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/repo.md#REPO-02"
anchors = [".github/workflows/ci.yml", "crates/roko-layer-check/src/lib.rs::run_layer_check", "crates/roko-cli/src/lib.rs", "crates/roko-cli/Cargo.toml"]
links = { depends_on = [], blocks = [], related = ["find-8cc7ac", "bug-623001"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "J=\"$(awk '/^  layer-check:/{f=1;next} /^  [a-z][a-z-]*:$/{f=0} f' .github/workflows/ci.yml)\" && printf '%s\\n' \"$J\" | grep -q 'name: Layer Check' && printf '%s\\n' \"$J\" | grep -q 'run: cargo run -p roko-layer-check' && ! printf '%s\\n' \"$J\" | grep -q -- '-p roko-cli' && test ! -e scripts/layer_check.rs && ! grep -q 'layer_check' crates/roko-cli/Cargo.toml && grep -rqw 'fn scans_skip_the_checkers_own_sources' crates/roko-layer-check/src && cargo test -p roko-layer-check scans_skip_the_checkers_own_sources && cargo run -p roko-layer-check"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:19:23Z"
commit = "ffd3a77d7"
forced = false
evidence = "ffd3a77d7: the layer checker is crates/roko-layer-check (moved from scripts/layer_check.rs, which roko-cli compiled twice); CI job Layer Check runs cargo run -p roko-layer-check with no roko-cli build and no rust-cache (it built roko-cli for 11-21 minutes and kept a 712 MB cache per ref); roko-cli re-exports the crate so the deprecated roko layer-check prints the same report. The checker skips its own crate in its crate-wide scans (new test scans_skip_the_checkers_own_sources, red then green). cargo run -p roko-layer-check exits 0 (30/37 labeled), cargo test -p roko-layer-check 11 passed, clippy -D warnings clean for roko-cli and roko-layer-check, nightly fmt clean; the verify static part fails at f042f6fac and passes at ffd3a77d7. Folding the canaries into Test + Clippy and one shared rust-cache key were not done: cargo tree shows 34 packages with different features for -p roko-cli and --workspace, so they are different builds."
+++

## Problem

CI's required `Layer Check` job (`.github/workflows/ci.yml`, job `layer-check`) ran
`cargo build -p roko-cli` and then `cargo run -p roko-cli -- layer-check`. The check itself takes
under a second; the roko-cli build took 20.8 minutes in runs 48122282751 and 47811538472
(2026-12-07/08, after a Cargo.lock change) and 11.0 minutes in run 45043181851 with a warm cache, and
the job kept its own 712 MB rust-cache entry per ref (`v0-rust-layer-check-Linux-x64-…`). The
repository's caches add up to about 9.8 GB of GitHub's 10 GB limit with main and one PR ref.

The command it ran is deprecated: `roko layer-check` prints "deprecated, use 'roko doctor'", but
`roko doctor` never runs the check (nothing in roko-cli calls `layer_check` except that command), and
`docs/v2/CLI-REFERENCE.md` and `docs/v3/28-CLI.md` repeat the claim. The checker's source lived in
`scripts/layer_check.rs`, outside every crate, and roko-cli compiled it twice: as a library module
(`#[path = "../../../scripts/layer_check.rs"] pub mod layer_check;`) and as a second binary
(`[[bin]] name = "layer_check"`), so its unit tests ran twice and every roko-cli build linked a
binary nobody used.

## Why it matters

The check must keep running on every pull request: branch protection on main requires a check named
`Layer Check`. Running it through the deprecated command blocks deleting that command, and building
roko-cli for it costs 11-21 runner minutes per run and a cache entry that pushes others out.

## Where

- `crates/roko-layer-check/` (new): the checker as its own crate; `src/lib.rs::run_layer_check` (moved
  from `scripts/layer_check.rs` with its tests), `src/main.rs` (the binary CI runs).
- `.github/workflows/ci.yml`, job `layer-check`: `cargo run -p roko-layer-check`, no roko-cli build, no
  rust-cache.
- `crates/roko-cli/src/lib.rs`: `pub use roko_layer_check as layer_check;` keeps
  `roko_cli::layer_check::run_layer_check()` (used by `Command::LayerCheck` in `main.rs`) working.
- `crates/roko-cli/Cargo.toml`: the `[[bin]] layer_check` target is gone; roko-cli depends on
  roko-layer-check.

## Current state

Fixed on branch `work/refactor-ci` (refactor round 2026-12-09, worker NB1). Moving the source under
`crates/` brought it into its own crate-wide scans: run unchanged, it reported 8 violations in its own
needle strings and test fixtures. The two crate-wide scans now skip `crates/roko-layer-check`, which
keeps the scanned set what it was when the file sat in `scripts/`; the unit test
`scans_skip_the_checkers_own_sources` runs the scans over the real workspace and fails without that.

## Plan

1. Move `scripts/layer_check.rs` to `crates/roko-layer-check/src/lib.rs` (anyhow, cargo_metadata and
   serde_json only), add a small `main.rs`, make it a workspace member with no `layer`.
2. Drop roko-cli's `#[path]` module and `[[bin]] layer_check`; re-export the crate as `layer_check`.
3. CI's `Layer Check` runs `cargo run -p roko-layer-check`; correct the two docs lines that say
   `roko doctor` runs the check.

## Done when

- `Layer Check` builds only roko-layer-check and its three dependencies, and still fails on a layer
  violation or negative pattern.
- `roko layer-check` still works (until it is deleted) and prints the same report.
- The verify command passes.

## Notes

- Deleting the deprecated `roko layer-check` command (and its "use 'roko doctor'" text in
  `crates/roko-cli/src/main.rs`) is left to the worker who owns the CLI's deprecated commands; after
  that, roko-cli's dependency on roko-layer-check and the re-export in `lib.rs` can go too.
- `.gitignore` still lists `!scripts/layer_check.rs` (stale and harmless; `.gitignore` edits need
  Will's approval).
- The other half of the audit finding (REPO-03: fold the golden-path canaries into Test + Clippy and
  share one rust-cache key across the Rust jobs) was checked and is not done, on purpose:
  `cargo tree -p roko-cli -e normal,build,dev` and `cargo tree --workspace` resolve 34 dependency
  packages with different features (serde +rc, serde_json +preserve_order, tokio +test-util,
  roko-agent-server +chain, hyper +full, …), and `cargo build -p roko-cli` and `cargo test -p roko-cli`
  differ on libc (extra_traits). So the canaries under `--workspace` test another configuration than
  the shipped `roko` binary's, and a cache saved by one of those jobs barely matches another's build.
  Branch protection also pins the job names. `ci.yml` now says so at the golden-path job.
