+++
id = "find-d8f350"
kind = "finding"
title = "One task's state between tries lives in about 14 mutex-wrapped maps keyed by the same plan/task string on a 59-field dispatcher"
status = "done"
triage = "verified"
severity = "p2"
size = "L"
subsystem = ["roko-cli/graph_task_dispatch"]
created = 2026-12-09
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "33bb8d75a"
source = "tmp/refactor-2026-12-09/audit/cli-task.md#TASK-03"
anchors = ["crates/roko-cli/src/graph_task_dispatch.rs::GraphTaskDispatcher", "crates/roko-cli/src/graph_task_dispatch/turn_policy.rs::take_turn_cap_retry", "crates/roko-cli/src/graph_task_dispatch/try_allowance.rs::take_allowance_stop_note"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test $(grep -c 'parking_lot::Mutex<' crates/roko-cli/src/graph_task_dispatch.rs) -lt 8 && cargo test -p roko-cli --lib graph_task_dispatch"

[closed]
at = 2026-12-11
at_ts = "2026-12-10T23:10:04Z"
commit = "33bb8d75a"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "33bb8d75a: task_run.rs keeps one TaskRunState per TaskRunKey (plan/task) behind one lock in place of the ten per-task maps, the per-task parts of TryBook and the checkout-writes and gaming-flag maps; plan_run.rs keeps one PlanRunState per plan id in place of five plan-keyed maps; the three next-prompt carry-overs are one ResumeNotes, each taken where the try needs it and rendered once in the old order. grep -c parking_lot::Mutex< graph_task_dispatch.rs went from 23 to 5. rcargo test -p roko-cli --no-fail-fast matches the main baseline binary for binary (4521 passed, 0 failed, 24 ignored) plus the 4 new tests; clippy -D warnings clean."
+++

## Problem

`GraphTaskDispatcher` (crates/roko-cli/src/graph_task_dispatch.rs) keeps one task's state between tries in about 14
separate `parking_lot::Mutex` maps and sets keyed by the same `"{plan_id}/{task_id}"` string, rebuilt with `format!`
about 60 times across the module: `worktree_generations`, `turn_cap_retries`, `timeout_retries`, `allowance_stops`,
`task_attempts`, `handed_back`, `unchanged_tries`, `blocked`, `uncounted_tries`, `accepted_checkouts`, plus the
plan-keyed `workspace_rung_plans`, `checkout_writes`, `gaming_flags`, and the per-task state behind their own types
(`tries`/`TryBook`, `best_tries`, `gate_retry_context`, `diff_bases`, `baselines`, `depths`). Twenty of the struct's
fields are mutexes. Three of the maps are carry-overs to the next try with the same take/keep shape
(`take_turn_cap_retry`/`keep_turn_cap_retry`, `take_timeout_retry`/`keep_timeout_retry`,
`take_allowance_stop_note`/`keep_allowance_stop`), which `dispatch()` appends to the next prompt one by one.

## Why it matters

Nothing guarantees a task's state is cleared together, and a reader can't see in one place what "a task between tries"
knows; each incident added one more map. It is what makes TASK-01 (phases), TASK-08 (done, find-277ced) and TASK-11
(attempt numbering) bigger than they need to be. Audit finding TASK-03 (tmp/refactor-2026-12-09/audit/cli-task.md).

## Where

`crates/roko-cli/src/graph_task_dispatch.rs` (the struct, `new`, `attach_retry_feedback`, `dispatch`), and the
take/keep helpers in `turn_policy.rs`, `try_allowance.rs`, `red_flags.rs` (`handed_back`, `unchanged_tries`),
`blocked.rs` users in graph_task_dispatch.rs (`note_blocked_try`, `take_uncounted_try`), `attempt.rs`
(`open_attempt`'s `task_attempts`), `attempt_workspace.rs` (`accepted_checkouts`, `worktree_generations`).

## Current state

Not started.

## Plan

1. `TaskRunKey { plan_id, task_id }` with one constructor from a spec and task and `Display` as `plan/task` (the string
   other modules and persisted files use stays the same).
2. `TaskRunState` holding the per-task fields (`worktree_generation`, `attempts_started`, `handed_back`,
   `unchanged_try`, `blocked: BlockedHandBacks`, `uncounted_try`, `accepted_checkout`) and the carry-over
   `resume: Vec<ResumeNote>` with `enum ResumeNote { TurnCap(TurnCapRetry), Timeout { previous_ms }, Stop(String) }`
   (`Stop` covers the allowance, time, budget and output-limit notes, which share one prompt section today).
3. One `Mutex<HashMap<TaskRunKey, TaskRunState>>` with short accessors (`with_task(key, |state| ..)`); never held
   across an `.await` (the maps are touched from sibling tasks' tries; today each has its own lock, and every
   operation is short and synchronous, so one lock is fine).
4. `take_resume_notes(key)` returns the notes in today's prompt order (turn cap, timeout, stop) for `dispatch()` to
   append; `attach_retry_feedback` restores the kept turn caps and timeouts into it.
5. Leave the run-level and plan-level maps (`checkouts_used`, `workspace_rung_plans`, `unpacked_domains`,
   `running_plans`, `approval_plans`, `commit_titles`, `checkout_writes`, `gaming_flags`) and the state with its own
   types (`TryBook`, `BestTries`, `RetryFeedbackBook`, `DiffBases`, `Baselines`, `Depths`) as they are in the first
   step; fold `TryBook`'s per-task parts in later.

Keep the order the notes reach the prompt and the persisted retry feedback (`.roko/.../retry-feedback.json`) as they
are; the existing dispatch tests (turn-cap and timeout resume, hand-back, blocked try, accepted-checkout seeding) are
the check.

## Done when

`grep -c 'parking_lot::Mutex<' crates/roko-cli/src/graph_task_dispatch.rs` drops below 8 and
`rcargo test -p roko-cli --lib graph_task_dispatch` passes unchanged.

## Notes

The refactor round 2026-12-09 (RC1) did TASK-02, TASK-06 and TASK-08 first; this is next in the audit's order, then
TASK-01.
