+++
id = "bug-0fc2bb"
kind = "bug"
title = "The daily-budget and costs-log tests stamped records with the clock and asked the clock for today separately, so a run across midnight UTC read the day after its records"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/graph_task_dispatch", "roko-learn/costs_log"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "b27e91d68"
source = "audit flaky-tests FLK-11 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/flaky-tests.md#FLK-11"
anchors = ["crates/roko-cli/src/graph_task_dispatch/budget.rs::GraphDailyBudget", "crates/roko-cli/src/graph_task_dispatch/budget.rs::test_day", "crates/roko-learn/src/costs_log.rs::daily_cost_through"]
links = { depends_on = [], blocks = [], related = ["bug-3e2d76"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'today: fn() -> chrono::NaiveDate' crates/roko-cli/src/graph_task_dispatch/budget.rs && grep -qw 'fn test_day' crates/roko-cli/src/graph_task_dispatch/budget.rs && grep -q 'async fn daily_cost_through' crates/roko-learn/src/costs_log.rs && cargo test -p roko-learn --lib costs_log && cargo test -p roko-cli --lib graph_task_dispatch::budget::tests"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T14:06:32Z"
commit = "8aafa39b3"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "8aafa39b3: GraphDailyBudget holds today as fn() -> NaiveDate, the clock UTC day by default, and the budget reads the day only through it; the daily tests fix it to test_day() (2026-06-15) and stamp their costs logs at noon of that day or the day before. CostsLog::daily_cost is daily_cost_through(today, days) with the clock day; the costs-log fixtures are stamped on a fixed day and read that day. The fixed day is half a year from the wall clock, so the tests passing shows that nothing they check reads its day from the clock. Shown first with a temporary test (never committed) that stamped records from the clock day, as main did, and read the window ending one day later, as a run across midnight does: the record left the last day of the window. At 16 threads, graph_task_dispatch::budget (47 tests) and costs_log (8 tests) pass 10 of 10 runs. Suites under rcargo for the seven touched crates: 10945 passed, 0 failed, 60 ignored; clippy -D warnings clean; nightly fmt."
+++

## Problem

The daily-budget tests (roko-cli `graph_task_dispatch/budget.rs`) and the costs-log tests (roko-learn
`costs_log.rs`) stamped their fixture records with `Utc::now()` and then asked for "today" separately: the test
computed `Utc::now().date_naive()` itself, or the code under test did (`GraphTaskDispatcher::daily_baseline` and
`daily_dispatch_stop`, `CostsLog::daily_cost`). A run that crossed 00:00 UTC between the two reads stamped one day
and read the next: `graph_daily_budget_blocks_dispatch` would find no spend and admit the dispatch,
`the_runs_own_spend_counts_toward_the_daily_ceiling` would see no stop, `a_new_utc_day_reads_the_costs_log_again`
would compare against the wrong day, and `cost_aggregations_cover_model_plan_and_daily_trends` would read its three
days shifted by one.

## Why it matters

CI runs at any hour. The window is milliseconds a day, so a failure would be unreproducible; bug-3e2d76 was a test
that failed on some dates.

## Where

- `crates/roko-cli/src/graph_task_dispatch/budget.rs::GraphDailyBudget` (`today`), `daily_baseline`,
  `daily_dispatch_stop`, and the tests from `test_day` on.
- `crates/roko-learn/src/costs_log.rs::CostsLog` (`daily_cost`, `daily_cost_through`) and its tests.

## Current state

Fixed on branch `work/r3-flakes-env`:

- `GraphDailyBudget` holds `today: fn() -> NaiveDate`, the clock's UTC day by default; the budget reads the day
  only through it. The daily tests' dispatcher (`daily_dispatcher`) fixes it to `test_day()` (2026-06-15) and stamps
  the costs log at noon of that day or the day before (`test_noon`).
- `CostsLog::daily_cost(days)` is `daily_cost_through(today, days)` with the clock's day; the test passes its day.
  The costs-log fixtures are stamped at noon of a fixed day and query that day (`spend_on` already took one).

The fixed day is half a year from the wall clock, so the tests passing shows that no day the budget or the log
reads comes from the clock.

## Plan

As above: a fixed day in the fixtures, and the day passed in where the code picked it, as
`detect_provider_exhaustion_at(…, now)` does in roko-agent.

## Done when

The budget and costs-log tests pass whatever the wall clock says; the `[[verify]]` runs them.

## Notes

Found by the round-3 flakiness audit (FLK-11). `recent_cost_rate_and_spike_detection_use_recent_records_only` still
reads the clock on both sides, deliberately: it measures a 10-minute window, not a day.
