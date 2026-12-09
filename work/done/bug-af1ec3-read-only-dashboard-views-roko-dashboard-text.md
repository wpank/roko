+++
id = "bug-af1ec3"
kind = "bug"
title = "Read-only dashboard views (roko dashboard, --text, roko show) wrote .roko/state/dashboard-gen.json for a generation number nothing read"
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
source = "audit cli-tui TUI-05 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD3 (tui)"
anchors = ["crates/roko-cli/src/tui/dashboard.rs::DashboardData::load_best_effort", "crates/roko-cli/src/tui/app/mod.rs::App"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-cli/src/tui/dashboard_gen.rs && ! grep -rqE 'last_data_gen|DurableDashboardGenerationCounter|dashboard-gen\\.json' crates/roko-cli/src && grep -rqw 'fn loading_dashboard_data_writes_nothing_under_roko' crates/roko-cli/src && cargo test -p roko-cli --lib loading_dashboard_data_writes_nothing_under_roko"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:50:15Z"
commit = "a87ffcd31"
forced = false
evidence = "a87ffcd31 on work/refactor-tui deletes tui/dashboard_gen.rs, the process-global counter registry, next_dashboard_data_generation, DashboardDataStamps, App.last_data_gen and the re-exports, so DashboardData::load_best_effort no longer writes .roko/state/dashboard-gen.json; generation stays an in-memory counter tick bumps. loading_dashboard_data_writes_nothing_under_roko (a load and a tick leave every file under .roko as it was, but the appended efficiency row) passes with dashboard_data_tick_updates_* in cargo test -p roko-cli --lib."
+++

## Problem

Every `DashboardData::load_best_effort` (the standalone TUI's refresh, `roko dashboard --text`, `roko show`) called
`next_dashboard_data_generation`, which loaded a per-root `DurableDashboardGenerationCounter` into a process-global
`OnceLock<Mutex<HashMap>>` and, when the input fingerprint changed, wrote `.roko/state/dashboard-gen.json.tmp` and
renamed it over `.roko/state/dashboard-gen.json` (errors dropped). The only production reader of
`DashboardData.generation` was `App.last_data_gen`, which was assigned in four places and never compared.

## Why it matters

A view that should only read mutated workspace state (the class of bug-399240), raced with other dashboards on one
file, woke the TUI's own `.roko/state` watcher, and kept a global mutable registry and about 200 lines for a value
nothing used. Audit finding TUI-05 (tmp/refactor-2026-12-09/audit/cli-tui.md).

## Where

`crates/roko-cli/src/tui/dashboard.rs::DashboardData::load_best_effort`, the deleted `tui/dashboard_gen.rs`,
`crates/roko-cli/src/tui/app/mod.rs` (`last_data_gen`), `crates/roko-cli/src/tui/mod.rs` (re-exports).

## Current state

Done: `dashboard_gen.rs`, the registry, `next_dashboard_data_generation`, `DashboardDataStamps` and its fingerprint,
`App.last_data_gen` and the re-exports are deleted. `DashboardData.generation` stays as an in-memory counter that
`tick` bumps (its test still covers that); a load starts it at 0. Old workspaces keep a stale `dashboard-gen.json`
that nothing reads.

## Plan

Done as above.

## Done when

`loading_dashboard_data_writes_nothing_under_roko` passes (a load and a tick leave every file under `.roko/` as it
was, but for the appended efficiency row) and nothing names the counter; the verify passes.

## Notes

None.
