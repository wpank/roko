+++
id = "bug-309c28"
kind = "bug"
title = "roko diagnose finds no failure for a prompt run whose task failed: it reads plans/, not the run's records"
status = "open"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["roko-cli/diagnose"]
created = 2026-10-13
updated = 2026-12-22
last_verified = 2026-10-13
source = "hermes-plugin-roko docs walkthrough 2026-10-13 (roko 5de43f9ab)"
anchors = ["crates/roko-cli/src/commands/diagnose.rs::build_report", "crates/roko-cli/src/commands/diagnose.rs::diagnose_tasks", "crates/roko-cli/src/commands/diagnose.rs::RunRecords::load", "crates/roko-cli/src/commands/diagnose.rs::last_error"]
links = { depends_on = [], blocks = [], related = ["bug-103bce"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn diagnose_names_a_prompt_runs_failed_task' crates/roko-cli/ && cargo test -p roko-cli diagnose_names_a_prompt_runs_failed_task"
+++

## Problem

`roko diagnose <run id>` for a prompt run (a one-task plan named after the run) says "No task failure was
recorded for this run, so the plan failed outside its tasks" and "plan '<run id>' was not found under plans",
although the run's task failed (`task_completed {outcome: failed}`, attempt verdict `provider_error`). Seen
2026-10-13 on run 5b2e8076 (roko `5de43f9ab`).

## Why it matters

`roko diagnose` is the documented way to learn why a run failed; for prompt runs, which chat hosts start, it
reads the wrong place and finds nothing.

## Where

`crates/roko-cli/src/commands/diagnose*.rs`: reads the plan directory under `plans/`, not the run's
`.roko/runs/<run>/` records.

## Plan

1. For a run with no plan directory, read its tasks and attempt verdicts from `.roko/runs/<run>/attempts.jsonl`
   and the run's event index, including the error events bug-103bce adds.
2. Test: diagnosing a prompt run whose task failed names the task and its reason.

## Done when

`diagnose_names_a_prompt_runs_failed_task` passes (the `[[verify]]` command).

Checked 2026-10-27: 2026-10-26 sweep: likely reworked substantially since filing (RunRecords reads global learn/run logs, not plans/), but settle by running `roko diagnose <run>` on a prompt run with no plan directory whose only attempt failed with verdict provider_error and no gate-failure/episode row, and checking whether the failed task is still reported.

2026-12-22 sweep (main 0fce7fe60): 337914fb3 made diagnose read the run's attempts.jsonl verdicts, so a prompt run's failed task (plan id = run id) should now be listed as failed rather than 'no task failure recorded'. Not proven: a task's reason (last_error, diagnose.rs:1713) still comes only from episodes and gate-failures.jsonl. Settle with the guarded test diagnose_names_a_prompt_runs_failed_task over a fixture: a Failed checkpoint for plan id = run id, one attempts.jsonl verdict with outcome provider_error, no episode and no gate-failure row, no plans/ directory; it must name the task and provider_error.
