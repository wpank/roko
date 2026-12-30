+++
id = "bug-025c65"
kind = "bug"
title = "A plan_started published again for a running plan resets its start and empties its plan check in the portal, which the hub's fold leaves alone (PORTAL-07)"
status = "done"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "6259a4e3a"
source = "audit portal PORTAL-07 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-07"
anchors = ["apps/portal/src/lib/runState/run.ts::planStarted"]
links = { depends_on = [], blocks = [], related = ["gap-c002bb"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'leaves a running plan its start, its plan check and its run' apps/portal/src/lib/runState.test.ts && (cd apps/portal && npx vitest run src/lib/runState.test.ts -t 'starts again')"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:06:10Z"
commit = "6259a4e3a"
executor = "claude-agent"
forced = false
evidence = "6259a4e3a: apps/portal/src/lib/runState/run.ts planStarted returns the state as it is for a plan already running, but for a larger task total, as the hub leaves a running plan alone: its start, its plan check and the run start stay. In src/lib/runState.test.ts, leaves a running plan its start, its plan check and its run when it starts again failed before (startedAtMs 3000 instead of 1000, planChecks emptied) and passes after. npm test all pass; tsc clean. Verify passes."
+++

## Problem

A `plan_started` for a plan that is already running (a duplicate publication, or a start published again within the
run) reset the plan in the portal's fold: `planStarted` (`apps/portal/src/lib/runState/run.ts`) set its
`startedAtMs` to the duplicate's time and emptied its `planChecks`, and moved the run's start when no plan set was
loaded. The hub's fold leaves a running plan alone ("a repeated start of a running plan leaves it alone": only
`if !plan.active` does `apply_with_ts` restamp `started_at_ms` and clear `plan_checks`,
`crates/roko-core/src/dashboard_snapshot.rs`).

## Why it matters

The plan's start is TIME's start until `last_run.started_at` arrives, and `planChecks` is CHECKS' passed side
(design system §4.8): the duplicate moved the live TIME and dropped the passed plan-check steps until they reported
again, and a reload then read different numbers.

## Where

`apps/portal/src/lib/runState/run.ts::planStarted`.

## Current state

Fixed on `work/r4-portal-fold`: a start of a running plan returns the state as it is, but for a larger task total.

## Plan

Done as above.

## Done when

`leaves a running plan its start, its plan check and its run when it starts again` passes in
`src/lib/runState.test.ts` (it failed before: start 3000 instead of 1000, plan check emptied), and the stops record in
`src/test/wire.test.ts` reads the same live and after a reload at its event 13, the repeated start.

## Notes

Audit finding PORTAL-07 (`tmp/refactor-2026-12-09/r4/audit/portal.md`).
