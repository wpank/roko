+++
id = "find-277ced"
kind = "finding"
title = "Three enums and four detection sites say a try stopped at a bound, and the judged-by-checks rule for bounded tries is written twice in dispatch()"
status = "done"
triage = "verified"
severity = "p2"
size = "M"
subsystem = ["roko-cli/graph_task_dispatch"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "248a32a2f"
source = "tmp/refactor-2026-12-09/audit/cli-task.md#TASK-08"
anchors = ["crates/roko-cli/src/graph_task_dispatch/try_allowance.rs::TryBound", "crates/roko-cli/src/graph_task_dispatch/watchdog.rs::AttemptInterrupted"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'enum TryStop|enum BoundedStop|BudgetExhausted\\(String\\)' crates/roko-cli/src/graph_task_dispatch/ && grep -rqw 'fn a_bounded_try_is_judged_by_its_checks_unless_the_plan_budget_stopped_it_unchecked' crates/roko-cli/src/ && cargo test -p roko-cli --lib graph_task_dispatch::try_allowance"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T21:43:46Z"
commit = "248a32a2f"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "248a32a2f: TryBound replaces TryStop, BoundedStop and the three bound variants of AttemptInterrupted (now AttemptInterrupted::Bound); TryBound::judged_by_checks is the one rule, TryBound::error and Settlement::bounded the one mapping; call_bound is read once per unsuccessful call. A characterization test pins the rule and the mapping; rcargo test -p roko-cli --lib graph_task_dispatch 513 passed; clippy clean"
+++

## Problem

"The try stopped at a bound" was modelled three times in `graph_task_dispatch/`: `TryStop { Plan, Rung, Time }`
(try_allowance.rs), `BoundedStop { Turns, Spend, Time, Budget }` (try_allowance.rs) and the
`AttemptInterrupted::{BudgetExhausted, AllowanceSpent, TimeBound}` variants (watchdog.rs), each with `String` reasons,
converted into one another at four sites in `dispatch()` and into a `Settlement` and an error by hand in two places.
The rule "a try at its bound is judged by the task's checks on the work it left, unless the plan's budget stopped it and
the task has no checks" lived twice in `dispatch()`: a `judged` closure over `BoundedStop` and a separate filter over
`AttemptInterrupted`. Seven incident ids patched this one decision (gap-2c9412, bug-3e04a6, gap-3e770b, bug-f0007b,
bug-4fabd0, gap-e14344, bug-62ae1e).

## Why it matters

It is the heart of the retry ladder, and nobody could find it in one place. Audit finding TASK-08
(tmp/refactor-2026-12-09/audit/cli-task.md).

## Where

`crates/roko-cli/src/graph_task_dispatch/try_allowance.rs` (`TryBound`, `TryAllowance::stop`, `call_bound`,
`interrupted_at_bound`, `keep_bounded_stop`), `watchdog.rs` (`AttemptInterrupted::Bound`, `failed_call_settlement`,
`run_watched`), `attempt.rs` (`Settlement::bounded`), `graph_task_dispatch.rs` (`dispatch`).

## Current state

Done on branch work/refactor-task: one `enum TryBound { Turns, RungSpend, RungTime, PlanBudget }` replaces both enums
and the three watchdog variants (`AttemptInterrupted::Bound(TryBound)`); `TryBound::judged_by_checks` is the one
judged-by-checks rule; `TryBound::error` and `Settlement::bounded` are the one mapping to the error and the verdict;
`call_bound` (was `bounded_stop`) is computed once per unsuccessful call and also gives the unjudged plan-budget stop
the failure path settles, where it recomputed `allowance.stop(..)` before. The verdict's bound words (`turns`,
`spend`, `time`, `budget`), failure reasons and errors are unchanged; a characterization test pins the rule and the
mapping.

## Plan

Done. TASK-09 (one typed classification of a failed provider call) is filed separately.

## Done when

The verify passes.

## Notes

The failure path's arm for an unjudged rung bound stays, though a rung bound is always judged (it is reached only if
that changes).
