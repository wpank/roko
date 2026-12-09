+++
id = "find-a47aa6"
kind = "finding"
title = "Dead async TUI event loop: event_loop::run, refresh_snapshot_async and the async VerdictsAggregator twins duplicated the sync loop every caller uses"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-cli/tui"]
created = 2026-12-09
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "a87ffcd31"
source = "audit cli-tui TUI-07 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD3 (tui)"
anchors = ["crates/roko-cli/src/tui/app/event_loop.rs::App::main_loop", "crates/roko-cli/src/tui/verdicts.rs::VerdictsAggregator"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'refresh_snapshot_async|open_blocking|tick_blocking|pub use event_loop::run' crates/roko-cli/src && ! grep -q 'async fn' crates/roko-cli/src/tui/app/event_loop.rs && cargo test -p roko-cli --lib tui::verdicts"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:50:13Z"
commit = "35f1f4803"
forced = false
evidence = "35f1f4803 on work/refactor-tui deletes the async event loop (event_loop::run and its tui::app::run re-export), refresh_snapshot_async, the async verdict-aggregator twins and the async VerdictsAggregator::open/tick; the blocking pair takes the plain names, and main_loop takes its tick from current_tick_duration. cargo check -p roko-cli --tests is clean, and cargo test -p roko-cli --lib tui::verdicts tui::app::tests::tui_event_loop passes (11 tests)."
+++

## Problem

`tui/app/event_loop.rs` had a second, async event loop, `pub async fn run(terminal, app)`, re-exported as
`tui::app::run`, with an async twin of `refresh_snapshot` (`refresh_snapshot_async`) and async twins of the verdict
aggregator calls; `tui/verdicts.rs` carried async `open`/`tick` beside `open_blocking`/`tick_blocking`. Nothing called
the async loop: every caller (`roko dashboard`, `roko plan run --tui`, serve follow) uses `App::run`/`run_to_exit`,
which drive the sync `main_loop`. The two loops had drifted: the async one never drained the background channels,
never expired notifications and had no shutdown check. Comments in the App constructor still said the verdicts
aggregator was "populated on the first async tick".

## Why it matters

About 150 lines that looked like a supported entry point, so a reader fixing a loop bug had to decide which loop was
real, and `VerdictsAggregator` carried two I/O stacks. Audit finding TUI-07 (tmp/refactor-2026-12-09/audit/cli-tui.md).

## Where

`crates/roko-cli/src/tui/app/event_loop.rs`, `crates/roko-cli/src/tui/app/mod.rs`, `crates/roko-cli/src/tui/verdicts.rs`.

## Current state

Done: the async loop, its refresh and aggregator twins, the re-export and the async `VerdictsAggregator::open`/`tick`
are deleted; the blocking pair now has the plain names, `reseed_verdicts_aggregator` and
`refresh_verdicts_from_aggregator` likewise; the aggregator's test runs without a Tokio test runtime; the stale
comments are corrected.

## Plan

Done as above.

## Done when

No async loop or async aggregator twin remains and roko-cli builds; the verify passes.

## Notes

None.
