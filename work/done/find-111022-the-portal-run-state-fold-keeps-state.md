+++
id = "find-111022"
kind = "finding"
title = "The portal run-state fold keeps state nothing reads, rebuilt on every event: a 600-sample token ring, lifetime totals, an ETA per plan, plan-set member positions and waves, and an unused nowMs parameter on fromSnapshot"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-09
last_verified_rev = "c794e1b02"
source = "tmp/refactor-2026-12-09/audit/portal.md PORT-11 (portal audit, refactor round 2026-12-09)"
discovered_from = "agent:audit-portal (refactor round 2026-12-09)"
anchors = ["apps/portal/src/lib/runState.ts::applyEvent", "apps/portal/src/lib/runState.ts::fromSnapshot"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE --include='*.ts' --include='*.tsx' \"MAX_USAGE_SAMPLES|etaMinutes|critical_path_eta\" apps/portal/src && grep -q \"export function fromSnapshot(snapshot: WireDashboardSnapshot): RunState\" apps/portal/src/lib/runState.ts && (cd apps/portal && npx tsc --noEmit && npx vitest run src/lib/runState.test.ts src/lib/runState.accept.test.ts src/lib/runState.cost.test.ts)"
superseded = "2026-12-16: find-5f1433 split apps/portal/src/lib/runState.ts into apps/portal/src/lib/runState/ (fromSnapshot is in snapshot.ts) and deleted runState.cost.test.ts with runCostUsd; the second verify checks the new place"
superseded_by = "714ce1a91"

[[verify]]
command = "! grep -rqE --include='*.ts' --include='*.tsx' \"MAX_USAGE_SAMPLES|etaMinutes|critical_path_eta\" apps/portal/src && grep -q \"export function fromSnapshot(snapshot: WireDashboardSnapshot): RunState\" apps/portal/src/lib/runState/snapshot.ts && (cd apps/portal && npx tsc --noEmit && npx vitest run src/lib/runState.test.ts src/lib/runState.accept.test.ts src/lib/runState.edges.test.ts)"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:52:46Z"
commit = "c794e1b02"
forced = false
evidence = "c794e1b02 on work/refactor-portal. lib/runState.ts no longer keeps the usage ring (MAX_USAGE_SAMPLES), lifetime totals, PlanRun.etaMinutes with the critical_path_eta_updated case and the snapshot ETA block, or the plan-set members position and wave; fromSnapshot takes the snapshot alone (36 call sites); contracts.ts drops critical_path_eta_updated and critical_path_eta_minutes. PlanRun.generation (read by the retry logic) and the members dependsOn and conflictsWith (read by waitReason) are kept. tsc clean, vitest 738 of 738 including the golden wire test, orphans none, all 35 tracked plans validate. The split by concern is find-5f1433."
+++

## Problem

`apps/portal/src/lib/runState.ts`, the portal's fold of the dashboard event stream, kept state that nothing outside
it and its tests read, and paid for it on every event: `usage` (a 600-sample token ring, `MAX_USAGE_SAMPLES`, rebuilt
by every token `efficiency_event`), `totals` (lifetime cost and tokens, rebuilt by every `efficiency_event`, and
restored from the snapshot's `stats`), `PlanRun.etaMinutes` (with the `critical_path_eta_updated` case and
`fromSnapshot`'s ETA block), and the plan-set members' `position` and `wave`. `fromSnapshot(snapshot, nowMs)` began
with `void nowMs; // … unused here`.

## Why it matters

Each event cost a reader 900 lines of context, and dead state was copied on every event. Found by the 2026-12-09
portal audit (PORT-11), which also asks for the module to be split by concern (filed separately).

## Where

`apps/portal/src/lib/runState.ts` (`RunState`, `PlanRun`, `PlanSetMember`, `initialRunState`, `applyEvent`'s
`efficiency_event`, `plan_set_loaded` and `critical_path_eta_updated` cases, `fromSnapshot`),
`apps/portal/src/stores/dashboard.ts` (`replaceFromSnapshot`), `apps/portal/src/api/contracts.ts`
(`critical_path_eta_updated`, `critical_path_eta_minutes`).

## Current state

Fixed in this change: the dead state and the `nowMs` parameter are deleted, with the tests that asserted on them.
Checked first, and kept: `PlanRun.generation` (the fold's task retry logic reads it, though the audit listed it),
and the members' `dependsOn` and `conflictsWith` (`lib/planSet.ts::waitReason` reads them).

## Plan

Done as above.

## Done when

`grep -rnE --include='*.ts' --include='*.tsx' "MAX_USAGE_SAMPLES|etaMinutes|critical_path_eta" apps/portal/src` finds nothing (the golden snapshot JSON keeps the server's own field), `fromSnapshot` takes one
argument, and `npx tsc --noEmit` and the runState tests pass.

## Notes

`runCostUsd` in the same module has no production caller either (its tests in `runState.cost.test.ts` are its only
users); left for the split item to decide.
