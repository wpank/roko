+++
id = "bug-6c6119"
kind = "bug"
title = "The portal's CHECKS total took the workspace rungs from GET /api/config, which needs config-edit, so a viewer saw 3/3 where the terminal said 3/9"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-serve/plans"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "17d7a15d6"
source = "refactor round 2026-12-09, audit finding PORT-08 (tmp/refactor-2026-12-09/audit/portal.md)"
discovered_from = "agent:audit-portal (refactor round 2026-12-09)"
anchors = ["crates/roko-serve/src/routes/plans/reads.rs::plan_tasks", "crates/roko-serve/src/plan_types.rs::PlanTasksDto", "apps/portal/src/components/plan/PlanPage.tsx"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn plan_tasks_route_names_the_workspace_rungs' crates/roko-serve/src/routes/plans/tests.rs && ! grep -rq 'useGateRungs' apps/portal/src && cargo test -p roko-serve --lib -- plan_tasks_route_names_the_workspace_rungs"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T19:01:23Z"
commit = "17d7a15d6"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "17d7a15d6 on work/refactor-serve. PlanTasksDto.workspace_rung_names (the required [[gates.rungs]] that run a command, empty when the plan opts out) is filled by the tasks route from the workspace config; PlanPage reads it for the card and the task detail; useGateRungs and its query key are deleted and apps/portal/src no longer reads /api/config for rungs. Red first: plan_tasks_route_names_the_workspace_rungs failed (field absent); after: it passes, roko-serve passes in full, roko-cli run::tests and serve_runtime 53, the portal typechecks and passes 753 of 753 tests (node 22)."
+++

## Problem

The portal's CHECKS reading ("x of y") took the workspace's rungs from `GET /api/config`
(`apps/portal/src/api/queries.ts::useGateRungs`, which read `gates.rungs[].name` and turned any error into `[]`).
That route needs the config-edit permission (`route_permissions.rs`), so a viewer or operator session, a
redacting server or a transient 500 silently dropped the rungs from y: the portal read "3/3" where the terminal
and Hermes read "3/9". It also counted every declared rung, required or not, and shipped the whole config to
count them. The design system (§4.8) says y comes "all from `GET /api/plans/{id}/tasks`", but that route sent
only `workspace_rungs: bool`, not which rungs.

## Why it matters

One definition of TIME/SPENT/CHECKS across the portal, the terminal and Hermes (design system §4.8).

## Where

- `crates/roko-serve/src/plan_types.rs::PlanTasksDto` (`workspace_rung_names`),
  `crates/roko-serve/src/routes/plans/reads.rs::plan_tasks` (fills it from the workspace's config).
- `apps/portal/src/components/plan/PlanPage.tsx` (reads it), `apps/portal/src/api/queries.ts` (`useGateRungs`
  and the `gateRungs` query key deleted), `apps/portal/src/api/contracts.ts` (`WirePlanTasks`).

## Current state

Fixed on branch work/refactor-serve (refactor round 2026-12-09, audit finding PORT-08).

## Plan

- `PlanTasksDto.workspace_rung_names`: the names of the required `[[gates.rungs]]` that run a command
  (`GatesConfig::required_rungs`, the ones a Graph task runs after its own steps), empty when the plan opts out
  with `[meta] workspace_rungs = false`. The tasks route fills it; runtimes leave it empty.
- The portal's PlanPage takes the rungs from the tasks answer for the card and the task detail; `useGateRungs`
  and its query key go, and the tests seed the rungs in the tasks answer.

## Done when

`plan_tasks_route_names_the_workspace_rungs` passes (it failed before: the field was absent), the portal's
typecheck and tests pass, and `apps/portal/src` no longer reads `/api/config` for rungs.

## Notes

A task of another work domain runs its `[gates.packs.<domain>]` rungs, and a hardened task can run optional
ones too; the route names the default set, the same the portal counted from the config before. `usePlanCap`
still turns any error into "no cap" (the same finding's side note), left for another change.
