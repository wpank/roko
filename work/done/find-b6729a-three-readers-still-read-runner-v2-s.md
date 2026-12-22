+++
id = "find-b6729a"
kind = "finding"
title = "Three readers still read Runner-v2's .roko/state/events.json, which nothing writes: roko show history, the TUI's DashboardData and DashboardSnapshot::load_from_workdir"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/tui"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "1f80e5c57"
source = "refactor round 2026-12-15, worker R2-2 (exec), closing find-91c481"
discovered_from = "find-91c481"
anchors = ["crates/roko-cli/src/commands/show.rs::render_history", "crates/roko-cli/src/tui/dashboard.rs::load_event_log", "crates/roko-core/src/dashboard_snapshot.rs::DashboardSnapshot::load_from_workdir"]
links = { depends_on = [], blocks = [], related = ["find-91c481"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'join\\(\"events\\.json\"\\)|state/events\\.json' crates/ --include=*.rs"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T19:39:28Z"
commit = "1f80e5c57"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:29Z"
forced = false
evidence = "the three readers of .roko/state/events.json are deleted (roko show history and work-item history, the TUI DashboardData event log and its cursor, DashboardSnapshot::load_from_workdir's event errors and diagnoses) with their helpers and fixtures; the static verify passes; roko-core and roko-cli lib tests pass"
+++

## Problem

Nothing has written `.roko/state/events.json` (Runner-v2's "event log snapshot") since the event loop was deleted on
2026-09-06, yet three readers still read it:

- `roko show history` (`crates/roko-cli/src/commands/show.rs::render_history`, and the related-events section of a
  plan or task view) shows `DashboardData::event_log`, so it always prints "No event log entries found in
  .roko/state/events.json." unless an older roko left the file;
- the TUI's `DashboardData` (`crates/roko-cli/src/tui/dashboard.rs`: `event_log`, `event_log_cursor`,
  `load_event_log`) follows the file with an `EventLogCursor` (`tui/cursors.rs`);
- roko-core's `DashboardSnapshot::load_from_workdir` (`crates/roko-core/src/dashboard_snapshot.rs`,
  `read_event_entries`, `append_event_diagnoses`, `append_event_errors`) bootstraps a hub's errors and diagnoses from it.

find-91c481 removed the file's layout accessor (`RokoLayout::event_log_snapshot`) and `PersistPaths::events_json`
with the other dead Runner-v2 state files, and left these readers because removing them changes `roko show`'s output.

## Why it matters

A reader of a dead source can only ever show what an older roko left, and `roko show history` points people at a file
nothing writes. The live event record is `.roko/events.jsonl` (and its per-run index).

## Where

The three readers above, and their tests (`tui/dashboard.rs`'s
`dashboard_data_tick_updates_jsonl_cursors_and_event_log`, dashboard_snapshot's tests that write `events.json`).

## Plan

Delete the readers and their tests. For `roko show history`, either read the workspace event log
(`.roko/events.jsonl`) or drop the section; grep `crates/*/tests` for the old strings and run those test files.

## Done when

`grep -rn 'events\.json' crates/ --include=*.rs` finds no reader (only `events.jsonl`), and the roko-core and
roko-cli (tui, show) tests pass.
