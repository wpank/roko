+++
id = "bug-0726e2"
kind = "bug"
title = "roko dashboard --page opened the default tab on a terminal: the App kept vestigial legacy page state and rebuilt a full DashboardScaffold on every refresh"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-cli/tui"]
created = 2026-12-09
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "06a38f10e"
source = "audit cli-tui TUI-11 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD3 (tui)"
anchors = ["crates/roko-cli/src/tui/app/mod.rs::tab_for_page", "crates/roko-cli/src/tui/app/mod.rs::App::open_page", "crates/roko-cli/src/tui/app/event_loop.rs::App::refresh_snapshot"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'current_page|signal_selection|gate_failure_selection|tab_to_page' crates/roko-cli/src/tui/app && grep -rqw 'fn app_says_how_to_print_a_page_with_no_tab' crates/roko-cli/src/tui && cargo test -p roko-cli --lib -- tui::app::tests::app_starts_on_requested_page tui::app::tests::app_says_how_to_print_a_page_with_no_tab"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T00:03:01Z"
commit = "06a38f10e"
forced = false
evidence = "06a38f10e on work/refactor-tui. tab_for_page and App::open_page make roko dashboard --page open the tab that shows the page (as SwitchTab does), standalone or connected; a page only the text view prints opens the default tab with a toast naming roko dashboard --text --page <slug>. current_page, scaffold, scroll_offset, signal_selection, gate_failure_selection, tab_to_page, pages(), the clamps and the App scaffold builds are deleted. Red first: app_starts_on_requested_page read Dashboard for plan-view and app_says_how_to_print_a_page_with_no_tab found no hint; both pass with the 697 tests of cargo test -p roko-cli --lib tui::."
+++

## Problem

`roko dashboard --page plan-view` on a terminal opened the default tab: the interactive App only stored the page in a
vestigial `DashboardScaffold` (`scaffold.set_active_page`, `current_page`), and nothing set `tui_state.active_tab`
from it. The App also kept `scroll_offset`, `signal_selection` and `gate_failure_selection` for legacy pages it never
draws (only assignments, clamps and the Debug impl read them), synced `current_page` from every tab switch through
`tab_to_page`, and rebuilt the scaffold on every full refresh: `DashboardScaffold::new_in` loads a whole
`TuiDashboardModel`, building a throwaway Tokio runtime (and an OS thread when called inside one), just so
`pages().scaffold(self.current_page)` could clamp a page id nothing rendered. The constructor built one too.

## Why it matters

A documented flag did nothing; every `r` (and every App start) paid a second full workspace load; five fields made
readers think there were two navigation models. Audit finding TUI-11 (tmp/refactor-2026-12-09/audit/cli-tui.md).

## Where

`crates/roko-cli/src/tui/app/mod.rs::tab_for_page` and `App::open_page` (the page-to-tab map),
`App::new_connected_with_state_hub` (applies `--page`), `crates/roko-cli/src/tui/app/event_loop.rs::App::refresh_snapshot`,
`crates/roko-cli/src/tui/app/actions.rs` (`SwitchTab`, `ToggleAgentTopology`).

## Current state

Done: `--page` opens the tab that shows the page (health -> Dashboard, plan-view -> Plans, agent-status -> Agents,
log-view -> Logs, config-view -> Config, signals -> Inspect, learning -> Learning, provider-health -> Providers), as a
`SwitchTab` would; a page only the text view prints (trends, correlations, gate-results, parameters, experiments,
optimizer, model-comparison, dreams) opens the default tab with a toast saying
`roko dashboard --text --page <slug>` prints it. The five fields, `tab_to_page`, `pages()`, both clamps,
`current_page()`/`active_page()` and the scaffold builds in the App are deleted. `DashboardScaffold` now serves the
text view only (gap-339445).

## Plan

Done as above.

## Done when

`app_starts_on_requested_page` and `app_says_how_to_print_a_page_with_no_tab` pass; the verify passes.

## Notes

None.
