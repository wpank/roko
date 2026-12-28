+++
id = "find-f760fe"
kind = "finding"
title = "The Graph engine's event sink and five roko-core traits had no production implementation: GraphEventSink, RuntimeEventPublisher, RuntimeEventProjector, EffectExecutor, TriggerProtocol, CFactorSource"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-graph/engine"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "2e861004f"
source = "audit orphans ORPH-61 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-61"
anchors = ["crates/roko-graph/src/engine.rs::GraphEngine", "crates/roko-graph/src/lib.rs", "crates/roko-core/src/runtime_event.rs", "crates/roko-core/src/foundation.rs", "crates/roko-core/src/trigger.rs", "crates/roko-core/src/cfactor.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! test -e crates/roko-graph/src/events.rs && ! grep -rqw -e with_event_sink -e GraphEventSink -e GraphExecutionEvent crates && ! grep -rqE 'trait (RuntimeEventPublisher|RuntimeEventProjector|EffectExecutor|TriggerProtocol|CFactorSource)\\b|struct CFactorPolicy\\b' crates && cargo test -p roko-graph --lib engine"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:11:29Z"
commit = "1a43d1ee6"
by = "agent:refactor-2026-12-09 r3-orphans-core"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "4c2331970 (roko-core: RuntimeEventPublisher, RuntimeEventProjector, EffectExecutor, TriggerProtocol, CFactorSource with the types only they reach, -736/+43) and 1a43d1ee6 (roko-graph: GraphEventSink, events.rs and the engine's emit path, -2233/+3) on work/r3-orphans-core. Proof: no impl of any trait outside test code in crates, apps, tests or chain; with_event_sink was test-only since 2c62f74d2. ReactiveHandler and IdleBlocker stay for held gap-8d80d3 and gap-fbd580; the other crates' traits are filed as find-03841b. Checks on 2e861004f: rcargo check --workspace --all-targets 0 warnings; rcargo test --no-fail-fast on roko-core, roko-fs, roko-graph, roko-compose, roko-gate, roko-runtime, roko-std, roko-conductor, roko-serve, roko-agent and roko-cli: 12140 passed, 0 failed, 60 ignored (lib roko-core 1914, roko-graph 477, roko-gate 579, roko-cli 3644, roko-serve 953; layout_ratchet passes); rcargo clippy --workspace --no-deps -D warnings clean; roko-layer-check clean; nightly fmt."
+++

## Problem

Traits with no production implementation, each an extension point that looks wired (audit ORPH-61). This item
covers the ones in roko-core and roko-graph:

- roko-graph `GraphEventSink` (`src/events.rs`): `with_event_sink` is called only by tests since 2c62f74d2
  (2026-10-01) removed the `--log-file` `GraphEventLogger` attach, so every production engine runs with
  `event_sink: None` and the emit path (`publish_graph_event`, `report_lost_events`, `publish_node_started`,
  `publish_settled`) returns at its first line. The rest of `events.rs` (`GraphExecutionEvent`, `EventSeqCounter`,
  the field groups and constructors) is reachable only through it.
- roko-core `RuntimeEventPublisher`, `RuntimeEventProjector` (`runtime_event.rs`, with
  `RuntimeEventPublishDisposition`), `EffectExecutor` (`foundation.rs`, with `Effect` and `EffectOutcome`),
  `TriggerProtocol` (`trigger.rs`, with `TriggerHandle` and `TriggerState`, which only it returns) and
  `CFactorSource` (`cfactor.rs`, with `CFactorPolicy`, the one type that takes a source, and `CFactorSummary`).
  `ConfigWatchCallback` goes with ORPH-42.

## Why it matters

`GraphEventSink` in particular says the Graph engine streams its events somewhere. It does not: events reach the
dashboard through roko-cli's event log.

## Where

`crates/roko-graph/src/{events.rs, engine.rs, engine/tests.rs, lib.rs}`, `crates/roko-graph/README.md`;
`crates/roko-core/src/{runtime_event.rs, foundation.rs, trigger.rs, cfactor.rs, lib.rs}`; the docs/v3 pages that
describe them (03-GRAPH, 15-TRIGGERS, the c-factor and cell depth pages).

## Current state

`GraphSnapshot::last_event_seq` is an on-disk checkpoint field and stays. The traits of this finding in other crates
are left: `ReactiveHandler` (roko-runtime) is the handler held gap-8d80d3 plans to give `ReactiveAgentSupervisor`,
and `IdleBlocker` (roko-serve showcase) is what held gap-fbd580's ledger (9352) registers, so both stay;
`AgentEventStream` (roko-agent), `Calibrator` and `ShadowModelRunner` (roko-learn), `FeedbackCollector`
(roko-plugin), `AffectWeightedQuery` (roko-daimon), `ImageGenProvider` (roko-dreams, ORPH-02) and
`SubAgentDispatcher` (ORPH-60) are other workers' crates; the follow-up item lists them.

## Plan

Delete each trait with the code only it reaches, one commit per crate; delete their tests; fix the docs.

## Done when

The `[[verify]]` passes.

## Notes

Audit: tmp/refactor-2026-12-09/r3/audit/orphans.md ORPH-61 (refactor round 3).
