+++
id = "find-f7160c"
kind = "finding"
title = "run_graph_plan_body is a 1,770-line function and plan_runner.rs 13,000 lines: every run phase lands in one scope"
status = "done"
triage = "verified"
severity = "p2"
size = "L"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "79a545d00"
source = "tmp/refactor-2026-12-09/audit/cli-exec.md#EXEC-03"
anchors = ["crates/roko-cli/src/graph_execution/plan_runner.rs::run_graph_plan_body", "crates/roko-cli/src/graph_execution/run_close.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "awk '/^async fn run_graph_plan_body/{s=NR} s && /^}/{print NR-s; exit}' crates/roko-cli/src/graph_execution/plan_runner.rs | awk '{exit !($1 < 300)}' && cargo test -p roko-cli --lib graph_execution::"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T14:21:47Z"
commit = "79a545d00"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "L"
claimed_at = "2026-12-15T12:25:26Z"
forced = false
evidence = "79a545d00: run_graph_plan_body is 148 lines (the verify's awk measure), its phases child modules of plan_runner with module docs: run_setup.rs, run_services.rs, plan_set_driver.rs, and run_close::close_run for the end of the run; the guards that live as long as the run travel in RunSetup/RunServices/PlanSetRun. roko-cli lib suite 3649 passed unchanged. Not done, and optional for this item: signals.rs (the stop request, signal guard and forced exit) and a module for run_one_plan with its delivery and plan check; plan_runner.rs is 11,316 lines, about 6,500 of them tests."
+++

## Problem

`run_graph_plan_body` in `crates/roko-cli/src/graph_execution/plan_runner.rs` was a 1,770-line function (plan_runner.rs
12,986 lines; `run_one_plan` 820). It destructures every `GraphPlanRunParams` field and runs ~80 commented phases in one
scope: plan load and filter, acceptance pinning, config/provider/extension build, gate env limits, disk admission, run
view, rung probes, the spec gate with red-on-base, learning sinks, the plan-set scheduler, TUI thread, control channel,
inject socket, the plan-set driver loop, batch promotion, learning save, run metrics, rung report, `--json` and the
summary. The module also holds process-wide signal handling and stderr redirection.

## Why it matters

Every feature lands as one more phase in the same function (its comments cite ~60 bug/gap ids), so nothing can be
tested without a full run, and early `?` returns leave cleanup to Drop guards scattered through the body. Audit finding
EXEC-03.

## Where

`crates/roko-cli/src/graph_execution/plan_runner.rs::run_graph_plan_body`, `run_one_plan`; the new
`crates/roko-cli/src/graph_execution/run_close.rs`.

## Current state

Step 1 done on branch work/refactor-exec: the close of a run moved to `run_close.rs` (`close_batch`,
`save_run_learning`, `persist_run_metrics`, `rung_report`, `RunReport::print_json` / `print_summary`), moves only, with
a module doc on the order the body calls them in. `run_graph_plan_body` is 1,346 lines. Still in the body: setup,
services, the TUI/control/inject plumbing and the driver loop.

## Plan

Keep behaviour identical; one module per step, each with its own commit and the existing end-to-end tests as the net:

1. Done: `run_close.rs`.
2. `plan_set_driver.rs`: the driver loop (from `// ── Plan-set driver` to `drop(running)`), `PlanControl`,
   `RoutedCommands`, `route_execution_commands`, `report_blocked_plan`, returning the run's results
   (`plan_outcomes`, `plan_task_verdicts`, `plan_unverified_work`, `stopped_by`, `reran_plans`, `first_error`,
   `total_output_count`, `all_succeeded`); `run_close::PlanSetResults` would then own its maps.
3. `run_setup.rs`: `RunSetup::prepare(params)` for plan load/filter/pin, config with run switches, time limit, gate
   limits, disk admission, run view, rung probes and the spec gate (they return early with `RunExit` or `Err`).
4. `run_services.rs`: the factory, extensions, probes, learning/feedback object graph, batch and worktrees, conductor,
   dispatcher and agent slots, as one struct.
5. `signals.rs`: `PlanRunInterrupt(Handle)`, the signal guard, the forced exit, the running-checkpoint registry and the
   stderr redirect (updates ~13 import sites; see EXEC-15 for folding the registry into `OPEN_COMMITS`).

Mind the Drop order: the TUI restores the terminal before the summary prints, and each plan's checkpoint closes before
`RunCompleted` is published.

## Done when

`run_graph_plan_body` is under 300 lines (the verify's static part) and `cargo test -p roko-cli --lib graph_execution::`
passes unchanged.

## Notes

`GraphPlanRunParams` (33 fields) is EXEC-12; the multi-plan run-metrics id is EXEC-05.
