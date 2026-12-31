+++
id = "bug-d7afee"
kind = "bug"
title = "A run's tasks reading counts passing verdicts in roko status but every recorded output, unverified ones included, in roko plan status and roko diagnose"
status = "done"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["roko-cli/status"]
created = 2026-12-30
updated = 2026-12-31
last_verified = 2026-12-31
last_verified_rev = "62efeb146"
source = "found while unifying the run views' JSON for CLI-01 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-01"
anchors = ["crates/roko-cli/src/status_view.rs::RunRecord::entry", "crates/roko-cli/src/commands/diagnose.rs::run_tasks"]
links = { depends_on = [], blocks = [], related = ["bug-d52170"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn every_view_counts_a_runs_tasks_alike' crates/roko-cli/src && cargo test -p roko-cli --lib every_view_counts_a_runs_tasks_alike"

[closed]
at = 2026-12-31
at_ts = "2026-12-30T23:54:49Z"
commit = "62efeb146"
forced = false
evidence = "One rule and one function: roko-core dashboard_snapshot::tasks_reading counts the tasks whose last verdict passed (TaskOutcomeClass::passed: passed, passed with pre-existing failures, already satisfied) of all the run tasks. roko-cli CheckpointInspection::tasks_reading replaces passed_tasks and reads each recorded verdict as the outcome roko publishes for it (completed_outcome; a record from before verdicts passes only in a succeeded run, recorded_outcome); roko status and show, plan status, diagnose and their rows, plan list and serve plan rows (PlanSummary::task_ids) count through it; the run view footer and the serve run summary that MCP run_status answers with (passed now counts already satisfied, total is all the run tasks, same fields) count through tasks_reading; the portal run card counts countsAsPassed. Definition in docs/v3/28-CLI.md beside TIME, SPENT and CHECKS. Red then green: every_view_counts_a_runs_tasks_alike (diagnose and plan status read 2/3, status, plan list and the run view 1/3), run_summary_counts_its_tasks_as_every_surface_does (total 3, passed 1), the portal TASKS test (4/4). On a copy of this workspace plans and checkpoints, 02-backend-plan-execution read 0/9 in status and plan list and 7/9 in plan status and diagnose with the installed roko, and 0/9 on all four with this build."
+++

## Problem

A run's tasks reading ("2/3 tasks") counts different tasks on different surfaces:

- `roko status` (and `roko show costs`, `roko plan list`, serve's plan rows): a passed run counts every task; any
  other run counts the tasks its checkpoint committed a passing verdict for (`CheckpointInspection::passed_tasks`:
  `Passed`, `PassedWithPreexistingFailures`, `AlreadySatisfied`).
- `roko plan status` and `roko diagnose` (header, readings line, and since CLI-01 their JSON `run.tasks.passed`):
  the tasks the checkpoint recorded an output for (`TaskState::Completed` in `diagnose_tasks`), whatever its
  verdict, so a task left `unverified` or `forced_accept` counts.

A run whose three tasks all finished unverified reads `0/3 tasks` in `roko status` and `3/3 tasks` in `roko plan
status`, while plan status's own rows read `not checked`.

## Why it matters

The run readings are meant to read the same on every surface (the design system's §4.8); since CLI-01 the JSON of
all three views gives this reading under one key, `tasks.passed`, so the two meanings now sit under one name.

## Where

`crates/roko-cli/src/status_view.rs::RunRecord::entry` (passed), `crates/roko-cli/src/commands/diagnose.rs::run_tasks`
(completed), read by `plan_status_view.rs` readings.

## Current state

Found while unifying the JSON keys for CLI-01 (work/r4-cli-status); not changed there, since a reading's meaning was
out of that change's scope.

## Plan

Decide which count TASKS is (the design system says tasks done of all; the run view's footer counts rows that
passed, `RunModel::progress`), make `run_tasks` and `RunRecord::entry` share it, and add a test that builds one run
with an unverified task and reads its tasks on every surface.

## Done when

`every_view_counts_a_runs_tasks_alike` passes: `roko status`, `roko plan status` and `roko diagnose` give the same
tasks reading for a run with an unverified task.

## Notes

Serve's plan rows (`tasks_done`) follow `roko plan list` (`overlay_graph_checkpoint_status`, passing verdicts).
