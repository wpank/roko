+++
id = "bug-fa4d25"
kind = "bug"
title = "run_graph_plan_in_run silently drops the caller's run id when log_file is set"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "6dc1b7f2c"
source = "tmp/refactor-2026-12-09/audit/cli-exec.md#EXEC-17"
anchors = ["crates/roko-cli/src/graph_execution/plan_runner.rs::run_graph_plan_in_run", "crates/roko-cli/src/graph_execution/event_log.rs::run_recorded"]
links = { depends_on = [], blocks = [], related = ["bug-ccc7c4"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_logged_run_keeps_its_callers_run_id' crates/roko-cli/src/ && cargo test -p roko-cli --lib a_logged_run_keeps_its_callers_run_id"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T13:13:09Z"
commit = "6dc1b7f2c"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:25:26Z"
forced = false
evidence = "6dc1b7f2c: event_log::run_recorded takes the caller's run id and names the run graph_run_id(run_id), so a --log-file run keeps .roko/runs/<id>/ and its log lines carry the id. Red first: a_logged_run_keeps_its_callers_run_id failed in the baseline lib run and passes since (roko-cli lib suite: 3651 passed, the one failure find-43f45b's red test)."
+++

## Problem

`run_graph_plan_in_run(params, run_id)` drops the caller's run id when `params.log_file` is set:
`if params.log_file.is_some() { return super::event_log::run_recorded(params).await; }` does not pass `run_id` on, and
`run_recorded` mints `graph_run_id(None)` and calls `run_graph_plan_observed(params, None, run_id)`. The doc admits it
("a `--log-file` run mints its own"). No current caller combines the two (only `roko plan run --log-file`, which names no
id), so it is latent.

## Why it matters

The next caller that names a run and wants a log (serve, the cloud worker) would get its records under a run directory it
does not expect: the bug-ccc7c4 class again. Audit finding EXEC-17.

## Where

`crates/roko-cli/src/graph_execution/plan_runner.rs::run_graph_plan_in_run`,
`crates/roko-cli/src/graph_execution/event_log.rs::run_recorded`.

## Current state

Unchanged (not reached in the 2026-12-09 refactor round, RD2).

## Plan

Give `run_recorded(params, run_id: Option<String>)` the id and use `graph_run_id(run_id.as_deref())` (and pass the id to
`run_graph_plan_observed`), or assert `run_id.is_none()` when `log_file` is set. Fix the doc of `run_graph_plan_in_run`.

## Done when

A unit test: `run_graph_plan_in_run(params_with_log_file, Some("r1"))` writes `.roko/runs/r1/` (named
`a_logged_run_keeps_its_callers_run_id`).
