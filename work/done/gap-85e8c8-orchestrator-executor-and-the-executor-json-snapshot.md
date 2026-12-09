+++
id = "gap-85e8c8"
kind = "gap"
title = "orchestrator/executor and the executor.json snapshot helpers serve no production path; only GateResult is live"
status = "done"
triage = "verified"
severity = "p2"
size = "M"
subsystem = ["roko-cli/orchestrator"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "0a7c164bc"
source = "tmp/refactor-2026-12-09/audit/cli-plan.md#PLAN-02"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/cli-plan.md"
anchors = ["crates/roko-cli/src/orchestrator/executor/mod.rs", "crates/roko-cli/src/snapshot_migrate.rs::load_executor_snapshot", "crates/roko-cli/src/runner/persist.rs::save_executor_snapshot"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! test -e crates/roko-cli/src/orchestrator/executor && ! test -e crates/roko-cli/src/snapshot_migrate.rs && ! test -e crates/roko-cli/src/snapshot_reconcile.rs && ! grep -rqE 'orchestrator::executor|ExecutorSnapshot|RecoveryEngine|PlanStateMachine' crates/roko-cli"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:48:47Z"
commit = "0a7c164bc"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "Deleted orchestrator/executor/, snapshot_migrate.rs, snapshot_reconcile.rs, runner::persist::save_executor_snapshot, tests/snapshot.rs (+ testdata/snapshots) and tests/merge_proof.rs; GateResult moved to runner/types.rs beside PlanReport. Checked: fmt --check clean; clippy -p roko-cli -p roko-execution --no-deps -D warnings clean; cargo test -p roko-execution 161 passed; cargo test -p roko-cli --no-fail-fast 0 failed (lib 3957 passed, all 72 integration test binaries and the doctests pass)."
+++

## Problem

`crates/roko-cli/src/orchestrator/executor/` (~4,960 lines: action, plan_state, priority_ceiling, recovery, reorder,
resource_budget, snapshot, state_machine) is the state of the parallel executor that gap-666ab3 removed. Its own
header says the persisted snapshot (`executor.json`) "and the types it holds remain", but nothing persists or loads
it: `save_executor_snapshot` (runner/persist.rs), `load_executor_snapshot` (snapshot_migrate.rs) and
`reconcile_snapshot_vs_plans` (snapshot_reconcile.rs) have no caller. `RecoveryEngine`, `PriorityCeiling`,
`ResourcePool`, `PlanStateMachine`, `ExecutorEvent`, `ExecutorSnapshot`, ... have no production reference;
`PlanStateMachine`/`ExecutorEvent` appear only in tests/merge_proof.rs and `ExecutorSnapshot` only in
tests/snapshot.rs. The one live type is `GateResult`, the element of `runner::PlanReport.gate_results`.

## Why it matters

~5,200 lines that model a phase state machine, priority ceilings and resource pools the Graph engine does not use;
readers take them for the live executor, and a roko-core doc comment points at `orchestrator::executor::PlanState`.

## Where

- `crates/roko-cli/src/orchestrator/executor/`, `crates/roko-cli/src/snapshot_migrate.rs`,
  `crates/roko-cli/src/snapshot_reconcile.rs`, `crates/roko-cli/src/runner/persist.rs::save_executor_snapshot`.
- Tests: `crates/roko-cli/tests/snapshot.rs` (+ `testdata/snapshots/`), `crates/roko-cli/tests/merge_proof.rs`.

## Plan

Move `GateResult` next to `PlanReport` (runner/types.rs); delete the rest, the two snapshot modules,
`save_executor_snapshot`, the two test files and their fixtures; fix the roko-cli doc comments that cite the
deleted types.

## Done when

The `[[verify]]` passes: the executor directory and snapshot modules are gone and nothing names their types.

## Notes

Found by the 2026-12-09 refactor audit (tmp/refactor-2026-12-09/audit/cli-plan.md, PLAN-02). `.roko/state/executor.json`
files on disk stay unread; the readers that remain (roko-core's dashboard bootstrap, roko-serve projections, repl's
resume hint, `--resume-plan` aliases in graph_checkpoint.rs) read it as plain JSON or a path and are other areas'
(cli-exec, cli-cmd audits). `runner::RunReport`/`PlanReport` themselves look unconstructed (RUN-09's area).
roko-core's `PlanDisplayState` doc (dashboard_snapshot.rs) still points at `orchestrator::executor::PlanState`;
it is left for the next roko-core change, since editing roko-core rebuilds the whole workspace.
