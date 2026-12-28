+++
id = "find-94985d"
kind = "finding"
title = "RokoLayout named ten .roko paths nothing writes or reads, and the dashboard snapshot built learn/experiments.json by hand beside its accessor"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-core/layout"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "2e861004f"
source = "audit orphans ORPH-32 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-32"
anchors = ["crates/roko-core/src/layout.rs::RokoLayout", "crates/roko-core/src/dashboard_snapshot.rs::DashboardSnapshot::load_from_workdir"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'pub fn (efficiency_log_path|run_metrics|run_traces_dir|playbook_path|skills_dir|config_file|cargo_target_dir|sessions_dir|session_dir|pid_file)\\(' crates/roko-core/src/layout.rs && grep -q 'experiments_path()' crates/roko-core/src/dashboard_snapshot.rs && cargo test -p roko-core --lib layout"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:11:21Z"
commit = "e9db6cd5f"
by = "agent:refactor-2026-12-09 r3-orphans-core"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "e9db6cd5f on work/r3-orphans-core deletes RokoLayout's efficiency_log_path, run_metrics, run_traces_dir, playbook_path, skills_dir, config_file, cargo_target_dir, sessions_dir, session_dir and pid_file with their test lines, fixes the doc lines that described those files, and makes DashboardSnapshot::load_from_workdir read layout.experiments_path() instead of joining learn_dir by hand: 2 files, -97/+16 lines. Proof: rg on each accessor call over crates, apps, tests and chain found no call outside layout.rs (run_metrics lost its one caller with roko-fs MetricsLog in d2df2c136). config_dir stays: create_startup_dirs and top_level_dirs call it. Checks on 2e861004f: rcargo check --workspace --all-targets 0 warnings; rcargo test --no-fail-fast on roko-core, roko-fs, roko-graph, roko-compose, roko-gate, roko-runtime, roko-std, roko-conductor, roko-serve, roko-agent and roko-cli: 12140 passed, 0 failed, 60 ignored (lib roko-core 1914, roko-graph 477, roko-gate 579, roko-cli 3644, roko-serve 953; layout_ratchet passes); rcargo clippy --workspace --no-deps -D warnings clean; roko-layer-check clean; nightly fmt."
+++

## Problem

`RokoLayout` (`crates/roko-core/src/layout.rs`), the catalog of `.roko` paths, names files nothing writes or reads
(audit ORPH-32): `efficiency_log_path` (an alias of `efficiency_path`), `run_traces_dir`, `playbook_path`
(`memory/playbook.toml`), `skills_dir`, `config_file` (`config/config.toml`), `cargo_target_dir`
(`cache/cargo-target`), `sessions_dir` and `session_dir` (`state/sessions/`) and `pid_file` (`runtime/roko.pid`).
`rg '[.:]<name>\('` finds no call outside layout.rs, where only their own tests and each other call them.
`run_metrics` lost its one caller with roko-fs's `MetricsLog` (ORPH-04). `experiments_path` had no caller because
`DashboardSnapshot::load_from_workdir` joined `learn_dir.join("experiments.json")` by hand.

## Why it matters

The layout is the map of `.roko`. Entries for files nothing writes send a reader looking for files that are never
there, and a hand-built join next to an accessor is a second spelling the next move can miss.

## Where

`crates/roko-core/src/layout.rs` (the accessors, their tests, the module doc's tree and the `runs`, `cache`,
`memory` and `config` doc lines) and `crates/roko-core/src/dashboard_snapshot.rs::DashboardSnapshot::load_from_workdir`.

## Current state

The audit also named `config_dir` as serving only `config_file`, but `create_startup_dirs` and `top_level_dirs`
call it: a workspace's startup still makes `.roko/config/`, so it stays. The parked-only accessors (chain, arena,
identity, relay journal) stay; ORPH-11 owns moving them behind their features.

## Plan

Delete the ten accessors and their test lines; make the dashboard snapshot read `layout.experiments_path()`; fix the
doc comments that describe the deleted files.

## Done when

The `[[verify]]` passes, and the layout ratchet test (`crates/roko-core/tests/layout_ratchet.rs`) still passes.

## Notes

Audit: tmp/refactor-2026-12-09/r3/audit/orphans.md ORPH-32 (refactor round 3).
