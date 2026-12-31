+++
id = "dec-7a709a"
kind = "decision"
title = "Should retention expire or compact the per-run records in .roko/runs/<run>/ and the set-aside checkpoints, which grow by one per run and which every learning reader reads in full?"
status = "open"
triage = "unverified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-fs/retention"]
created = 2026-12-31
updated = 2026-12-31
source = "gap-e35f2b (round 4 wave 3): its run-history retention keeps runs/<run>/ because the learning readers read every run"
discovered_from = "agent:r4-retention-table (gap-e35f2b)"
anchors = ["crates/roko-fs/src/retention.rs::retention_policies", "crates/roko-learn/src/telemetry/rung_stats.rs::load_runs", "crates/roko-cli/src/graph_checkpoint/set_aside.rs"]
links = { depends_on = [], blocks = [], related = ["gap-e35f2b"], supersedes = [], duplicate_of = "" }
+++

## Problem

Each Graph run keeps its S01 records in `.roko/runs/<run>/` (`attempts.jsonl`, `decisions.jsonl`, `exposures.jsonl`,
`predictions.jsonl`, `manifest.json`, `census.json`, and a one-task run's `tasks.toml`). Nothing bounds them: one
directory per run, for good.

gap-e35f2b's retention table (`crates/roko-fs/src/retention.rs`) expires a finished run's event history
(`events-by-run/`, `runtime-events-by-run/`) after `[retention] run_history_days`, but keeps `runs/<run>/`, because
its readers read every run's records, with no window:

- `roko learn self-model fit/replay` (`crates/roko-cli/src/commands/learn_self_model.rs`, `ingest::read_runs`);
- `roko learn sizing` (`crates/roko-cli/src/commands/learn_sizing.rs`, `first_tries`);
- `roko learn rungs` and serve's learning route (`roko_learn::telemetry::rung_stats::load_runs`, all runs unless a
  count is asked);
- the M2 loop census (`crates/roko-learn/src/loop_audit/mod.rs`, serve's `routes/learning/loops.rs`);
- plan estimates (`crates/roko-cli/src/plan_estimate.rs`, `load_past_attempts`).

Deleting a run's records changes what each of those shows for every later run, not only for the run deleted, and
loses the dataset "a data engine that improves with use" is built on.

The same holds for the checkpoints a fresh start sets aside, `state/graph/<plan>/checkpoint.json.bak.<ms>` with
their activity logs: one more per fresh start over a stopped run, kept for good, because `roko resume <run>` can put
any of them back (`crates/roko-cli/src/graph_checkpoint/set_aside.rs`). Retention keeps the event history of a run
one of them names.

## Why it matters

The directory grows by one per run in every project (Hermes runs serve per project), and the readers above read it
whole, so they slow down with it.

## Decision needed

Which of:

1. Keep every run's records (today's behaviour): small per run, and the learning readers' input.
2. Expire them with the run's event history, under `[retention] run_history_days`, and accept that the learning
   readers fit over the window only.
3. Compact finished runs' records past the window into one dataset file per month that the learning readers read,
   and delete the directories.

## Done when

The decision is recorded, and, for 2 or 3, the retention table carries it with a test that a run in progress or
named by a checkpoint keeps its records.
