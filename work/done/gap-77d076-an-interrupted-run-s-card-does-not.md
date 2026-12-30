+++
id = "gap-77d076"
kind = "gap"
title = "An interrupted run's card does not say why it stopped: the portal's run_completed contract lacks the reason (and run_id) serve sends (PORTAL-08's second half)"
status = "done"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-30
updated = 2026-12-31
last_verified = 2026-12-31
last_verified_rev = "62efeb146"
source = "audit portal PORTAL-08 (refactor round 4, 2026-12-30), the proposal's card half"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-08"
anchors = ["apps/portal/src/api/contracts.ts", "apps/portal/src/lib/runCard.ts"]
links = { depends_on = [], blocks = [], related = ["bug-18ad74"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rq 'says why an interrupted run stopped' apps/portal/src && (cd apps/portal && npx vitest run -t 'says why an interrupted run stopped')"

[closed]
at = 2026-12-31
at_ts = "2026-12-30T23:55:00Z"
commit = "62efeb146"
forced = false
evidence = "The portal run_completed contract has run_id and reason (contracts.ts, that variant only); runCompleted keeps the reason with the run first end (RunState.run.reason), and an interrupted run card says it (Card::stopped, the PlanPage sentence): roko stopped while this run was going (machine restart or crash), with 0 of 3 tasks passed. Resume runs only what is left. The golden stops record carries the reason roko serve sends (INTERRUPTED_REASON). Test: wire.test.ts says why an interrupted run stopped, red without the reason (the generic sentence), green after. The hub snapshot keeps no reason, so after a reload the card says what it said before: gap-f7b77d filed for that half."
+++

## Problem

roko serve's `run_completed` says why a run ended so when its outcome alone does not (`reason`: a roko process dying,
bug-dceafd, or serve shutting down, ASYNC-01) and which run ended (`run_id`, gap-6f0eca)
(`DashboardEvent::RunCompleted`, `crates/roko-core/src/dashboard_snapshot.rs`). The portal's contract for the event
(`apps/portal/src/api/contracts.ts`) has neither field, and an interrupted run's card says it was interrupted but not
why.

## Why it matters

An interrupted run needs a person's decision (resume or not), and "why" is the first thing they need. It is the
second half of audit finding PORTAL-08, whose fold half is fixed.

## Where

`apps/portal/src/api/contracts.ts` (the `run_completed` variant), `apps/portal/src/lib/runState/run.ts::runCompleted`
(keep the reason in the run state), `apps/portal/src/lib/runCard.ts` (the interrupted card's note).

## Current state

Not started. The golden stops record (`apps/portal/src/test/wire/stops-events.jsonl`) already carries a
`run_completed` with `reason: "its roko process stopped"`.

## Plan

Add `run_id?` and `reason?` to the contract, keep `reason` with the run's end in the run state (and read it from the
snapshot if the hub keeps it; today it does not), and show it on the interrupted card. A test reads the stops
record's interrupted run and finds the reason on its card.

## Done when

The verify's named test passes.

## Notes

Audit finding PORTAL-08 (`tmp/refactor-2026-12-09/r4/audit/portal.md`), proposal's second half. Left out of
work/r4-portal-fold, which keeps to the fold, its tests and the golden records.
