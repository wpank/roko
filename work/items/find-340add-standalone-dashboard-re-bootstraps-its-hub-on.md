+++
id = "find-340add"
kind = "finding"
title = "Standalone dashboard re-bootstraps its hub on state-snapshot.json changes and on every refresh, but bootstrap_from_workdir is once-only and nothing writes that file since Runner-v2"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/tui"]
created = 2026-12-09
updated = 2026-12-10
last_verified = 2026-12-10
source = "audit cli-tui TUI-02 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD3 (tui)"
anchors = ["crates/roko-cli/src/tui/app/channels.rs::App::drain_background_channels", "crates/roko-cli/src/tui/app/event_loop.rs::App::refresh_snapshot"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'last_snapshot_hash' crates/roko-cli/src && ! grep -q 'bootstrap_from_workdir' crates/roko-cli/src/tui/app/event_loop.rs && cargo test -p roko-cli --lib tui::app"
+++

## Problem

A standalone `roko dashboard` re-bootstraps its hub when `.roko/state/state-snapshot.json` changes size
(`drain_background_channels`, field `last_snapshot_hash`, which holds a size, not a hash), and `refresh_snapshot`
calls `bootstrap_from_workdir` again on every `r`. Both are no-ops: `SharedStateHub::bootstrap_from_workdir` returns
at once after its first call (`if expected.bootstrapped || expected.live_events_applied`), and the results are dropped
with `let _ =`. Nothing writes `state-snapshot.json` any more: its writer was Runner-v2, deleted on 2026-09-06
(`runner::persist::PersistPaths::state_snapshot_json` is a path nobody writes).

## Why it matters

The code reads as if the dashboard reloads the durable projection, which hides that it does not from anyone debugging
a stale dashboard. Audit finding TUI-02 (tmp/refactor-2026-12-09/audit/cli-tui.md).

## Where

`crates/roko-cli/src/tui/app/channels.rs::App::drain_background_channels` (the size check and the
`bootstrap_from_workdir` call), `crates/roko-cli/src/tui/app/event_loop.rs::App::refresh_snapshot`,
`crates/roko-cli/src/tui/app/mod.rs` (`last_snapshot_hash`).

## Current state

Unchanged. Since bug-89117a the event log is followed by `EventLogFollower`, which is what actually feeds a standalone
dashboard's hub.

## Plan

Delete the size check, `last_snapshot_hash` and both repeat `bootstrap_from_workdir` calls (the constructor's first
call stays: it seeds the hub from the workspace's other files). If a reload of a durable projection is ever wanted
again, it needs a fresh hub (bootstrap is once-only by design) and a `EventLogFollower` restarted on it.

## Done when

The verify passes and the TUI tests pass unchanged.

## Notes

TUI-03 (one state path, gap-666a64's narrow scope) waits for Will; this deletion does not depend on it.
