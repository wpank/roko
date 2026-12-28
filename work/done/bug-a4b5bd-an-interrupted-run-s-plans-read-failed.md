+++
id = "bug-a4b5bd"
kind = "bug"
title = "An interrupted run's plans read failed in the dashboard snapshot and the portal's fold: their reducers map every run_completed outcome but succeeded and cancelled to the failed plan phase, beside a run card that says interrupted"
status = "done"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["roko-core/dashboard", "portal"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "84e0dc8a9"
source = "found while fixing bug-96c2df (ASYNC-01, refactor round 3, 2026-12-28)"
discovered_from = "item:bug-96c2df"
anchors = ["crates/roko-core/src/dashboard_snapshot.rs::DashboardSnapshot::apply", "apps/portal/src/lib/runState/run.ts::runCompleted", "apps/portal/src/lib/runState/state.ts::PlanPhase"]
links = { depends_on = [], blocks = [], related = ["bug-96c2df"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn an_interrupted_run_leaves_its_running_plans_interrupted' crates/roko-core/src && grep -q \"outcome === 'interrupted') return 'interrupted'\" apps/portal/src/lib/runState/run.ts && grep -q \"'cancelled' | 'interrupted'\" apps/portal/src/lib/runState/state.ts && cargo test -p roko-core --lib an_interrupted_run_leaves_its_running_plans_interrupted"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T17:57:06Z"
commit = "c01704d71"
forced = false
evidence = "c01704d71: plans get an interrupted phase (PLAN_PHASE_INTERRUPTED in roko-core dashboard_snapshot): a run_completed with outcome interrupted ends its running plans interrupted instead of failed, and a plan set counts an interrupted member as ended. The portal fold agrees: PlanPhase gains interrupted, runCompleted maps the outcome to it, fromSnapshot keeps it, and the run card, plan rows, primary action, plan-set wait reason and task rows treat it as a stop. Red first: roko-core an_interrupted_run_leaves_its_running_plans_interrupted read failed; the two new portal runState tests read failed and pending on the old fold. Green: rcargo test -p roko-core (lib 1991 passed, portal_wire 2), portal tsc --noEmit clean and vitest 86 files 784 tests."
+++

## Problem

A run that ends `interrupted` (its roko process died, bug-dceafd, or `roko serve` stopped it as it shut down,
bug-96c2df) says so in its summary, but the dashboard views fold its `run_completed` into `failed` plans. The
reducers know three outcomes: `succeeded` makes running plans `completed`, `cancelled` makes them `cancelled`, and
anything else makes them `failed`, while their running tasks end `interrupted`. So a run page or dashboard that
replays an interrupted run's events shows its plans as failed beside a run card that says interrupted.

## Why it matters

The views disagree about one run, and "failed" is wrong: nothing failed, and the run can be resumed.

## Where

- `crates/roko-core/src/dashboard_snapshot.rs` (`DashboardSnapshot::apply`, the `RunCompleted` arm: `plan.phase`).
- `apps/portal/src/lib/runState/run.ts::runCompleted` (`planPhaseForOutcome`) and `PlanPhase` in
  `apps/portal/src/lib/runState/state.ts`, which has no `interrupted` phase.
- `crates/roko-cli/src/runner/status_file.rs::terminal_phase` already maps `interrupted` to its own phase.

## Plan

Give plans an `interrupted` phase (roko-core's snapshot and the portal's fold together, with the portal's wire test),
or map an `interrupted` outcome to the phase a stop shows (`cancelled`) if a new phase is not wanted.

## Done when

A roko-core test folds a `run_completed` with outcome `interrupted` and its running plans do not read `failed`, and
the portal's fold agrees.

## Notes

Found while fixing bug-96c2df (ASYNC-01).
