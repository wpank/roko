+++
id = "bug-7256b9"
kind = "bug"
title = "A plan run roko serve cancels can end with a 'completed with task-level failures' error, when it settles within the cancel handler's 500 ms"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-serve/plans"]
created = 2026-10-15
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "3b6f72063"
source = "roko-checks, bug-1d09e8 serve verification (tmp/hermes-roko-v5/findings/roko-checks.md), 2026-10-15"
discovered_from = "bug-1d09e8"
anchors = ["crates/roko-serve/src/routes/plans/run_control.rs::launch_single_plan_run", "crates/roko-serve/src/routes/plans/run_control.rs::cancel_plan_run"]
links = { depends_on = [], blocks = [], related = ["bug-1d09e8", "bug-db89d4"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_cancelled_run_publishes_no_task_failure_error' crates/roko-serve/src && cargo test -p roko-serve --lib a_cancelled_run_publishes_no_task_failure_error"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T17:32:03Z"
commit = "3b6f72063"
forced = false
evidence = "3b6f72063: launch_single_plan_run reads the run stop (RunState::of_stop of its token) once after the run returns and gives a run that a cancel or the shutdown of serve stopped no failure message, so no ServerEvent::Error \"completed with task-level failures\" goes out beside a cancelled or interrupted status; a run that fails without a stop keeps the error. Red first on 6cc95ee07: a_cancelled_run_publishes_no_task_failure_error (the run own token cancelled, so its task ends by itself, not by the cancel route abort) and a_run_the_shutdown_stops_publishes_no_task_failure_error both failed with [\"plan stopped completed with task-level failures\"]. Green: both pass, and rcargo test -p roko-serve --lib ran 962 passed with only the ASYNC-09 marks test failing, fixed in the next commit."
+++

## Problem

A plan run that `roko serve` cancels can end with an `error` event "plan <id> completed with task-level failures",
although the person cancelled it and nothing failed. Hosts show it as a failure under a cancelled run.

Whether the error appears depends on timing. The cancel handler (`cancel_plan_run`) waits 500 ms after the cancel,
then aborts the run's handler task:
- a run that settles after that is aborted before it can publish the error;
- a run that settles within the 500 ms publishes it.

Seen 2026-10-15 on work/bug-1d09e8 (04e7d475b), `tmp/hermes-roko-v5/roko-checks/cancel-demo/run-serve.sh`, run
`after-serve`. The run was cancelled with `/mcp` `run_cancel` while T2's stand-in agent ran. The agent died on the
SIGTERM, so the run settled at once. The events end with `run_completed outcome=cancelled`, then
`error: "plan cancel-demo completed with task-level failures"`. On main 7b6a5af44 the same run (`before-serve-1`)
settled later and was aborted, so it had no such row.

## Why it matters

A cancel is the person's choice, not a failure. bug-1d09e8 stopped reporting the cancelled task as failed. This
row then becomes the one misleading failure left on a cancelled run, once bug-db89d4 turns the closing tally into a
notice.

## Where

`crates/roko-serve/src/routes/plans/run_control.rs`, in the task the plan-run handler spawns (around
`let failure = (!success).then(|| format!("plan {plan_id} completed with task-level failures"))`). It publishes
`ServerEvent::Error` for any run that did not succeed, cancelled ones included.

## Current state

`plan_run_end` already ends a cancelled run as `RunState::Cancelled`, with no error. Only the bus error above is
published regardless of the cancel.

## Plan

1. Publish the error only when the run was not cancelled:
   `let failure = (!success && !task_cancel.is_cancelled()).then(...)`.
2. Test with a runtime whose `run_plan` returns `success: false` as soon as its cancel token fires. After a cancel,
   no `Error` event names the plan and the status says cancelled.

## Done when

`[[verify]]` passes: a cancelled run that settles at once publishes no "completed with task-level failures" error.

Checked 2026-10-27: 2026-10-26 sweep: still open. Four touching commits (resumable_run, refusal-before-start, planner questions) did not add a cancel check to the failure-message branch.

2026-12-22 sweep at 0fce7fe60: unchanged. The failure branch is in launch_single_plan_run (run_control.rs:855-868, now also naming a spec-gate refusal) and the 500 ms wait in cancel_plan_run (run_control.rs:1289).
