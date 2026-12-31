+++
id = "gap-08decf"
kind = "gap"
title = "The portal's fold is a hand copy of the hub's, and its golden-record parity covered only the happy path: no stop, degraded cleanup, repeated start or outcome table, so three drifts failed nothing (PORTAL-13)"
status = "done"
triage = "verified"
severity = "p2"
goal = "visibility"
size = "M"
subsystem = ["apps/portal"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "e4c509592"
source = "audit portal PORTAL-13 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-13"
anchors = ["crates/roko-core/tests/portal_wire.rs::the_portal_s_golden_stops_match_what_roko_folds", "crates/roko-core/tests/portal_wire.rs::the_portal_s_outcome_classes_match_roko_s", "apps/portal/src/test/wire.test.ts"]
links = { depends_on = [], blocks = [], related = ["bug-c3f07d", "bug-025c65", "bug-18ad74"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn the_portal_s_golden_stops_match_what_roko_folds' crates/roko-core/tests/portal_wire.rs && test -s apps/portal/src/test/wire/stops-states.jsonl && test -s apps/portal/src/test/wire/task-outcomes.json && cargo test -p roko-core --test portal_wire && (cd apps/portal && npx vitest run src/test/wire.test.ts)"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:26:53Z"
commit = "e4c509592"
executor = "claude-agent"
forced = false
evidence = "e4c509592: crates/roko-core/tests/portal_wire.rs writes, from roko types, a third golden record into apps/portal/src/test/wire/ (stops-events.jsonl: two runs ending other than by passing, with a repeated plan start between plan-check steps, a stop cancelling two running tasks, a degraded cleanup leaving one agent running, a failed task blocking another, a roko process dying mid-task; stops-states.jsonl: what a reload reads of the hub snapshot after each event) and task-outcomes.json (the hub class and plan counts of each task outcome). apps/portal/src/test/wire.test.ts asserts after every event of the stops record that the live fold picture (plan set, run end, each plan phase, counts, times, plan check and SPENT, each task status, each agent activity) equals the reload picture, the same at the end of the passing run, and every outcome row. Against the fold before 6259a4e3a it failed at event 13 and on the three cancel words; with only PORTAL-01 or PORTAL-08 undone, at event 23 or 26. cargo test -p roko-core: 2039 passed, 0 failed; npm test: 86 files, 824 tests pass; tsc clean. The resume record parity is left to bug-12b511."
+++

## Problem

The portal folds roko serve's dashboard events in its own TypeScript (`apps/portal/src/lib/runState/`), a hand copy
of the hub's fold (`DashboardSnapshot::apply_with_ts`, `crates/roko-core/src/dashboard_snapshot.rs`). Its parity
with the hub was held by golden records (`apps/portal/src/test/wire/`, written by roko-core's `tests/portal_wire.rs`)
that covered one passing run and a resume's SPENT: no task a stop cut off, no degraded cleanup, no repeated start, no
blocked task, and no check that the portal classes an outcome as the hub does. One audit pass found three drifts
(PORTAL-01, -07, -08), each a live-versus-reload difference that nothing failed on.

## Why it matters

Every fix to the hub's fold (bug-1d09e8, bug-60ccba, gap-f59fe9, ...) has to be redone by hand in TypeScript, and
the design system's §4.8 forbids a reading that changes on reload.

## Where

- `crates/roko-core/tests/portal_wire.rs`: the golden records, from roko's own types.
- `apps/portal/src/test/wire.test.ts`: folds them with the portal's code.

## Current state

Done on `work/r4-portal-fold`:

- `the_portal_s_golden_stops_match_what_roko_folds` writes a third record, `stops-events.jsonl`, two runs on one hub
  that end other than by passing (a repeated start between plan-check steps; a stop that cancels two running tasks;
  a degraded cleanup that leaves one agent running; a failed task blocking another after the status poll called it
  skipped; a roko process dying with a task running), and `stops-states.jsonl`, what a reload reads of the hub's
  snapshot after each event. It also asserts the record in the hub's own terms.
- `the_portal_s_outcome_classes_match_roko_s` writes `task-outcomes.json`: for each outcome roko sends (and the other
  words the classifier knows), `classify_task_outcome`'s class and what a plan counts once a task ends with it.
- `wire.test.ts` checks, after every event of the stops record, that the live fold's picture (plan set and run end;
  each plan's phase, counts, times, plan check and SPENT; each task's status; each agent's activity) equals the
  picture a reload reads from the hub's snapshot at that moment; the same at the end of the passing run; and each row
  of the outcome table, live and after a reload.

Before the fixes it failed at event 13 (PORTAL-07), event 23 (PORTAL-01) and event 26 (PORTAL-08), and on the three
cancel words of the table.

## Plan

Done as above. The audit's longer-term idea (serve sends the folded plan state, so the portal stops folding) is not
taken up here.

## Done when

`cargo test -p roko-core --test portal_wire` and `npx vitest run src/test/wire.test.ts` pass.

## Notes

Audit finding PORTAL-13 (`tmp/refactor-2026-12-09/r4/audit/portal.md`). The records leave out one case on purpose: a
plan's next run (a resume, or a rerun within the run), where the two folds still part; that is filed apart, with a
verify that extends this parity to the resume record.
