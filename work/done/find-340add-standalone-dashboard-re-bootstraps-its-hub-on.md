+++
id = "find-340add"
kind = "finding"
title = "Standalone dashboard re-bootstraps its hub on state-snapshot.json changes and on every refresh, but bootstrap_from_workdir is once-only and nothing writes that file since Runner-v2"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/tui"]
created = 2026-12-09
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "4c636c112"
source = "audit cli-tui TUI-02 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD3 (tui)"
anchors = ["crates/roko-cli/src/tui/app/channels.rs::App::drain_background_channels", "crates/roko-cli/src/tui/app/event_loop.rs::App::refresh_snapshot"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'last_snapshot_hash' crates/roko-cli/src && ! grep -q 'bootstrap_from_workdir' crates/roko-cli/src/tui/app/event_loop.rs && cargo test -p roko-cli --lib tui::app"

[closed]
at = 2026-12-11
at_ts = "2026-12-10T23:05:17Z"
commit = "4c636c112"
forced = false
evidence = "The repeated bootstrap_from_workdir calls (on a state-snapshot.json size change in drain_background_channels and in refresh_snapshot) and last_snapshot_hash are deleted; the constructor seeds the hub once and the event-log follower carries everything after (crates/roko-cli/src/tui/app/channels.rs, event_loop.rs, mod.rs). The 701 tests of cargo test -p roko-cli --lib tui:: pass, standalone_dashboard_passes_over_the_log_its_seed_already_holds among them."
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
