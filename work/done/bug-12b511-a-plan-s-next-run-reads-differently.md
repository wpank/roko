+++
id = "bug-12b511"
kind = "bug"
title = "A plan's next run reads differently live and after a reload: on a resume or a rerun within the run the hub's fold keeps the last run's task rows and zeroes (plan set) or keeps (rerun) their counts, while the portal's resumes or starts afresh"
status = "done"
triage = "verified"
severity = "p2"
goal = "visibility"
size = "M"
subsystem = ["apps/portal"]
created = 2026-12-30
updated = 2026-12-31
last_verified = 2026-12-31
last_verified_rev = "62efeb146"
source = "work/r4-portal-fold (refactor round 4, 2026-12-30): found while extending the portal's fold parity check (PORTAL-13)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-13"
anchors = ["crates/roko-core/src/dashboard_snapshot.rs::DashboardSnapshot::apply_with_ts", "apps/portal/src/lib/runState/run.ts::beginNewRun"]
links = { depends_on = [], blocks = [], related = ["gap-08decf", "bug-1b238f", "gap-c002bb", "gap-f59fe9"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'resume-states.jsonl' apps/portal/src/test/wire.test.ts && cargo test -p roko-core --test portal_wire && (cd apps/portal && npx vitest run src/test/wire.test.ts)"

[closed]
at = 2026-12-31
at_ts = "2026-12-30T23:54:56Z"
commit = "62efeb146"
forced = false
evidence = "Decided by the portal rule, which roko itself follows: a plan next run after a completed run starts afresh; after a failed, cancelled or interrupted one it resumes, keeping and counting the tasks that ended well and dropping the rest, as roko runs them again. roko plan status counts a resumed run so (the kept tasks records), and the terminal run view too (roko replays each kept task verdict as the plan starts). The hub now does the same (DashboardSnapshot::begin_next_run, called by the PlanSetLoaded and PlanStarted arms), and a kept task that starts again leaves its plan count (PlanDisplayState::count, also used by count_settled), so a rerun within the run no longer counts its failed task twice. The golden resume record carries the replayed verdict, and resume-states.jsonl (replacing resume-spent.jsonl) holds what a reload reads after every event; wire.test.ts holds the portal picture to it after every event and live on from a reload at any event, for the resume and stops records. Red: a_plans_next_run_keeps_what_ended_well_or_starts_afresh with the old arms (counts zeroed, every row kept); green with cargo test -p roko-core (2039 passed) and npx vitest run src/test/wire.test.ts (35 passed)."
+++

## Problem

The hub's fold and the portal's model a plan's next run differently, so its counts and rows read one way live and
another after a reload. Folding the golden resume record (`apps/portal/src/test/wire/resume-events.jsonl`) with the
portal's code and comparing each plan's counts with the hub's after every event (`resume-spent.jsonl`) shows two
places, and the hub's rows show a third:

1. A resume announced by a plan set. After a cancelled run, `plan_set_loaded` makes the portal resume the plan
   (`beginNewRun` in `apps/portal/src/lib/runState/run.ts`): it keeps the tasks that ended well, counted. The hub's
   `PlanSetLoaded` arm zeroes the plan's counts but keeps every task row. In the record (events 15 to 30) the portal
   reads done 1, then 2 once T2 passes; the hub reads 0, then 1, while its rows show both tasks passed.
2. A plan run again within its run (gap-c002bb: `plan_started` with no plan set before it). The portal resumes it
   (drops the failed task, counts 0 failed); the hub's `PlanStarted` arm keeps the counts as they were. In the record
   (events 42 to 45) the hub reads failed 1 while that same task runs again; once it ends it is counted twice.
3. A fresh run after a completed one. The portal drops the plan's task rows; the hub keeps them, with their old
   outcomes, until each task starts again, and counts none of them.

## Why it matters

Design system §4.8: a reading may not change on reload. The plan list's done/total and its progress segments
(`apps/portal/src/lib/planRows.ts`) read the plan's counts, so a resumed plan reads 2 of 2 live and 1 of 2 after a
reload; the hub's own figures for a rerun count a task both failed and running.

## Where

- `crates/roko-core/src/dashboard_snapshot.rs::DashboardSnapshot::apply_with_ts`: the `PlanSetLoaded` and
  `PlanStarted` arms (counts reset or kept; task rows never dropped).
- `apps/portal/src/lib/runState/run.ts::beginNewRun`: fresh after completed, resume (keep what ended well) otherwise.

## Current state

Found by work/r4-portal-fold while building the per-event parity check (PORTAL-13); left out of that change because it
decides behaviour every surface shows. The stops record (`stops-events.jsonl`) runs no plan twice for this reason.

## Plan

1. Decide what a plan's next run counts: the portal's rule (a run after a completed one starts afresh; after a
   failed, cancelled or interrupted one it resumes, keeping and counting the tasks that ended well, and drops the
   rest) looks right for a resume, and the hub double counts on a rerun. Check what `roko plan status` and the
   terminal's run view count for a resumed run.
2. Make the hub's two arms follow it (drop or keep the plan's task rows, recount), with unit tests in
   dashboard_snapshot.rs, and the portal's fold if the decision differs from it.
3. Write the resume record's per-event hub states as the stops record does (`resume-states.jsonl` from
   `reload_state`), and run wire.test.ts's picture parity over it after every event.

## Done when

The verify passes: wire.test.ts reads `resume-states.jsonl` and the picture parity holds after every event of the
resume record.

## Notes

Related: PORTAL-13's item, bug-1b238f (the resume record), gap-c002bb, gap-f59fe9.
