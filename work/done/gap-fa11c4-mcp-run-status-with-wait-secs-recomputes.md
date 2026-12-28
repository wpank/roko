+++
id = "gap-fa11c4"
kind = "gap"
title = "MCP run_status with wait_secs recomputes the run's whole summary every second, re-reading its event index from the start, its run records and all of learn/costs.jsonl, though nothing it reads changed"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-serve/mcp"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "84e0dc8a9"
source = "audit async-concurrency ASYNC-09 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/async-concurrency.md#ASYNC-09"
anchors = ["crates/roko-serve/src/routes/mcp.rs::run_status", "crates/roko-serve/src/routes/runs.rs::summarize_run"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn run_status_reads_the_summary_again_only_when_the_run_changed' crates/roko-serve/src && grep -rqw 'fn summary_marks_change_with_what_a_summary_reads' crates/roko-serve/src && cargo test -p roko-serve --lib run_status_reads_the_summary_again_only_when_the_run_changed && cargo test -p roko-serve --lib summary_marks_change_with_what_a_summary_reads"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T17:56:58Z"
commit = "5205409e4"
forced = false
evidence = "5205409e4: run_status (run_status_with) takes the run SummaryMarks before its first summary read and reads the summary again only when a look finds a change: this server handle state or queue place, the config snapshot, rows appended to the run index since the last look (streamed output skipped unparsed, a row still being written not counted until whole), and the size and mtime of each run-directory file and of learn/costs.jsonl; a plan-write operation is read on every look as before. Reply shape and values unchanged. Red first: run_status_reads_the_summary_again_only_when_the_run_changed (paused time, 3 s wait) read the summary 4 times instead of 1. Green: 1 with nothing new, 1 with only streamed output, 2 when a task_started row arrives; summary_marks_change_with_what_a_summary_reads covers each mark. rcargo test -p roko-serve (lib 963 passed, every integration binary passed, run_status_replies 6)."
+++

## Problem

The MCP tool `run_status { run_id, wait_secs }` waits up to 30 s for a run's state to change by computing the
run's whole summary once a second (`routes/mcp.rs::run_status`, `WAIT_POLL`). Each computation reads the run's
event index from the start (up to 64 MiB, skipping streamed rows), loads the run's records, streams every line
of the workspace's `learn/costs.jsonl` for the rung report, and for an ended run runs git plumbing. A Hermes host
long-polls a running run, so a run whose agent is working costs up to 30 such reads per call, per polling host,
though nothing the summary reads changed in most of them.

## Why it matters

The cost grows with the run's index and with the workspace's cost history, which is never rotated per run, and
with every host that polls: blocking-pool time and disk reads spent recomputing the same answer.

## Where

- `crates/roko-serve/src/routes/mcp.rs::run_status` (the wait loop).
- `crates/roko-serve/src/routes/runs.rs::summarize_run` (what one summary reads: `read_for_summary`,
  `RunRecords::load`, `RungReport::of_with_costs`, `run_result`).

## Current state

Audit finding ASYNC-09 (`tmp/refactor-2026-12-09/r3/audit/async-concurrency.md`, p3), re-checked against
6cc95ee07: the loop calls `run_or_operation`, hence `summarize_run`, on every one-second tick while the run is
active and its state unchanged.

## Plan

Recompute only when something the summary is read from changed. Between computations each look is cheap: what
this server holds of the run in memory (its handle's state, its place in the queue), the config the summary reads,
the rows appended to the run's index since the last look (read from where the last look stopped, streamed output
skipped unparsed, as the summary skips it), and the size and modification time of each file of the run's
directory and of `learn/costs.jsonl`. A run this server holds no handle of is settled as before when its process
is gone, which writes its index. The costs reader stays as it is: the summary computed under a set of marks is
the cache around it. A plan write's operation is read on every look, as before: its answer is in memory and says
how long it has run.

The reply is the same summary, as fresh: it is recomputed whenever anything it reads changed.

## Done when

The verify passes: a 3 s `run_status` wait over a run that does not change reads its summary once, and a row the
summary reads appended during the wait makes it read the summary again.

## Notes

`run_status` is a Hermes plugin contract tool: its reply keeps its shape and values.
