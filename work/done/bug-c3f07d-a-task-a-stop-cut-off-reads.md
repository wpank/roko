+++
id = "bug-c3f07d"
kind = "bug"
title = "A task a stop cut off reads failed in the portal, red and counted in its plan's failures, while serve, the TUI and the terminal say cancelled: classifyOutcome had no cancelled class (PORTAL-01)"
status = "done"
triage = "verified"
severity = "p1"
goal = "visibility"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "6259a4e3a"
source = "audit portal PORTAL-01 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-01"
anchors = ["apps/portal/src/lib/runState/tasks.ts::classifyOutcome", "apps/portal/src/lib/runState/tasks.ts::taskCompleted"]
links = { depends_on = [], blocks = [], related = ["bug-1d09e8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'classifies .cancelled. as its own status' apps/portal/src/lib/runState.test.ts && (cd apps/portal && npx vitest run src/lib/runState.test.ts src/test/wire.test.ts -t 'cancelled|stop cut off|outcome classes')"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:06:09Z"
commit = "6259a4e3a"
executor = "claude-agent"
forced = false
evidence = "6259a4e3a: apps/portal/src/lib/runState/tasks.ts classifyOutcome classes an outcome naming a cancel as cancelled, after the pass checks and before the failure words, as classify_task_outcome does; taskCompleted counts it neither done nor failed, and taskStarted takes nothing back when it starts again. In src/lib/runState.test.ts, classifies \"cancelled\" as its own status (live) and keeps a task a stop cut off apart from a failed one (reload) failed before the change (both read failed) and pass after. npm test in apps/portal: 86 files all pass; tsc clean. Verify passes."
+++

## Problem

roko reports a task a stop cut off as `task_completed{outcome: "cancelled"}` (`task_cancelled` in
`crates/roko-cli/src/runner/graph_tui_bridge.rs`, bug-1d09e8). The hub classes it `TaskOutcomeClass::Cancelled`,
neither done nor failed (`classify_task_outcome`, `crates/roko-core/src/dashboard_snapshot.rs`), and serve, the TUI
and the terminal read it as cancelled. The portal's copy of the classification, `classifyOutcome`
(`apps/portal/src/lib/runState/tasks.ts`), had no cancelled class: `cancel` was among its failure words, so each task
a stop cut off turned red ("failed") live and counted in its plan's `tasksFailed`. After a reload the row still read
failed (the reload re-classifies the server's outcome) while the plan's counts, taken from the server, left it out,
so the card's rows and counts disagreed.

## Why it matters

Every stop (the portal's Cancel, Hermes's `run_cancel`, serve shutting down a run) broke the cross-surface rule of the
design system's §4.8 for each task it cut off: the portal said failed where every other surface said cancelled.

## Where

- `apps/portal/src/lib/runState/tasks.ts::classifyOutcome`: the classification, live (`taskCompleted`) and on a
  reload (`snapshot.ts`'s `fromSnapshot`).
- `apps/portal/src/lib/runState/tasks.ts::taskCompleted` and `taskStarted`: the plan's counts, and what a task that
  starts again takes back out of them.

## Current state

Fixed on `work/r4-portal-fold`: `classifyOutcome` classes an outcome naming a cancel `cancelled`, after the pass
checks and before the failure words, as the server does; `taskCompleted` counts a cancelled task as neither done nor
failed, and `taskStarted` takes nothing back when a cancelled task starts again. The UI already draws a cancelled task
(glyphs.ts shows it as skipped).

## Plan

Done as above. `src/test/wire.test.ts` now checks `classifyOutcome` and its counts against the hub's own table
(`task-outcomes.json`, written by roko-core's `tests/portal_wire.rs`), so the next outcome class roko adds fails
there.

## Done when

`classifies "cancelled" as its own status` and `keeps a task a stop cut off apart from a failed one` pass in
`src/lib/runState.test.ts`, and the outcome table in `src/test/wire.test.ts` passes for `cancelled`, `canceled` and
`Cancelled` (all three failed before the fix).

## Notes

Audit finding PORTAL-01 (`tmp/refactor-2026-12-09/r4/audit/portal.md`). The server side was fixed by bug-1d09e8.
