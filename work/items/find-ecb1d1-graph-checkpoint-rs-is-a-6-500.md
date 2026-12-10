+++
id = "find-ecb1d1"
kind = "finding"
title = "graph_checkpoint.rs is a 6,500-line module whose ~15 public readers each re-read and re-parse checkpoint.json their own way"
status = "open"
triage = "verified"
severity = "p2"
size = "L"
subsystem = ["roko-cli/graph_checkpoint"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "tmp/refactor-2026-12-09/audit/cli-exec.md#EXEC-14"
anchors = ["crates/roko-cli/src/graph_checkpoint.rs::recorded_batch_delivery", "crates/roko-cli/src/graph_checkpoint.rs::canonical_checkpoint_status_now", "crates/roko-cli/src/graph_checkpoint.rs::settle_abandoned_attempts"]
links = { depends_on = [], blocks = [], related = ["find-765147", "bug-4026d8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "awk '/^mod tests/{exit} /join\\(\"checkpoint.json\"\\)/{n++} END{exit !(n<=1)}' crates/roko-cli/src/graph_checkpoint.rs && cargo test -p roko-cli --lib graph_checkpoint"
+++

## Problem

`crates/roko-cli/src/graph_checkpoint.rs` (about 6,500 lines, tests from ~4,100) holds the commit protocol
(`CheckpointCommits`, generations, the BLAKE3 prefix), the plan's cost (`GraphCostLedgerCheckpoint`), resume and
generation selection, set-aside/restore of old checkpoints, the resume preview, plan conversion helpers
(`convert_plan`, `plan_task_infos`), writers into roko-learn's telemetry (abandoned `AttemptVerdictRecord`s into
`.roko/runs/<run>/attempts.jsonl` and hand-built `learn/costs.jsonl` rows via `AbandonedCostRow`), and ~15 public status
readers (`plan_of_run`, `recorded_batch_run`, `recorded_run_batch_branch`, `recorded_batch_delivery`,
`canonical_checkpoint_status(_now)`, ...). Most readers rebuild the path
(`workdir.join(".roko/state/graph").join(safe_plan_component(plan_id)).join("checkpoint.json")`) and parse with a
private partial struct or raw `serde_json::Value` indexing, bypassing `read_manifest`'s migration and validation.
`canonical_checkpoint_status` and `canonical_checkpoint_status_now` differ only in whether a dead `running` checkpoint
reads `interrupted`. `AbandonedCostRow` re-declares the shape of `graph_task_dispatch/feedback.rs`'s `SettledCostRow`
"in the shape the dispatcher writes".

## Why it matters

A view that calls several readers (plan status, diagnose, serve) reads the file several times and can mix two
generations; each reader is another place to update when an extension's shape changes; the cost-row copy will drift from
the dispatcher's. Audit finding EXEC-14.

## Where

`crates/roko-cli/src/graph_checkpoint.rs`: the readers named above, `settle_abandoned_attempts`, `AbandonedCostRow`.

## Current state

Partly started in the 2026-12-09 refactor round (RD2): `recorded_plan_check_failure` and `canonical_task_outcomes` read
through `canonical_extensions` / `extension_value` and a typed `PlanVerifyRecord` (9b1504a19, find-7d4430); the cost
ledger is gone from v5 checkpoints (104109cd7, find-b6a2af). The rest is as described.

## Plan

1. Split into `graph_checkpoint/{mod.rs (types, paths), commit.rs, cost.rs, resume.rs, set_aside.rs, abandoned.rs,
   view.rs}`, moves only.
2. In view.rs add `CheckpointView::load(workdir, plan_id) -> Option<CheckpointView>` that reads once through
   `read_manifest` and exposes typed accessors (`status_now()`, `task_outcomes()`, `stop_cause()`, `batch()`,
   `plan_check_failure()`, `run_id()`); turn the free readers into thin wrappers, then migrate callers (plan_status_view,
   diagnose, status_view, plan_set).
3. Make `SettledCostRow`/`AttemptKeyed` `pub(crate)` and build the abandoned row with them.

## Done when

`rg -n 'join\("checkpoint.json"\)' crates/roko-cli/src -g '!**/tests*'` returns one hit (the path helper); the
graph_checkpoint, plan status and diagnose tests pass.

## Notes

roko-serve reads the same files with its own code (EXEC-02, filed separately); keep field names stable. Related:
find-765147 (the read-only views walk `.roko/` each their own way), bug-4026d8 (unsynced manifest writes).
