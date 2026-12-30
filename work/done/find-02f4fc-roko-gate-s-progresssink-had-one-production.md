+++
id = "find-02f4fc"
kind = "finding"
title = "roko-gate's ProgressSink had one production implementation, a no-op, threaded through every gate pipeline call"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-gate"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "2e861004f"
source = "audit orphans ORPH-62 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-62"
anchors = ["crates/roko-gate/src/production_service.rs::ProductionGateRunner", "crates/roko-cli/src/runner/gate_adapter.rs", "crates/roko-cli/src/audit/rerun.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqw -e ProgressSink -e NoopProgressSink -e GatePipelineProgress crates/roko-gate/src crates/roko-cli/src crates/roko-cli/tests && cargo test -p roko-gate --lib production_service"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:11:30Z"
commit = "2e861004f"
by = "agent:refactor-2026-12-09 r3-orphans-core"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "2e861004f on work/r3-orphans-core drops ProductionGateRunner::run's progress sink with ProgressSink, NoopProgressSink and GatePipelineProgress, the sends and the two sink tests, and updates roko-cli's callers and test runners: 7 files, +14/-192. Proof: every production caller passed NoopProgressSink and every other implementation ignored the argument (rg -w over crates, apps, tests and chain). Checks on 2e861004f: rcargo check --workspace --all-targets 0 warnings; rcargo test --no-fail-fast on roko-core, roko-fs, roko-graph, roko-compose, roko-gate, roko-runtime, roko-std, roko-conductor, roko-serve, roko-agent and roko-cli: 12140 passed, 0 failed, 60 ignored (lib roko-core 1914, roko-graph 477, roko-gate 579, roko-cli 3644, roko-serve 953; layout_ratchet passes); rcargo clippy --workspace --no-deps -D warnings clean; roko-layer-check clean; nightly fmt."
+++

## Problem

`ProductionGateRunner::run` takes an `Arc<dyn ProgressSink>`, and the only production sink is `NoopProgressSink`,
which discards every `GatePipelineProgress` event (audit ORPH-62). 8064a9d10 (round 2) deleted the sinks that
consumed gate progress with `GatePipelineCell`, `GateService` and serve's gate runner. Every caller in roko-cli
(`runner/gate_adapter.rs`, `audit/rerun.rs`) passes `Arc::new(NoopProgressSink)`, the test runners ignore the
argument, and only production_service.rs's own `CountingProgressSink` test reads the events.

## Why it matters

Every rung call threads a sink that does nothing through four signatures, and the doc says "the graph cell, TUI,
telemetry" receive the events. None does.

## Where

`crates/roko-gate/src/production_service.rs` (`GatePipelineProgress`, `ProgressSink`, `NoopProgressSink`, the
`progress_sink`/`progress` parameters and sends), `crates/roko-gate/src/lib.rs`; callers and test runners in
`crates/roko-cli/src/runner/{gate_adapter.rs, gate_dispatch.rs}`, `crates/roko-cli/src/audit/rerun.rs`,
`crates/roko-cli/src/graph_execution/plan_runner.rs` and `crates/roko-cli/tests/gate_parity.rs`.

## Current state

`ProductionGateRunner` keeps a real second implementation (the gate_parity fixture), so the trait stays; only the
parameter goes.

## Plan

Delete the three types, the parameter and the sends, and the counting test. If gate progress should reach the TUI
later, it goes on the event log.

## Done when

The `[[verify]]` passes.

## Notes

Audit: tmp/refactor-2026-12-09/r3/audit/orphans.md ORPH-62 (refactor round 3).
