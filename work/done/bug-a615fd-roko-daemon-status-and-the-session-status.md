+++
id = "bug-a615fd"
kind = "bug"
title = "roko daemon status and the session status count signals in the legacy .roko/engrams.jsonl, which nothing writes, so they report 0 signals"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/daemon"]
created = 2026-12-17
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "a547934d9"
source = "refactor round 2, R2-18 paths, 2026-12-17"
discovered_from = "find-77b85c"
anchors = ["crates/roko-cli/src/daemon.rs::count_signals_processed", "crates/roko-cli/src/status.rs::collect_session_status"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'signals_path_with_fallback' crates/roko-cli/src/daemon.rs && grep -rqw 'fn status_counts_the_signal_log' crates/roko-cli/src && cargo test -p roko-cli --lib status_counts_the_signal_log"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T16:29:11Z"
commit = "a547934d9"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-17T15:42:57Z"
forced = false
evidence = "a547934d9: roko daemon status (count_signals_processed) and the session status (collect_session_status) count RokoLayout::signals_path_with_fallback, the .roko/signals.jsonl roko serve and the daemon write, with engrams.jsonl only when that is missing; the daemon shutdown flushes signals.jsonl. Red first: status_counts_the_signal_log failed with 0 for 2 signals, passes after (also counts a legacy-only engrams.jsonl). Checks: cargo test -p roko-cli --lib status_counts_the_signal_log and the daemon and status tests pass."
+++

## Problem

`roko daemon status` prints how many signals the workspace has processed, and `collect_session_status`
(`crates/roko-cli/src/status.rs`) gives a session's `signal_count`; both count the lines of `.roko/engrams.jsonl`,
the legacy name of the signal log. roko serve and the daemon write `.roko/signals.jsonl` (`FileSubstrate`,
`RokoLayout::signals_path`), and nothing writes `engrams.jsonl` any more: it is read only as a fallback when
`signals.jsonl` does not exist (`RokoLayout::signals_path_with_fallback`). So both counts are 0 in every workspace
that has no leftover legacy log, however many signals it holds. `flush_daemon_artifacts` (`crates/roko-cli/src/daemon.rs`)
likewise flushes `engrams.jsonl` and not `signals.jsonl`.

Seen while moving these paths onto RokoLayout accessors (find-77b85c): the accessors kept the paths, so the
behaviour is unchanged.

## Why it matters

A status view that reads a file nothing writes reports a number that is always wrong (0), which reads as "the
daemon processed nothing".

## Where

- `crates/roko-cli/src/daemon.rs`: `count_signals_processed` (reads `engrams_path()`), `flush_daemon_artifacts`.
- `crates/roko-cli/src/status.rs`: `collect_session_status` (`signal_count`).

## Plan

Count `RokoLayout::signals_path_with_fallback()` instead (the canonical log, the legacy one only when the
canonical is missing), and flush `signals_path()`. Test: a workspace whose `signals.jsonl` has two lines and no
`engrams.jsonl` counts 2.

## Done when

The verify passes: `daemon status`'s count and the session's `signal_count` read the signal log roko writes.
