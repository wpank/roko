+++
id = "find-866692"
kind = "finding"
title = "runner/tui_bridge.rs keeps a no-op capture() that 17 call sites, capture_runner_event and event_detail feed: the screenshot collector it served is gone"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/runner"]
created = 2026-12-16
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "1d709bb69"
source = "refactor round 2, R2-14 layout, 2026-12-16 (while doing find-749174)"
discovered_from = "find-749174"
anchors = ["crates/roko-cli/src/runner/tui_bridge.rs::TuiBridge::capture"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'fn capture(&self' crates/roko-cli/src/runner/tui_bridge.rs"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T11:20:28Z"
commit = "da829cbfb"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-17T10:40:59Z"
forced = false
evidence = "TuiBridge::capture, capture_runner_event, event_detail and their 17 calls deleted from runner/tui_bridge.rs (each bridge method publishes the same DashboardEvent); verify passes (no fn capture(&self); rcargo test -p roko-cli --lib tui:: 697 and runner::tui_bridge 4 passed"
+++

## Problem

`crates/roko-cli/src/runner/tui_bridge.rs` keeps `TuiBridge::capture`, a no-op: the screenshot collector it fed went
with Runner-v2. Seventeen call sites still call it, and `capture_runner_event` and `event_detail` exist only to compute
its arguments.

## Why it matters

Dead code that reads as live: a reader follows every capture point to find nothing recorded.

## Where

`crates/roko-cli/src/runner/tui_bridge.rs` (`capture`, `capture_runner_event`, `event_detail` and their call sites).

## Plan

Delete `capture`, `capture_runner_event`, `event_detail` and the calls; keep whatever else the call sites do.

## Done when

The verify passes: `tui_bridge.rs` has no `fn capture(`, and roko-cli's tests pass.

## Notes

Found by R2-14 while rewriting find-749174's Runner-v2 comments, which left the no-op's comment saying what it is.
