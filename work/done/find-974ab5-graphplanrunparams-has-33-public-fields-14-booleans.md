+++
id = "find-974ab5"
kind = "finding"
title = "GraphPlanRunParams has 33 public fields (14 booleans) and no constructor; six hosts and ~28 tests spell every one, and their defaults drift"
status = "done"
triage = "verified"
severity = "p3"
size = "M"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "8b598ac99"
source = "tmp/refactor-2026-12-09/audit/cli-exec.md#EXEC-12"
anchors = ["crates/roko-cli/src/graph_execution/plan_runner.rs::GraphPlanRunParams", "crates/roko-cli/src/serve_runtime.rs"]
links = { depends_on = [], blocks = [], related = ["find-bbc874"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test $(grep -ro 'worktree_per_task_explicit: false' crates/roko-cli/src | wc -l) -le 2 && cargo test -p roko-cli --lib graph_execution::"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T13:45:29Z"
commit = "8b598ac99"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-15T12:25:26Z"
forced = false
evidence = "8b598ac99: GraphPlanRunParams is in graph_execution/run_params.rs with new(plans_dir, workdir) holding every default; the flag pairs are CheckpointMode, BudgetMode and WorktreeMode (serve and the trigger cells resolve isolation through WorktreeMode::configured), RunOutput and RunSwitches group the rest; hosts and tests name only what they change. grep -ro for worktree_per_task_explicit: false finds 0; the run_params tests and the roko-cli lib suite pass (3651 passed)."
+++

## Problem

`GraphPlanRunParams` (`crates/roko-cli/src/graph_execution/plan_runner.rs`) has 33 public fields (14 booleans) and no
`Default` or constructor; six production sites (`commands/plan.rs`, `commands/run_cmd.rs`, `run.rs`,
`serve_runtime.rs`, `worker/cloud.rs`, `graph_entry_cells.rs`) and about 28 tests spell every one. The copies already
drift: serve recomputes worktree isolation inline (`roko_config.runner.worktree_per_task &&
batch::worktree_isolation_blocker(&workdir).is_none()`) instead of calling `batch::resolve_worktree_per_task`, which does
the same plus a warning; `graph_entry_cells.rs` hard-codes `live_agent_output: ToolSteps` while serve passes its own.
Boolean pairs encode one three-state choice each: `fresh`/`force_resume`, `no_budget`/`budget_override`,
`worktree_per_task`/`worktree_per_task_explicit`.

## Why it matters

Every new run switch (about ten were added in 2026-10/11) touches 34 struct literals, and each host's defaults are
decided by copy-paste. Audit finding EXEC-12.

## Where

`plan_runner.rs::GraphPlanRunParams` and the literals named above.

## Current state

Unchanged (not reached in the 2026-12-09 refactor round, RD2).

## Plan

`impl GraphPlanRunParams { pub fn new(plans_dir, workdir) -> Self }` with today's common defaults, host presets
(`for_serve(...)`, `for_prompt_run(...)`) and struct-update syntax at the call sites; replace the boolean pairs with enums
(`CheckpointMode { Resume, Fresh, ForceResume }`, `Budget { Config, Override(f64), None }`,
`WorktreeMode { Config, Explicit(bool) }`). Tests use `GraphPlanRunParams { quiet: true, ..GraphPlanRunParams::new(dir,
repo) }`. Make serve call `resolve_worktree_per_task`.

## Done when

`rg -c 'worktree_per_task_explicit: false' crates/roko-cli/src` drops to about one, and `cargo test -p roko-cli` passes.

## Notes

Related: find-bbc874 (`cmd_plan_run_engine` takes 23 positional parameters).
