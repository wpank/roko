+++
id = "find-3d7c29"
kind = "finding"
title = "roko status parsed every run's checkpoint manifest four times, read the costs log and ran git once per run, for all runs ever, to show five"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli/status"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "63b9c6480"
source = "audit performance PERF-06 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/performance.md#PERF-06"
anchors = ["crates/roko-cli/src/status_view.rs::run_records", "crates/roko-cli/src/status_view.rs::collect_shown", "crates/roko-cli/src/graph_execution/batch.rs::MergeCommands", "crates/roko-learn/src/costs_log.rs::runs_priced_as"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn status_reads_only_the_runs_it_lists' crates/roko-cli/src/status_view.rs && grep -qw 'fn merge_commands_read_at_once_are_merge_commands' crates/roko-cli/src/graph_execution/batch.rs && cargo test -p roko-cli --lib -- status_reads_only_the_runs_it_lists merge_commands_read_at_once_are_merge_commands"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T19:05:11Z"
commit = "63b9c6480"
forced = false
evidence = "63b9c6480: roko status reads each run checkpoint manifest once into a CheckpointView (crates/roko-cli/src/status_view.rs::run_records); every delivered run merge command comes from three git for-each-ref calls whatever the number of runs (graph_execution/batch.rs::MergeCommands, which answers as merge_command does, branch by branch: merge_commands_read_at_once_are_merge_commands); the listed runs estimated rates from one read of the costs log (roko_learn costs_log::runs_priced_as). The text (collect_shown) inspects only the five runs it lists, counts the rest and takes Next from every run; --json and roko show (collect) list every run as before. status_reads_only_the_runs_it_lists checks the shown lines equal the full ones. Measured: on a 300-run synthetic workspace roko status took 8-24 s with main binary and 0.2-0.5 s with this one, text and --json byte-identical; on a copy of the main checkout runs, status, --json status and show costs print the same bytes from both. Not done: the two O(file) reads of the costs log for the workspace totals (daily_cost, unpriced_calls) remain; they do not grow with runs."
+++

## Problem

`roko status` read every run on record to show five: per checkpoint under `.roko/state/graph/` it read and parsed
the manifest four times (a raw read, `canonical_checkpoint_status_now`, `inspect_canonical_checkpoint`,
`recorded_batch_delivery`), inspected the checkpoint (which reads the run's activity log), read the whole costs log
once per run (`run_priced_as`), and for every delivered run ran one or two `git merge-base --is-ancestor`
processes (`batch::merge_command`). Only `SHOWN_RUNS` (5) rows are printed.

## Why it matters

`roko status` is the command people and Hermes run most; its cost grew with every run ever (300 runs: ~1,200 JSON
parses and up to 600 git processes per call). Audit PERF-06 (p3) of the round-4 performance audit.

## Where

- `crates/roko-cli/src/status_view.rs`: `run_records`, `RunRecord::entry`, `collect`, `collect_shown`.
- `crates/roko-cli/src/graph_execution/batch.rs::MergeCommands`.
- `crates/roko-learn/src/costs_log.rs::runs_priced_as`.
- `crates/roko-cli/src/graph_checkpoint/view.rs::CheckpointView::updated_at_ms`.

## Current state

Fixed on `work/r4-cli-status`. Each manifest is read once into a `CheckpointView` (status, run id, time, delivery
branch); the merge commands of every delivered run come from three `git for-each-ref` calls whatever the number of
runs (`MergeCommands`, which answers as `merge_command` does, branch by branch); the estimated rates of the listed
runs come from one read of the costs log. The checkpoint inspection (passed tasks, SPENT) runs only for the runs a
view lists: the text (`collect_shown`) the newest five, counting the rest and taking Next from every run on record;
`--json` and `roko show` (`collect`) every run, as before. The output is the same: the text's lines from
`collect_shown` equal those from `collect`, and the JSON keeps its keys and their order.

## Plan

Done as above.

## Done when

`status_reads_only_the_runs_it_lists` (status_view.rs) and `merge_commands_read_at_once_are_merge_commands`
(batch.rs) pass.

## Notes

Not done: `roko status` still reads the costs log twice for the workspace totals (`daily_cost(31)`, which also reads
rotated archives, and `unpriced_calls`, the live file only); that cost does not grow with the number of runs. A
listed run's inspection still parses its manifest itself (typed, with migration) besides the view's read.
