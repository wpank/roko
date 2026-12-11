+++
id = "find-23ee33"
kind = "finding"
title = "GraphTaskDispatcher::dispatch is a 1,240-line function with more than ten hand-rolled exits that each redo settle, feedback, lease release and dashboard close"
status = "done"
triage = "verified"
severity = "p1"
size = "L"
subsystem = ["roko-cli/graph_task_dispatch"]
created = 2026-12-09
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "e3b0c1fec"
source = "tmp/refactor-2026-12-09/audit/cli-task.md#TASK-01"
anchors = ["crates/roko-cli/src/graph_task_dispatch.rs::dispatch"]
links = { depends_on = ["find-d8f350"], blocks = [], related = ["find-d8f350", "find-b8bbec"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "python3 -c \"import re,sys; s=open('crates/roko-cli/src/graph_task_dispatch.rs').read(); i=s.index('    async fn dispatch('); j=s.index('\\n    }\\n', i); sys.exit(0 if s.count('\\n', i, j) < 200 else 1)\" && cargo test -p roko-cli --lib graph_task_dispatch"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T00:10:32Z"
commit = "e3b0c1fec"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "e3b0c1fec: dispatch is a 43-line list of phases defined in graph_task_dispatch/try_run.rs (admit, reflex_match and serve_by_reflex, acquire_checkout, open_try, prepare_try, call_agent, account_call, verify_try, land), each documented with the incident ids beside its branches. Every end of an opened try goes through finish: the dashboard row closes once, the attempt settles once, then emit_feedback or publish_settlement. end_failed adds the RetainForFailure release, awaited, on every failing exit, which covers TASK-04: the plan_dispatch and budget-settle exits now release, and the detached tokio::spawn copy and fail_attempt are gone. Red first: a_try_refused_before_its_agent_runs_keeps_its_worktree failed on 33bb8d75a and passes now. The static verify passes (dispatch is 43 lines). rcargo test -p roko-cli --no-fail-fast: 4526 passed, 0 failed, 24 ignored, which is the main baseline binary for binary plus 5 new tests. clippy -D warnings is clean, and no function in graph_task_dispatch.rs or try_run.rs is over the 100-line limit."
+++

## Problem

`impl TaskDispatcher for GraphTaskDispatcher { async fn dispatch(..) }` (crates/roko-cli/src/graph_task_dispatch.rs,
lines 1247-2489 after RC1's changes, about 1,240 lines) is the core loop of every plan run and the place every incident
fix lands: dozens of `bug-`/`gap-`/`reg-` ids inline. It returns from more than ten places (role disabled, reflex hit,
`plan_dispatch` error, the interrupted call with and without streamed usage, budget-settle failure, pinned-model
substitution, the unsuccessful call's several exits, failed verification, success), and every exit redoes by hand some
subset of "settle the attempt, emit feedback or publish the settlement, release the lease, close the TUI agent row".
TASK-04 (four copy-pasted lease releases, one inside a detached `tokio::spawn`, and two exits that skip it) shows they
have already drifted.

## Why it matters

Nobody can hold the function in their head; a reviewer can't tell whether a new early return leaks a reservation, a
lease or a dashboard row. Audit finding TASK-01 (tmp/refactor-2026-12-09/audit/cli-task.md).

## Where

`crates/roko-cli/src/graph_task_dispatch.rs::dispatch`.

## Current state

Not started. RC1 (refactor round 2026-12-09) made the pieces smaller first: the streaming copy of the try is gone
(find-f00f63), the verify step loop is one function (bug-0967f3), and "the try stopped at a bound" is one `TryBound`
with one judged-by-checks rule, error and settlement (find-277ced). TASK-03 (`TaskRunState`, find-d8f350) and TASK-09
(one failure classification, find-b8bbec) are filed; doing TASK-03 first makes this one smaller.

## Plan

Do it as a pure move first (no behaviour change), then collapse the duplicate exits.

1. A `TryRun<'a>` struct owning what one try holds: the spec, the task, the budget reservation and its allowance, the
   scratch workspace or lease, the opened `AttemptContext`, the dashboard row (`pre_dispatch_agent_id`, ordinal), the
   routing context for feedback, and the disk reservation and in-flight guard (they end with the try).
2. Phases as methods, each with a doc comment saying what it owns and why, the incident ids beside their branches:
   `admit()` (pause hold, daily budget, plan reservation `reserve_waiting`, task budget, role check), `try_reflex()`,
   `acquire_checkout()` (disk admission, worktree or scratch dir, best-try restore, stale `index.lock`, sibling
   registration), `open()` (turn caps, routing context, **attempt open before prompt assembly, S01 §4.2**, diff base,
   retry feedback), `prepare()` (`DispatchContext`, self-model forecast, `plan_dispatch`, timeout, rung allowance,
   `TryAllowance`, the resume notes, `AgentDispatchRequest`, FAST bound), `call()` (TUI spawn, watchdog, conductor,
   `run_watched(run_bridge_with_failover(..))`, refused spend, checkout writes), `classify_call_end()` returning
   `enum CallEnd { Finished(dispatch), AtBound(dispatch, TryBound), Failed(Settlement, RokoError) }`, `verify()` and
   `land()` (accept onto the plan branch or hand the lease on to `plan.gate`, stamp `TaskAttempt` and the verdict).
3. One `finish(self, settlement, result)` on `TryRun` that settles the attempt, emits feedback (or publishes the
   settlement when no provider result exists), releases a failed try's lease (`RetainForFailure`, awaited, on every
   failing exit: this also closes TASK-04) and closes the TUI row; a `Drop` on the dashboard row closes it when a `?`
   escapes.

Keep the order of side effects exactly: the attempt opens before prompt assembly; spend is recorded and the
reservation settled before the TUI transcript forward; a failed call settles at once, a successful one after
verification; feedback after verification; the lease is handed on or accepted after settlement.

## Done when

No function body in graph_task_dispatch.rs is over about 200 lines (`dispatch` reads as the list of phases), and
`rcargo test -p roko-cli --lib graph_task_dispatch` plus the roko-cli integration tests pass unchanged (the dispatch
tests drive `dispatch` end to end: `graph_task_cell_reaches_real_provider_runtime`,
`agent_exit_before_first_event_fails_the_attempt_promptly`, `a_sigterm_exit_during_the_drain_settles_as_cancelled`,
the ladder's bounded-try and budget tests).

## Notes

TASK-14's flow doc (the module doc names each phase) is written with this change; RC1 replaced the module doc's stale
streaming text with a short accurate one.
