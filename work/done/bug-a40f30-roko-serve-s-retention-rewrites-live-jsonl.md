+++
id = "bug-a40f30"
kind = "bug"
title = "roko serve's retention rewrites live JSONL logs in place without their appenders' lock, so a row appended meanwhile is lost and a crash can truncate the log, and a serve plan run's gate results, read from a byte offset into events.jsonl, go missing after any rotation"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["roko-cli/serve_runtime"]
created = 2026-12-30
updated = 2026-12-31
last_verified = 2026-12-30
last_verified_rev = "4f7b82cd8"
source = "tmp/refactor-2026-12-09/r4/audit/performance.md#PERF-04"
discovered_from = "audit:r4/performance.md PERF-04"
anchors = ["crates/roko-serve/src/retention.rs::apply_retention", "crates/roko-cli/src/serve_runtime.rs::collect_runner_gate_results"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_row_appended_during_retention_is_kept' crates/roko-serve/src/retention.rs && grep -qw 'fn serve_gate_evidence_survives_a_rotation_of_the_event_log' crates/roko-cli/src/serve_runtime.rs && cargo test -p roko-serve --lib a_row_appended_during_retention_is_kept && cargo test -p roko-cli --lib serve_gate_evidence_survives_a_rotation_of_the_event_log"
superseded = "2026-12-31: 372acfbd8 (gap-e35f2b) moved roko serve's retention into roko-fs, crates/roko-fs/src/retention.rs, with a_row_appended_during_retention_is_kept; verify 2 names it there"
superseded_by = "372acfbd8"

[[verify]]
command = "grep -qw 'fn a_row_appended_during_retention_is_kept' crates/roko-fs/src/retention.rs && grep -qw 'fn serve_gate_evidence_survives_a_rotation_of_the_event_log' crates/roko-cli/src/serve_runtime.rs && cargo test -p roko-fs --lib a_row_appended_during_retention_is_kept && cargo test -p roko-cli --lib serve_gate_evidence_survives_a_rotation_of_the_event_log"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T20:10:22Z"
commit = "fdadc1fef"
forced = false
evidence = "fdadc1fef (and e1676106d, its clippy follow-up): roko serve retention rotates its four JSONL logs (episodes, events, learn/efficiency, learn/c-factor) through roko_fs::log_rotation::rotate_if_needed_sync, the locked rename-rotation the appenders use, once a live file reaches the policy size, and never rewrites a live log; it then deletes the log archive generations older than the policy age, the newest kept, by roko_fs::log_rotation::expired_generations, which roko cache prune now shares (characterization test old_log_archives_but_each_logs_newest_are_candidates passed before and after). TailKeep and tail_keep_file are gone; the age no longer trims an idle live log; state/*.bak.* is a SweepBackups strategy; the dead roko.log, chain-watcher.log and engrams.jsonl policies are gone; check_retention and apply_retention share one decision; serve runs retention on the blocking pool. A serve plan run reads its gate results from its own event index (.roko/events-by-run/<sha256(run id)>.jsonl, flushed before the run returns, never rotated) instead of a byte offset into events.jsonl. Red first: a_row_appended_during_retention_is_kept read the appended row as two broken lines, serve_gate_evidence_survives_a_rotation_of_the_event_log read no gate results; both pass. Final run on the branch: roko-serve lib 975, roko-fs lib 155, roko-core lib 1919, roko-cli lib serve_runtime and cli_fallback pass; clippy -D warnings on the six touched crates and nightly fmt clean."
+++

## Problem

`roko serve`'s retention (`crates/roko-serve/src/retention.rs`, run by the cold-archival tick every
`cold_storage.interval_secs`) kept the newest N lines of `episodes.jsonl`, `events.jsonl`,
`learn/efficiency.jsonl` and `learn/c-factor.jsonl` by rewriting each live log in place (`tail_keep_file`:
`fs::read_to_string`, then `fs::write` of the tail, its error ignored), and renamed `engrams.jsonl`,
`roko.log` and `chain-watcher.log` to `.old`, both without the sibling `*.jsonl.lock` every appender of those
logs takes (`roko_fs::log_rotation::append_jsonl_line_sync`, the hub's event log writer). So:

- a row appended between the read and the write was lost, and a row an appender was writing while retention
  ran was cut in two (red: `a_row_appended_during_retention_is_kept` read `{"appended":1,"no` and
  `te":"kept"}` as two lines);
- a crash or a full disk during the `fs::write` left a truncated or empty log;
- a serve plan run read its gate results from a byte offset into `.roko/events.jsonl` taken at its start
  (`serve_runtime.rs` `runner_events_offset`, `read_runner_events_since`), so any rewrite, rotation or
  compaction of the log during the run made its gate results read as none (red:
  `serve_gate_evidence_survives_a_rotation_of_the_event_log` read `[]`).

## Why it matters

The event log is the dashboard's history and `roko status`'s input, and a serve run's gate results are what a
chat host reports. Audit finding PERF-04 (`tmp/refactor-2026-12-09/r4/audit/performance.md`, p2).

## Where

- `crates/roko-serve/src/retention.rs` (`apply_retention`, the policies), called from
  `crates/roko-serve/src/lib.rs` `start_cold_archival_timer`.
- `crates/roko-cli/src/serve_runtime.rs` `collect_runner_gate_results`.
- `crates/roko-fs/src/log_rotation.rs`: the locked rename-rotation the appenders already use.

## Plan

Retention rotates a JSONL log through `roko_fs::log_rotation`'s locked rotation (the live file renamed to a
timestamped archive generation, a new one started) instead of rewriting it, and deletes the log's archive
generations older than the policy's age, the newest kept (the rule `roko cache prune` applies, shared).
A serve plan run reads its gate results from its own event index, `.roko/events-by-run/`, which no rotation
or compaction touches.

## Done when

The `[[verify]]` passes: an append in progress while retention runs is kept whole, and a serve run's gate
results survive a rotation of the event log.
