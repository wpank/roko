+++
id = "gap-ae2586"
kind = "gap"
title = "The hub's DashboardSnapshot keeps no running try's call cost or resume's carried spend, so its readers cannot show SPENT as design system 4.8 defines it"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-core/dashboard_snapshot"]
created = 2026-12-09
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "06394e699"
source = "refactor round 2026-12-09, RD3 (tui) while fixing TUI-06"
discovered_from = "agent:refactor-2026-12-09 RD3 (tui)"
anchors = ["crates/roko-core/src/dashboard_snapshot.rs::DashboardSnapshot::apply_with_ts", "crates/roko-cli/src/tui/state/snapshot.rs::TuiState::update_from_dashboard_snapshot"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'fn run_spent_usd' crates/roko-core/src/dashboard_snapshot.rs && grep -q 'live_tries' crates/roko-core/src/dashboard_snapshot.rs && cargo test -p roko-core --lib run_spent"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T22:35:20Z"
commit = "06394e699"
forced = false
evidence = "The hub snapshot keeps carried_usd and live_tries per plan (roko serve run-summary rule: a try leaves at its cost row or attempt_settled, a refused call counts once); PlanDisplayState::spent_usd and DashboardSnapshot::run_spent_usd give SPENT and the TUI header reads run_spent_usd (crates/roko-core/src/dashboard_snapshot.rs, crates/roko-cli/src/tui/state/snapshot.rs). Red first: the four run_spent tests failed on the old reducer; they pass with the 46 dashboard_snapshot tests; portal_wire passes with its golden files unchanged; roko-serve the_hub_snapshot_spends_what_the_run_summary_does folds one run through both and reads 1.1875; roko-cli spent_counts_a_running_tries_calls_and_a_resumes_carried_spend passes."
+++

## Problem

Design system §4.8 defines SPENT as each settled try's cost plus each running try's latest
`call_cost.attempt_cost_usd`, plus `budget_carried` on a resume. roko serve's run summary and the portal compute it
from a run's events. The hub's `DashboardSnapshot` cannot: its reducer ignores `CallCost`
(`DashboardEvent::AttemptMerged { .. } | DashboardEvent::CallCost { .. } => {}`) and only logs `BudgetCarried`, so a
reader of the snapshot (the TUI header since TUI-06, `roko dashboard`, any hub client) sees a try's spend only once
its `cost_usd` efficiency row arrives, and a resumed run without what its earlier parts spent.

## Why it matters

SPENT must read the same on every surface (design system §4.8). The TUI now shows the run's settled spend from the
snapshot, its one writer (audit finding TUI-06); during a long try it lags the portal by the try's calls so far.

## Where

`crates/roko-core/src/dashboard_snapshot.rs`: `PlanState`, `DashboardSnapshot::apply_with_ts` (the `CallCost`,
`EfficiencyEvent` cost rows, `AttemptSettled`, `BudgetCarried` and `PlanSetLoaded` arms);
`crates/roko-cli/src/tui/state/snapshot.rs::run_spent_usd` (the TUI reader).

## Current state

The TUI's `run_spent_usd` sums the plan set's `PlanState.cost_usd` (settled tries and side calls). Nothing in the
snapshot holds live call cost or carried spend.

## Plan

1. `PlanState` gains `carried_usd: f64` (set by `BudgetCarried`) and `live_tries: BTreeMap<String, f64>`
   (`"<task>/<attempt>"` -> the latest `attempt_cost_usd` from `CallCost`, kept as the max).
2. A try's entry goes when its `cost_usd` efficiency row (which names the attempt) or its `attempt_settled` arrives,
   the same swap serve's run summary makes (bug-80c642), so a settling try counts once.
3. `PlanSetLoaded` resets both, as it resets `cost_usd`.
4. `PlanState::spent_usd()` = `carried_usd + cost_usd + live_tries` sum, and `DashboardSnapshot::run_spent_usd()`
   over the plan set; the TUI's `run_spent_usd` calls it.
5. Tests: a try's calls show while it runs, its row replaces them without double counting, a resume carries.

## Done when

The snapshot's run spend equals serve's `metrics.cost_usd` for the same events (one fixture through both), and the
TUI header reads it; the verify passes.

## Notes

roko-core's dashboard_snapshot.rs is CORE-10's (moving it out of the kernel, splitting the reducer): coordinate.
