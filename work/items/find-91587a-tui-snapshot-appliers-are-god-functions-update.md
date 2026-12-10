+++
id = "find-91587a"
kind = "finding"
title = "TUI snapshot appliers are god functions: update_from_dashboard_snapshot (about 800 lines) and update_from_snapshot (about 440) should be split per concern"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-cli/tui"]
created = 2026-12-09
updated = 2026-12-11
last_verified = 2026-12-10
source = "audit cli-tui TUI-14 part 2 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD3 (tui)"
anchors = ["crates/roko-cli/src/tui/state/snapshot.rs::TuiState::update_from_dashboard_snapshot", "crates/roko-cli/src/tui/state/snapshot.rs::TuiState::update_from_snapshot"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "python3 -c \"import re,sys; L=open('crates/roko-cli/src/tui/state/snapshot.rs').read().split(chr(10)); s=[i for i,l in enumerate(L) if re.match(r'    pub(\\(crate\\))? fn update_from_dashboard_snapshot', l)][0]; e=next(j for j in range(s+1,len(L)) if L[j]=='    }'); sys.exit(0 if e-s<200 else 1)\" && cargo test -p roko-cli --lib tui::state"
+++

## Problem

The TUI's two snapshot appliers are god functions: `TuiState::update_from_dashboard_snapshot` (about 800 lines, the hub
snapshot) and `TuiState::update_from_snapshot` (about 440 lines, the disk-loaded `DashboardData`) in
`crates/roko-cli/src/tui/state/snapshot.rs`. They overlap (both write plans, agents, gates and the SPENT/token totals;
see TUI-06) and are among the most-edited functions in the TUI.

## Why it matters

Audit finding TUI-14, part 2 (tmp/refactor-2026-12-09/audit/cli-tui.md); part 1 (`dispatch_action`) is done.

## Where

`crates/roko-cli/src/tui/state/snapshot.rs::TuiState::update_from_dashboard_snapshot`,
`crates/roko-cli/src/tui/state/snapshot.rs::TuiState::update_from_snapshot`.

## Current state

Not started.

## Plan

1. Split `update_from_dashboard_snapshot` into `apply_plans`, `apply_agents`, `apply_gates`, `apply_costs` and
   `apply_output` over the same snapshot, keeping the order they run in (later steps read fields earlier ones wrote,
   e.g. the token aggregation reads `self.agents`), each with a doc comment naming the TuiState fields it owns.
2. Characterize first where coverage is thin: `state/tests.rs` already drives both appliers; add a test per step that
   applies a snapshot and checks the fields that step owns, before moving code.
3. `update_from_snapshot` and dashboard.rs's `&Value` run-state parsers go away with TUI-03 (one state path, which
   waits for Will's decision on gap-666a64); until then split it the same way only if it keeps growing.

## Done when

No function over 200 lines in `crates/roko-cli/src/tui/state/`; `cargo test -p roko-cli --lib tui::state` passes
unchanged.

## Notes

Do it together with, or after, TUI-06 (one writer for SPENT and tokens), which changes the cost block.

- 2026-12-11 (refactor round 2026-12-09, RF3): not started; TUI-03 (find-f5669e) and TUI-06 (bug-81bde3) are done, so
  nothing blocks it. The interactive TUI no longer calls `update_from_snapshot`: a standalone refresh applies only
  `TuiState::apply_learning_files` (split out of it), and its run-state half is left only for states built without a
  hub, through `TuiState::from_dashboard_data`, which about 25 widget and state tests use as a fixture builder (step 3:
  move those fixtures to hub snapshots, then delete the run-state half). The SPENT writer is now
  `snap.run_spent_usd()` (gap-ae2586).
