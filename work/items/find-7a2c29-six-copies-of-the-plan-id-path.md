+++
id = "find-7a2c29"
kind = "finding"
title = "Six copies of the plan-id path sanitizer, and serve re-derives the Graph checkpoint directory itself"
status = "open"
triage = "verified"
severity = "p2"
size = "M"
subsystem = ["roko-serve"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "tmp/refactor-2026-12-09/audit/cli-exec.md#EXEC-02"
anchors = ["crates/roko-cli/src/graph_checkpoint.rs::safe_plan_component", "crates/roko-serve/src/routes/run_result.rs::graph_plan_state_dir", "crates/roko-fs/src/layout.rs::path_component"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test $(grep -rlE \"matches!\\(character, '-' \\| '_' \\| '\\.'\\)\" crates/ | wc -l) -le 1 && cargo test -p roko-serve run_result"
+++

## Problem

The plan-id path sanitizer exists in six copies: `graph_checkpoint.rs::safe_plan_component`,
`crates/roko-serve/src/routes/run_result.rs::graph_plan_state_dir`, `crates/roko-fs/src/layout.rs::path_component`,
`crates/roko-cli/src/plan.rs`, `crates/roko-cli/src/agent_serve.rs` and `graph_task_dispatch/prompt_log.rs`, all the
same `is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')` map with two different empty-case rules (`"plan"` in
graph_checkpoint/serve, `"_"` and "all dots" in roko-fs). serve's `graph_plan_state_dir` is a copy of
`safe_plan_component` plus the root, and serve then joins `checkpoint.json` / `activities.jsonl` by hand
(`routes/run_result.rs`, `routes/plans/merge.rs`). graph_checkpoint.rs spells the root `workdir.join(".roko/state/graph")`
about a dozen times; serve uses `RokoLayout::for_project(workdir).state_dir().join("graph")`.

## Why it matters

The checkpoint location is an on-disk contract between `roko plan run` and `roko serve` (and `roko status`). If one copy
changes, or `RokoLayout` gains a state-dir override that the CLI side ignores, serve silently reads nothing and shows a
run as missing; the empty-id rules already diverged. Audit finding EXEC-02.

## Where

The six functions above; `graph_checkpoint.rs::resolve_checkpoint_paths` and its `.join(".roko/state/graph")` sites;
`crates/roko-cli/src/status_view.rs`.

## Current state

Unchanged (not reached in the 2026-12-09 refactor round, RD2).

## Plan

Add `RokoLayout::graph_root()` and `RokoLayout::graph_plan_dir(plan_id)` in roko-fs/src/layout.rs using the existing
`path_component` with the `"plan"` empty-case rule (what is on disk today, so no existing directory moves), and a small
`GraphCheckpointPaths::for_plan(workdir, plan_id)` there so serve stops spelling `checkpoint.json` and `activities.jsonl`.
Make `resolve_checkpoint_paths`, every `.join(".roko/state/graph")` in graph_checkpoint.rs, status_view.rs and serve's
`graph_plan_state_dir` call it. RD1 owns roko-fs and another worker serve: coordinate.

## Done when

`rg -n "matches!\(character, '-' \| '_' \| '\.'\)" crates/ -g '!target'` returns one hit, `rg -n 'state/graph"'
crates/roko-cli/src crates/roko-serve/src` returns only test fixtures, and `cargo test -p roko-serve run_result` and
`cargo test -p roko-cli --lib graph_checkpoint` pass.

## Notes

Every current plan id is a slug, so any rule that keeps `[A-Za-z0-9._-]` maps them identically.
