+++
id = "find-bbc874"
kind = "finding"
title = "cmd_plan_run_engine takes 23 positional parameters, ten of them bools, so swapping two adjacent flags compiles and silently changes a run"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "b4d8ee639"
source = "audit agent-cmd CMD-17 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/commands/plan.rs::cmd_plan_run_engine"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'pub(crate) struct PlanRunArgs' crates/roko-cli/src/commands/plan.rs && ! grep -q 'too_many_arguments' crates/roko-cli/src/commands/plan.rs && cargo test -p roko-cli --bin roko cli_parses_plan_resume_flag"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T15:41:46Z"
commit = "b4d8ee639"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-16T15:15:20Z"
forced = false
evidence = "b4d8ee639: PlanCmd::Run(PlanRunArgs); cmd_plan_run_engine(plans_dir, workdir, cli, &PlanRunArgs) builds GraphPlanRunParams by field name; roko run <plan-dir> and roko resume build PlanRunArgs { .., ..PlanRunArgs::for_plans(dir) }. The plan-run parse tests in main_tests use the struct; bin suite 422 passed, clippy clean."
+++

## Problem

the call passes `resume_plan.as_deref(), fresh, force_resume, max_retries, max_tasks, budget_override, no_budget, frozen_learning, no_holdout, no_audit, effective_model_override.clone(), dangerously_skip_permissions, log_file.as_deref(), worktree_flag, rich_topology, promote.clone(), no_tui, max_parallel_plans..., fail_fast, force` positionally; swapping two adjacent bools (`no_holdout`, `no_audit`) compiles and silently changes a run.

## Why it matters

the most important command's options travel as an unnamed tuple; every new flag edits three places; `roko run plans/<dir>` (run_cmd.rs:420) and `roko resume` (plan.rs:2320-2330) rebuild a full `PlanCmd::Run` literal just to get here.

## Where

crates/roko-cli/src/commands/plan.rs:3506-3622 (definition), plan.rs:1401-1428 (the only call)

## Current state

Not done in the 2026-12-09 refactor round (RC3 reached CMD-01..06, 08, 12 and 13 on work/refactor-cmd). Note
that work/refactor-cmd already removed the per-command `--workdir`/`--json` fields, the deprecated commands and
the typed-overrides layer, so line numbers in the audit text below have moved.

## Plan

make `PlanCmd::Run` a tuple variant over `#[derive(Args)] struct PlanRunArgs` and pass `&PlanRunArgs` (or a `PlanRunOptions` derived from it, replacing the unused `resolved_overrides::PlanRunInput`, CMD-12). `roko run plans/<dir>` and `roko resume` then build `PlanRunArgs { plans_dir, resume_plan, ..Default::default() }`.

## Done when

`cargo clippy` (`too_many_arguments` allow can be removed); the plan-run parse tests in main_tests.rs.

## Notes

Risk: none external.
Audit: tmp/refactor-2026-12-09/audit/cli-cmd.md CMD-17 (existing: none   reverses: none).
