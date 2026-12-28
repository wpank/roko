+++
id = "gap-67db90"
kind = "gap"
title = "A run waiting in serve's queue when serve shuts down vanishes: its client got a 202 and a run id, but nothing durable records it, so after a restart its id answers 404 and nothing says it never started"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-serve/shutdown"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "3b6f72063"
source = "found while fixing bug-96c2df (ASYNC-01, refactor round 3, 2026-12-28)"
discovered_from = "item:bug-96c2df"
anchors = ["crates/roko-serve/src/state.rs::AppState::shutdown_within", "crates/roko-serve/src/run_table.rs::RunTable", "crates/roko-serve/src/routes/plans/run_control.rs::cancel_queued_run", "crates/roko-serve/src/run_end.rs::refused_rows"]
links = { depends_on = [], blocks = [], related = ["bug-96c2df"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_run_queued_at_shutdown_ends_interrupted_with_its_reason' crates/roko-serve/src && grep -q 'SERVE_STOPPED_BEFORE_START_REASON' crates/roko-serve/src/interrupted_runs.rs && cargo test -p roko-serve --lib a_run_queued_at_shutdown_ends_interrupted_with_its_reason"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T17:32:12Z"
commit = "3b6f72063"
forced = false
evidence = "3b6f72063: AppState::shutdown_within takes every queued run off the queue right after it cancels the server token (end_queued_runs), leaves an ended handle as a cancel of a queued run does, and writes into the run own index the rows of a run that never started: an error and a run_completed with outcome interrupted and SERVE_STOPPED_BEFORE_START_REASON; /ws hears RunCompleted; ShutdownReport lists them under never_started. run_end::unstarted_rows is now the one writer of a never-started run end (refused_rows and record_unstarted_run use it). Red first: a_run_queued_at_shutdown_ends_interrupted_with_its_reason failed with 404 run not found from a second AppState over the workspace; green it reads state interrupted, active false, interrupted.reason the new reason; rcargo test -p roko-serve --lib 962 passed."
+++

## Problem

A run waiting in serve's run queue (decision 9105) when serve shuts down is dropped with the process. Its client got
a 202 with `queued: true` and a run id, but nothing durable records the run: after a restart `run_status` and
`GET /api/plans/{id}/status` do not know the id (404), and nothing says it never started. The Hermes plugin reads a
not-found run as "roko serve stopped while this run was going", which happens to be right, but roko itself does not
say so.

## Why it matters

Every other way a run ends now leaves a record (bug-96c2df: a run the shutdown stops ends `interrupted`, in its
index, checkpoint and manifest). A queued run is the one kind that vanishes.

## Where

- `crates/roko-serve/src/state.rs::AppState::shutdown_within`: the shutdown, which cancels and waits for the running
  runs but leaves the queue alone.
- `crates/roko-serve/src/run_table.rs::RunTable` (`queue`), `crates/roko-serve/src/routes/plans/run_control.rs`
  (`cancel_queued_run` records a queued run that is cancelled), `crates/roko-serve/src/run_end.rs` (the rows a run
  that never started writes to its own index).

## Plan

At shutdown, take every queued run off the queue and write into its own index the rows `run_end` writes for a run
that never started: an error saying serve stopped before the run started, and a `run_completed` that a later serve
reads as `interrupted` (or `cancelled`), with a reason.

## Done when

A serve route test queues a run behind a live one, shuts the server down, and a second `AppState` over the same
workspace reports the queued run's id as ended, with the reason.

## Notes

Found while fixing bug-96c2df (ASYNC-01).
