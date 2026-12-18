+++
id = "find-d9c4ee"
kind = "finding"
title = "StateHub::replay_log_into_snapshot, ingest_log and replay_from_log have no caller since the standalone dashboard follows the event log itself"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-runtime/state_hub"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "398ee9a0e"
source = "refactor round 2026-12-09, RD3 (tui) while fixing bug-89117a"
discovered_from = "agent:refactor-2026-12-09 RD3 (tui)"
anchors = ["crates/roko-runtime/src/state_hub.rs::StateHub::replay_log_into_snapshot", "crates/roko-runtime/src/state_hub.rs::StateHub::ingest_log"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'fn (replay_log_into_snapshot|ingest_log|replay_from_log)' crates/roko-runtime/src/state_hub.rs && cargo test -p roko-runtime --lib state_hub"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T18:23:18Z"
commit = "0e1f86c01"
forced = false
evidence = "Done by the TUI state work merged in PR 90 (refactor round 1, wave F): StateHub replay_log_into_snapshot, ingest_log and replay_from_log are deleted (rg finds no definition on main); their guard test moved to the event-log follower in roko-cli; the final check ran roko-runtime tests green."
+++

## Problem

`StateHub::replay_log_into_snapshot` (with its `StateHubSnapshotProvenance::event_log_replayed` guard),
`StateHub::ingest_log` and `StateHub::replay_from_log` in `crates/roko-runtime/src/state_hub.rs` have no caller. The
TUI was the only one, and since bug-89117a a standalone dashboard folds `.roko/events.jsonl` in through its own
`EventLogFollower` (`crates/roko-cli/src/tui/event_log_follow.rs`), which records where it stopped so it can follow
the log without applying a line twice. `replay_log_into_snapshot` also read at most 16 MB and replayed nothing past
that.

## Why it matters

Dead public API in the hub that reads as the supported way to load the log; a caller that used it beside a follower
would double count. Found while fixing bug-89117a (refactor round 2026-12-09, RD3).

## Where

`crates/roko-runtime/src/state_hub.rs::StateHub::replay_log_into_snapshot`, `::ingest_log`, `::replay_from_log`, and
the `event_log_replayed` provenance field.

## Current state

Left in place: roko-runtime belonged to another worker this round. `replay_events_from_reader` stays: the follower
uses it.

## Plan

Delete the three functions and `event_log_replayed` (check `rg -n 'event_log_replayed|replay_log_into_snapshot|ingest_log|replay_from_log' crates apps`
first), with their tests; keep `replay_events_from_reader`.

## Done when

The verify passes.

## Notes

None.
