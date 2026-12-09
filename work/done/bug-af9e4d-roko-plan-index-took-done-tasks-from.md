+++
id = "bug-af9e4d"
kind = "bug"
title = "roko plan index took done tasks from Runner-v2's run-state.json, which nothing writes since 2026-09-06, so a stale local file changed the committed, CI-checked plans index"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/index"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "be39e9d47"
source = "audit cli-runner RUN-10 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC2 (runner)"
anchors = ["crates/roko-cli/src/index.rs::plan_index_entry"]
links = { depends_on = [], blocks = [], related = ["gap-082a14"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn plans_index_counts_done_tasks_from_tasks_toml_alone' crates/roko-cli/src/index.rs && ! grep -q 'fn load_run_state_completed' crates/roko-cli/src/index.rs && cargo test -p roko-cli --lib index::tests::plans_index_counts_done_tasks_from_tasks_toml_alone"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T21:31:47Z"
commit = "be39e9d47"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "be39e9d47 on work/refactor-runner. index.rs plan_index_entry counts done and ready tasks from each plan's tasks.toml alone; load_run_state_completed (the .roko/state/run-state.json overlay, written only by Runner-v2's test-only save_run_state) is deleted, so the committed, CI-checked plans/INDEX.md no longer depends on machine-local state. Red first: plans_index_counts_done_tasks_from_tasks_toml_alone (a run-state.json naming both tasks done and a Graph checkpoint must not change the render) failed before and passes after; roko-cli lib index::tests, runner:: and orchestrator:: (584) pass; clippy -p roko-cli clean. Finished plans showing done in the index is gap-082a14 (Graph runs write status back to tasks.toml)."
+++

## Problem

`roko plan index` overlaid each plan's done count from `.roko/state/run-state.json`'s `completed_tasks`
(`index.rs::load_run_state_completed`, commented "tasks.toml is never updated by plan run; completion state lives
in run-state.json"). Only Runner-v2's `persist::save_run_state` wrote that file, and it has had test callers only
since the Runner-v2 loop went (2026-09-06); Graph runs write `.roko/state/graph/<plan>/checkpoint.json`. So the
overlay never saw a run since September, while a stale pre-September file on a developer's machine still changed
the counts. Either way the index read machine-local state, although `plans/INDEX.md` is committed and CI checks
it with `roko plan index --check`: a developer who regenerated it after a local run would commit counts no other
machine renders.

## Why it matters

The deterministic plans index that tools, agents and CI read must derive from tracked files only.

## Where

- `crates/roko-cli/src/index.rs::plan_index_entry` (`collect_plan_index_entries`)

## Current state

Fixed on work/refactor-runner: the index counts done and ready tasks from each plan's `tasks.toml` alone, and the
run-state reader is gone. How a run of the plan went stays where it lives, in the Graph checkpoint, which
`roko plan status` shows.

## Plan

1. Red: `plans_index_counts_done_tasks_from_tasks_toml_alone` (a run-state.json naming both tasks done, and a
   Graph checkpoint, must not change the render).
2. Drop the overlay and its reader.

## Done when

The verify passes.

## Notes

- Plans that Graph runs finished still show not done in the index, because Graph runs never write task status
  back to `tasks.toml`: that is gap-082a14, the right place to fix it (the index then shows it, the same on every
  machine). Reading the checkpoint here instead, as the audit proposed, would make the committed index depend on
  the machine that rendered it.
- Source: tmp/refactor-2026-12-09/audit/cli-runner.md, RUN-10.
