+++
id = "gap-4f0538"
kind = "gap"
title = "A plan that reads a file another plan of its set creates cannot run: the execution policy's PLAN_CONTEXT_MISSING knows only the plan's own tasks' outputs, not its depends_on_plan plans'"
status = "open"
triage = "verified"
severity = "p3"
size = "M"
subsystem = ["roko-cli/plan_validate"]
created = 2026-12-17
updated = 2026-12-17
last_verified = 2026-12-17
source = "work/items/gap-9310eb-the-editor-s-save-refuses-a-plan.md"
discovered_from = "gap-9310eb"
anchors = ["crates/roko-cli/src/plan_policy.rs::validate_plan_context", "crates/roko-cli/src/plan_policy.rs::transitive_dependency_outputs", "crates/roko-cli/src/runner/plan_loader.rs::load_plans"]
parent = "spec-9a3131"
links = { depends_on = [], blocks = [], related = ["gap-9310eb"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_read_prerequisite_another_plan_creates_runs' crates/roko-cli/src && cargo test -p roko-cli --lib a_read_prerequisite_another_plan_creates_runs"
+++

## Problem

A plan in a set that reads a file another plan of the set creates cannot run. The lint knows a plan's
`depends_on_plan` outputs (`plan_validate::file_reference_diagnostics` with the set's `plan_output_paths`), so it shows
no PLAN_031 for such a read. The execution policy (`plan_policy::validate_plan_context`) knows only the plan's own
tasks' outputs (`transitive_dependency_outputs`), so it reports `PLAN_CONTEXT_MISSING`, which blocks a run. Before
gap-9310eb the runner's plan loader refused that plan and `load_plans` silently left it out of the set's run; since
then `plan run`'s preflight refuses the whole set, naming the finding.

## Why it matters

`depends_on_plan` exists so a plan can build on another plan's work, and reading what the other plan wrote is the
usual way to do that. Today only archived plans and one demo use `depends_on_plan`, so nothing current is blocked.

## Where

- `crates/roko-cli/src/plan_policy.rs::validate_plan_context`, `transitive_dependency_outputs`
- `crates/roko-cli/src/plan_validate.rs::PlanChecks::plan` (where the policy's PLAN_CONTEXT_MISSING is kept as
  `shown_as_other`), `collect_plan_output_paths`
- `crates/roko-cli/src/runner/plan_loader.rs::load_plans` (loads each plan of a set on its own)

## Current state

The lint and the policy answer "is this read prerequisite there?" differently for a cross-plan read: the lint says
yes, the policy no, and every refusing layer goes by the policy.

## Plan

1. Give the policy's context check the outputs of the plans a plan depends on (`depends_on_plan`), as the lint's
   file-reference pass has them, when a set is checked; the loader's `load_plans` passes the set's outputs too.
2. Test: a set where plan B reads `b-input.md`, which plan A (B's `depends_on_plan`) writes, passes `plan run`'s
   preflight and loads both plans.

## Done when

The test below passes.
