+++
id = "bug-8bc0c6"
kind = "bug"
title = "A multi-plan run's run-metrics row gets a third, unrelated run id (graph-run-<ms>) instead of the run's own"
status = "done"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "bda315434"
source = "tmp/refactor-2026-12-09/audit/cli-exec.md#EXEC-05"
anchors = ["crates/roko-cli/src/graph_execution/run_close.rs::persist_run_metrics", "crates/roko-cli/src/graph_execution/plan_runner.rs::run_graph_plan_body"]
links = { depends_on = [], blocks = [], related = ["bug-c872f6"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'graph-run-' crates/roko-cli/src/graph_execution/ && grep -rqw 'fn a_two_plan_run_keeps_its_own_id_in_its_run_metrics' crates/roko-cli/src/ && cargo test -p roko-cli --lib a_two_plan_run_keeps_its_own_id_in_its_run_metrics"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T00:52:09Z"
commit = "bda315434"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "bda315434: run_graph_plan_body takes the run id as a String and persist_run_metrics writes it for a run of several plans; the dead new_batch_run_id fallbacks are gone. Red first: a_two_plan_run_keeps_its_own_id_in_its_run_metrics read graph-run-1796863611735 for run-two-plans, green after; clippy clean"
+++

## Problem

A run of two or more plans wrote its `.roko/learn/run-metrics.jsonl` row under a third, unrelated id:
`match per_plan.as_slice() { [plan] => plan.run_id.clone(), _ => None }.unwrap_or_else(|| format!("graph-run-{}",
now_ms))`. The run's own id (the `run_id` `run_graph_plan_observed` always fills) names `status.json`,
`.roko/events.jsonl` and its index, the knowledge batch, the batch branch's run and `--json`'s `run_id`; only the
metrics row of a multi-plan run took `graph-run-<ms>`. The body's `run_id: Option<String>` is never `None`, so its two
`unwrap_or_else(super::batch::new_batch_run_id)` fallbacks could never run.

## Why it matters

The same "two unrelated ids for one run" defect bug-c872f6 fixed for attempts and events, still open for run metrics:
the cost trend (gap-de0e96) and any join of metrics to events or batches could not find multi-plan runs. Audit finding
EXEC-05.

## Where

`crates/roko-cli/src/graph_execution/run_close.rs::persist_run_metrics`,
`crates/roko-cli/src/graph_execution/plan_runner.rs::run_graph_plan_body` and `run_graph_plan_observed`.

## Current state

Fixed on branch work/refactor-exec: the body takes `run_id: String`; a multi-plan run's metrics row carries it (a single
plan's row keeps its checkpoint run, as before); the dead fallbacks are gone (`new_batch_run_id` stays: the cloud worker
uses it).

## Plan

Done.

## Done when

`a_two_plan_run_keeps_its_own_id_in_its_run_metrics` passes (red before the fix: the row said `graph-run-<ms>`).

## Notes

`rg 'graph-run-' crates/` finds no reader of the old prefix.
