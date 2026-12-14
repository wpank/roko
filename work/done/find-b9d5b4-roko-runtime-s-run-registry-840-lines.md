+++
id = "find-b9d5b4"
kind = "finding"
title = "roko-runtime's run registry (840 lines, 13 re-exported names) had no user outside its own file and confused readers with a third run manifest"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "S"
subsystem = ["roko-runtime"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "3f3a05bbd"
source = "audit xcut XCUT-04 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE3 (services)"
anchors = ["crates/roko-runtime/src/lib.rs", "crates/roko-runtime/src/run_report.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["gap-33828a"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! test -e crates/roko-runtime/src/run_registry.rs && ! grep -rqE 'RunRegistry|roko_runtime::RunManifest|run_registry::' crates apps --include='*.rs' && cargo check -p roko-runtime"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T20:46:44Z"
commit = "3f3a05bbd"
forced = false
evidence = "3f3a05bbd on work/refactor-services. Deleted roko-runtime run_registry.rs (RunRegistry, RunManifest, RunIndex and the rest, 840 lines), its crate-root re-exports and blake3, which only it used; run_report.rs and the README point at roko-cli graph_execution/run_manifest.rs; gap-33828a re-anchored there. roko-runtime tests pass; clippy -D warnings clean; no RunRegistry left in crates or apps."
+++

## Problem

roko-runtime's `run_registry.rs` (840 lines: `RunRegistry`, `RunManifest`, `RunIndex`, `RunIntent`, `RunScope`,
`RunStartDecision`, `ExecutionRunContext`, `RunStatus`, `compute_plan_fingerprint`,
`compute_task_graph_fingerprint`, `migrate_legacy_singleton`, re-exported from the crate root) had no user outside
its own file. It wrote `<state_dir>/runs/<plan_id>.json`, which nothing reads.

## Why it matters

Three "run manifest" types confused readers: this dead one, the live
`crates/roko-cli/src/graph_execution/run_manifest.rs` (`.roko/runs/<run>/manifest.json`) and roko-learn's
`RunProvenanceManifest`. `run_report.rs` and the crate README pointed at it as what persists a run, and gap-33828a
anchored it as the place to add `origin`. Audit XCUT-04.

## Where

`crates/roko-runtime/src/run_registry.rs` (deleted), `crates/roko-runtime/src/lib.rs`, `run_report.rs`,
`README.md`, `Cargo.toml` (blake3, used only there).

## Current state

Done on work/refactor-services: the module, its re-exports and the blake3 dependency are deleted; `run_report.rs`
points at roko-cli's `graph_execution/run_manifest.rs`; gap-33828a is re-anchored there. RE1 trims the two
roko-learn doc sentences that disambiguated against the dead type (work/refactor-learn).

## Plan

Delete.

## Done when

The verify passes: the module is gone, nothing in `crates/` or `apps/` names `RunRegistry`, and roko-runtime builds.

## Notes

roko-graph's test helpers named `*_run_registry` are unrelated.
