+++
id = "find-82e2ad"
kind = "finding"
title = "roko-compose's cost_attribution.rs, roko-gate's error.rs and roko-serve's runtime_event_bridge.rs had no caller"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-compose"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "2e861004f"
source = "audit orphans ORPH-10 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-10"
anchors = ["crates/roko-compose/src/lib.rs", "crates/roko-gate/src/lib.rs", "crates/roko-serve/src/lib.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! test -e crates/roko-compose/src/cost_attribution.rs && ! test -e crates/roko-gate/src/error.rs && ! test -e crates/roko-serve/src/runtime_event_bridge.rs && ! grep -rqw -e CostAttribution -e GateError -e RuntimeEventBridge -e included_for_cost_attribution crates && cargo test -p roko-compose --lib prompt"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:11:24Z"
commit = "352c7350a"
by = "agent:refactor-2026-12-09 r3-orphans-core"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "8c0a92723 (compose: cost_attribution.rs and CompositionManifest::included_for_cost_attribution, -228), 2ea0ca0cf (gate: error.rs GateError, -47) and 352c7350a (serve: runtime_event_bridge.rs RuntimeEventBridge, -293) on work/r3-orphans-core: -568 lines in all. Proof: rg -w on each name over crates, apps, tests and chain found only definitions, re-exports and a doc link; the bridge was roko-runtime RuntimeEventDashboardProjector's one production user, filed as find-03841b. Checks on 2e861004f: rcargo check --workspace --all-targets 0 warnings; rcargo test --no-fail-fast on roko-core, roko-fs, roko-graph, roko-compose, roko-gate, roko-runtime, roko-std, roko-conductor, roko-serve, roko-agent and roko-cli: 12140 passed, 0 failed, 60 ignored (lib roko-core 1914, roko-graph 477, roko-gate 579, roko-cli 3644, roko-serve 953; layout_ratchet passes); rcargo clippy --workspace --no-deps -D warnings clean; roko-layer-check clean; nightly fmt."
+++

## Problem

Three modules in three crates have no caller (audit ORPH-10):

- `crates/roko-compose/src/cost_attribution.rs` (`CostAttribution`, `SectionCost`): only compose's `pub use` and a
  doc link in prompt.rs name them. `CompositionManifest::included_for_cost_attribution` (prompt.rs), which shaped
  sections "as `CostAttribution` expects", has no caller either.
- `crates/roko-gate/src/error.rs` (`GateError`): only lib.rs's re-export names it. fd1f1d023 (round 1) deleted the
  last user with roko-gate's generated.rs.
- `crates/roko-serve/src/runtime_event_bridge.rs` (`RuntimeEventBridge`): its one top-level name appears nowhere
  else.

## Why it matters

They are leftovers of compose's enrichment pipeline and serve's runtime projection, which the rounds deleted, and
read as live parts of those crates.

## Where

The three files, their `pub mod`/`pub use` lines, prompt.rs's `included_for_cost_attribution`, and the
docs/v3/06-COMPOSITION.md rows naming cost_attribution.rs.

## Current state

`RuntimeEventBridge` was the only production user of roko-runtime's `RuntimeEventDashboardProjector`; that crate is
outside this item (filed separately).

## Plan

Delete the three files, their declarations and the prompt.rs helper, one commit per crate.

## Done when

The `[[verify]]` passes.

## Notes

Audit: tmp/refactor-2026-12-09/r3/audit/orphans.md ORPH-10 (refactor round 3).
