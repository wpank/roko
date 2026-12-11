+++
id = "find-5829f0"
kind = "finding"
title = "knowledge_helpers.rs is pre-wired infrastructure behind allow(dead_code): 14 of its 16 functions have no caller"
status = "open"
triage = "unverified"
severity = "p3"
size = "S"
subsystem = ["roko-cli"]
created = 2026-12-11
updated = 2026-12-11
source = "tmp/refactor-2026-12-09/audit/cli-misc.md#MISC-18"
anchors = ["crates/roko-cli/src/knowledge_helpers.rs::apply_neuro_gate_hints", "crates/roko-cli/src/knowledge_helpers.rs::build_knowledge_routing_advice"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'allow(dead_code)' crates/roko-cli/src/knowledge_helpers.rs && ! grep -rqE 'record_lifecycle_knowledge|task_helpers' crates/roko-cli/src && cargo test -p roko-cli --lib knowledge_helpers"
+++

## Problem

`crates/roko-cli/src/knowledge_helpers.rs` (986 lines) called itself "Pre-wired infrastructure. All public functions
are built but not yet connected" and kept clippy quiet with `#![allow(dead_code)]`. Only two of its sixteen
functions had callers: `apply_neuro_gate_hints` (graph_task_dispatch/retry_budget.rs) and
`build_knowledge_routing_advice` (dispatch/model_routing.rs). The rest (strategy fragments, anti-knowledge queries,
reinforcement, routing boost, lifecycle knowledge, success-entry builders, emotion tags) were called only by each
other and by tests; `task_helpers.rs` existed only for one of them.

## Why it matters

About 750 lines that looked like live knowledge wiring (CLAUDE.md rule 2, "built but never connected"). A reader
looking for how knowledge reaches a run found this first; Graph runs write knowledge through
`runtime_feedback/verified_knowledge.rs`.

## Where

`crates/roko-cli/src/knowledge_helpers.rs`, `crates/roko-cli/src/task_helpers.rs`, `crates/roko-cli/src/lib.rs`.

## Current state

Re-checked on 2026-12-11 with `rg -w` for every function name over `crates/` and `apps/`. spec-7a71d6 (the staged
learning loops) is done and plans none of these functions.

## Plan

Keep the two live functions and their routing-advice tests, with a module doc that says what they are for; delete
the rest, the `allow(dead_code)`, the lifecycle/admission tests and `task_helpers.rs`.

## Done when

`knowledge_helpers.rs` has no `allow(dead_code)`, `rg -n 'record_lifecycle_knowledge|task_helpers' crates` is
empty, and `cargo clippy -p roko-cli -- -D warnings` passes.

## Notes

The deleted `low_confidence_rejected_by_admission_gate` test exercised roko-neuro's `LightAdmissionGate`, not this
module.
