+++
id = "find-f233b3"
kind = "finding"
title = "roko_core::task::GlobalTaskId had no user after the cross-plan DAG was deleted, and PlanDisplayState's doc pointed at the deleted orchestrator executor"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-core"]
created = 2026-12-10
updated = 2026-12-10
source = "refactor round 2026-12-09 leftovers (lead's list for RD1)"
discovered_from = "agent:refactor-2026-12-09 RD1 (core)"
anchors = ["crates/roko-core/src/task.rs", "crates/roko-core/src/dashboard_snapshot.rs::PlanDisplayState"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqw 'GlobalTaskId' crates --include='*.rs' && ! grep -q 'orchestrator::executor::PlanState' crates/roko-core/src/dashboard_snapshot.rs && cargo build -p roko-core"
+++

## Problem

Two leftovers from the 2026-12-09 deletions in roko-cli:

- `roko_core::task::GlobalTaskId` (a `plan:task` cross-plan task id, "used by the cross-plan DAG
  (`UnifiedTaskDag`)") has no user: `UnifiedTaskDag` and the orchestrator DAG went with the plan-authoring
  round's deletions, and `rg -w GlobalTaskId crates apps` finds only its own file and the lib.rs re-export.
- `PlanDisplayState`'s doc comment (`dashboard_snapshot.rs`) points readers at
  `roko_cli::orchestrator::executor::PlanState` "for the rich internal executor state"; the orchestrator executor
  was deleted, so the pointer leads nowhere.

## Why it matters

A dead public type in the most depended-on crate, and a doc comment that sends readers to code that does not exist.

## Where

`crates/roko-core/src/task.rs` (`GlobalTaskId`, its tests), `crates/roko-core/src/lib.rs` (re-export),
`crates/roko-core/src/dashboard_snapshot.rs` (`PlanDisplayState`).

## Current state

`GlobalTaskId` and its tests are deleted; `PlanDisplayState`'s doc says what it is without the dead pointer.

## Plan

As above.

## Done when

The `[[verify]]` passes.

## Notes
