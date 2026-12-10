+++
id = "find-f5669e"
kind = "finding"
title = "The interactive TUI took run state from five competing paths chosen by three booleans; the StateHub is now its one source of run state (TUI-03)"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "L"
subsystem = ["roko-cli/tui"]
created = 2026-12-10
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "4c636c112"
source = "audit cli-tui TUI-03 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RF3 (tui2)"
anchors = ["crates/roko-cli/src/tui/app/event_loop.rs::App::refresh_snapshot", "crates/roko-cli/src/tui/app/channels.rs::App::drain_background_channels", "crates/roko-cli/src/tui/app/mod.rs::App", "crates/roko-cli/src/tui/state/snapshot.rs::TuiState::apply_learning_files"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["gap-666a64", "find-340add", "find-d9c4ee", "find-91587a"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'tick_snapshot|FORCED_HEALTH|replay_disk_snapshots|reapply_hub_snapshot' crates/roko-cli/src && grep -q 'decoration, never run state' crates/roko-cli/src/tui/mod.rs && grep -rqw 'fn standalone_refresh_takes_run_state_from_the_hub_alone' crates/roko-cli/src/tui && cargo test -p roko-cli --lib tui::app"

[closed]
at = 2026-12-11
at_ts = "2026-12-10T23:05:16Z"
commit = "4c636c112"
forced = false
evidence = "The StateHub is the interactive TUI one source of run state: App.state_hub, snapshot_rx and state_events are always present (standalone: in-process hub fed by the one EventLogFollower; connected: the caller hub; headless: an in-process hub holding its snapshot). tick_snapshot, the legacy-fallback branch, the health-fallback redraw and RenderDirty::FORCED_HEALTH, replay_disk_snapshots and reapply_hub_snapshot are deleted; a standalone refresh follows the log and applies only TuiState::apply_learning_files from DashboardData; tui/mod.rs documents the data paths with the side channels as decoration, never run state. Red first: standalone_refresh_takes_run_state_from_the_hub_alone read the status file phase dispatch instead of idle on the old code; it passes now with the 701 tests of cargo test -p roko-cli --lib tui::."
+++

## Problem

Five mechanisms competed to put run state into the interactive TUI, chosen by three booleans (`_state_hub.is_none()`,
`replay_disk_snapshots`, `snapshot_rx.is_none()`): the StateHub's snapshot channel, its event subscription, a
filesystem watcher that re-bootstrapped the hub, a disk `DashboardData` reload copied into `TuiState` by
`update_from_snapshot`, and side channels (websockets, git, sys metrics, verdicts). Every constructor that reaches the
loop passes a hub, so the "legacy fallback" branch (`tick_snapshot`), the "health fallback" redraw
(`RenderDirty::FORCED_HEALTH`) and `tick_snapshot` itself could not run. A standalone dashboard's `r` reloaded
`DashboardData` from disk, which overwrote the hub's plan list and wrote run state the hub does not hold (the runner
status file's phase, disk task and agent summaries, per-plan costs); `reapply_hub_snapshot` then re-applied the hub's
snapshot over it, an ordering band-aid, and whatever the hub snapshot did not overwrite stayed from disk.

## Why it matters

Audit finding TUI-03 (tmp/refactor-2026-12-09/audit/cli-tui.md). Reasoning about staleness or double counting (TUI-01)
needed all five paths in your head, and each new feature picked whichever channel was nearest. Will approved the one
state path on 2026-12-10. It is the narrow scope of gap-666a64 (parked by decision 9, 2026-10-15): the persisted JSONL
logs stay; the dashboard reads them through its hub.

## Where

`crates/roko-cli/src/tui/app/mod.rs` (`App` fields and constructors), `crates/roko-cli/src/tui/app/channels.rs`
(`drain_background_channels`), `crates/roko-cli/src/tui/app/event_loop.rs` (`main_loop`, `refresh_snapshot`),
`crates/roko-cli/src/tui/state/snapshot.rs` (`update_from_snapshot`, `apply_learning_files`),
`crates/roko-cli/src/tui/mod.rs` (the module doc).

## Current state

Done on branch work/refactor-tui2 (refactor round 2026-12-09, RF3):

- The StateHub is the only source of run state: `App.state_hub` is not optional (a headless capture gets an
  in-process hub holding its snapshot), and `snapshot_rx` and `state_events` are always there. Standalone = an
  in-process hub seeded once and fed by the one `EventLogFollower`; connected = the caller's hub.
- Deleted: `tick_snapshot`, the legacy-fallback branch, the health-fallback redraw and `RenderDirty::FORCED_HEALTH`,
  the disk run-state reload in `refresh_snapshot`, `reapply_hub_snapshot`, `replay_disk_snapshots`.
- `DashboardData` is kept for what the hub does not carry: a standalone `r` loads it and applies only
  `TuiState::apply_learning_files` (learning files, the signal log's alerts and verdict rows, budget config). The App
  no longer reads run state from it (agent stream ids, the task modal's agents, the output panel's line count).
- tui/mod.rs documents the data paths, with the side channels (git, sys metrics, verdicts, topology, websockets) as
  "decoration, never run state".

## Plan

Done as above. Left for later: `TuiState::update_from_snapshot`'s run-state half survives only for states built
without a hub (`TuiState::from_dashboard_data`, the widget tests' fixture builder); find-91587a step 3 removes it with
those fixtures moved to hub snapshots.

## Done when

The verify passes: none of the deleted names is left in `crates/roko-cli/src`, tui/mod.rs carries the data-path doc,
and `standalone_refresh_takes_run_state_from_the_hub_alone` (a refresh loads the config but not a run the hub has not
heard of) passes with the rest of `tui::app`.

## Notes

Related: gap-666a64 (parked, the broad version; not un-parked), find-340add and find-d9c4ee (done in the same round),
find-91587a.
