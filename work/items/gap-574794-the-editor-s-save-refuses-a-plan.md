+++
id = "gap-574794"
kind = "gap"
title = "The editor's save refuses a plan that reads a file a plan it depends on writes: validate_plan_source checks the plan alone, with no plan outputs, while plan validate and plan run on the set take it"
status = "open"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/plan_validate"]
created = 2026-12-22
updated = 2026-12-22
last_verified = 2026-12-22
source = "work/r3-plan-prereqs (gap-4f0538), 2026-12-22"
discovered_from = "gap-4f0538"
anchors = ["crates/roko-cli/src/plan_authoring.rs::validate_plan_source", "crates/roko-cli/src/plan_validate.rs::collect_plan_output_paths"]
parent = "spec-9a3131"
links = { depends_on = [], blocks = [], related = ["gap-4f0538", "gap-9310eb"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn the_save_takes_a_plan_that_reads_what_a_plan_beside_it_writes' crates/roko-cli/src && cargo test -p roko-cli --lib the_save_takes_a_plan_that_reads_what_a_plan_beside_it_writes"
+++

## Problem

The editor's save refuses a plan that reads a file a plan it depends on writes. `plan_authoring::validate_plan_source`
checks the source as one plan on its own (`validate_plan_text` with no plan outputs), so when plan `b` declares
`depends_on_plan = ["a"]` and reads `b-input.md`, which only plan `a` writes, the execution policy reports
`PLAN_CONTEXT_MISSING` for the read, a finding that blocks, and the save refuses `b` until `a` has run and left the
file in the workspace. `plan validate plans` and `plan run plans` take the same pair of plans (gap-4f0538).

## Why it matters

`depends_on_plan` exists so one plan can build on another's work, and the portal's editor, serve's validate, save and
create routes and `roko plan revise` all go through this check: a person cannot save the second plan of such a pair,
though the set runs.

## Where

- `crates/roko-cli/src/plan_authoring.rs::validate_plan_source` (passes an empty `PlanOutputs`)
- `crates/roko-cli/src/plan_validate.rs::collect_plan_output_paths` (what a set's plans write, by plan id)
- serve's plan validate/save/create routes, which call it with the plan's directory under the workspace's `plans/`

## Current state

Since gap-4f0538 the lint's file-reference pass, the execution policy, `plan run`'s preflight and the runner's
`load_plans` give a plan of a set the outputs of the plans it depends on. The save checks one plan, as
`roko plan validate plans/<plan>` does, and has none.

## Plan

1. Decide which set a saved plan belongs to: the plans beside it under the workspace's plans directory, as `plan run
   plans` would load them, is the natural answer.
2. Have `validate_plan_source` collect that set's outputs (`collect_plan_output_paths` over its tasks.toml files, the
   saved plan's new source in place of its file on disk) and pass them to `validate_plan_text`.
3. Test: saving `b` beside `a` succeeds; saving `b` alone is still refused.

## Done when

The test below passes: the save accepts a plan whose read prerequisite a plan it depends on, beside it, writes.

## Notes

- A set's outputs are keyed by `[meta] plan`, while the scheduler (`plan_set_order`) and the loader name a plan by its
  directory; the two agree for every plan in `plans/` today (0 of 34 differ), but a plan whose `[meta] plan` is not
  its directory name would lose its outputs to a `depends_on_plan` that names the directory.
