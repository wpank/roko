+++
id = "bug-81bde3"
kind = "bug"
title = "TUI header SPENT and token totals had two writers that took turns: the all-time efficiency.jsonl sum and the hub's total, neither the run's spend"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-cli/tui"]
created = 2026-12-09
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "a78ffd0ff"
source = "audit cli-tui TUI-06 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD3 (tui)"
anchors = ["crates/roko-cli/src/tui/state/snapshot.rs::TuiState::update_from_dashboard_snapshot", "crates/roko-cli/src/tui/state/snapshot.rs::TuiState::update_from_snapshot"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["gap-ae2586"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'self.cost_dollars = data.efficiency.total_cost_usd' crates/roko-cli/src/tui/state/snapshot.rs && grep -rqw 'fn spent_is_the_shown_runs_spend_and_only_the_hub_writes_it' crates/roko-cli/src/tui && cargo test -p roko-cli --lib spent_is_the_shown_runs_spend_and_only_the_hub_writes_it"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T00:29:58Z"
commit = "a78ffd0ff"
forced = false
evidence = "a78ffd0ff on work/refactor-tui. The hub snapshot is the one writer of the TUI header SPENT: cost_dollars is run_spent_usd, the spend of the snapshot plan set plans (reset by each new plan set), and update_from_snapshot no longer writes the all-time efficiency.jsonl sum or token totals; $0 reads $0. Running tries live call cost and resume carried spend are filed for roko-core as gap-ae2586. Red first: spent_is_the_shown_runs_spend_and_only_the_hub_writes_it read 9.0 after a disk load; it passes with the 698 tests of cargo test -p roko-cli --lib tui::."
+++

## Problem

Two writers took turns on the TUI header's SPENT and token totals. `TuiState::update_from_snapshot(&DashboardData)`
set `cost_dollars = data.efficiency.total_cost_usd` (the sum of every row of `.roko/learn/efficiency.jsonl`, every
run ever) and the tokens from the same all-time summary; `update_from_dashboard_snapshot` set `cost_dollars` from the
hub's `stats.cost_usd_total`, but only when it was above zero. Which one showed depended on which ran last: after `r`
the all-time figure, kept while the hub reported $0, then the hub's on its next costed snapshot. Neither was the run's
spend: in a standalone dashboard the hub's total is seeded with the same all-time sum (`bootstrap_efficiency_stats`)
plus every logged cost row.

## Why it matters

SPENT must mean one thing on every surface: what the run being shown has spent (design system §4.8). Audit finding
TUI-06 (tmp/refactor-2026-12-09/audit/cli-tui.md).

## Where

`crates/roko-cli/src/tui/state/snapshot.rs::run_spent_usd` and `TuiState::update_from_dashboard_snapshot` (the one
writer); `TuiState::update_from_snapshot` no longer writes them.

## Current state

Done: the hub snapshot is the one writer of `cost_dollars` (and of the token totals, already summed from its agents);
`cost_dollars` is the run's spend, the plan set's plans' `cost_usd` (settled tries and side calls, reset by each new
plan set), and $0 reads $0. A running try's live call cost and a resume's carried spend are not in the snapshot yet:
gap-ae2586.

## Plan

Done as above; the live and carried parts are gap-ae2586 (roko-core).

## Done when

`spent_is_the_shown_runs_spend_and_only_the_hub_writes_it` passes; the verify passes.

## Notes

None.
