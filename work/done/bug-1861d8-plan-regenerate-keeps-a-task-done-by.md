+++
id = "bug-1861d8"
kind = "bug"
title = "plan regenerate keeps a task done by its id or a substring of its title, so new work reads done"
status = "done"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-cli/plan_generate"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "73b5df129"
source = "tmp/refactor-2026-12-09/audit/cli-plan.md#PLAN-12"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/cli-plan.md"
anchors = ["crates/roko-cli/src/plan_generate/pipeline.rs::preserve_completed_task_status", "crates/roko-cli/src/plan_generate/pipeline.rs::write_regenerated_plan"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn regenerated_done_keeps_an_unchanged_task_done' crates/roko-cli/src/plan_generate/ && cargo test -p roko-cli --lib regenerated_done_"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:45:11Z"
commit = "73b5df129"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "same_task (id, normalized title, files, verify commands) decides which regenerated tasks keep done; a planner-written done that is not an unchanged old done task goes back to ready; kept tasks are printed and an unparseable old tasks.toml is a warning (plan_generate/pipeline.rs). Red first: 3 of 4 new regenerated_done_ tests failed on the old id/substring matcher; green: 6/6, and the plan_authoring plan_validate serve_runtime plan_generate lib tests 275/275."
+++

## Problem

`roko plan regenerate` rewrites a plan's tasks.toml from its plan.md and then marks a regenerated task
`status = "done"` when any done task of the old plan matches it by
`old.id == task.id || old_title == normalized || old_title.contains(&normalized) || normalized.contains(&old_title)`
(`preserve_completed_task_status`). Planners number tasks `T1..Tn` afresh, so a new `T1` with different work
inherits the old `T1`'s `done`; an old done "Add tests" marks a new "Add tests for the parser edge cases" done; an
old title that normalizes to "" is contained in every title. When the old tasks.toml does not parse, `.ok()` drops
it and nothing is preserved, with no message.

## Why it matters

Nothing on the Graph path writes `status = "done"` into tasks.toml any more, so a task reads done there only
because a person marked it (or an old runner did) or because regeneration copied the mark. The Graph run itself
does not skip a task by its authored status (the audit's "plan run skips done tasks" does not hold for the Graph
engine: `plan_task_infos` converts every task and `RUNTIME_TASK_FIELDS` keeps `status` out of the fingerprint).
The false mark is read by: `roko plan list`/`plan status` and the index (progress), serve's plan task view
(`completed`), `plan_estimate` (remaining cost), queue manifests, and `outside_plan_status`: a plan set treats a
regenerated prerequisite plan whose tasks all read done as complete, so its dependents start before its new work
has run.

## Where

- `crates/roko-cli/src/plan_generate/pipeline.rs::preserve_completed_task_status` (the match),
  `write_regenerated_plan` (prints what it wrote), `ReadSource::read` (`existing: TasksFile::parse_str(..).ok()`).

## Current state

The matching rule is as described; no test covers it.

## Plan

1. Keep a task done only when it is the same task as a done task of the old plan: the same id, the same title
   (normalized), the same files and the same verify commands. Never by a title substring.
2. Print one line per task that keeps its done status, and a warning when the old tasks.toml does not parse
   (no task keeps its status then).

## Done when

Unit tests in pipeline.rs pass: a new task under an old done task's id with other work is not done; a title
substring (and an empty normalized title) marks nothing done; an unchanged task stays done; a task whose files or
checks changed is not done; an unparseable old plan yields a warning line.

## Notes

Found by the 2026-12-09 refactor audit (tmp/refactor-2026-12-09/audit/cli-plan.md, PLAN-12). Filed p2, not the
audit's p1: the Graph run does not skip authored-done tasks, so the harm is misreported progress and plan-set
prerequisites, not skipped execution.
