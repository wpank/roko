+++
id = "find-0a8cdb"
kind = "finding"
title = "The chain-only crates (roko-demo with alloy full, mirage-rs with revm, roko-chain-watcher) were default workspace members, so every workspace build, CI test job and the MSRV check compiled the stack decision 9201 parked"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "M"
subsystem = ["workspace", "ci"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "e96f9562f"
source = "audit repo REPO-11 (refactor round 2026-12-09), approved by Will 2026-12-10"
discovered_from = "agent:refactor-2026-12-09 RE3 (services)"
anchors = ["Cargo.toml", ".github/workflows/ci.yml", "crates/roko-demo/Cargo.toml"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["spec-c89168"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q '\"../apps/mirage-rs\"' chain/Cargo.toml && grep -q '^exclude = \\[\"crates/roko-demo\", \"apps/mirage-rs\", \"apps/roko-chain-watcher\"\\]' Cargo.toml && cargo tree --workspace -e normal,dev,build --prefix none | python3 -c \"import sys; t = sys.stdin.read().splitlines(); sys.exit(1 if not t or any(l.startswith(('alloy ', 'revm ')) for l in t) else 0)\" && cargo metadata --manifest-path chain/Cargo.toml --format-version 1 --no-deps > /dev/null"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T20:56:17Z"
commit = "e96f9562f"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "e96f9562f on work/refactor-services. roko-demo, mirage-rs and roko-chain-watcher form chain/Cargo.toml (package.workspace; the root excludes them; revm, jsonrpsee, k256 and lru specs moved there). The default workspace's dependency tree (normal, dev, build) has no alloy umbrella crate and no revm. CI's Lean CLI + Alloy opt-in job runs cargo test --manifest-path chain/Cargo.toml --target-dir target --workspace --all-features (419 tests pass, no warnings), Formatting and cargo-deny check both workspaces (both pass locally), Docker images and dev.sh build through --manifest-path. The roko feature builds again: SimulationGate implements Cell; the e2e test and example use Verify and Store."
+++

## Problem

`crates/roko-demo` (alloy with the "full" feature set), `apps/mirage-rs` (revm) and `apps/roko-chain-watcher` were
unconditional workspace members. None has a dependent, and all three serve only the chain demo, which decision
9201 parked. Every `cargo build/test/clippy --workspace`, CI's Test + Clippy job and the MSRV check
(`cargo +1.91 check --workspace`) therefore compiled alloy "full" and revm, which the default product never runs.
Separately, `--all-features` builds failed: mirage-rs's `roko`-feature test (`tests/roko_e2e.rs`) and the
`persona_chain_native` example imported the kernel traits `Gate` and `Substrate`, which no longer exist (they are
`Verify` and `Store`).

## Why it matters

The parking decision's saving did not reach CI or the mandatory pre-commit `cargo test --workspace`, and cargo-deny
audited alloy's advisories as part of the default graph. Audit REPO-11; Will approved moving them out on
2026-12-10.

## Where

- Workspace `Cargo.toml` (`members`, `exclude`, `[workspace.dependencies]`), new `chain/Cargo.toml` and
  `chain/Cargo.lock`, the three crates' manifests (`package.workspace = "../../chain"`)
- `.github/workflows/ci.yml` ("Lean CLI + Alloy opt-in"), `.github/workflows/deny.yml`
- `Dockerfile`, `docker/mirage.Dockerfile`, `docker/mirage-demo.Dockerfile`, `docker/demo.Dockerfile`, `dev.sh`,
  `docker-compose.dev.yml`, `CONTRIBUTING.md`, `docs/ARCHITECTURE.md`
- `apps/mirage-rs/tests/roko_e2e.rs`, `apps/mirage-rs/examples/persona_chain_native.rs`

## Current state

Done on work/refactor-services. The three crates stay where they are and form the chain workspace
(`chain/Cargo.toml`); the root excludes them, so no `--workspace` command builds them. The chain-only workspace
dependencies (revm, jsonrpsee, k256, lru) moved to the chain workspace. CI's "Lean CLI + Alloy opt-in" job (same
name, still proving what it proved) gained a step that runs
`cargo test --manifest-path chain/Cargo.toml --target-dir target --workspace --all-features`; the Formatting job
and cargo-deny check both workspaces; the Docker images and dev.sh build mirage-rs and roko-demo through
`--manifest-path`. The `roko` feature did not build on main (so neither did the images that build mirage-rs with
`--features binary,roko`): the kernel's `Verify` became a `Cell`, which `SimulationGate` did not implement, and the
feature's test and an example imported the old trait names. `SimulationGate` implements `Cell` and the test and
example use `Verify` and `Store`, so the chain workspace builds and passes with every feature on.

## Plan

Done as above. The alternative (keep them as members and add `--exclude` to every CI and documented command) was
rejected: every `--workspace` command a person types would still compile them.

## Done when

The verify passes: the root workspace has no member that pulls in alloy "full" or revm, and the chain workspace
resolves on its own.

## Notes

CLAUDE.md's header ("36 workspace members"), its roko-demo key-crates row and its Building section are the lead's
to update. spec-c89168 notes roko-demo's direct alloy "full" dependency for the default CLI build.
