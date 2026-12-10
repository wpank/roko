+++
id = "find-493ee1"
kind = "finding"
title = "The FAST deadline and [timeouts] plan_total_secs are the same timer written twice, and neither arms the forced-exit backstop"
status = "open"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "tmp/refactor-2026-12-09/audit/cli-exec.md#EXEC-07"
anchors = ["crates/roko-cli/src/graph_execution/fast_lane.rs::FastPlanDeadline", "crates/roko-cli/src/graph_execution/time_limit.rs::RunTimeLimit"]
links = { depends_on = [], blocks = [], related = ["find-0c1982"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'FastPlanDeadline' crates/ && cargo test -p roko-cli --lib time_limit"
+++

## Problem

The FAST run deadline (`graph_execution/fast_lane.rs`: `FastPlanDeadline`, `arm_plan_deadline`, `arm_deadline`,
`plan_deadline`) and `[timeouts] plan_total_secs` (`graph_execution/time_limit.rs`: `RunTimeLimit`, `arm`, `arm_after`)
are the same mechanism written twice: a `tokio::spawn` that sleeps, then calls `interrupt.request(PlanRunInterrupt::X)`
and logs, in a struct whose `Drop` aborts the task. They differ only in the duration's source and the enum variant.
plan_runner arms one or the other (`let _time_limit = fast_deadline.is_none().then(|| time_limit::arm(...)).flatten()`).
Neither arms the forced-exit backstop (`spawn_forced_exit_deadline`) a signal stop gets, so a deadline stop that hangs
has none in a CLI run (dev.sh's own kill covers FAST only).

## Why it matters

Two modules and two Drop types for one mechanism, and an unanswered question about the forced-exit grace for time-limit
stops. Audit finding EXEC-07.

## Where

`crates/roko-cli/src/graph_execution/fast_lane.rs::FastPlanDeadline`, `crates/roko-cli/src/graph_execution/time_limit.rs::RunTimeLimit`,
`plan_runner.rs::run_graph_plan_body` (where both are armed).

## Current state

Unchanged (not reached in the 2026-12-09 refactor round, RD2).

## Plan

One `time_limit::arm(interrupt, limit, elapsed, reason: PlanRunInterrupt) -> RunTimeLimit`; FAST computes its limit from
`ROKO_FAST_PLAN_DEADLINE_SECS` (through EXEC-06's resolver) and passes `Deadline`; delete `FastPlanDeadline`. Decide
whether a time-limit stop should also arm the forced-exit grace in CLI runs (that is a behaviour change: ask first).

## Done when

`rg -n 'FastPlanDeadline' crates/` is empty and the fast_lane and time_limit unit tests pass against the merged function.
