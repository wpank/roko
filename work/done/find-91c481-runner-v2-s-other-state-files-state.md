+++
id = "find-91c481"
kind = "finding"
title = "Runner-v2's other state files (state/events.json, task-trackers.json, orchestrator.json, run-state.json) are still named or read though nothing writes them"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-cli/tui"]
created = 2026-12-11
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "9ac0084c0"
source = "refactor round 2026-12-09, worker RH3 (readers), 2026-12-11"
discovered_from = "find-0d4b9c"
anchors = ["crates/roko-core/src/dashboard_snapshot.rs::DashboardSnapshot::load_from_workdir", "crates/roko-cli/src/tui/dashboard.rs", "crates/roko-core/src/layout.rs", "crates/roko-cli/src/runner/persist.rs", "crates/roko-cli/src/doctor.rs"]
links = { depends_on = [], blocks = [], related = ["find-0d4b9c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'task-trackers\\.json|orchestrator\\.json|state\\.join\\(\"events\\.json\"\\)|fn event_log_snapshot|fn orchestrator_snapshot|fn run_state_path' crates/ --include=*.rs && ! grep -qE 'state-snapshot\\.json|executor\\.json' crates/roko-cli/src/doctor.rs"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T15:00:49Z"
commit = "9ac0084c0"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-15T12:25:26Z"
forced = false
evidence = "9ac0084c0: deleted the TUI's task-trackers.json reader (plan counts and task status come from tasks.toml and live state, as whenever no tracker existed), RokoLayout's orchestrator_snapshot, run_state_path and event_log_snapshot with PersistPaths' three fields, roko doctor's state-snapshot.json, executor.json and events.json entries, and commands/attempts.rs (no caller). The item's verify passes; roko-cli lib 3649 and bin 447 tests passed, doctor and tui tests among them. events.json's three remaining readers (roko show history, the TUI cursor, DashboardSnapshot::load_from_workdir) change roko show's output and are filed as find-b6729a; index.rs keeps its test that an older binary's run-state.json changes nothing."
+++

## Problem

find-0d4b9c removed every reader of Runner-v2's `.roko/state/state-snapshot.json` and `executor.json`. The loop
that was deleted on 2026-09-06 also wrote other state files that nothing writes now, and they are still named or
read:

- `.roko/state/events.json` (the "event log snapshot"): roko-core's `DashboardSnapshot::load_from_workdir` reads
  its errors and diagnoses into a hub's bootstrap, and the TUI's `DashboardData` follows it with an
  `EventLogCursor` for its event log; `RokoLayout::event_log_snapshot` and `PersistPaths::events_json` name it.
- `.roko/state/task-trackers.json`: the TUI's `load_task_trackers` (plan summaries, plan task snapshots) reads it.
- `.roko/state/orchestrator.json` and `.roko/state/run-state.json`: `RokoLayout::orchestrator_snapshot` and
  `run_state_path`, `PersistPaths::{orchestrator_json, run_state_json}` (unread), and an index exclusion in
  `crates/roko-cli/src/index.rs`.
- `crates/roko-cli/src/doctor.rs` still lists `state/state-snapshot.json`, `state/executor.json` and
  `state/events.json` among the state files it reports (doctor was another worker's file in the 2026-12-09 round).
- `crates/roko-cli/src/commands/attempts.rs` (the attempt pruner) has no caller at all.

## Why it matters

Same as find-0d4b9c: readers of a dead source can only ever see what an older roko left, and every view built
on them has to be reasoned about twice.

## Where

The files above; check each reader with `grep -rn` before deleting.

## Current state

Nothing deleted. `PersistPaths::{episodes_jsonl, status_json}` are also unread; check `status.json`'s writer
before touching it (the TUI's fixture path reads it through `runner::status_file`).

## Plan

1. Confirm no writer for each file (`grep -rn` the file names and the layout accessors over `crates/`).
2. Delete the readers and the layout/PersistPaths names; keep serve's retention sweep of `state/*.bak.*` files.
3. Decide `commands/attempts.rs`: wire it to a command or delete it.

## Done when

The `[[verify]]` passes and the roko-core, roko-cli (tui, doctor) tests pass.
