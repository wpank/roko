+++
id = "find-f00f63"
kind = "finding"
title = "GraphTaskDispatcher's streaming dispatch path (StreamingTaskDispatcher impl, about 1,600 lines) has no production caller, and its progress_tx is threaded through the verify stack"
status = "done"
triage = "verified"
severity = "p2"
size = "M"
subsystem = ["roko-cli/graph_task_dispatch"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "d45eebd41"
source = "tmp/refactor-2026-12-09/audit/cli-task.md#TASK-02"
anchors = ["crates/roko-cli/src/graph_task_dispatch.rs::GraphTaskDispatcher", "crates/roko-cli/src/graph_task_dispatch/verification.rs::settle_task_verification"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'StreamingTaskDispatcher|dispatch_streaming|progress_tx' crates/roko-cli/src && test ! -e crates/roko-cli/src/graph_task_dispatch/streaming.rs && cargo test -p roko-cli --lib graph_task_dispatch"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T20:51:36Z"
commit = "d45eebd41"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "d45eebd41: deleted graph_task_dispatch/streaming.rs (the StreamingTaskDispatcher impl and its tests), streaming_event_channel_capacity, the progress_tx parameter of the verify stack and the red_flags screen, fast_bounded and AttemptInterrupted::outcome; the audit selection and diff snapshot tests run through dispatch. rcargo test -p roko-cli --lib graph_task_dispatch 511 passed; clippy -p roko-cli -D warnings clean"
+++

## Problem

`GraphTaskDispatcher` implemented roko-graph's `StreamingTaskDispatcher` (`graph_task_dispatch/streaming.rs`, about 830
production and 810 test lines): a second copy of the per-task try (pause, budget reservation, attempt open, routing,
watchdog, verify, settle) that no production code calls. The engine's task cell calls `TaskDispatcher::dispatch`
(crates/roko-graph/src/cells/task_executor.rs); every `.dispatch_streaming(` call in roko-cli was in a test. The module
doc still said the streaming path would become the production route "until #256 atomically activates" it, which never
happened. To feed it, a `progress_tx: Option<&Sender<GraphTaskEvent>>` parameter was threaded through
`settle_task_verification`, `screen_and_verify`, `run_verify_steps`, `screen_attempt`, `reject_attempt`,
`settle_unchanged_tree` and `settle_suspect`; `dispatch()` always passed `None`.

## Why it matters

Every fix to the try's flow had to be repeated on the dead copy or let drift (it already lacked the hand-off check,
scratch-dir tasks, the turn-cap and timeout raises and failover), and tests that passed on it proved nothing about
production. Audit finding TASK-02 (tmp/refactor-2026-12-09/audit/cli-task.md).

## Where

`crates/roko-cli/src/graph_task_dispatch.rs` (module doc, imports, `mod streaming`), the deleted
`graph_task_dispatch/streaming.rs`, `verification.rs` and `red_flags.rs` (the `progress_tx` parameter), `fast.rs`
(`fast_bounded`), `watchdog.rs` (`AttemptInterrupted::outcome`), and the tests in `audit_select.rs`,
`diff_snapshot.rs`, `ladder.rs` and `watchdog.rs` that drove `dispatch_streaming`.

## Current state

Deleted on branch work/refactor-task: the impl and its tests, `streaming_event_channel_capacity`, the `progress_tx`
parameter and its progress events, `fast_bounded` and `AttemptInterrupted::outcome`, which only the streaming path
used. The audit test runs all five tasks through `dispatch`; the diff-snapshot test checks the batch path keeps an
attempt's changed files (which the plan-branch conflict feedback reads); the two ladder tests and the watchdog test
that only repeated a batch test for the streaming path are gone, their batch twins
(`two_failed_attempts_escalate_one_rung`, `a_bounded_try_is_judged_by_its_checks`,
`graph_watchdog_intervenes_on_stalled_task`) stay. The module doc now says what the dispatcher does.

## Plan

Done. The roko-graph side (`StreamingTaskDispatcher`, `ProviderAttemptRecorder`, `NoopAttemptRecorder`, `TaskLease`)
now has no implementor in the workspace; whether to delete it is the roko-graph owner's call.

## Done when

The verify passes: no streaming dispatch or `progress_tx` remains in roko-cli, and the module's tests pass.

## Notes

No external contract: the streaming path was never reachable over MCP, REST or the CLI.
