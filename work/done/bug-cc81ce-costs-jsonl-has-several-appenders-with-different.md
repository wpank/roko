+++
id = "bug-cc81ce"
kind = "bug"
title = "costs.jsonl has several appenders with different protocols, and the one that rotates it hides spend from the day's reader"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-learn/costs_log"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "c7cf40b8a"
source = "audit durability DUR-07 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/durability.md#DUR-07"
anchors = ["crates/roko-learn/src/costs_log.rs::CostsLog", "crates/roko-learn/src/costs_log.rs::DayLog"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_days_rows_count_after_the_log_rotates' crates/roko-learn/src && grep -rqw 'fn a_day_log_counts_each_row_once_across_a_rotation' crates/roko-learn/src && cargo test -p roko-learn --lib -- a_days_rows_count_after_the_log_rotates a_day_log_counts_each_row_once_across_a_rotation"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T19:29:23Z"
commit = "c7cf40b8a"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "Every append to costs.jsonl goes through CostsLog (append_jsonl_line_sync under the file lock, rotated at the default size); spend_on, daily_cost and DayLog count the archives rotated on or after the day (roko_fs archive_rotation_date). a_days_rows_count_after_the_log_rotates was red on 6cc95ee07 (1.00 of 1.75 counted) and passes, with a_day_log_counts_each_row_once_across_a_rotation; roko-learn 1239 and roko-fs 187 lib tests pass."
+++

## Problem

`costs.jsonl` had several appenders with different protocols: `CostsLog::append` and Graph's `append_jsonl_line_async`
appended without the file's lock, the resume's abandoned rows used `roko_core::io::append_jsonl_line`, and the
feedback service, plan authoring and the distiller used `append_jsonl_line_sync`, which rotates the file at 100 MB.
Every day reader (`CostsLog::spend_on`, `daily_cost`) read the live file only.

## Why it matters

Once a rotation renamed the log away, today's spend restarted from zero for `roko status`, the daily ceiling and
serve, and an unlocked append racing the rename landed in the archive. Audit DUR-07 (p3); Will's decision
2026-12-28: one appender, and the daily reader counts rotated archives for the day.

## Where

`crates/roko-learn/src/costs_log.rs` (`CostsLog::append*`, `DayLog`, `spend_on`, `daily_cost`),
`crates/roko-fs/src/log_rotation.rs` (`discover_archives_sync`, `archive_rotation_date`), and every writer: Graph
feedback and side calls, the resume's abandoned rows, the feedback service, plan authoring, the distiller, chat and
ACP.

## Current state

Fixed on `work/r3-spend-ceilings`: every writer appends through `CostsLog` (one line per row under `<file>.lock`,
rotated at the default `log_rotation_max_mb`). A day's rows are read from the live file and the archives rotated
that day or later (a row is appended before the rotation that archives it); `DayLog` reads incrementally, again
from the start after a rotation. Red on 6cc95ee07: `spend_on` counted $1.00 of $1.75 after a rotation.
`roko_core::io::append_jsonl_line`'s doc says a rotated file needs the locked appender.

## Plan

Done as above.

## Done when

A rotated day's rows still count once, through `spend_on`, `daily_cost` and `DayLog`; the `[[verify]]` passes.

## Notes

`read_all` and the totals built on it (`total_cost`, `cost_by_model`) still read the live file only.
