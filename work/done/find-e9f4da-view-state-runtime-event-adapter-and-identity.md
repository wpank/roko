+++
id = "find-e9f4da"
kind = "finding"
title = "view_state, runtime_event_adapter and identity_map (about 2,300 lines with their parity test) have no production caller"
status = "done"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "a0d1a72fc"
source = "tmp/refactor-2026-12-09/audit/cli-exec.md#EXEC-11"
anchors = ["crates/roko-cli/src/graph_execution/mod.rs", "crates/roko-cli/src/graph_execution/view_state.rs", "crates/roko-cli/src/graph_execution/runtime_event_adapter.rs", "crates/roko-cli/src/graph_execution/identity_map.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-cli/src/graph_execution/view_state.rs && test ! -e crates/roko-cli/tests/side_effect_parity.rs && ! grep -rqE 'GraphViewState|GraphRuntimeEventAdapter|GraphIdentityMap|HotGraphStatus|populate_dependencies' crates/ && cargo build -p roko-cli --tests"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:42:34Z"
commit = "a0d1a72fc"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "a0d1a72fc: deleted graph_execution/{view_state,runtime_event_adapter,identity_map}.rs, their mod.rs rows and re-exports, tests/side_effect_parity.rs and its fixture (2,472 lines). The symbol grep over crates/ and apps/ is empty; rcargo check -p roko-cli --tests clean"
+++

## Problem

`crates/roko-cli/src/graph_execution/view_state.rs` (663 lines), `runtime_event_adapter.rs` (1,092) and
`identity_map.rs` (227), with their `pub use` re-exports in `graph_execution/mod.rs`, have no production caller. The
only user outside the three files is `crates/roko-cli/tests/side_effect_parity.rs` (#259), whose fixture is
`tests/fixtures/engine_convergence/side_effect_parity/fixtures.json`. The module table in mod.rs calls view_state the
"TUI/HTTP graph status projection" and the adapter "Graph event to canonical runtime event conversion", but the TUI and
serve read the StateHub `DashboardEvent` stream and the run view (`run_view.rs`). The adapter's last production use went
in f760dd380 (2026-09-04, "remove 6,530 lines of dead code"), which left the adapter and its projector behind.

## Why it matters

About 2,300 lines (with the 300-line parity test and its fixture) that read as the live architecture mislead anyone
documenting or changing how run state reaches the TUI and serve. Audit finding EXEC-11.

## Where

`crates/roko-cli/src/graph_execution/{view_state,runtime_event_adapter,identity_map}.rs`, `graph_execution/mod.rs`,
`crates/roko-cli/tests/side_effect_parity.rs`, `crates/roko-cli/tests/fixtures/engine_convergence/side_effect_parity/`.

## Current state

Re-verified 2026-12-09 against c6b119f4e: `rg 'view_state::|runtime_event_adapter::|identity_map::|GraphViewState\b|
GraphNodeRow|GraphNodeStatus|GraphRuntimeEventAdapter|GraphIdentityMap|GraphViewStateProjector|SharedGraphViewState|
HotGraphStatus|populate_dependencies|GraphStatusSummary'` over crates/, apps/, docs/ and tools/ finds only the three
modules, mod.rs and the parity test. Deleted on branch work/refactor-exec.

## Plan

Done. The "replay causes no duplicate side effects" property the parity test claimed is held by roko-graph's
ActivityReplayer (the real replay path) and its own tests.

## Done when

The symbol grep finds nothing and `cargo test -p roko-cli` builds and passes.

## Notes

The types were `pub` in roko_cli's lib, but no other crate or app imports them.
