+++
id = "bug-3b3a6f"
kind = "bug"
title = "Six writers append to rotated .roko/learn logs without the log's lock: serve's efficiency rows, judge calibration, hindsight adjustments, the homeostasis ledger, provider-model outcomes and run metrics"
status = "open"
triage = "unverified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-gate/judge"]
created = 2026-12-30
updated = 2026-12-30
source = "audit of unlocked JSONL appenders while fixing bug-551c64 (round 4 wave 3, work/r4-flake-logs, 2026-12-30)"
discovered_from = "item:bug-551c64"
anchors = ["crates/roko-serve/src/dispatch.rs::EfficiencyTracker::record_event", "crates/roko-gate/src/judge_calibration.rs::append_calibration_record", "crates/roko-learn/src/hindsight.rs::append_new_adjustments", "crates/roko-learn/src/homeostasis/ledger.rs::append", "crates/roko-learn/src/provider_model_outcome.rs::ProviderModelOutcomeStore::append", "crates/roko-learn/src/run_metrics.rs::append_run_metrics"]
links = { depends_on = [], blocks = [], related = ["bug-551c64", "bug-cc81ce", "bug-950251"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -Eq 'append_jsonl_line(_relaxed)?_sync|lock_jsonl' crates/roko-serve/src/dispatch.rs && grep -Eq 'append_jsonl_line(_relaxed)?_sync|lock_jsonl' crates/roko-gate/src/judge_calibration.rs && grep -Eq 'append_jsonl_line(_relaxed)?_sync|lock_jsonl' crates/roko-learn/src/hindsight.rs && grep -Eq 'append_jsonl_line(_relaxed)?_sync|lock_jsonl' crates/roko-learn/src/homeostasis/ledger.rs && grep -Eq 'append_jsonl_line(_relaxed)?_sync|lock_jsonl' crates/roko-learn/src/provider_model_outcome.rs && grep -Eq 'append_jsonl_line(_relaxed)?_sync|lock_jsonl' crates/roko-learn/src/run_metrics.rs"
+++

## Problem

Six writers append to rotated `.roko/learn` logs without the log's lock. `roko_fs::log_rotation` rotates every
live `.roko/learn/*.jsonl` by renaming it under `<log>.jsonl.lock` (`rotatable_jsonl_paths`, `lock_jsonl`), and
serve's retention rotates `learn/efficiency.jsonl` from 20 MiB. A row appended without that lock while a rotation
renames the log lands in the archive generation (bug-cc81ce, for `costs.jsonl`), and one appended while a writer
rewrites the log in place (`roko_learn::efficiency::null_ambiguous_gate_failed_entries`) is lost:

| Writer | Log |
|---|---|
| `crates/roko-serve/src/dispatch.rs::EfficiencyTracker::record_event` (tokio `OpenOptions` append) | `learn/efficiency.jsonl` |
| `crates/roko-gate/src/judge_calibration.rs::append_calibration_record` (plan-run judge and audit B3 judge) | `learn/judge-calibration.jsonl` |
| `crates/roko-learn/src/hindsight.rs::append_new_adjustments` | `learn/episode-adjustments.jsonl` |
| `crates/roko-learn/src/homeostasis/ledger.rs::append` (`telemetry/writer.rs` writes the same file locked) | `learn/controller.jsonl` |
| `crates/roko-learn/src/provider_model_outcome.rs::ProviderModelOutcomeStore::append` | `learn/provider-model-outcomes.jsonl` |
| `crates/roko-learn/src/run_metrics.rs::append_run_metrics` (`roko_core::io::append_jsonl`) | `learn/run-metrics.jsonl` |

Three more stores append the same way but nothing in production builds their paths yet:
`section_outcome.rs::SectionOutcomeStore::append_many` (meant for `learn/section-outcomes.jsonl`),
`routing_log.rs::RoutingDecisionLogStore::append` / `append_blocking`, and `wal.rs::WalWriter`
(`learn/wal.jsonl`).

## Why it matters

Goal tooling: these logs feed routing, the learn views, M1's controller and the run trend. A rotation should cost no
row. bug-551c64 moved the Graph run's efficiency, gate-failure and helper-call rows and ACP's efficiency rows onto
the locked appender; these are the rest.

## Where

The table's functions. The locked appender is `roko_fs::log_rotation::append_jsonl_line_sync` (rotation, the torn-line
rule and secret redaction in one locked step); a writer that needs async wraps it in `spawn_blocking`, as
`graph_task_dispatch/tui_forward.rs::append_learn_row` does.

## Current state

Found by an audit of unlocked appenders while fixing bug-551c64 (round 4 wave 3, work/r4-flake-logs, 2026-12-30).
hindsight's duplicate check reads only the live file, so after a rotation it can also append adjustments already
recorded in the archive.

## Plan

1. Route each writer in the table through `append_jsonl_line_sync` with `ROTATE_AT_MB` (roko-gate may need roko-fs as
   a dependency, or the row handed to a caller that has it).
2. A test per writer, or one shared one, that the append waits for the log's lock and reads after a torn last line
   (bug-551c64's `a_graph_efficiency_row_appends_under_the_log_lock` is the shape).
3. Either wire the three latent stores through the same appender or delete them.

## Done when

No writer of a live `.roko/learn/*.jsonl` appends without its lock, and the `[[verify]]` passes.
