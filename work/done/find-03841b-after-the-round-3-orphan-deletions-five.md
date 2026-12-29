+++
id = "find-03841b"
kind = "finding"
title = "After the round-3 orphan deletions, five more traits have no production implementation, and roko-runtime RuntimeEventDashboardProjector and roko-std expand_pointer lost their last users"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-runtime"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "a70df3268"
source = "audit orphans ORPH-61 and ORPH-10 follow-up (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-61"
anchors = ["crates/roko-agent/src/runtime_events.rs::AgentEventStream", "crates/roko-learn/src/heuristics.rs::Calibrator", "crates/roko-learn/src/cascade/types.rs::ShadowModelRunner", "crates/roko-plugin/src/lib.rs::FeedbackCollector", "crates/roko-daimon/src/phase2_stubs.rs::AffectWeightedQuery", "crates/roko-runtime/src/runtime_event_dashboard.rs::RuntimeEventDashboardProjector", "crates/roko-std/src/tool/expand_pointer.rs"]
links = { depends_on = [], blocks = [], related = ["find-f760fe", "find-82e2ad"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqw -e AgentEventStream -e Calibrator -e ShadowModelRunner -e FeedbackCollector -e AffectWeightedQuery -e RuntimeEventDashboardProjector -e ExpandPointerTool crates && cargo build -p roko-agent -p roko-learn -p roko-plugin -p roko-daimon -p roko-runtime -p roko-std"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:02:00Z"
commit = "95dc03fa2"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "One commit per crate, re-checked at 72adfe066 with rg -w over crates, apps and tests: f85c26356 roko-runtime RuntimeEventDashboardProjector and ProjectionResult (one user, serve RuntimeEventBridge, went in 352c7350a), -1,014; f49c2c4e7 roko-std expand_pointer tool (never registered; its pointer store and type went in d2df2c136, e4216df3e), -203; 2d16b484c roko-agent AgentEventStream, -14; 3acd06745 roko-learn Calibrator with Verdict, and ShadowModelRunner with the router field, test-only setter, shadow_evaluate and the helpers only it reached, -507; dc2c82d41 roko-plugin FeedbackCollector with FeedbackSignal, FeedbackOutcome, the manifest field and builder method, -157 (not an external contract: a plugin reaches roko only as plugin.toml or a WASM package, never Rust); e2a144451 roko-daimon AffectWeightedQuery with ScoredEntry, blend_with_contrarian and contrarian_pad, -106; 95dc03fa2 rewords the plugin README so no file under crates/ names a deleted trait. ORPH-61 traits: GraphEventSink, RuntimeEventPublisher, RuntimeEventProjector, EffectExecutor, TriggerProtocol, CFactorSource, ConfigWatchCallback and ImageGenProvider were already gone on main; SubAgentDispatcher goes with ORPH-60 (find-bfb90c); ReactiveHandler and IdleBlocker stay for held gap-8d80d3 and gap-fbd580. The rest of heuristics.rs has no caller either: filed find-023b97. Verify static part passes; check --workspace --all-targets 0 warnings; tests: roko-runtime lib 115, roko-std 190+40+16+14+3, roko-agent lib 2085, roko-learn lib 1185, roko-plugin lib 37 and sdk 3, roko-daimon lib 83 (100 with cross-cut-functors), all passing."
+++

## Problem

The round-3 orphan deletions (find-f760fe, find-82e2ad, find-fded71, find-b67883) left more code with no production
caller, in crates those changes stayed out of:

- Traits of audit ORPH-61 with no implementation outside `#[cfg(test)]` code and `tests/`:
  `AgentEventStream` (`crates/roko-agent/src/runtime_events.rs`; its last user, roko-cli's inline/agent_events.rs,
  went in the rounds), `Calibrator` (`crates/roko-learn/src/heuristics.rs`), `ShadowModelRunner`
  (`crates/roko-learn/src/cascade/types.rs`, with `CascadeRouter`'s `free_tier_shadow_runner` field and its
  test-only setter `with_free_tier_shadow_runner`), `FeedbackCollector` (`crates/roko-plugin/src/lib.rs`, with the
  registry's `feedback_collectors`) and `AffectWeightedQuery` (`crates/roko-daimon/src/phase2_stubs.rs`).
- `RuntimeEventDashboardProjector` and `ProjectionResult` (`crates/roko-runtime/src/runtime_event_dashboard.rs`,
  about 1,000 lines): their one production user was roko-serve's `RuntimeEventBridge`, deleted in 352c7350a
  (find-82e2ad). `rg -n 'RuntimeEventDashboardProjector' crates` now finds only the file, its tests and
  roko-runtime's lib.rs re-export.
- roko-std's `expand_pointer` tool (`crates/roko-std/src/tool/expand_pointer.rs`): nothing registers it; its pointer
  store (roko-fs `PointerStore`) and pointer type (roko-core `MemoryPointer`) are gone (d2df2c136, e4216df3e).

## Why it matters

Each looks like a wired extension point or a live tool, and roko-runtime's README describes the projector as "the
one mapping from a runtime-event envelope".

## Where

The files above; `rg -n -w '<Name>' crates apps tests` for each.

## Current state

Not done in find-f760fe because these are other workers' crates in refactor round 3 (roko-agent, roko-learn,
roko-std) or crates outside that change (roko-runtime, roko-plugin, roko-daimon). `ReactiveHandler` and
`IdleBlocker` are not on this list: held gap-8d80d3 plans the reactive handler, and held gap-fbd580's ledger
registers an idle blocker.

## Plan

Re-check each with `rg -w`, then delete it with the code only it reaches (fields, setters, re-exports, tests, README
rows), one commit per crate. Check first whether roko-plugin's SDK traits (`EventSource`, `FeedbackCollector`; the
workspace Cargo.toml calls it the plugin SDK) are an external contract for out-of-tree plugins.

## Done when

The `[[verify]]` passes.

## Notes

Found while closing find-f760fe and find-82e2ad (tmp/refactor-2026-12-09/r3/audit/orphans.md ORPH-61, ORPH-10).
