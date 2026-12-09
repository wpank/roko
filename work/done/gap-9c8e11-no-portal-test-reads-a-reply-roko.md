+++
id = "gap-9c8e11"
kind = "gap"
title = "No portal test reads a reply roko actually sends: the wire types are copied by hand, every test builds its own JSON, and nothing ties WireDashboardEvent, WireDashboardSnapshot or WirePlanTasks to the Rust types, so a field change can pass both CI jobs and break the portal"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["apps/portal"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "dda43ec75"
source = "tmp/refactor-2026-12-09/audit/portal.md PORT-14 (portal audit, refactor round 2026-12-09)"
discovered_from = "agent:audit-portal (refactor round 2026-12-09)"
anchors = ["crates/roko-core/tests/portal_wire.rs", "apps/portal/src/test/wire.test.ts", "apps/portal/src/api/contracts.ts", "apps/portal/src/lib/runReadings.ts::runClock"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw \"fn the_portal_s_golden_run_matches_what_roko_sends\" crates/roko-core/tests/portal_wire.rs && test -s apps/portal/src/test/wire/run-events.jsonl && test -s apps/portal/src/test/wire/dashboard-snapshot.json && cargo test -p roko-core --test portal_wire && (cd apps/portal && npx vitest run src/test/wire.test.ts src/lib/runReadings.test.ts)"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:45:50Z"
commit = "dda43ec75"
forced = false
evidence = "dda43ec75 on work/refactor-portal. crates/roko-core/tests/portal_wire.rs writes one scripted Graph run from roko DashboardEvent values into apps/portal/src/test/wire (run-events.jsonl as GET /api/events frames it, dashboard-snapshot.json as the snapshot state) and compares as JSON, ROKO_UPDATE_PORTAL_WIRE=1 rewrites; plan-tasks.json and plan-detail.json are copied from the serve DTOs and reads.rs builders (a serve-written golden is gap-03c060). src/test/wire.test.ts renders the plan page from them: TASKS 2 of 2, TIME 7 seconds, SPENT 0.88 of 3.00, CHECKS 4 of 4, live and from the snapshot alone; removing the plan-check restore makes the reload case fail. runReadings.test.ts covers runClock (1,333,588 ms reads 22:13) and runSpentUsd. The roko-core test passed in compare mode; portal tsc clean, vitest 744 of 744, orphans none, export ok."
+++

## Problem

The portal's wire types (`apps/portal/src/api/contracts.ts`) are copied by hand, and no portal test read a reply
roko actually sends: every test built its own JSON (e.g. `components/plan/readings.accept.test.tsx`). Nothing tied
`WirePlanTasks`, `WirePlanDetail`, `WireDashboardEvent` or `WireDashboardSnapshot` to `PlanTasksDto`,
`DashboardEvent` or `DashboardSnapshot`, so a serve or roko-core change to a field could pass both CI jobs and break
the portal at runtime (the class of bug that hit the Hermes plugin, 94d0d08 → 3dc3929). TIME and SPENT's one
definition (`lib/runReadings.ts`) was covered only through card tests, and no test pinned §4.8's rounding example
(1,333,588 ms reads `22:13`).

## Why it matters

The run card's readings must mean the same on every surface (design system §4.8); the portal reads them from these
replies. Found by the 2026-12-09 portal audit (PORT-14), which notes that golden replies would have caught PORT-05,
PORT-06, PORT-08 and PORT-09.

## Where

- `crates/roko-core/tests/portal_wire.rs`: writes one scripted Graph run from roko's own types into
  `apps/portal/src/test/wire/` (`run-events.jsonl`, each event as `GET /api/events` frames it; `dashboard-snapshot.json`,
  the snapshot those events fold into) and fails when the shapes no longer match.
- `apps/portal/src/test/wire/plan-tasks.json`, `plan-detail.json`: `GET /api/plans/{id}/tasks` and
  `GET /api/plans/{id}` for that plan, copied from roko-serve's DTOs and route builders
  (`crates/roko-serve/src/routes/plans/reads.rs`).
- `apps/portal/src/test/wire.test.ts`: folds the files with the portal's own code and renders the plan page, live
  and after a reload.
- `apps/portal/src/lib/runReadings.test.ts`: `runClock` and `runSpentUsd` directly.

## Current state

Fixed in this change, as above. The run card reads TASKS 2/2, TIME 7 seconds, SPENT $0.88 of $3.00 and CHECKS 4 of
4 from the golden run, live and from the snapshot alone; with the snapshot restore of plan checks removed (the
PORT-07 bug) the reload case reads 2 of 4 and fails.

## Plan

Done as above. Follow-up: have roko-serve's route tests write the two REST replies as well (filed separately), once
PORT-08 has changed `PlanTasksDto`.

## Done when

`cargo test -p roko-core --test portal_wire` passes without `ROKO_UPDATE_PORTAL_WIRE` set (the files match what
roko sends), and `npx vitest run src/test/wire.test.ts src/lib/runReadings.test.ts` in apps/portal passes; renaming a
`DashboardEvent` field fails the first.

## Notes

The roko-core test compares JSON, not text: a map's key order is not part of the wire, and serde_json's map order
differs between workspace builds.
