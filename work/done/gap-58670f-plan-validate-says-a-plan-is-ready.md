+++
id = "gap-58670f"
kind = "gap"
title = "plan validate says a plan is ready to run when plan run refuses it for a missing read prerequisite: the lint shows it as a PLAN_031 warning, every refusing layer as PLAN_CONTEXT_MISSING"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/plan_validate"]
created = 2026-12-17
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "e1c8746b7"
source = "work/items/gap-9310eb-the-editor-s-save-refuses-a-plan.md"
discovered_from = "gap-9310eb"
anchors = ["crates/roko-cli/src/plan_validate.rs::result_line", "crates/roko-cli/src/plan_validate.rs::next_command"]
parent = "spec-9a3131"
links = { depends_on = [], blocks = [], related = ["gap-9310eb"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_plan_with_a_missing_read_prerequisite_is_not_ready' crates/roko-cli/src && cargo test -p roko-cli --lib a_plan_with_a_missing_read_prerequisite_is_not_ready"

[closed]
at = 2026-12-22
at_ts = "2026-12-22T20:00:35Z"
commit = "e1c8746b7"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-22T18:19:57Z"
forced = false
evidence = "e1c8746b7, as the lead decided on 2026-12-22 (recorded in the item): plan_validate.rs result_line and next_command go by ValidationReport::ready, the lint passing the plans and no finding keeping one from running (ValidationReport::blocking over PlanDiagnostics::blocking, the errors as_refusal counts). A plan whose only finding is a missing read prerequisite (PLAN_031 warning to the lint, PLAN_CONTEXT_MISSING to a run) now ends with: 1 warning stops a run, fix it in plans/<plan>/tasks.toml, then check again; Next roko plan validate plans/<plan>. Exit code, --strict and --json unchanged (exit 0, 1 with --strict). Red first on main: a_plan_with_a_missing_read_prerequisite_is_not_ready printed Ready to run with 1 warning and Next roko run. At e1c8746b7: cargo test -p roko-cli --lib a_plan_with_a_missing_read_prerequisite_is_not_ready passes (1 passed); tests/plan_validate.rs plan_validate_says_a_missing_read_prerequisite_stops_a_run checks the binary output; rcargo test -p roko-cli --no-fail-fast: 4400 passed, 0 failed; clippy -p roko-cli -D warnings and nightly fmt clean."
+++

## Problem

`roko plan validate` says a plan is ready to run when `plan run` refuses it. A `context.read_files` entry that does not
exist, and that no task the reader waits for creates, is a PLAN_031 (or PLAN_030) warning in the lint, so `plan
validate plans/<p>` ends with `✓ Ready to run  with N warnings` and `Next  roko run plans/<p>`. `plan run`, serve's
run, the editor's save and the runner's plan loader refuse the same plan as `PLAN_CONTEXT_MISSING`, an error that
blocks a run (gap-9310eb gave them one refusal, `PlanDiagnostics::blocking`, which includes it). In a fresh worktree,
16 of the 18 plans under `plans/portal-programme/` read like that (their `tmp/portal-audit/` and moved
`work/items/` files are absent).

## Why it matters

The lint's result line and its Next command are what a person reads before running a plan; here they point at a
command that is refused.

## Where

- `crates/roko-cli/src/plan_validate.rs::result_line`, `next_command` (they go by `ValidationReport::exit_code`,
  which counts the lint's own errors and warnings)
- `crates/roko-cli/src/plan_validate.rs::PlanDiagnostics::shown_as_other` (the PLAN_CONTEXT_MISSING findings the lint
  leaves out)

## Current state

Since gap-9310eb every refusing layer refuses on `PlanDiagnostics::blocking`, and `plan validate`'s output was kept
as it was (its text, `--json` and `--strict` are the lint's contract). So the lint shows the warning and calls the
plan ready.

## Plan

1. Decide (lead or Will) whether `plan validate`'s result line may change: say a plan with a finding that blocks a run
   is not ready (and Next is `plan validate` again), while its exit code and `--strict` stay the lint's.
2. If so, have `result_line`/`next_command` go by `ValidationReport::as_refusal()` for the ready/not-ready verdict, and
   add a test.

## Done when

`plan validate` on a plan whose only finding is a missing read prerequisite does not print `Ready to run`; the test
below passes.

## Notes

Decided 2026-12-22 by the lead (refactor round 3), on step 1: yes. `plan validate`'s result line and Next command go
by whether a run would refuse the plan (`ValidationReport::as_refusal()`, `PlanDiagnostics::blocking`). A plan with a
finding that blocks a run does not print `Ready to run`: the line names what stops it, and Next points at fixing it
and validating again. The lint's exit code, `--strict` and `--json` stay its contract and do not change; a field for
`--json` is a question for later, not part of this item.
