+++
id = "bug-562507"
kind = "bug"
title = "Plan authoring validates a temporary copy holding only tasks.toml, so a plan with a pinned acceptance test cannot be saved or revised"
status = "open"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-cli/plan_authoring"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
source = "tmp/refactor-2026-12-09/audit/cli-plan.md#PLAN-07"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/cli-plan.md"
anchors = ["crates/roko-cli/src/plan_authoring.rs::validate_plan_source", "crates/roko-cli/src/plan_validate.rs::validate_plans_dir_impl"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_plan_with_a_pinned_acceptance_test_saves' crates/roko-cli/src/ && cargo test -p roko-cli --lib a_plan_with_a_pinned_acceptance_test_saves"
+++

## Problem

`plan_authoring::validate_plan_source` validates a plan's source text by writing it, alone, into a fresh temporary
directory (`<tmp>/<plan_id>/tasks.toml`) and running `validate_plans_dir_with_workdir` there. Every plan-relative
lookup then resolves against the temporary copy, which holds nothing but tasks.toml. PLAN_038 resolves each
`[task.accept]` `src` against the plan directory (`task_accept::accept_issues(task, plan_dir)`) and reports a missing
one as blocking, so a plan with a pinned acceptance test is refused with "src `accept/...` is missing from <tmp>".
`roko plan validate plans/<id>` passes the same file.

## Why it matters

Decision 3205 makes pinned `[task.accept]` tests the enforced form of acceptance. Any such plan is refused by
`save_plan_source` (the portal and serve editor save), by serve's validate route, and by every `roko plan revise`
attempt (`apply_revision_output` saves through `save_plan_source`, so each retry is rejected for the same reason and
burns `serve.revision_max_retries` planner calls). The two validators disagree about one file.

## Where

- `crates/roko-cli/src/plan_authoring.rs::validate_plan_source` (the temporary directory), `save_plan_source`.
- `crates/roko-cli/src/plan_validate.rs::validate_plans_dir_impl` (the per-plan rules), `validate_tasks_file`,
  `validate_file_references_with_plan_outputs` (both read tasks.toml from disk).
- Callers: `crates/roko-cli/src/serve_runtime.rs` (`validate_plan_source`, `save_plan_source`, `create_plan`).

## Current state

The per-plan rules live inline in `validate_plans_dir_impl`'s loop and read tasks.toml from disk, which is why
authoring writes a copy to lint it.

## Plan

1. Give plan_validate one per-plan entry point that takes the plan directory and the tasks.toml text
   (`validate_plan_text`), holding the rules the loop ran; `validate_plans_dir_impl` reads each file and calls it.
2. `validate_plan_source` takes the plan's real directory and calls it with the candidate text: plan-relative
   files resolve where the plan lives, and nothing is written to lint it. Serve's routes pass the discovered plan's
   directory; `create_plan` passes the directory it is about to create.

## Done when

`a_plan_with_a_pinned_acceptance_test_saves` in plan_authoring.rs passes: a plan dir with `accept/test_t.py` and a
task whose `[task.accept]` names it saves through `save_plan_source`, and `validate_plans_dir_with_workdir` on the
same plan reports the same rule ids.

## Notes

Found by the 2026-12-09 refactor audit (tmp/refactor-2026-12-09/audit/cli-plan.md, PLAN-07). serve's JSON
(`PlanSourceReport`) is unchanged; the Hermes MCP tools do not go through this path. PLAN-09 (one rule registry)
would also fold the PLAN_CONTEXT_MISSING special case that authoring adds back.
