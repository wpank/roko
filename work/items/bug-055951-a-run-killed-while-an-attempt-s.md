+++
id = "bug-055951"
kind = "bug"
title = "A run killed while an attempt's check runs bills the attempt's finished call in the plan ledger but never in learn/costs.jsonl, so the daily ceiling misses it"
status = "open"
triage = "unverified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-cli/graph_task_dispatch"]
created = 2026-12-31
updated = 2026-12-31
source = "kill matrix (TQ-10 part 2, refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/test-quality.md#TQ-10"
anchors = ["crates/roko-cli/src/graph_task_dispatch/try_run.rs::settle_reservation", "crates/roko-cli/src/graph_checkpoint/prepared.rs::record_interrupted_attempts", "crates/roko-cli/src/graph_checkpoint/abandoned.rs::abandoned_cost_line"]
links = { depends_on = [], blocks = [], related = ["bug-b7f6a8", "bug-219ca7", "gap-d0c5d9"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_call_finished_before_a_kill_in_its_check_is_billed' crates/roko-cli/tests/kill_matrix.rs && cargo test -p roko-cli --test kill_matrix -- --ignored a_call_finished_before_a_kill_in_its_check_is_billed"
+++

## Problem

A plan run killed after an attempt's agent call finished, while the attempt's check runs, bills that call in the
plan's ledger but never in `.roko/learn/costs.jsonl`. Seen with the kill matrix (`crates/roko-cli/tests/kill_matrix.rs`,
the check kill point: SIGKILL of the run's whole process tree while T1's verify step runs, then
`roko run plans/kills --resume-plan`), scripted Claude CLI calls of $0.001 each:

- at the kill, the checkpoint's `committed.spent_micro_usd` is 1000 (T1#1's finished call), with no hold left;
- the resume settles T1#1 `abandoned` (`process_stopped`) and logs it as interrupted with no spend;
- after the resume the checkpoint holds 3000 (T1#1, T1#2, T2#1), while costs.jsonl has two rows, T1:2 and T2:1,
  $0.002: T1#1's call has no row.

Expected: every call an agent finished is billed once in costs.jsonl, so the daily ceiling (`max_daily_usd`),
`roko status` and serve's views count what the plan's ledger counts.

## Why it matters

The daily ceiling reads costs.jsonl only (`roko_learn::spend_ceilings::DailyCeiling`), so each attempt killed
between its call and its verdict lets its call's spend escape the day's cap, and the two SPENT readings of one run
disagree. A check can run for minutes (a cargo build), so this is the widest kill window of an attempt. The round
v7 kill matrix had this point (c-verify) but its trigger missed, so bug-b7f6a8's fix never saw it.

## Where

- `crates/roko-cli/src/graph_task_dispatch/try_run.rs`: right after the agent's dispatch returns,
  `settle_reservation` folds the call's cost into the plan ledger and drops the attempt's hold; the check runs after.
- `crates/roko-cli/src/graph_checkpoint/prepared.rs::record_interrupted_attempts`: an interrupted attempt's spend
  comes only from its settled hold; with none, it stays unknown.
- `crates/roko-cli/src/graph_checkpoint/abandoned.rs::abandoned_cost_line`: no row for an unknown cost ("a $0 row
  would read as a free attempt").
- The attempt's cost row is otherwise written when it settles, after its check (graph_task_dispatch/feedback.rs).

## Current state

Kills during the agent's call (the hold has a call in flight) and after an attempt settled are billed correctly;
only the window from the call's end to the verdict loses the row.

## Plan

Options (a design choice):
1. Keep a finished call's cost in the attempt's hold, as booked-but-unsettled, until the attempt settles, so the
   checkpoint keeps what a resume needs to bill it.
2. Record the finished call's cost per attempt in the checkpoint when the reservation settles, and have the resume
   read it for an interrupted attempt with no hold.
3. Write the call's cost row when the call ends, and have the attempt's settled row carry only the outcome.

## Done when

`a_call_finished_before_a_kill_in_its_check_is_billed` passes: costs.jsonl's rows for the plan's tasks sum to the
checkpoint's committed spend after the resume, and T1#1 has one row. The `[[verify]]` command passes.

## Notes

- The test is `#[ignore]`d (slow, as the whole kill matrix is) and red until this is fixed; the attempt and
  delivery kill cases check the same agreement and pass.
- Evidence (branch work/r4-critical-tests on 9d6877e56): `cargo test -p roko-cli --test kill_matrix -- --ignored`
  runs 3 passed, 1 failed: `a_call_finished_before_a_kill_in_its_check_is_billed` panics on
  `T1's first try is billed once` (left 0, right 1). A debug dump of that run: checkpoint `committed.spent_micro_usd`
  1000 right after the kill and 3000 after the resume; costs.jsonl rows `...:kills:T1:2` $0.001 and
  `...:kills:T2:1` $0.001 only; the resume's warning names `...:kills:T1:1` as interrupted with no spend.
