+++
id = "find-5f1433"
kind = "finding"
title = "The portal run-state fold is one 1,680-line module (a 900-line applyEvent switch and fromSnapshot): split it by concern, applyEvent as a table, with no behaviour change"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["apps/portal"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "f042f6fac"
source = "tmp/refactor-2026-12-09/audit/portal.md PORT-11 (portal audit, refactor round 2026-12-09)"
discovered_from = "agent:audit-portal (refactor round 2026-12-09)"
anchors = ["apps/portal/src/lib/runState.ts::applyEvent", "apps/portal/src/lib/runState.ts::runCostUsd"]
links = { depends_on = [], blocks = [], related = ["find-111022"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -d apps/portal/src/lib/runState && test \"$(wc -l < apps/portal/src/lib/runState.ts 2>/dev/null || echo 0)\" -lt 100 && (cd apps/portal && npx tsc --noEmit && npm test)"
+++

## Problem

`apps/portal/src/lib/runState.ts` is one module of about 1,680 lines: types, `applyEvent` (one ~900-line `switch`;
`task_started` alone is ~160 lines) and `fromSnapshot` (~300 lines). It is also the portal's copy of the server's
fold (`DashboardSnapshot::apply` in `crates/roko-core/src/dashboard_snapshot.rs`), so every fix that lands in one
fold has to be found in the other (bug-60ccba, bug-1d09e8, bug-a35713).

## Why it matters

Every change to how one event folds means reading the whole switch. Found by the 2026-12-09 portal audit
(PORT-11); its dead state was deleted separately (the sibling item), leaving the split.

## Where

`apps/portal/src/lib/runState.ts` and its importers (`stores/dashboard.ts`, `lib/runCard.ts`, `lib/taskRows.ts`,
`lib/planRows.ts`, `lib/planSet.ts`, `lib/runReadings.ts`, the components and tests that import from it).

## Current state

Unchanged apart from the dead state's deletion. `runCostUsd` has no production caller (only `runState.cost.test.ts`
uses it): delete it with its tests in this split, or give it a caller.

## Plan

1. Split by concern, with no behaviour change: `runState/plans.ts` (plan and plan-set events), `tasks.ts` (tasks,
   tries, checks), `agents.ts` (agents and transcripts), `cost.ts` (`call_cost`, `efficiency_event`,
   `budget_carried`), `snapshot.ts` (`fromSnapshot`), and an `index.ts` that re-exports today's names so importers
   do not change.
2. Make `applyEvent` a table from event type to reducer.
3. Keep `src/test/wire.test.ts` (golden replies, live and after a reload) and the runState tests passing unchanged.

## Done when

The largest file under `apps/portal/src/lib/runState/` is under 500 lines and every portal test passes unchanged.

## Notes

Check `roko plan validate` on `plans/portal-programme/*` afterwards: done plans name `runState.ts` in `read_files`,
and a missing or shorter file can fail them (PLAN_CONTEXT_RANGE, PLAN_CONTEXT_SYMBOL).
