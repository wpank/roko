+++
id = "find-bbe4ca"
kind = "finding"
title = "FAST and cache switches with no effect: ROKO_TASK_VERIFY_ONLY and ROKO_AGENT_SHARED_TARGET change nothing in a Graph run, and roko-fs's cargo_clean, clean_stale_targets and GcEngine have no caller"
status = "open"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-15
updated = 2026-12-15
last_verified = 2026-12-15
source = "refactor round 2 (R2-N1 docs) while writing docs/v3 pages for gap-de6f67"
discovered_from = "gap-de6f67"
anchors = ["dev.sh", "crates/roko-core/src/config/env_registry.rs", "crates/roko-fs/src/target_cleanup.rs"]
links = { depends_on = [], blocks = [], related = ["find-0c1982", "gap-de6f67"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'ROKO_TASK_VERIFY_ONLY' dev.sh && ! grep -qE 'ROKO_AGENT_SHARED_TARGET|ROKO_EXPLICIT_CARGO_CLEAN' crates/roko-core/src/config/env_registry.rs"
+++

## Problem

Found while writing docs/v3/depth/31-self-hosting/07-fast-development.md (static reading):

1. `./dev.sh fast` exports `ROKO_TASK_VERIFY_ONLY=1`, and the env registry documents it ("Run only the authored
   verify command, skip pipeline gates"), but only `run_gate_once` reads it, which only tests call.
2. `ROKO_AGENT_SHARED_TARGET` is read only by `shared_target_dir` (`crates/roko-cli/src/dispatch_v2.rs`), whose only
   effect is in `CliProviderConfig::build_invocation`, which only tests call (find-30598f); Codex's writable
   directories do not depend on it.
3. `roko_fs::cargo_clean` (with `ROKO_EXPLICIT_CARGO_CLEAN`), `clean_stale_targets` and `GcEngine` have no caller
   outside roko-fs; the only stale-target removal is `roko cache prune`.
4. The env registry gives `ROKO_COMPILE_CONCURRENCY` the default "system default"; the config default is 1.
5. `./dev.sh fast --help` says "the canonical pipeline is skipped in this experimental lane"; FAST skips the Rust
   checks, the send-back, baseline judging and rung probes, while required `[[gates.rungs]]`, verify depth and audits
   still run.

## Why it matters

Switches that do nothing and helpers nothing calls read like live controls (the failure find-2acc74 named).

## Where

`dev.sh` (`cmd_fast`), `crates/roko-core/src/config/env_registry.rs`, `crates/roko-cli/src/runner/gate_dispatch.rs`,
`crates/roko-cli/src/dispatch_v2.rs`, `crates/roko-fs/src/target_cleanup.rs`, `crates/roko-fs/src/gc.rs`.

## Plan

Delete the dead switches and helpers with their registry entries (after find-0c1982, which reworks how FAST is
resolved, and find-30598f, which deletes the test-only invocation builder), fix the registry default, and make the
help text say what FAST skips.

## Done when

The verify passes.
