+++
id = "gap-9310eb"
kind = "gap"
title = "The editor's save refuses a plan with a non-blocking error (PLAN_CONCURRENT_OVERLAP) that plan run runs, and the runner's plan loader checks only the policy layer: one validate_plan that every layer refuses on blocks_run"
status = "open"
triage = "verified"
severity = "p3"
size = "M"
subsystem = ["roko-cli/plan_validate"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
source = "tmp/refactor-2026-12-09/audit/cli-plan.md#PLAN-09"
discovered_from = "gap-099918"
anchors = ["crates/roko-cli/src/plan_authoring.rs::validate_plan_source", "crates/roko-cli/src/runner/plan_loader.rs::load_plan", "crates/roko-cli/src/plan_rules.rs::blocks_run"]
parent = "spec-9a3131"
links = { depends_on = [], blocks = [], related = ["gap-099918"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn authoring_and_the_loader_refuse_what_blocks_a_run' crates/roko-cli/src && cargo test -p roko-cli --lib authoring_and_the_loader_refuse_what_blocks_a_run"
+++

## Problem

The editor's save and `plan run` disagree about one rule. `plan_authoring::validate_plan_source` marks a plan
invalid on any error-severity finding, so it refuses to save a plan with `PLAN_CONCURRENT_OVERLAP` (two tasks that
can run together write overlapping files). `plan run`'s preflight (`commands/plan.rs::validate_before_run`), serve's
run (`serve_runtime.rs`) and the runner's plan loader (`runner/plan_loader.rs::load_plan`) run such a plan: the rule
does not block a run (`plan_rules::PLAN_CONCURRENT_OVERLAP.blocks_run == false`). The runner's plan loader also checks
only the policy layer (`plan_policy::validate_plan_context`), not the lint's blocking rules, which `plan run`'s
preflight checks before it.

## Why it matters

gap-099918 gave every layer one rule table (`crates/roko-cli/src/plan_rules.rs`), with `blocks_run` saying what stops
a run. Its third step, "one answer to runnable" (every layer asks the same `validate_plan(...)` and refuses on
`blocks_run`), was left for a change that may alter behaviour: the portal would then save a plan it refuses today.

## Where

- `crates/roko-cli/src/plan_authoring.rs::validate_plan_source` (`PlanSourceReport::from_diagnostics`: `valid = errors == 0`)
- `crates/roko-cli/src/runner/plan_loader.rs::load_plan`
- `crates/roko-cli/src/commands/plan.rs::validate_before_run`, `crates/roko-cli/src/serve_runtime.rs` (both already
  ask `blocks_run`)

## Current state

Since gap-099918 (2026-12-16) the special cases are rule properties (`lint_reports_as`, `checks_saved_file`,
`blocks_run`) and no layer compares rule ids as strings. What still differs is which findings each layer refuses on.

## Plan

1. Decide (Will): should an editor save refuse a plan that `plan run` runs? If not, make
   `PlanSourceReport::valid` "no finding that blocks a run" (`Diagnostic::blocks_run`), keeping the error count as is
   for the portal's badge.
2. Give plan_validate one entry, `validate_plan(plan_dir, text, workdir)`, that the lint, the authoring save and the
   runner's plan loader call; the loader refuses on `blocks_run`.

## Done when

A plan whose only error is `PLAN_CONCURRENT_OVERLAP` saves from the portal and runs, and the three layers name the same
blocking findings for every plan_validate fixture; the verify test passes.

## Notes

Serve's `PlanSourceReport`/`PlanValidationDto` JSON must keep its shape (the portal reads `rule_id`, `severity`).
