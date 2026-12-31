+++
id = "find-1a0e9b"
kind = "finding"
title = "Six library crates still hold unused public items that round 3's orphans appendix does not list"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-core", "roko-compose", "roko-graph", "roko-runtime", "roko-fs", "roko-gate"]
created = 2026-12-30
updated = 2026-12-31
last_verified = 2026-12-31
last_verified_rev = "977ffa75b"
source = "found while doing find-089c1b (refactor round 4, 2026-12-30)"
discovered_from = "item:find-089c1b"
anchors = ["crates/roko-core/src/config/cache.rs::new_static", "crates/roko-core/src/job.rs::JobType", "crates/roko-graph/src/workspace.rs::total_lease_count", "crates/roko-runtime/src/lifecycle.rs::HealthProbeConfig", "crates/roko-compose/src/attention.rs::ModelAttentionCurves", "crates/roko-gate/src/benchmark_gate.rs"]
links = { depends_on = [], blocks = [], related = ["find-089c1b"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqwE 'new_static|try_reload|total_lease_count|with_base_branch|JobPriority|UnavailableTrigger|ModelAttentionCurves|HealthProbeConfig' crates --include='*.rs' && cargo check -p roko-core -p roko-compose -p roko-graph -p roko-runtime"

[closed]
at = 2026-12-31
at_ts = "2026-12-30T23:03:53Z"
commit = "977ffa75b"
forced = false
evidence = "6 commits on work/r4-dead-code-2, one per crate, Rust -956/+41 and docs -113/+54: e846a1e06 roko-core (ConfigCache::new_static, ConfigSection::as_key, try_reload with try_reload_with, JobType, JobPriority, UnavailableTrigger, NoOpAffectPolicy), 0d46d4e7c roko-graph (in-memory provider with_base_branch and total_lease_count; the test-only AgentCellConfig and ComposeCellConfig from_node_config), 456d4fe88 roko-runtime (HealthProbeConfig with the ProbeSpec and ProbeHandler only it held), f5e9b75e2 roko-fs (test-only RetentionPolicy, SinkTelemetry, SinkTelemetrySnapshot), 29a61d75d roko-compose (ModelAttentionCurves, the PositionAttentionModel only it held, test-only placement_adjusted_score; dynamic_placement stays), 977ffa75b roko-gate (BenchmarkRegressionGate bench_args and baseline_dir with the Verify path that was their only reader and that nothing ran; judge_output, the one production use, unchanged). Each re-checked at 9d6877e56 with rg over crates apps tests chain demo fuzz benchmarks, type-aware for the masked ones. Kept on purpose, test-only, as the lead asked for a path a learning or event item may want: core_event_to_dashboard_events and SystemPromptBuilder::with_section_effectiveness (noted on the item). Docs fixed: 21-CONFIG and the hot-reload depth page, 14-FEEDS-RECIPES and the feed-sources page, 06-COMPOSITION and the lost-in-the-middle page, roko-compose README. Checks on the branch tip: verify static part passes; rcargo check --workspace --all-targets 0 warnings; tests roko-core 2036, roko-graph 551, roko-runtime 183, roko-fs 161, roko-compose 154, roko-gate 615, roko-cli 4416 passed, 0 failed; clippy --workspace --no-deps -D warnings clean; nightly fmt; work.py check 0 problems. Filed find-8d08f1 (AgentCell and ComposeCell are test-only)."
+++

## Problem

find-089c1b deleted round 3's Appendix A rows in roko-core, roko-fs, roko-compose, roko-gate, roko-graph, roko-std,
roko-runtime, roko-execution and agent-relay, and the items only those rows used. Rerunning the audit's scan on the
way found more unused code in the same crates that the appendix does not list, because the audit's token-level method
counts an `impl X` header or a same-named type in another crate as a use, or because the item lost its last caller
after the audit (e72ef7feb):

- **No reference on any Rust line** (the audit's own "dead" class, at b983bde81, not in Appendix A):
  `crates/roko-core/src/config/cache.rs` `new_static` (a doc link names it); `config/hot_reload.rs` `as_key` and
  `try_reload` (a doc link names it); `crates/roko-graph/src/workspace.rs` `with_base_branch`,
  `total_lease_count`. (roko-core's `immune.rs` calibration and memory methods and `config/schema.rs`'s
  `synthesize_standard_providers` are dead too, but kept on purpose behind `allow(dead_code)` with a reason.)
- **Used only by their own `impl` blocks** (no constructor or other use): roko-core `job.rs` `JobType`, `JobPriority`;
  `feed_cell.rs` `UnavailableTrigger`; `foundation.rs` `NoOpAffectPolicy`; roko-compose `attention.rs`
  `ModelAttentionCurves`; roko-runtime `lifecycle.rs` `HealthProbeConfig`.
- **Fields nothing can set any more**: roko-gate `benchmark_gate.rs` `BenchmarkRegressionGate`'s `bench_args`
  and `baseline_dir` fields can no longer be set (their builders were rows), so they always hold their defaults;
  only `judge_output` has a production caller (roko-cli `bench_verify.rs`).
- **Test-only once the rows went** (out of scope for find-089c1b, which kept test-only items):
  roko-core `core_event::core_event_to_dashboard_events` (its production callers were roko-runtime's two
  `publish_core_event`, rows); roko-fs `RetentionPolicy`, `SinkTelemetry` and `SinkTelemetrySnapshot`
  (`ObservabilityHealth`, a row, was the only non-test holder of the first; the observability module doc still
  calls `RetentionPolicy` "shared by audit and traces"); roko-graph `AgentCellConfig::from_node_config` and
  `ComposeCellConfig::from_node_config` (their production callers were the `from_node` rows); roko-compose
  `SystemPromptBuilder::with_section_effectiveness` and the section-effectiveness adjustment behind it (the role
  spec's section-effectiveness builds were rows; the live section loop is roko-learn's `SectionBandit`).

## Why it matters

The same as ORPH-20/21: rustc never reports an unused `pub` item, and each of these reads as live API.

## Where

The files above. Parked code (cognitive-clock's heartbeat modules, channels' `reactive_agent.rs`, cross-cut-functors'
`natural_transforms.rs`) has more unused items; parked features stay (decision 9201), so they are not listed.

## Current state

Found by rerunning the round-3 audit's scan (`tmp/refactor-2026-12-09/r3/audit/orphans.md`, "Method") over the
whole repository at b983bde81, once as written and once without counting `impl` header lines, on branch
`work/r4-dead-pub-a`.

## Plan

1. Re-check each item at current main with `rg -n '\b<name>\b' crates/ apps/ tests/ chain/ -g '!target'`, and
   type-aware for the masked ones (who constructs the type, who calls the method on that type).
2. Delete the dead ones crate by crate, with their docs mentions. For the test-only ones, decide per item whether
   to delete it with its tests or wire it (the section-effectiveness path and the core-event mapping are the ones
   a learning or event item might want).
3. Leave `foundation.rs` until the round-4 worker editing it (work/r4-acp-pricing) has merged.

## Done when

The `[[verify]]` passes: the distinctive names are gone from Rust code, and the crates build.

## Notes

Filed from find-089c1b's work (refactor round 4, 2026-12-30).

2026-12-30 (work/r4-dead-code-2, round 4 wave 3): re-checked at 9d6877e56 with `rg -n '\b<name>\b'` over
crates, apps, tests, chain, demo, fuzz and benchmarks, type-aware for the masked ones, and deleted with their
re-exports, docs mentions and what only they used:

- roko-core: `ConfigCache::new_static` (its unwatched constructor is `#[cfg(test)]` now), `ConfigSection::as_key`,
  `try_reload` with the private `try_reload_with` and their two tests, `JobType`, `JobPriority`,
  `UnavailableTrigger`, `NoOpAffectPolicy` (work/r4-acp-pricing, which edited foundation.rs, is merged).
- roko-graph: the in-memory provider's `with_base_branch` and `total_lease_count`; the test-only
  `AgentCellConfig::from_node_config` and `ComposeCellConfig::from_node_config` with their tests.
- roko-runtime: `HealthProbeConfig`, and `ProbeSpec` and `ProbeHandler`, which only it held.
- roko-fs: the test-only `RetentionPolicy`, `SinkTelemetry` and `SinkTelemetrySnapshot` with their six tests.
- roko-compose: `ModelAttentionCurves`, the `PositionAttentionModel` only it held, and the test-only
  `placement_adjusted_score`; `attention.rs` keeps `dynamic_placement`, which prompt assembly runs.
- roko-gate: `BenchmarkRegressionGate`'s `bench_args` and `baseline_dir`, and with them the `Verify` path that was
  their only reader and that nothing ran (the gate is built only by roko-cli's `bench` verify step, which calls
  `judge_output`): the `Verify` and `Cell` impls, `run_cargo_bench`, `timeout_ms`, `with_timeout_ms`,
  `with_threshold_pct` (test-only) and `baseline_path`.

Kept on purpose, test-only (the lead's rule for this item: a test-only item a learning or event path might want
stays): roko-core `core_event::core_event_to_dashboard_events`, the core-event mapping, test-only since
roko-runtime's `publish_core_event` rows went; and roko-compose `SystemPromptBuilder::with_section_effectiveness`
with the section-effectiveness adjustment behind it (loop 3; the live section loop is roko-learn's
`SectionBandit`). No open item asks for either yet.

Found on the way: roko-graph's `AgentCell` and `ComposeCell` themselves are constructed only by their own tests,
filed as find-8d08f1. roko-compose's `RoleSystemPromptSpec::compose_build_with_budget` and
`compose_build_with_budget_and_composer` are test-only wrappers of the live
`compose_build_from_sections_with_budget_and_composer`; not filed (two short wrappers).
