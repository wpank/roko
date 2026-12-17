+++
id = "bug-1b238f"
kind = "bug"
title = "The portal's SPENT departs from the server's around a resume: a fresh run after a resumed one starts at the old carried spend, and a reload drops a resume's carried spend and the running tries' calls"
status = "done"
triage = "verified"
severity = "p2"
goal = "visibility"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "e323ca6ed"
source = "worker R2-N3 (portal), splitting the run-state fold for find-5f1433, refactor round 2, 2026-12-16"
discovered_from = "agent:r2-portal (refactor round 2, find-5f1433)"
anchors = ["apps/portal/src/lib/runState/run.ts::beginNewRun", "apps/portal/src/lib/runState/snapshot.ts::fromSnapshot", "apps/portal/src/api/contracts.ts::WirePlanDisplayState"]
links = { depends_on = [], blocks = [], related = ["gap-c1726f", "bug-80c642", "bug-b7f6a8", "gap-2cd0ec", "find-5f1433"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqF \"SPENT matches the server's after a resume\" apps/portal/src && (cd apps/portal && npx tsc --noEmit && npm test)"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T19:03:53Z"
commit = "e323ca6ed"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:48Z"
forced = false
evidence = "e323ca6ed: apps/portal/src/lib/runState/spend.ts mirrors the hub's fold (plan liveTries keyed task/attempt with refused calls, side calls in costUsd, budget_carried on a known plan at once, every part reset at plan_set_loaded by startSpendOver and kept across a plan_started alone), and snapshot.ts reads carried_usd and live_tries. Red then green: wire.test.ts's golden replay of roko-core's portal_wire resume record (0f605b9d9) checks SPENT against run_spent_usd at each of its 45 events, live and after a reload there, and 7 new SPENT cases in runState.edges.test.ts. The verify passes: tsc clean, npm test 86 files, 782 tests."
+++

## Problem

The portal's SPENT for a plan (`lib/runReadings.ts::runSpentUsd`: a plan's `costUsd` + its tasks' `liveCall` +
its `carriedUsd`) disagrees with the server's own fold (`PlanDisplayState::spent_usd` in
`crates/roko-core/src/dashboard_snapshot.rs`, which roko serve, the TUI and Hermes read) in two cases:

1. **A fresh run after a resumed one starts at the old carry.** `budget_carried` sets the plan's `carriedUsd`. When
   that run ends and the plan runs again afresh, `beginNewRun` (`lib/runState/run.ts`) builds the new run's plan
   from `{ ...existing }` and resets `costUsd`, but not `carriedUsd`. With no `budget_carried` for the new run,
   its SPENT starts at the earlier resume's carry. Folding `budget_carried p $1.50`, `plan_started p`,
   `plan_completed p`, `run_completed`, `plan_set_loaded [p]`, `plan_started p` gives `carriedUsd` 1.5 and SPENT
   $1.50 before the new run made a call. The server resets `carried_usd` at `PlanSetLoaded` ("The next run, not a
   resume, carries nothing": `run_spent_carries_what_a_resumes_earlier_processes_spent`).
2. **A reload drops the carried spend and the running tries' calls.** The snapshot's plan sends `carried_usd`
   (when not zero) and `live_tries` (each running try's calls so far), and `spent_usd` counts both, but
   `fromSnapshot` (`lib/runState/snapshot.ts`) reads neither, and `WirePlanDisplayState` (`api/contracts.ts`) does
   not type them. After a reload during a resumed run, the portal's SPENT leaves out the earlier parts' spend for
   the rest of the run (`budget_carried` came before the reload). After a reload during any try, it leaves out
   that try's calls until the try's own cost row arrives.

Expected (design system §4.8): SPENT is each settled try's cost, plus each running try's latest
`call_cost.attempt_cost_usd`, plus, on a resume, what the earlier parts spent; the same live and after a reload, on
every surface.

## Why it matters

Goal visibility: the run card's glass, the top bar's chip, the list rows and the header all read `runSpentUsd`, so a
wrong part shows on every SPENT on the page and disagrees with Hermes and the terminal. The golden wire test
(`src/test/wire.test.ts`) does not catch it: its run has no resume, and its snapshot is taken after every try
settled. Related: gap-c1726f (SPENT's definition), bug-80c642 (one record per reader), bug-b7f6a8
(`budget_carried`), gap-2cd0ec (a resumed run's TIME).

## Where

- `apps/portal/src/lib/runState/run.ts::beginNewRun`: the new run's plan keeps `carriedUsd`.
- `apps/portal/src/lib/runState/snapshot.ts::fromSnapshot`: no `carriedUsd`, no `liveCall` from the snapshot.
- `apps/portal/src/api/contracts.ts`: `WirePlanDisplayState` lacks `carried_usd` and `live_tries`.
- Server side, for reference: `DashboardEvent::PlanSetLoaded` and `BudgetCarried` in `apply_with_ts`, and
  `PlanDisplayState::{carried_usd, live_tries, spent_usd}`.

## Current state

Found while splitting the fold (find-5f1433, which kept behaviour unchanged). Both cases are in the fold as it was
before the split.

## Plan

1. Red first: a fold test that a fresh run after a resumed one reads SPENT 0 before any call, and a reload test that
   a snapshot plan with `carried_usd` and a `live_tries` entry reads the same SPENT as the live fold of the same
   events.
2. `beginNewRun` starts the new run without `carriedUsd`; `plan_started` still takes a pending carry
   (`state.carried`). Check when the server resets it (at `PlanSetLoaded`, for a plan not active) and match that,
   including a `plan_started` with no `plan_set_loaded` before it.
3. Type `carried_usd` and `live_tries` on `WirePlanDisplayState`; `fromSnapshot` sets the plan's `carriedUsd`, and
   for each `live_tries` entry (keyed `"<task>/<attempt>"`, with `calls_usd` and `refused_usd`) the named task's
   `liveCall`, worth what `LiveTry::spent_usd` counts (`calls_usd - refused_usd`). A golden-file change goes
   through roko-core's `portal_wire` test.

## Done when

Both tests pass, and the run card's SPENT reads the server's `spent_usd` for the same events, live and after a
reload. The `[[verify]]` command runs them.

## Notes

The `[[verify]]` guards on a test title the fix adds (`SPENT matches the server's after a resume`); a vitest filter
that matches no test would pass. While there, compare the live `call_cost` reducer with the server's on refused
calls: it takes `attempt_cost_usd` whole, where the server leaves out `refused_usd` (gap-ae2586).
