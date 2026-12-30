+++
id = "find-089c1b"
kind = "finding"
title = "Ten crates kept the public items round 3's orphans audit found no Rust line using (ORPH-20/21, Appendix A)"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-core", "roko-fs", "roko-compose", "roko-gate", "roko-graph", "roko-std", "roko-runtime", "roko-execution", "agent-relay"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "audit orphans ORPH-20/ORPH-21 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-21"
anchors = ["crates/roko-core/src/prediction.rs", "crates/roko-core/src/defaults.rs", "crates/roko-compose/src/role_prompts.rs", "crates/roko-runtime/src/state_hub.rs", "crates/roko-graph/src/control.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqwE 'DEFAULT_MAX_MERGE_RETRIES|PheromoneFieldSummary|KindRegistry|resolve_from_gate_verdict|records_from_parsed_review_verdict|COGNITIVE_LOOP_ALIASES|MachineLifecycleState|ObservabilityHealth|ActiveInferenceScorer|compose_build_with_budget_and_section_effectiveness|has_warnings_or_errors|acknowledged_cursor|resolve_latest|put_sync|restart_wave|into_node_failed|with_gate_feedback_text|enable_event_log' crates apps --include='*.rs' && cargo check -p roko-core -p roko-fs -p roko-compose -p roko-gate -p roko-graph -p roko-std -p roko-runtime -p roko-execution -p agent-relay"
+++

## Problem

Round 3's orphans audit (`tmp/refactor-2026-12-09/r3/audit/orphans.md`, ORPH-20 and ORPH-21, Appendix A) lists
public items that no Rust line references except their own definition. 153 of its rows sit in roko-core, roko-fs,
roko-compose, roko-gate, roko-graph, roko-std, roko-runtime, roko-execution, roko-lang-rust and apps/agent-relay.
rustc's dead-code lint never fires on a reachable `pub` item, so they stay green in CI with no caller.

## Why it matters

They make the kernel and the library crates read as larger and more wired than they are (CLAUDE.md rule 2,
"built but never connected"), and some outlived the callers rounds 1 and 2 deleted (the rows marked `R`).

## Where

The appendix rows for those crates (`name:line` at e72ef7feb), their `pub use` re-exports, and the docs/v3 pages and
crate READMEs that name them.

## Current state

Round 3 deleted whole modules after the audit, so some rows are gone already. Each remaining row is re-checked at
current main with `rg -n '\b<name>\b' crates/ apps/ tests/ chain/ demo/ fuzz/ benchmarks/ -g '!target'`, minding
serde, clap, string-registered routes, macros, trait impls, `cfg(feature)` code (parked features stay), doc links and
re-exports.

## Plan

1. Delete every row still dead, one commit per crate, with its re-exports and docs mentions.
2. Rerun the audit's scan after each crate and delete the next layer: items whose only users were deleted rows.
3. Keep rows a held item plans to use, rows an external contract needs, and test-only items (Appendix B is out of
   scope); skip files other round-4 workers edit (`crates/roko-core/src/io.rs` and the writers bug-8c6119 names;
   roko-gate's audit check cost rows).

## Done when

The `[[verify]]` passes: none of the rows' distinctive names is left in Rust code, and the crates build.

## Notes

Worked on branch `work/r4-dead-pub-a` (refactor round 4). Other dead items found on the way that are not
Appendix A rows are filed separately.
