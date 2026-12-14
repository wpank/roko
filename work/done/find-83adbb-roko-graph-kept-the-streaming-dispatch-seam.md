+++
id = "find-83adbb"
kind = "finding"
title = "roko-graph kept the streaming dispatch seam (StreamingTaskDispatcher, ProviderAttemptRecorder, NoopAttemptRecorder, TaskLease, ProviderAttemptReceipt) after its last implementor was deleted"
status = "done"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-graph/cells"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "58fe696d2"
source = "refactor round 2026-12-09 lead (engine task 4)"
discovered_from = "find-f00f63"
anchors = ["crates/roko-graph/src/cells/task_executor.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqwE 'StreamingTaskDispatcher|ProviderAttemptRecorder|NoopAttemptRecorder|TaskLease|ProviderAttemptReceipt' crates/roko-graph/src && cargo build -p roko-graph"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:46:49Z"
commit = "58fe696d2"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "58fe696d2 on work/refactor-engine. StreamingTaskDispatcher, ProviderAttemptRecorder, NoopAttemptRecorder, TaskLease, ProviderAttemptReceipt and the TaskDispatchEvent/TaskDispatchStatus/AttemptReconcileDecision aliases deleted with their tests and cells re-exports (rg -w over crates and apps found no other user). roko-graph lib 497 passed plus integration tests; roko-cli, roko-serve, roko-acp check --tests; clippy -p roko-graph clean. The TaskDispatcher defaults agent_slots.rs forwards are filed as find-152ab6."
+++

## Problem

roko-graph's `task_executor.rs` kept the streaming dispatch seam of #274 after the task-dispatch refactor of
2026-12-09 deleted its last implementor (find-f00f63): `StreamingTaskDispatcher` (`dispatch_streaming`,
`reconcile_attempt` over a `ProviderAttemptRecorder`), `ProviderAttemptRecorder`, `NoopAttemptRecorder`,
`TaskLease`, plus `ProviderAttemptReceipt` and the "spec-named" aliases `TaskDispatchEvent`, `TaskDispatchStatus` and
`AttemptReconcileDecision`. `rg -w` over `crates` and `apps` finds them only in their own file, its tests and the
`cells` re-export.

## Why it matters

A trait with no implementor and a no-op recorder described as "replaced before #256 activation" read as the live
dispatch contract.

## Where

- `crates/roko-graph/src/cells/task_executor.rs`, `crates/roko-graph/src/cells/mod.rs`

## Current state

Deleted on work/refactor-engine with their tests. `TaskDispatcher`'s own `dispatch_request`/`dispatch_stream`/
`reconcile_attempt` defaults stay for now: roko-cli's agent_slots.rs forwards them (find-152ab6).

## Plan

Delete the types, their tests and re-exports; fix the module doc.

## Done when

The verify passes.

## Notes

None.
