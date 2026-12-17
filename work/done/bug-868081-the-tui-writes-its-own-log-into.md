+++
id = "bug-868081"
kind = "bug"
title = "The TUI writes its own log into the .roko/ directory it watches, with no path filter, so every log line wakes its refresh path"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-cli/tui"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "ea37e6906"
source = "audit cli-tui TUI-04 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD3 (tui)"
anchors = ["crates/roko-cli/src/tui/app/mod.rs::tui_log_path", "crates/roko-cli/src/tui/fs_watch.rs::watch_roko_dir"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn refresh_handler_ignores_the_tui_log' crates/roko-cli/src/tui && cargo test -p roko-cli --lib refresh_handler_ignores_the_tui_log"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T20:04:16Z"
commit = "ea37e6906"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:19Z"
forced = false
evidence = "ea37e6906: fs_watch's notify handler and poll fallback wake the dashboard only for what it consumes (ConsumedPaths: events.jsonl, the state/plans/gates trees, files directly in learn/, matched under the watched and canonical .roko/), and the TUI logs to .roko/logs/tui.log (RokoLayout::tui_log). Red first: refresh_handler_ignores_the_tui_log and poll_fallback_ignores_the_tui_log failed before (a tui.log write sent Coalesced) and pass after. rcargo test -p roko-cli --no-fail-fast: 0 failed; clippy -D warnings clean."
+++

## Problem

The TUI's tracing log is `.roko/tui.log` (`tui_log_path`), and `fs_watch::watch_roko_dir` watches `.roko/` itself
(non-recursively, plus `state`, `plans`, `gates`, `learn`). `RefreshHandler::handle_event` sends
`FsRefresh::Coalesced` for any non-empty batch, with no path filter, and the poll fallback's fingerprint hashes
`tui.log` too. So every line the TUI logs (websocket reconnect warnings each backoff, topology fetch errors, verdict
tick warnings) schedules a refresh 200 ms later, and anything on the refresh path that logs keeps the loop going.

## Why it matters

Self-sustaining wakeups, and churn under `.roko/` for every other watcher (serve, portal). Since bug-89117a a refresh
only reads what was appended to the event log, so each wakeup is cheap, but it still redraws. Audit finding TUI-04
(tmp/refactor-2026-12-09/audit/cli-tui.md).

## Where

`crates/roko-cli/src/tui/app/mod.rs::tui_log_path`, `crates/roko-cli/src/tui/fs_watch.rs::watch_roko_dir` and its
`RefreshHandler`, `crates/roko-cli/src/tui/fs_watch.rs::roko_dir_fingerprint`.

## Current state

Unchanged.

## Plan

1. Give `RefreshHandler` an allow-list of what the TUI consumes: `events.jsonl` at the root, and anything under
   `state/`, `plans/`, `gates/`, `learn/`; drop every other path (the TUI log included). Same filter in the poll
   fallback's fingerprint.
2. Move the log to `.roko/logs/tui.log` via `RokoLayout` (grep docs/ and tools/ for `tui.log` first, and say where it
   went in `roko dashboard --help` if it is mentioned there).
3. Unit test on the handler: an event for `.roko/tui.log` sends nothing, one for `.roko/events.jsonl` sends
   `Coalesced`.

## Done when

The verify passes.

## Notes

None.
