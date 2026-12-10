+++
id = "find-f146f8"
kind = "finding"
title = "ACP's per-prompt learning writes (cascade observation, efficiency event) are detached tasks with no join point"
status = "open"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-acp"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "audit compose-acp COMP-12 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-acp/src/bridge_events/mod.rs::record_cascade_observation", "crates/roko-acp/src/bridge_events/cost.rs::emit_acp_efficiency_event"]
links = { depends_on = [], blocks = [], related = ["bug-0e081d", "gap-5f3c21"], supersedes = [], duplicate_of = "" }
+++

## Problem

`record_cascade_observation` returns the `JoinHandle` of a `spawn_blocking` task and its caller drops it;
`emit_acp_efficiency_event` spawns and discards its handle. `handle_session_prompt` returns while
`.roko/learn/cascade-router.json` and `efficiency.jsonl` writes are still running. The cascade write serialises on a
process-local `CASCADE_ROUTER_IO_LOCK`, which does not exclude a concurrent `roko run` writing the same file.

## Why it matters

Short-lived ACP processes (the editor closes) and tests lose or misplace writes (bug-0e081d); back-to-back prompts
can route on stale router state; the same learning files have three writers (Graph dispatch, serve, ACP), each
with its own locking. Audit COMP-12 (tmp/refactor-2026-12-09/audit/compose-acp.md); gap-5f3c21 is the same shape for distillation.

## Where

`crates/roko-acp/src/bridge_events/mod.rs` (the learning writes after the stream), `bridge_events/cost.rs`,
`bridge_events/experiments.rs`.

## Current state

Unchanged.

## Plan

Keep a `tokio::task::JoinSet` (or `TaskTracker`) on the ACP server for learning writes, push both handles, and await
them at the end of the prompt (small file writes) or at least before the next prompt and at shutdown. Longer term,
send ACP outcomes through the feedback owner the Graph path uses instead of ACP-local writers.

## Done when

A test runs two prompts back to back and the second routes on the first one's observation; bug-0e081d's check still
passes.

## Notes

Cross-process locking needs roko-learn's journal semantics checked.
