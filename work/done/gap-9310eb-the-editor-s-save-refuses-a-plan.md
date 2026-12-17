+++
id = "gap-9310eb"
kind = "gap"
title = "The editor's save refuses a plan with a non-blocking error (PLAN_CONCURRENT_OVERLAP) that plan run runs, and the runner's plan loader checks only the policy layer: one validate_plan that every layer refuses on blocks_run"
status = "done"
triage = "verified"
severity = "p3"
size = "M"
subsystem = ["roko-cli/plan_validate"]
created = 2026-12-16
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "6002d3ed7"
source = "tmp/refactor-2026-12-09/audit/cli-plan.md#PLAN-09"
discovered_from = "gap-099918"
anchors = ["crates/roko-cli/src/plan_authoring.rs::validate_plan_source", "crates/roko-cli/src/runner/plan_loader.rs::load_plan", "crates/roko-cli/src/plan_rules.rs::blocks_run"]
parent = "spec-9a3131"
links = { depends_on = [], blocks = [], related = ["gap-099918"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn authoring_and_the_loader_refuse_what_blocks_a_run' crates/roko-cli/src && cargo test -p roko-cli --lib authoring_and_the_loader_refuse_what_blocks_a_run"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T19:21:10Z"
commit = "6002d3ed7"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-17T17:16:38Z"
forced = false
evidence = "4ee7cbb10 and 6002d3ed7: plan_validate's per-plan check (validate_plan_text and the directory validation on it) is the one entry point and PlanDiagnostics::blocking what refuses (PLAN_CONTEXT_MISSING kept as shown_as_other); the editor's save (PlanSourceReport, serve validate/save/create, plan revise), serve's run (plan_run_validation), plan run's preflight and runner/plan_loader.rs::load_plan all refuse on it and show findings through as_refusal (a blocking finding is an error, any other a warning), so an overlap-only plan saves with a PLAN_CONCURRENT_OVERLAP warning and runs; a request's one-task plan in .roko/runs is refused only on parse, schema and policy findings. Red first: 6 new tests failed on main's code. cargo test -p roko-cli --lib authoring_and_the_loader_refuse_what_blocks_a_run passes (the save, a run's validation and the loader name the same blocking findings for 9 fixtures); rcargo test -p roko-cli: 4394 passed; plan validate plans text, --json and --strict print what main prints."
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

1. Decided (Will, 2026-12-18, "One entry point"): save (serve's plan validate/save/create routes and
   `roko plan revise`), `plan run` (its preflight) and the runner's plan loader use one validation entry point that
   refuses exactly the blocking findings; warnings, PLAN_CONCURRENT_OVERLAP among them, are shown but never refuse.
   `roko plan validate`'s own output and `--strict` stay as they are (the lint's contract, separate from refusal).
2. The entry point is plan_validate's per-plan check (`validate_plan_text`, and the directory validation built on
   it); `PlanDiagnostics::blocking` is what refuses, and `as_refusal` is how a refusing layer shows the findings
   (a blocking finding is an error, any other a warning). The save, serve's run, `plan run`'s preflight and the
   loader all go through it.

## Done when

A plan whose only error is `PLAN_CONCURRENT_OVERLAP` saves from the portal and runs, and the three layers name the same
blocking findings for every plan_validate fixture; the verify test passes.

## Notes

Serve's `PlanSourceReport`/`PlanValidationDto` JSON must keep its shape (the portal reads `rule_id`, `severity`).

2026-12-17 (work/r2-validate): done as decided. Choices the lead should know:
- The save and serve report a finding in refusal terms: `severity = "error"` for a finding that blocks, `"warning"`
  for any other, so PLAN_CONCURRENT_OVERLAP comes back as a warning (the portal's badge reads "1 warning" and its Run
  button stays on, with no portal change); `plan validate --json` keeps it an error. This replaces step 1's "keeping
  the error count as is", which would have left the portal's Run button refusing the plan.
- `PLAN_PARSE` is gone: the save reports an unparseable source as the lint does (PLAN_001, PLAN_034).
- A missing read prerequisite (PLAN_CONTEXT_MISSING, shown by the lint as PLAN_030/031) now stops `plan run` in its
  preflight, as the loader already did; in a plan set it refuses the set instead of the loader silently dropping
  that plan.
- The one-task plan `roko run "<prompt>"` writes in `.roko/runs/<run>/` is refused only on parse, schema and
  execution-policy findings: the lint's other rules would refuse a person's own words ("starting from scratch" is a
  PLAN_033 greenfield claim) or `--role researcher`'s scope (PLAN_036).

