+++
id = "bug-a35713"
kind = "bug"
title = "CHECKS paints all of a plan's own checks from its last step's result, and forgets them on reload: with three plan checks, a passed first step reads all three passed, a failed second step reads none, and a reload reads them waiting for good"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["apps/portal", "roko-core/dashboard_snapshot"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "9739d3863"
source = "tmp/refactor-2026-12-09/audit/portal.md PORT-07 (portal audit, refactor round 2026-12-09)"
discovered_from = "agent:audit-portal (refactor round 2026-12-09)"
anchors = ["apps/portal/src/lib/runCard.ts::planCheckSignals", "apps/portal/src/lib/runState.ts::fromSnapshot", "apps/portal/src/components/plan/PlanPage.tsx", "crates/roko-core/src/dashboard_snapshot.rs::PlanDisplayState"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'pub plan_checks: Vec<PlanCheckResult>' crates/roko-core/src/dashboard_snapshot.rs && grep -qw 'fn plan_check_results_are_kept_by_step_and_cleared_by_a_new_run' crates/roko-core/src/dashboard_snapshot.rs && grep -qF 'one step at a time' apps/portal/src/components/plan/readings.accept.test.tsx && cargo test -p roko-core --lib plan_check_results_are_kept_by_step_and_cleared_by_a_new_run && (cd apps/portal && npx vitest run src/components/plan/readings.accept.test.tsx src/lib/runState.tries.test.ts)"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:07:34Z"
commit = "9739d3863"
forced = false
evidence = "9739d3863 on work/refactor-portal. roko-core PlanDisplayState::plan_checks keeps the latest result of each step of the plan check (PlanCheckResult step, steps, name, passed), filled from PlanCheckFinished whenever it reports and cleared by the next run or plan set (serde default, skipped when empty). The portal folds planChecks by step, restores them in fromSnapshot, and runCard planCheckSignals maps step i to its own result (waiting until it reports); PlanPage reads planCheckVerdict. Red first: readings.accept.test.tsx (one step at a time) read 10 of 10, 7 of 10 and 7 of 10 on the old code and reads 8, 8 and 10 of 10 now; roko-core plan_check_results_are_kept_by_step_and_cleared_by_a_new_run failed with no results kept and passes. Portal tsc clean, vitest 758 of 758; roko-core all targets pass, clippy -D warnings clean."
+++

## Problem

The run card's CHECKS reading counts the plan's own checks (`[meta] verify`, or a Cargo workspace's default
check) wrongly, and loses them on a reload. The fold kept one `planCheck = { passed, name }` per plan, replaced by
each `plan_check_finished`, and `planCheckSignals(count, result)` painted all of the plan's `plan_checks` from it,
"passed or failed together". The event's `step`/`steps` were typed but never read. With three plan checks:

- step 1 passed, steps 2 and 3 not run yet: CHECKS read all three passed (10 of 10 on the test plan, expected 8);
- step 2 failed after step 1 passed: CHECKS read none of the three passed (7 of 10, expected 8);
- after a page reload or an SSE gap snapshot: the plan checks read "waiting" for good (7 of 10 on a run that passed
  10 of 10), and PlanPage's "and so did the plan's own check" sentence and its "plan check" fact disappeared.

`fromSnapshot` never set the plan check, and the server's snapshot kept no plan-check state to restore it from: its
`PlanCheckFinished` arm only pushed an event-log line.

## Why it matters

The design system's §4.8 (`tmp/hermes-roko-v8/design/roko-design-system.md`): CHECKS is "x of y", and "x is those
that passed, each counted once". The portal broke that on every multi-check plan, after any reload, and the
snapshot that Hermes and other clients read had nothing to count from. Found by the 2026-12-09 portal audit
(PORT-07).

## Where

- `apps/portal/src/lib/runState.ts`: the `plan_check_finished` case of `applyEvent`, `beginNewRun` and the
  `plan_started` reset, `fromSnapshot`.
- `apps/portal/src/lib/runCard.ts::planCheckSignals`: the CHECKS signals of the plan's own checks.
- `apps/portal/src/components/plan/PlanPage.tsx`: the "passed" sentence and the fold's "plan check" fact.
- `crates/roko-core/src/dashboard_snapshot.rs::PlanDisplayState`: the snapshot's plan state, and the
  `PlanCheckFinished` arm of `DashboardSnapshot::apply_with_ts`.
- Events come from `crates/roko-cli/src/graph_execution/plan_check_events.rs` (one `plan_check_finished` per step;
  a failed step ends the check).

## Current state

Fixed in this change: the snapshot keeps `plan_checks` (each step's latest result, in step order; serde default,
skipped when empty, cleared when the plan's next run starts or a plan set is loaded); the portal folds
`planChecks` by step, restores them from the snapshot, maps step i to its own result ('waiting' until it reports),
and PlanPage's sentence and fact read one verdict (`planCheckVerdict`).

## Plan

Done as described above. Where y comes from (the number of plan checks declared by `GET /api/plans/{id}/tasks`) is
unchanged; PORT-08 (another worker) moves the workspace rungs' part of y to the tasks route.

## Done when

The vitest acceptance (`readings.accept.test.tsx`, "one step at a time": 8 of 10 after step 1 of 3, 8 of 10 with
pips pass/fail/waiting after step 2 fails, 10 of 10 after a reload from the snapshot) and the roko-core test
`plan_check_results_are_kept_by_step_and_cleared_by_a_new_run` pass; the `[[verify]]` command runs both.

## Notes

- The snapshot field is additive (`#[serde(default, skip_serializing_if = "Vec::is_empty")]`): older portals and
  Hermes ignore it, and a snapshot written before it loads.
- Hermes' own CHECKS (a separate repo) could read `plans.<id>.plan_checks` from the snapshot the same way.
