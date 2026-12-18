+++
id = "find-152ab6"
kind = "finding"
title = "TaskDispatcher's dispatch_request, dispatch_stream and reconcile_attempt defaults are never called: only agent_slots.rs forwards them"
status = "done"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-graph/cells"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "38b8a56ce"
source = "agent:refactor-2026-12-09 RD4 (engine), after deleting the streaming dispatch seam"
discovered_from = "audit engine (refactor round 2026-12-09)"
anchors = ["crates/roko-graph/src/cells/task_executor.rs::TaskDispatcher", "crates/roko-cli/src/graph_execution/agent_slots.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'fn (dispatch_request|dispatch_stream|reconcile_attempt)' crates/roko-graph/src/cells/task_executor.rs"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T13:54:23Z"
commit = "bb65996f5"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:26:25Z"
forced = false
evidence = "bb65996f5 on work/r2-engine: TaskDispatcher has one method, dispatch; dispatch_request, dispatch_stream and reconcile_attempt are deleted with TaskDispatchRequest, TaskDispatchOutcome, AttemptReconciliation, PROGRESS_MESSAGE_MAX_BYTES, their re-exports, the forwarding in roko-cli graph_execution/agent_slots.rs and the three tests of the defaults; TaskDispatchOutcomeKind stays for GraphTaskEvent::AttemptTerminal. The verify passes (none of the three names is in task_executor.rs); rcargo test -p roko-graph lib 496 passed; roko-cli agent_slots tests pass; clippy -D warnings clean."
+++

## Problem

roko-graph's `TaskDispatcher` trait has three default methods besides `dispatch`: `dispatch_request` (the typed
`TaskDispatchRequest` -> `TaskDispatchOutcome` contract, #247), `dispatch_stream` and `reconcile_attempt`
(`AttemptReconciliation`). `TaskExecutorCell` calls only `dispatch`, and no dispatcher overrides the three: the only
other code that names them is roko-cli's `graph_execution/agent_slots.rs`, which forwards them to the dispatcher it
wraps, and roko-graph's own tests. So the request/outcome/reconciliation types (`TaskDispatchRequest`,
`TaskDispatchOutcome`, `TaskDispatchOutcomeKind` outside `GraphTaskEvent::AttemptTerminal`, `AttemptReconciliation`)
describe a dispatch contract no run uses.

## Why it matters

The streaming seam built on top of them (`StreamingTaskDispatcher`, `ProviderAttemptRecorder`,
`NoopAttemptRecorder`, `TaskLease`, `ProviderAttemptReceipt`) was deleted on work/refactor-engine; what is left
still reads as the dispatch contract and adds forwarding code to every wrapper.

## Where

- `crates/roko-graph/src/cells/task_executor.rs::TaskDispatcher` and the types above
- `crates/roko-cli/src/graph_execution/agent_slots.rs` (the forwarding impl)

## Current state

`dispatch` (spec, input, ctx -> signals) is the one method a run calls.

## Plan

1. Delete the three default methods and their forwarding in agent_slots.rs.
2. Delete `TaskDispatchRequest` and `AttemptReconciliation`; keep `TaskDispatchOutcomeKind` for
   `GraphTaskEvent::AttemptTerminal`, and `TaskDispatchOutcome` only if something still reads it.
3. Move or delete the roko-graph tests of the defaults.

## Done when

The verify passes: `TaskDispatcher` has no `dispatch_request`, `dispatch_stream` or `reconcile_attempt`.

## Notes

Touches graph_execution, which another worker owned during the 2026-12-09 round.
