+++
id = "bug-8f1297"
kind = "bug"
title = "A plan a stop cuts off can still read failed: the Graph runner closes a cancelled or interrupted plan with PlanCompleted success false before its run's run_completed, so the snapshot and the portal phase it failed"
status = "open"
triage = "unverified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["roko-cli/graph_execution", "roko-core/dashboard", "portal"]
created = 2026-12-28
updated = 2026-12-28
source = "found while fixing bug-a4b5bd (refactor round 3, 2026-12-28)"
discovered_from = "item:bug-a4b5bd"
anchors = ["crates/roko-cli/src/graph_execution/plan_runner.rs::close_plan", "crates/roko-core/src/dashboard_snapshot.rs::DashboardSnapshot::apply", "apps/portal/src/lib/runState/run.ts::planCompleted"]
links = { depends_on = [], blocks = [], related = ["bug-a4b5bd"], supersedes = [], duplicate_of = "" }
+++

## Problem

When a Graph run is stopped (a person's cancel, or `roko serve` stopping it), the plan runner closes each plan it
was running with `close_plan` and `succeeded` false, which publishes `DashboardEvent::PlanCompleted { success:
false }` before the run's `run_completed`. roko-core's `DashboardSnapshot::apply` and the portal's `planCompleted`
fold set such a plan's phase to `failed` at once, and the later `run_completed` (outcome `cancelled` or
`interrupted`) only re-phases plans still active. So a plan a stop cut off reads `failed` beside a run that says
cancelled or interrupted. bug-a4b5bd fixed the fold of plans still running at `run_completed` (a crash-settled
run's index, which has no `plan_completed`); this is the case where the runner closes the plan itself.

Found by reading the code while fixing bug-a4b5bd (round 3, 2026-12-28); not yet seen on a live run.

## Why it matters

The views call a stop a failure, the thing bug-1d09e8 and bug-a4b5bd set out to stop.

## Where

- `crates/roko-cli/src/graph_execution/plan_runner.rs`: `close_plan`, called with `false` when a stop leaves no
  graph output, and with `outcome.succeeded()` on the settled path, false for an `Interrupted` or `Cancelled`
  outcome; it reaches `GraphTuiBridge::plan_completed`, which publishes `DashboardEvent::PlanCompleted`.
- `crates/roko-core/src/dashboard_snapshot.rs` (`PlanCompleted` arm), `apps/portal/src/lib/runState/run.ts`
  (`planCompleted`).

## Plan

Options: have a stopped plan's close say why (a `PlanCompleted` that carries an outcome, read by both folds); or
have `run_completed` with a stop outcome re-phase the plans of its plan set that closed failed with no task that
failed for itself. First confirm the order on a real cancelled run (hub events of `roko plan run` cancelled
mid-task).

## Done when

A cancelled and an interrupted plan run's plans read `cancelled` and `interrupted` in the snapshot and the portal.
