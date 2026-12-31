+++
id = "gap-f7b77d"
kind = "gap"
title = "After a reload an interrupted run's card does not say why it stopped: the hub's snapshot keeps no run_completed reason"
status = "open"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-31
updated = 2026-12-31
last_verified = 2026-12-31
source = "work/r4-tasks-reading (refactor round 4, wave 3): the reload half of gap-77d076"
discovered_from = "item:gap-77d076"
anchors = ["crates/roko-core/src/dashboard_snapshot.rs::DashboardSnapshot::apply_with_ts", "apps/portal/src/lib/runState/snapshot.ts::fromSnapshot", "crates/roko-core/tests/portal_wire.rs::reload_state"]
links = { depends_on = [], blocks = [], related = ["gap-77d076"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rq 'says why an interrupted run stopped after a reload' apps/portal/src && cargo test -p roko-core --test portal_wire && (cd apps/portal && npx vitest run -t 'says why an interrupted run stopped')"
+++

## Problem

After a reload, an interrupted run's card no longer says why it stopped. gap-77d076 made the portal keep
`run_completed.reason` with the run's end (`RunState.run.reason`) and the interrupted card's sentence say it
("roko stopped while this run was going (machine restart or crash), with 1 of 3 tasks passed. Resume runs only what
is left."), but only when the page saw the run end live. The hub's snapshot (`DashboardSnapshot`,
`crates/roko-core/src/dashboard_snapshot.rs`) keeps the run's `run_outcome` and `run_duration_ms` and drops the
`reason`, so `fromSnapshot` (`apps/portal/src/lib/runState/snapshot.ts`) cannot read it, and a page loaded after the
run ended (the usual way a person finds an interrupted run) reads "roko stopped before it finished".

## Why it matters

An interrupted run waits for its person to decide whether to resume it, and why it stopped comes first (gap-77d076,
PORTAL-08). The design system's §4.8 says a run reads the same live and after a reload; wire.test.ts's picture leaves
the reason out for this reason alone.

## Where

- `crates/roko-core/src/dashboard_snapshot.rs::DashboardSnapshot::apply_with_ts`: the `RunCompleted` arm keeps the
  first end's `run_outcome` and `run_duration_ms`; it would keep `run_reason` beside them, cleared where they are
  (`PlanStarted`, `PlanSetLoaded`).
- `crates/roko-core/tests/portal_wire.rs::reload_state`: the keys a reload reads (add `run_reason`).
- `apps/portal/src/api/contracts.ts` (`WireDashboardSnapshot`), `apps/portal/src/lib/runState/snapshot.ts`
  (`fromSnapshot`'s run block): read it into `run.reason`.
- `apps/portal/src/test/wire.test.ts::picture`: compare `run.reason` too.

## Current state

Left out of gap-77d076 because `contracts.ts`' snapshot types and `snapshot.ts` were being changed by another worker
(r4-portal-next, find-351f94) in the same wave; gap-77d076 kept its contract change to the `run_completed` variant.

## Plan

1. `DashboardSnapshot` gains `run_reason: Option<String>` (serde default, skipped when none), set with `run_outcome`
   by the first `RunCompleted`, cleared with it.
2. `reload_state` reads it; rewrite the goldens (`stops-states.jsonl` gains it after the interrupted run's end).
3. The portal's `WireDashboardSnapshot` gains `run_reason?`, and `fromSnapshot` reads it into `run.reason`; the
   wire test's picture compares `run.reason`, and "says why an interrupted run stopped" checks the card after a
   reload too.

## Done when

The verify passes: the card says why the stops record's interrupted run stopped after a reload as well as live.

## Notes

Follow-up of gap-77d076 (refactor round 4, wave 3).
