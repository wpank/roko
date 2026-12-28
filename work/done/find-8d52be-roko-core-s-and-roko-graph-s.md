+++
id = "find-8d52be"
kind = "finding"
title = "roko-core's and roko-graph's CellContext each carried is_over_budget, time_remaining_ms and with_parent_graph, which nothing calls"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-graph"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "2e861004f"
source = "audit orphans ORPH-23 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-23"
anchors = ["crates/roko-core/src/cell.rs::CellContext", "crates/roko-graph/src/cell.rs::CellContext"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'fn (is_over_budget|time_remaining_ms|with_parent_graph)\\(' crates/roko-core/src/cell.rs crates/roko-graph/src/cell.rs && cargo test -p roko-graph --lib cell"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:11:22Z"
commit = "918cac696"
by = "agent:refactor-2026-12-09 r3-orphans-core"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "918cac696 on work/r3-orphans-core deletes is_over_budget, time_remaining_ms and with_parent_graph from both roko-core's and roko-graph's CellContext, fixes the deadline_ms field docs and the docs/v3 cell-contract page: 3 files, -70/+6 lines. Proof: rg on the three method calls over crates, apps, tests and chain is empty, tests included. Checks on 2e861004f: rcargo check --workspace --all-targets 0 warnings; rcargo test --no-fail-fast on roko-core, roko-fs, roko-graph, roko-compose, roko-gate, roko-runtime, roko-std, roko-conductor, roko-serve, roko-agent and roko-cli: 12140 passed, 0 failed, 60 ignored (lib roko-core 1914, roko-graph 477, roko-gate 579, roko-cli 3644, roko-serve 953; layout_ratchet passes); rcargo clippy --workspace --no-deps -D warnings clean; roko-layer-check clean; nightly fmt."
+++

## Problem

roko-core (`crates/roko-core/src/cell.rs`) and roko-graph (`crates/roko-graph/src/cell.rs`) each define a
`CellContext` with the same three methods, `is_over_budget`, `time_remaining_ms` and `with_parent_graph`, and no code
calls any of the six (audit ORPH-23): `rg '\.(is_over_budget|time_remaining_ms|with_parent_graph)\('` over crates,
apps, tests and the chain workspace is empty. roko-learn's cross_session_cost.rs called `is_over_budget` until the
rounds deleted it.

## Why it matters

Dead helpers on a type every cell sees read as a budget and deadline contract that the engine enforces through
them. It does not.

## Where

`crates/roko-core/src/cell.rs::CellContext` and `crates/roko-graph/src/cell.rs::CellContext`; their field docs
point readers at `time_remaining_ms`; docs/v3/depth/02-cell/cell-trait-contract.md lists the methods.

## Current state

The fields (`budget_remaining`, `deadline_ms`, `parent_graph_id`) stay: struct literals and the engine set them.

## Plan

Delete the six methods, fix the field docs and the docs/v3 page. Merging the two `CellContext`s is an architecture
question for the engine owner, outside this cleanup.

## Done when

The `[[verify]]` passes.

## Notes

Audit: tmp/refactor-2026-12-09/r3/audit/orphans.md ORPH-23 (refactor round 3).
