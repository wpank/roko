+++
id = "gap-9f073f"
kind = "gap"
title = "orchestrator/dag.rs is a second task-DAG implementation whose only live part is detect_cycle_nodes"
status = "open"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-cli/orchestrator"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
source = "tmp/refactor-2026-12-09/audit/cli-plan.md#PLAN-03"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/cli-plan.md"
anchors = ["crates/roko-cli/src/orchestrator/dag.rs::UnifiedTaskDag", "crates/roko-cli/src/task_parser.rs::validate_structure"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! test -e crates/roko-cli/src/orchestrator/dag.rs && ! grep -rqwE 'UnifiedTaskDag|IncrementalDag|CpmAnalysis' crates/roko-cli/src && grep -rqw 'fn detect_cycle_nodes_finds_every_node_on_a_cycle' crates/roko-cli/src/task_parser.rs && cargo test -p roko-cli --lib detect_cycle_nodes_finds_every_node_on_a_cycle"
+++

## Problem

`crates/roko-cli/src/orchestrator/dag.rs` (2,559 lines) is a second task-DAG implementation (`UnifiedTaskDag`,
`IncrementalDag`, `CpmAnalysis`, `DagPartition`, `DagExecutionSnapshot`, `FusionConfig`, `ExecutionWave`,
`DagMutation`, ...). Of the 17 names `orchestrator/mod.rs` re-exports from it, only `detect_cycle_nodes` has a
production caller (task_parser.rs `validate_structure`, plan_validate.rs's cycle rule). The live per-plan DAG is
`runner/task_dag.rs`/`runner/plan_dag.rs`, and the Graph engine has its own topology in roko-graph.

## Why it matters

Three DAG models for one concept; the unused one is the biggest and the first thing `orchestrator/mod.rs`
advertises. `DagExecutionSnapshot` looks like a persisted shape but nothing writes or reads it.

## Where

- `crates/roko-cli/src/orchestrator/dag.rs`, its re-exports in `crates/roko-cli/src/orchestrator/mod.rs`.
- `detect_cycle_nodes` callers: `crates/roko-cli/src/task_parser.rs`, `crates/roko-cli/src/plan_validate.rs`.

## Plan

Move `detect_cycle_nodes` into task_parser.rs (both callers check tasks.toml dependencies) with a direct unit test;
delete the rest of dag.rs and its re-exports.

## Done when

The `[[verify]]` passes: dag.rs is gone, no source names its types, and the moved cycle test passes.

## Notes

Found by the 2026-12-09 refactor audit (tmp/refactor-2026-12-09/audit/cli-plan.md, PLAN-03). After this,
`roko_core::GlobalTaskId` has no user outside roko-core's own tests, and its doc (roko-core task.rs) still names
`UnifiedTaskDag`; both are left for the next roko-core change, since editing roko-core rebuilds the workspace.
