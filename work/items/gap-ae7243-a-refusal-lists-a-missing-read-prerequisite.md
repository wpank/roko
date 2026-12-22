+++
id = "gap-ae7243"
kind = "gap"
title = "A refusal lists a missing read prerequisite twice: as_refusal keeps the lint's PLAN_030/031 warning beside the PLAN_CONTEXT_MISSING error, so plan run and the save count 1 error and 1 warning for one file"
status = "open"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/plan_validate"]
created = 2026-12-22
updated = 2026-12-22
last_verified = 2026-12-22
source = "work/r3-plan-prereqs (gap-58670f), 2026-12-22: roko plan run plans/reads --dry-run"
discovered_from = "gap-58670f"
anchors = ["crates/roko-cli/src/plan_validate.rs::PlanDiagnostics::as_refusal"]
parent = "spec-9a3131"
links = { depends_on = [], blocks = [], related = ["gap-9310eb", "gap-58670f"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_refusal_lists_a_missing_read_once' crates/roko-cli/src && cargo test -p roko-cli --lib a_refusal_lists_a_missing_read_once"
+++

## Problem

A refusal lists one missing read prerequisite twice. `PlanDiagnostics::as_refusal` keeps the lint's PLAN_030/PLAN_031
warning for the read and adds the `PLAN_CONTEXT_MISSING` error a run refuses on, so `plan run`'s preflight prints, for
a plan whose only problem is that `docs/grammar.md` is missing:

```text
  T1  Summarize the grammar
    ✗ declared context file `docs/grammar.md` does not exist and no dependency produces it  PLAN_CONTEXT_MISSING
    ! task 'T1' requires prerequisite 'docs/grammar.md' which does not exist on disk and is not created by a declared dependency  PLAN_031

  ✗ 1 error and 1 warning  fix them in plans/reads/tasks.toml, then run it again
```

Seen with `roko plan run plans/reads --dry-run` at work/r3-plan-prereqs (2026-12-22). The editor's save
(`PlanSourceReport::of`) and serve's run (`plan_run_validation`) read the same refusal, so the portal shows both too.

## Why it matters

A person reads two problems and "1 error and 1 warning" for one missing file. The lint lists it once
(`PlanDiagnostics::shown_as_other`); the refusal should too.

## Where

- `crates/roko-cli/src/plan_validate.rs::PlanDiagnostics::as_refusal`
- its readers: `commands/plan.rs::validate_before_run`, `serve_runtime.rs::plan_run_validation`,
  `plan_authoring.rs::PlanSourceReport::of`

## Current state

Since gap-9310eb every refusing layer shows findings through `as_refusal`: a blocking finding as an error, any other
as a warning, the findings the lint shows as another rule's (`PLAN_CONTEXT_MISSING`) added. The lint's own form of the
same finding stays beside it.

## Plan

1. In `as_refusal`, leave out a lint finding that a blocking finding it reports as (`PlanRule::lint_reports_as`) covers:
   the same task and path. Matching needs the path, which both messages hold; a field on the finding would be cleaner
   than parsing either message.
2. Test: the refusal of a plan whose only problem is one missing read lists one finding, `PLAN_CONTEXT_MISSING`.

## Done when

The test below passes.
