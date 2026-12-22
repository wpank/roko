+++
id = "gap-03c060"
kind = "gap"
title = "The portal golden REST replies (plan-tasks.json, plan-detail.json) are hand-copied from roko-serve DTOs: no serve test writes or checks them, so a serve change to the tasks or plan route passes both CI jobs"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-serve/plans"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "3c9412424"
source = "refactor round 2026-12-09, NB2 (portal), follow-up of gap-9c8e11"
discovered_from = "agent:nb2-portal (refactor round 2026-12-09)"
anchors = ["crates/roko-serve/src/routes/plans/reads.rs::plan_tasks", "crates/roko-serve/src/routes/plans/reads.rs::get_plan", "apps/portal/src/test/wire/plan-tasks.json"]
links = { depends_on = [], blocks = [], related = ["gap-9c8e11"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw \"fn the_portal_s_golden_plan_replies_match_what_serve_sends\" crates/roko-serve/src/routes/plans/tests.rs && cargo test -p roko-serve --lib the_portal_s_golden_plan_replies_match_what_serve_sends"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:19:42Z"
commit = "3c9412424"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:15:39Z"
forced = false
evidence = "3c9412424: crates/roko-serve/src/routes/plans/tests.rs the_portal_s_golden_plan_replies_match_what_serve_sends calls GET /api/plans/greeting/tasks and GET /api/plans/greeting through the router with a fake runtime and a pinned run handle, and compares each reply with apps/portal/src/test/wire/plan-tasks.json and plan-detail.json (ROKO_UPDATE_PORTAL_WIRE=1 rewrites them). It failed first on the hand-copied plan-tasks.json, which lacked workspace_rung_names; rewritten, it passes. Portal tests pass on the new files: npm test in apps/portal, 86 files, 739 tests. Verify passes."
+++

## Problem

The portal's golden wire replies (`apps/portal/src/test/wire/`, read by `src/test/wire.test.ts`) come from two
sources. The event frames and the snapshot (`run-events.jsonl`, `dashboard-snapshot.json`) are written by roko-core's
`tests/portal_wire.rs` from roko's own types, and that test fails when they drift. The two REST replies
(`plan-tasks.json` for `GET /api/plans/{id}/tasks`, `plan-detail.json` for `GET /api/plans/{id}`) are copied by hand
from roko-serve's DTOs and route builders, so nothing fails when serve changes them: a renamed `PlanTaskDto` field or
a field the route's hand-built `json!` drops (the SERVE-04 pattern, bug-35c1f3) still passes both CI jobs.

## Why it matters

These two routes give CHECKS its y (verify steps, `plan_checks`, `workspace_rungs`) and TIME and SPENT their start
and cap (`last_run.started_at`, `last_run.max_usd`), the readings §4.8 says must match on every surface. Follow-up of
gap-9c8e11 (PORT-14 of the 2026-12-09 portal audit).

## Where

`crates/roko-serve/src/routes/plans/tests.rs` (route tests with fake `CliRuntime`s, e.g. `PlanChecksRuntime`),
`crates/roko-serve/src/routes/plans/reads.rs` (`plan_tasks`, `get_plan`), `apps/portal/src/test/wire/plan-tasks.json`
and `plan-detail.json`.

## Current state

The two files are hand-copied (gap-9c8e11). It was left so because PORT-08 (another worker in the same round) was
changing `PlanTasksDto` and the tasks route at the time: a serve-written golden would have needed a refresh as soon
as both landed.

## Plan

1. Add a roko-serve route test whose fake runtime returns the golden plan's tasks, summary and checkpoint run, and
   that calls `GET /api/plans/greeting/tasks` and `GET /api/plans/greeting` through the router.
2. Compare each reply as JSON with the file in `apps/portal/src/test/wire/`, or rewrite it when
   `ROKO_UPDATE_PORTAL_WIRE` is set, as roko-core's `tests/portal_wire.rs` does (`started_at` comes from serve's run
   handle, so pin it or normalise it).
3. Run the portal's `src/test/wire.test.ts` against the rewritten files.

## Done when

Renaming a `PlanTaskDto` field fails a roko-serve test that names the portal's golden file, and the verify passes.

## Notes

Coordinate with whoever owns `PlanTasksDto` changes at the time; a golden test makes every DTO change refresh the
file in the same commit.
