+++
id = "find-43f45b"
kind = "finding"
title = "SPENT is computed five ways for one run; roko run's report sums episodes, which miss abandoned attempts and refused dispatches"
status = "open"
triage = "verified"
severity = "p2"
size = "M"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "tmp/refactor-2026-12-09/audit/cli-exec.md#EXEC-13"
anchors = ["crates/roko-cli/src/run.rs::run_prompt", "crates/roko-cli/src/graph_execution/run_view.rs", "crates/roko-cli/src/graph_execution/run_close.rs::RunReport"]
links = { depends_on = [], blocks = [], related = ["find-765147", "bug-80c642", "gap-2cd0ec"], supersedes = [], duplicate_of = "" }
+++

## Problem

One run's SPENT is computed five ways: the live footer (`graph_execution/run_view.rs`, per task the max
`attempt_cost_usd` of each attempt's `CallCost` events); the summary and `--json` (`run_close.rs` / the body: the sum of
`plan_budget_snapshot(..).spent_usd`); `roko run`'s report (`run.rs::run_prompt`: `cost: Some(episodes.iter().map(|e|
e.usage.cost_usd).sum())`, episodes read back from `.roko/episodes.jsonl` after a byte offset, or the run dir's own
`episodes.jsonl` "when learning is frozen"); the checkpoint's `committed.spent_micro_usd` (what `roko plan status` and
`roko diagnose` read since 8aba09b6b); and serve's run summary over `attempt_settled` rows (bug-80c642). The episode log
has no row for an attempt a crash abandoned (settled into attempts.jsonl and learn/costs.jsonl by
`settle_abandoned_attempts`), and refused-dispatch costs are booked to the plan budget (bug-8bcd98) but not to an
episode, so `roko run`'s cost can read lower than the plan's committed spend for the same run, and depends on the
learning settings.

## Why it matters

Design system §4.8 asks for one definition of SPENT on every surface (run readings: one definition); a person
comparing `roko run`'s cost line with `roko plan status` or the portal sees different money. Audit finding EXEC-13.

## Where

`crates/roko-cli/src/run.rs::run_prompt` (the episode sum), `crates/roko-cli/src/graph_execution/run_view.rs`,
`crates/roko-cli/src/graph_execution/run_close.rs::RunReport`, `crates/roko-cli/src/graph_task_dispatch/budget.rs`
(`plan_budget_snapshot`), `crates/roko-cli/src/graph_checkpoint.rs` (`CommittedGeneration::spent_micro_usd`).

## Current state

Unchanged (not reached in the 2026-12-09 refactor round, RD2). Since 104109cd7 (find-b6a2af) the committed generation
is the plan's only cost store, which makes it the natural single reader.

## Plan

1. Give the plan budget one public reader of the committed figure (`PlanBudget::spent_micro_usd()` = what the last
   generation committed) and make the summary, `--json`, `run_prompt` and the run view's final line read it (for
   `run_prompt`: the dispatcher's `plan_budget_snapshot` after the run, or the checkpoint's `committed.spent_micro_usd`).
2. Keep the live footer's event-driven figure while the run goes, and reconcile it to the committed figure in
   `RunView::finish`.
3. Drop the episode sum in run.rs.

## Done when

An end-to-end prompt-run test with a fake provider that reports cost: `report.cost` equals the checkpoint's
`committed.spent_micro_usd / 1e6`, including after a refused dispatch; the run_view snapshot tests pass.

## Notes

`roko run --json` and ACP consumers of `WorkflowRunReport.cost` (roko-acp `bridge_events/cost.rs`) then see the committed
figure, which is the intended one. Related: find-765147 (the read-only views disagree on spend), gap-2cd0ec and
bug-29f52f (a resume's TIME).
