+++
id = "find-2cc291"
kind = "finding"
title = "Runner-v2's run-state machinery (runner/state.rs, task_dag.rs, resume.rs, half of persist.rs, orchestrator/replan.rs, the run report types) lived on for tests only"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "L"
subsystem = ["roko-cli/runner"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "d250945c7"
source = "audit cli-runner RUN-09 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC2 (runner)"
anchors = ["crates/roko-cli/src/runner/persist.rs::PersistPaths", "crates/roko-cli/src/runner/plan_dag.rs::DEFAULT_ESTIMATED_MINUTES"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-cli/src/runner/state.rs && test ! -e crates/roko-cli/src/runner/task_dag.rs && test ! -e crates/roko-cli/src/runner/resume.rs && ! grep -rqE 'runner::(state|task_dag|resume)\\b|fn save_run_state|struct RunStateSnapshot' crates/ && grep -qw 'DEFAULT_ESTIMATED_MINUTES' crates/roko-cli/src/runner/plan_dag.rs && cargo test -p roko-cli --test runner_integration"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T21:32:21Z"
commit = "d250945c7"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "d250945c7 on work/refactor-runner. Deleted runner/state.rs, runner/task_dag.rs, runner/resume.rs, orchestrator/replan.rs, persist.rs's run-state half (RunStateSnapshot, ReplanLedgerSnapshot, TaskRevision, TaskDefFingerprint, save/load_run_state, save/load_state_snapshot(_backup), recover_jsonl, append_runner_event, write/verify_checkpoint, clean_stale_staging_files, section_outcomes_path) and runner::types::{RunReport, PlanReport, TaskCostReport, GateResult}, with tests/resume_cycle_e2e.rs, e2e_self_host.rs, runner_crash_recovery.rs and runner_integration.rs's TaskDag sections; plan_dag.rs holds DEFAULT_ESTIMATED_MINUTES. roko-cli lib index::tests, runner:: and orchestrator:: (584) pass, roko-cli --test runner_integration (5) passes, clippy -p roko-cli clean."
+++

## Problem

Runner-v2's run-state machinery outlived its loop (deleted 2026-09-06, `6b5da8616`) for tests only:
`runner/state.rs` (`RunState`, 1,812 lines), `runner/task_dag.rs` (`TaskDag`, 1,280), `runner/resume.rs`
(`prepare_resume`, 644) and half of `runner/persist.rs` (`RunStateSnapshot`, `ReplanLedgerSnapshot`, `TaskRevision`,
`TaskDefFingerprint`, `save_run_state`/`load_run_state`, `save_state_snapshot`/`load_state_snapshot(_backup)`,
`recover_jsonl`, `append_runner_event`, `write_checkpoint`/`verify_checkpoint`, `clean_stale_staging_files`,
`section_outcomes_path`), plus `orchestrator/replan.rs`, whose types existed only for the run-state replan ledger,
and the unconstructed `runner::types::{RunReport, PlanReport, TaskCostReport, GateResult}`. Four test files
(`resume_cycle_e2e.rs`, `e2e_self_host.rs`, `runner_crash_recovery.rs`, the `TaskDag` half of
`runner_integration.rs`) tested a resume model the engine no longer has. Nothing on the Graph path wrote run state.

## Why it matters

About 4,000 production lines and 2,000 test lines that read as how `roko resume` works; it uses the Graph
checkpoint (`.roko/state/graph/<plan>/checkpoint.json`).

## Where

- `crates/roko-cli/src/runner/persist.rs` (what stays: `PersistPaths`, the workspace event log and per-run index
  writers, `append_jsonl`, `atomic_write`, `GateThresholds`)
- `crates/roko-cli/src/runner/plan_dag.rs` (`DEFAULT_ESTIMATED_MINUTES`, its one use of `task_dag`)

## Current state

Removed on work/refactor-runner. `runner_integration.rs` keeps its projection, event-category, stderr-classifier and
contract checks.

## Plan

Delete the modules and the dead half of persist.rs with their tests; move the one constant plan_dag uses.

## Done when

The verify passes.

## Notes

- Older binaries' `.roko/state/run-state.json` and `state-snapshot.json` stay on disk unread (harmless).
  `PersistPaths` keeps naming them (`run_state_json`, `state_snapshot_json`); roko-runtime's `StateSnapshot` (serve's
  `run_state_json` string) is untouched.
- `runner/types.rs` still holds other Runner-v2 types (`RunnerEvent`, lifecycle projections) that the projection
  module and its tests use; pruning them is a separate change.
- Source: tmp/refactor-2026-12-09/audit/cli-runner.md, RUN-09.
