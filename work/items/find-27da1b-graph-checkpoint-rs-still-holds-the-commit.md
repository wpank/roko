+++
id = "find-27da1b"
kind = "finding"
title = "graph_checkpoint.rs still holds the commit protocol, cost, resume, set-aside and abandoned-attempt settlement in one 3,800-line module, and AbandonedCostRow re-declares the dispatcher's SettledCostRow"
status = "open"
triage = "unverified"
severity = "p3"
size = "M"
subsystem = ["roko-cli/graph_checkpoint"]
created = 2026-12-15
updated = 2026-12-15
source = "refactor round 2026-12-15, worker R2-2 (exec), closing find-ecb1d1"
discovered_from = "find-ecb1d1"
anchors = ["crates/roko-cli/src/graph_checkpoint.rs", "crates/roko-cli/src/graph_task_dispatch/feedback.rs::SettledCostRow"]
links = { depends_on = [], blocks = [], related = ["find-ecb1d1"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'struct AbandonedCostRow' crates/roko-cli/src/graph_checkpoint.rs && awk '/^mod tests/{exit} {n++} END{exit !(n<1000)}' crates/roko-cli/src/graph_checkpoint.rs && cargo test -p roko-cli --lib graph_checkpoint"
+++

## Problem

find-ecb1d1 gave graph_checkpoint one typed loader (`CheckpointView`) and moved its status readers into
`graph_checkpoint/view.rs`, with `canonical_plan_dir` and `GraphCheckpointPaths::in_dir` as the one spelling of a
checkpoint's place and files. The rest of the module is still one file of about 3,800 non-test lines (plus 2,500 of
tests): the commit protocol (`CheckpointCommits`, generations, the BLAKE3 prefix), the plan's cost
(`GraphCostLedgerCheckpoint`, holds), resume and generation selection, set-aside and restore of old checkpoints, the
resume preview, plan conversion helpers, and the settlement of abandoned attempts, whose `AbandonedCostRow`
re-declares the shape of `graph_task_dispatch/feedback.rs`'s `SettledCostRow` "in the shape the dispatcher writes".

The views that read several facts of one plan (plan_status_view, diagnose, status_view, plan_set) still call the free
readers one by one, each reading the manifest again.

## Why it matters

Each concern is another reason to change the same file, and the cost-row copy can drift from the dispatcher's.

## Where

`crates/roko-cli/src/graph_checkpoint.rs`; `crates/roko-cli/src/graph_task_dispatch/feedback.rs::SettledCostRow`.

## Plan

1. Move, unchanged, into child modules of graph_checkpoint (they see its private items, so few visibility changes):
   `commit.rs`, `cost.rs`, `resume.rs`, `set_aside.rs`, `abandoned.rs`, the tests beside what they test.
2. Make `SettledCostRow` and `AttemptKeyed` `pub(crate)` and build the abandoned cost row with them.
3. Move the multi-reader views onto one `CheckpointView::load` each.

## Done when

graph_checkpoint.rs holds the types and paths only (under about 1,000 non-test lines), `AbandonedCostRow` is gone, and
the graph_checkpoint, plan status and diagnose tests pass.
