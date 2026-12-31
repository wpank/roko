+++
id = "bug-21f429"
kind = "bug"
title = "The portal's plan list row says N of M tasks done of every task that finished without failing, while the run card's TASKS counts the tasks that passed"
status = "open"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-31
updated = 2026-12-31
last_verified = 2026-12-31
source = "work/r4-tasks-reading (refactor round 4, wave 3): found while making the run card's TASKS count passing verdicts (bug-d7afee)"
discovered_from = "item:bug-d7afee"
anchors = ["apps/portal/src/lib/planRows.ts::buildPlanRows", "apps/portal/src/lib/planWords.ts::planSquares"]
links = { depends_on = [], blocks = [], related = ["bug-d7afee"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rq 'reads the same tasks in the plan list as on its run card' apps/portal/src && (cd apps/portal && npx vitest run -t 'reads the same tasks in the plan list as on its run card')"
+++

## Problem

The portal's plan list row and the plan's run card say "N of M tasks done" of different N. The run card's TASKS
reading (`buildCard` in `apps/portal/src/lib/runCard.ts`) counts the tasks whose verdict passed, as every surface
counts TASKS since bug-d7afee. The plan list row (`buildPlanRows` in `apps/portal/src/lib/planRows.ts`, drawn by
`PlanRow` in `apps/portal/src/components/plans/PlanList.tsx` as a strip labelled "N of M tasks done") counts its
plan's `tasksDone`, every task that finished without failing: passed, already satisfied, not checked, accepted with
failures and skipped. A plan whose three tasks finished unchecked reads "0 of 3 tasks done" on its card and "3 of 3
tasks done" in the list; its skipped tasks light green squares in the list's strip.

## Why it matters

The design system's §4.7 makes the list's strip the TASKS cell's picture, and §4.8 says a reading means the same on
every surface. The list is where a person scans their plans.

## Where

- `apps/portal/src/lib/planRows.ts::buildPlanRows`: `done` and `segments` (live: the plan's `tasksDone`, with
  `tasksAccepted` and `tasksUnverified` as the amber segment; disk: serve's `tasks_done`, which is the last run's TASKS
  since bug-d7afee).
- `apps/portal/src/lib/planWords.ts::planSquares`, `apps/portal/src/components/plans/PlanList.tsx::PlanRow`.

## Current state

The run card's count and pips follow TASKS (bug-d7afee). The list was left as it was: its counts come from the fold's
per-plan counters, which have no passed-only count, and its acceptance tests (`segments.accept.test.tsx`,
`planBars.accept.test.ts`) pin the segments.

## Plan

Count a live plan's passed tasks from its task records (`countsAsPassed`, as the card does) for `done`; keep the amber
segment for not checked and accepted tasks and leave skipped ones unlit, so the list's strip lights what the card's
TASKS pips light. Update the acceptance tests that pin the old segments.

## Done when

A test builds one plan with an unchecked and a skipped task and reads the same "N of M tasks done" and the same lit
squares in the list row and on the run card.
