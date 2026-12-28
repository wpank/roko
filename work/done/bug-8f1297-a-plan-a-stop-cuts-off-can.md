+++
id = "bug-8f1297"
kind = "bug"
title = "A plan a stop cuts off can still read failed: the Graph runner closes a cancelled or interrupted plan with PlanCompleted success false before its run's run_completed, so the snapshot and the portal phase it failed"
status = "done"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["roko-cli/graph_execution", "roko-core/dashboard", "portal"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "89cd14415"
source = "found while fixing bug-a4b5bd (refactor round 3, 2026-12-28)"
discovered_from = "item:bug-a4b5bd"
anchors = ["crates/roko-cli/src/graph_execution/plan_runner.rs::close_plan", "crates/roko-core/src/dashboard_snapshot.rs::DashboardSnapshot::apply", "apps/portal/src/lib/runState/run.ts::planCompleted"]
links = { depends_on = [], blocks = [], related = ["bug-a4b5bd"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_plan_a_stop_cut_off_reads_as_stopped' crates/roko-core/src && grep -rqw 'fn a_run_serve_shuts_down_leaves_its_plan_interrupted' crates/roko-cli/src && grep -q \"event.outcome === 'cancelled'\" apps/portal/src/lib/runState/run.ts && cargo test -p roko-core --lib a_plan_a_stop_cut_off_reads_as_stopped && cargo test -p roko-cli --lib -- a_cancelled_run_reports_interrupted_tasks_as_cancelled a_run_serve_shuts_down_leaves_its_plan_interrupted a_stopped_plan_ends_in_its_runs_words"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:09:32Z"
commit = "b92fef6a9"
forced = false
evidence = "b92fef6a9: DashboardEvent::PlanCompleted and serve ServerEvent::PlanCompleted carry an optional outcome in run_completed words. The Graph runner says it for every plan it closes (close_plan takes the outcome and the stop; plan_end_word: interrupted for serve shutdown, cancelled for any other stop or an operator cancel, else the plan label, blocked or cancelled for plans that never started). roko-core snapshot and the portal fold read cancelled or interrupted as that phase, counted neither completed nor failed (one plan_phase_for_outcome with run_completed); serve carries the outcome both ways, its own stop closes say it, a one-shot run plan ends with the run verdict; the terminal event lines and serve_client print it. Order confirmed on real stopped runs in child tests: plan_completed comes before run_completed. Red first: a_cancelled_run_reports_interrupted_tasks_as_cancelled and the new a_run_serve_shuts_down_leaves_its_plan_interrupted read failed, a_plan_a_stop_cut_off_reads_as_stopped read failed, the two new portal plan_completed tests read failed; all pass now, and a_stopped_plan_ends_in_its_runs_words checks plan_end_word against graph_run_outcome for every stop. rcargo test roko-core 2039, roko-runtime 211, roko-serve 1167, roko-cli 4448 passed, 0 failed; portal tsc clean, vitest 86 files 787 tests; clippy -D warnings and nightly fmt clean."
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

## Update 2026-12-28: the order confirmed, and the runner says how the plan ended

Confirmed on real stopped runs (work/r3-small-followups): roko-cli's plan_runner child tests run a two-task plan
whose second task's provider works until it is stopped, and stop it with a cancel request
(`a_cancelled_run_reports_interrupted_tasks_as_cancelled`) or as `roko serve`'s shutdown does
(`a_run_serve_shuts_down_leaves_its_plan_interrupted`). In both the hub's `plan_completed` comes before its
`run_completed`, and on main the hub's snapshot read the plan `failed` beside a run that read `cancelled` or
`interrupted`.

Fixed at the source: `DashboardEvent::PlanCompleted` (and serve's `ServerEvent::PlanCompleted`) carry an optional
`outcome` in the run's words. The Graph runner says it for every plan it closes (`plan_end_word`: a stop reads as its
run does, `interrupted` for serve's shutdown and `cancelled` for any other stop or an operator's cancel; otherwise the
plan's outcome label, `blocked` for a plan that never started, `cancelled` for one cancelled before it started).
roko-core's snapshot and the portal's fold read a `cancelled` or `interrupted` outcome as that phase, counted neither
completed nor failed, as `run_completed` does for plans still running (bug-a4b5bd); anything else, and an event that
says no outcome, reads by `success` as before. Serve carries the outcome both ways between its bus and the hub, its
own closes of a plan say how a stop ended it, and a one-shot run's plan ends with the run's verdict. The terminal's
event lines and `serve_client`'s print say `cancelled` or `interrupted` too.
