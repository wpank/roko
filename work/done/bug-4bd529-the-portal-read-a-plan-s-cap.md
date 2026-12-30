+++
id = "bug-4bd529"
kind = "bug"
title = "The portal read a plan's cap from GET /api/plans/{id}/costs, a whole cost report it needed one number of, and cached any failure of that read as no cap"
status = "done"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["roko-serve/plans"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "15b693de9"
source = "audit portal PORTAL-14 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-14"
anchors = ["crates/roko-serve/src/routes/plans/reads.rs::get_plan", "crates/roko-serve/src/plan_types.rs::PlanDetailDto", "apps/portal/src/api/queries.ts::fetchRunFacts", "apps/portal/src/components/plan/PlanPage.tsx"]
links = { depends_on = [], blocks = [], related = ["gap-acfe4b"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq -e usePlanCap -e planCosts apps/portal/src && ! grep -q '\"task_costs\"' crates/roko-serve/src/routes/plans/reads.rs && grep -qw 'fn plan_detail_names_the_workspaces_plan_cap' crates/roko-serve/src/routes/plans/tests.rs && cargo test -p roko-serve --lib -- plan_detail_names_the_workspaces_plan_cap plan_costs the_portal_s_golden_plan_replies && cd apps/portal && npx vitest run src/components/plan/cap.accept.test.tsx src/test/wire.test.ts"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:30:45Z"
commit = "8f5677d4e"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "GET /api/plans/{id} names plan_cap_usd (the workspace max_plan_usd, null when unset); the portal run facts give the cap (last_run.max_usd, else plan_cap_usd); usePlanCap, its cache key and its swallowed errors are gone, so the plan page no longer reads /costs; the costs route drops the duplicate task_costs key (no reader but two serve tests, now reading tasks). gap-acfe4b rendering kept: an unknown cap, a failed read included, shows the spend alone. Red first on main: plan_detail_names_the_workspaces_plan_cap failed with the key missing, and cap.accept plan budget from the detail failed; both pass. At 8f5677d4e (exported tree) the portal typechecks and passes 86 test files (797 tests); at the tip roko-serve 1180 passed (golden plan replies, both costs tests), clippy -D warnings and nightly fmt clean."
+++

## Problem

The portal took a plan's budget (`[budget] max_plan_usd`, the cap SPENT counts against when the run's request set
none) from `GET /api/plans/{id}/costs`. `usePlanCap` wrapped the read in `catch { return null; }`, so a 401, a 500 or
a network error became a successful "no cap" that was cached for 60 s and never retried. The route reads the whole
`.roko/learn/efficiency.jsonl`, projects the remaining cost and snapshots provider health on every plan open, and
sends each task's costs twice (`task_costs` and `tasks` are the same array); the portal read one number of it.

## Why it matters

Goal visibility: SPENT's cap is one of the four readings (design system §4.8). A failure must not be recorded as a
fact about the plan, and a page open should not build a cost report it throws away.

## Where

- `crates/roko-serve/src/routes/plans/reads.rs::get_plan` (now names `plan_cap_usd`),
  `crates/roko-serve/src/plan_types.rs::PlanDetailDto`, `reads.rs::plan_costs` (the duplicate key).
- `apps/portal/src/api/queries.ts` (`usePlanCap` gone; `fetchRunFacts`), `apps/portal/src/api/contracts.ts`
  (`WirePlanDetail`), `apps/portal/src/components/plan/PlanPage.tsx`.

## Current state

Re-checked at c95f4bfc7. gap-acfe4b decided the rendering: SPENT's cap is the run's (`last_run.max_usd`), else the
plan's budget, else unknown, and an unknown cap shows the spend alone, never "no cap set". This item keeps that
rendering; it changes where the plan's budget is read from and stops treating a failed read as data. Readers of the
costs route's `task_costs`: none besides two of roko-serve's own tests (no CLI, TUI, Hermes or portal reader).

## Plan

1. Serve: `GET /api/plans/{id}` names `plan_cap_usd`, the workspace's `[budget] max_plan_usd` (null when unset),
   beside `last_run.max_usd`. The costs route drops the duplicate `task_costs` key (`tasks` stays).
2. Portal: the run facts read from the detail give the cap (`last_run.max_usd ?? plan_cap_usd`); `usePlanCap`, its
   key and its swallowed errors are gone, so the page no longer calls `/costs`. A failed detail read leaves the cap
   unknown (spend alone), as gap-acfe4b says, and caches nothing.
3. Tests: `plan_detail_names_the_workspaces_plan_cap` (serve route); `cap.accept.test.tsx` reads both caps from the
   stubbed detail, asserts `/costs` is not requested, and covers a failed read; test helpers stop seeding the old
   key; the golden `plan-detail.json` gains `"plan_cap_usd": null`.

## Done when

- The `[[verify]]` passes; roko-serve's tests and the portal's tests pass.

## Notes

- Source: `tmp/refactor-2026-12-09/r4/audit/portal.md` PORTAL-14 (refactor round 4, 2026-12-30).
- The audit's alternative, a "cap unknown" note on the card, was not done: gap-acfe4b decided an unknown cap shows
  the spend alone.
- `WirePlanDetail.resumable_run` and `last_run` are now required (`| null`), as serve always sends them (agreed with
  the PORTAL-12 worker).
