+++
id = "find-f146f8"
kind = "finding"
title = "ACP's per-prompt learning writes (cascade observation, efficiency event) are detached tasks with no join point"
status = "superseded"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-acp"]
created = 2026-12-10
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "b6c7860fd"
source = "audit compose-acp COMP-12 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-acp/src/bridge_events/mod.rs::record_cascade_observation", "crates/roko-acp/src/bridge_events/cost.rs::emit_acp_efficiency_event"]
links = { depends_on = [], blocks = [], related = ["bug-0e081d", "gap-5f3c21"], supersedes = [], duplicate_of = "" }

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:37:44Z"
commit = "cac9b3b3a"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-16T15:15:30Z"
forced = false
evidence = "Superseded. find-e6f156 (cac9b3b3a) removed the cascade side: an ACP prompt observes no router, and record_cascade_observation, compute_acp_reward and CASCADE_ROUTER_IO_LOCK are gone. bug-0e081d (7bc1434a7) awaits emit_acp_efficiency_event before the prompt returns. What stayed detached, the distillation and the opt-in dream, is gap-5f3c21 (3eef23a8b): the server owns those tasks and waits for them at shutdown. Re-checked 2026-12-16 (R2-6): no learning write in roko-acp runs as a dropped task."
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

2026-12-11 (refactor round, RH1, commit cac9b3b3a, find-e6f156): an ACP prompt no longer observes the cascade router;
`record_cascade_observation`, `compute_acp_reward` and `CASCADE_ROUTER_IO_LOCK` are deleted (a prompt is a capture,
and the router learns from settled verdicts on Graph runs). `emit_acp_efficiency_event` is awaited before the prompt
returns (bug-0e081d). What is left of this item is nothing on the cascade side, and "Done when"'s "the second routes
on the first one's observation" no longer applies; the lead may close it as superseded.
