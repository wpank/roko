+++
id = "find-bb4c00"
kind = "finding"
title = "roko-gate's `GatePipelineCell` (graph_cell.rs, 1,229 lines) is a second gate cell that only a test builds; production uses roko-graph's `PlanGateCell`"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "S"
subsystem = ["roko-gate"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "8064a9d10"
source = "audit engine ENG-01 (refactor round 2026-12-09)"
discovered_from = "tmp/refactor-2026-12-09/audit/engine.md"
anchors = ["crates/roko-gate/src/graph_cell.rs::GatePipelineCell", "crates/roko-cli/tests/gate_parity.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["find-c9245c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! test -e crates/roko-gate/src/graph_cell.rs && ! grep -rqw 'GatePipelineCell' crates/roko-gate/src crates/roko-cli/tests && cargo test -p roko-cli --test gate_parity"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T14:04:40Z"
commit = "8064a9d10"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:25:46Z"
forced = false
evidence = "8064a9d10 on work/r2-engine: roko-gate's graph_cell.rs (GatePipelineCell, GatePipelineCellInput, GraphEventProgressSink) and its re-exports are deleted, with the two ignored GatePipelineCell tests in roko-cli's gate_parity; the docs that named it (roko-graph cell.rs and plan_gate.rs, roko-core cell_payloads.rs and foundation.rs, docs/v3/07-GATES.md and its depth pages) name PlanGateCell. The verify passes: graph_cell.rs is gone, no GatePipelineCell in roko-gate/src or roko-cli/tests, and rcargo test -p roko-cli --test gate_parity passes (12 tests)."
+++

## Problem

`rg -l '\bGatePipelineCellInput\b|\bGatePipelineCell::new\b' crates apps -g '!target'` returns only roko-gate itself and `crates/roko-cli/tests/gate_parity.rs`. `GraphEventProgressSink` (graph_cell.rs:128) has no user at all outside its re-export. The rich topology's `plan.gate` node is `roko_graph::cells::PlanGateCell` (registered via `ProductionPlanTopology`, fed by `plan_cell_resources_with` in roko-cli/src/graph_execution/plan_runner.rs:3307-3330 with `Arc<ProductionGateService>`). The two cells wrap the same `ProductionGateRunner`; the module doc still says "The `roko-graph` engine can wrap or adapt it through its cell registry" (graph_cell.rs:10-11), which nothing does. roko-graph/src/cell.rs:27 and roko-core/src/cell_payloads.rs:13 name `GatePipelineCell` in docs as if it were the live consumer of `ctx.resources.gates`.

## Why it matters

1.2k lines plus a parity test suite that pins a cell production never runs, so "gate parity" tests green-light the wrong object; readers looking for how the rich topology gates find two candidates. Engine audit ENG-01 (`tmp/refactor-2026-12-09/audit/engine.md`).

## Where

crates/roko-gate/src/graph_cell.rs:1-1229, crates/roko-gate/src/lib.rs:114,234, crates/roko-cli/tests/gate_parity.rs:662-800, crates/roko-graph/src/cells/plan_gate.rs (the live one), crates/roko-graph/src/cell.rs:27, crates/roko-core/src/cell_payloads.rs:13

## Current state

Not started: the 2026-12-09 refactor round's engine worker (RD4) did not reach it.

## Plan

delete crates/roko-gate/src/graph_cell.rs and its `pub use`; delete the "Graph GatePipelineCell parity" half of crates/roko-cli/tests/gate_parity.rs (from line 662), or re-point those two tests at `PlanGateCell` with a stub `SharedGateEvaluator`. Fix the doc mentions in roko-graph/src/cell.rs:27 and roko-core/src/cell_payloads.rs:13 to name `PlanGateCell`. Check `GatePipelineCellOutput`-style payload types in roko-core/src/cell_payloads.rs for other users before deleting them too.

## Done when

The verify passes. The audit's check: `rg -n 'GatePipelineCell|GraphEventProgressSink' crates -g '!target'` comes back empty; `cargo test -p roko-cli --test gate_parity` and `cargo test -p roko-graph plan_gate` pass.

## Notes

Risk: none at runtime (no production constructor); roko-gate's public API shrinks (no external crates use it).. Existing: none        reverses: none.
