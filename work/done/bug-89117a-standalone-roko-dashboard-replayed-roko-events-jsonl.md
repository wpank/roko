+++
id = "bug-89117a"
kind = "bug"
title = "Standalone roko dashboard replayed .roko/events.jsonl from byte 0 on its first filesystem event, doubling SPENT, tokens, gate counts and episodes"
status = "done"
triage = "verified"
severity = "p1"
goal = "core"
size = "M"
subsystem = ["roko-cli/tui"]
created = 2026-12-09
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "c4dcc499c"
source = "audit cli-tui TUI-01 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD3 (tui)"
anchors = ["crates/roko-cli/src/tui/event_log_follow.rs::EventLogFollower", "crates/roko-cli/src/tui/app/mod.rs::App::new_with_page", "crates/roko-cli/src/tui/app/channels.rs::App::drain_background_channels"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn standalone_dashboard_applies_each_logged_event_once' crates/roko-cli/src/tui && grep -rqw 'fn standalone_dashboard_follows_a_compacted_or_rotated_log' crates/roko-cli/src/tui && ! grep -q 'last_events_offset' crates/roko-cli/src/tui/app/mod.rs && cargo test -p roko-cli --lib tui::app::tests::standalone_dashboard"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:33:17Z"
commit = "c4dcc499c"
forced = false
evidence = "c4dcc499c on work/refactor-tui. EventLogFollower (crates/roko-cli/src/tui/event_log_follow.rs) is the one reader of .roko/events.jsonl for a standalone dashboard: it folds the log in once when the dashboard opens, then each refresh applies only complete lines appended since, and a compacted or rotated log is found again by its last 16 lines; last_events_offset and the hand-rolled seek code are gone. Red first: after one refresh standalone_dashboard_applies_each_logged_event_once read (2.0, 2, 2) for spend, gates passed and episodes instead of (1.0, 1, 1); the half-written-line test read (0.0, 0, 0); the compacted-or-rotated test read (4.0, 3, 3) instead of (3.0, 2, 2). All three pass, with the 701 tests of cargo test -p roko-cli --lib tui::; clippy -p roko-cli clean."
+++

## Problem

`roko dashboard` with no hub socket builds an in-process StateHub: `App::new_with_page` bootstrapped it from the
workspace and replayed all of `.roko/events.jsonl` into it (`replay_log_into_snapshot`). The App then kept its own
byte offset for following the log, `last_events_offset`, which started at 0. On the first filesystem event under
`.roko/` (any write, the TUI's own log included) `drain_background_channels` read the log from that offset, byte 0,
and applied every line again through `replay_events_from_reader`. Applying an event adds to the snapshot's totals
(`EfficiencyEvent` cost and tokens, `GateResult` pass/fail counts, `EpisodeRecorded`), so SPENT, tokens, gate
counts and episodes doubled within a second of opening the dashboard.

The same block had three more defects: the offset was set to the file length read before the read, so bytes
appended in between were applied twice; a half-written last line failed to parse, was skipped, and the offset moved
past it, so that event was lost for good; and when the log shrank or was replaced (serve's hub compacts it to its
newest half in a new file; a lifecycle rotation renames it away) the dashboard stopped following it, then applied
the new file from the old offset.

## Why it matters

The standalone dashboard's spend, tokens and gate counts read 2x on exactly the numbers design-system §4.8 says
must read the same on every surface. Audit finding TUI-01 (tmp/refactor-2026-12-09/audit/cli-tui.md).

## Where

- `crates/roko-cli/src/tui/event_log_follow.rs::EventLogFollower`: the one reader of the log for a standalone
  dashboard: the initial fold-in and every later read.
- `crates/roko-cli/src/tui/app/mod.rs::App::new_with_page`: starts it; `App.event_log` holds it (`None` for a TUI
  connected to its caller's hub).
- `crates/roko-cli/src/tui/app/channels.rs::App::drain_background_channels` and
  `crates/roko-cli/src/tui/app/event_loop.rs::App::refresh_snapshot`: call `follow`.

## Current state

Fixed: `EventLogFollower::start` folds the log in once (passing over its lines when the bootstrap came from
`state-snapshot.json`, the rule `replay_log_into_snapshot` kept) and remembers where it stopped and the last 16
lines it read. `follow` reads only complete lines from there, so a line being written is read whole later. Before
reading on it checks that the last line it read still ends at its offset; when not, the file was replaced or
rewritten, and it finds its place again by the last lines it read (a compacted file keeps them; a rotated one does
not, so it is read from its start). The hand-rolled offset code and `last_events_offset` are gone, and `App::new` is
`new_with_page(root, None)` instead of a copy of it.

## Plan

Done as above. Not done here: roko-runtime's `StateHub::replay_log_into_snapshot` (and the already unused
`ingest_log`/`replay_from_log`) have no caller left; they are roko-runtime's to delete.

## Done when

The three `standalone_dashboard_*` tests in `crates/roko-cli/src/tui/app/tests.rs` pass: a refresh applies nothing
twice, an appended run counts once, a half-written line is applied once it is whole, and a compacted or rotated log
is followed without double counting; the verify passes.

## Notes

TUI-03 (one state path for the TUI, gap-666a64's narrow scope) waits for Will's decision; this follower is the
"one LogFollower" its proposal names, so it makes that change smaller, not harder.
