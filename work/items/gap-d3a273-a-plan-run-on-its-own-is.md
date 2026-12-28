+++
id = "gap-d3a273"
kind = "gap"
title = "A plan run on its own is refused for a read that a plan it depends on writes with \"no dependency produces it\": the refusal should name that plan and say to run it first or with the set"
status = "open"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/plan_validate"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "work/r3-plan-followups (gap-574794), 2026-12-28"
discovered_from = "gap-574794"
anchors = ["crates/roko-cli/src/plan_policy.rs::validate_plan_context", "crates/roko-cli/src/plan_validate.rs::missing_prerequisite_diagnostic"]
parent = "spec-9a3131"
links = { depends_on = [], blocks = [], related = ["gap-574794", "gap-4f0538"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_plan_run_alone_names_the_plan_that_writes_its_read' crates/roko-cli/src && cargo test -p roko-cli --lib a_plan_run_alone_names_the_plan_that_writes_its_read"
+++

## Problem

A plan run on its own is refused for a read that a plan it depends on writes, and the refusal says no dependency
writes the file. Plan `b` declares `depends_on_plan = ["a"]` and reads `b-input.md`, which only plan `a` writes. Since
gap-4f0538 and gap-574794, `plan validate plans`, `plan run plans` and the editor's save take `b` beside `a`. Run alone
before `a` has run (`roko plan run plans/b`, or the portal's Run on `b`, which serve checks as `plans/b` alone), `b`
is refused in the preflight with:

```text
✗ declared context file `b-input.md` does not exist and no dependency produces it  PLAN_CONTEXT_MISSING
```

A dependency does produce it: plan `a`, which this run leaves out. The plan-set scheduler would have said what to do
("depends on plan 'a', which is not in the selected plan set and is not complete; run 'a' first, or select both plans
together", `graph_execution/plan_set.rs::order_plan_set`), but the preflight refuses the run before it gets there.

## Why it matters

The person reads that nothing writes the file, though the plan they saved a minute ago names the plan that does. The
fix they need is to run `a` first or run the set, which the message does not say.

## Where

- `crates/roko-cli/src/plan_policy.rs::validate_plan_context` (the `PLAN_CONTEXT_MISSING` message; it sees the task's
  `depends_on_plan` and the set's `PlanOutputs`, which lack `a` when `b` is checked alone)
- `crates/roko-cli/src/plan_validate.rs::missing_prerequisite_diagnostic` (the lint's PLAN_031 says the same: "is not
  created by a declared dependency")

## Current state

Found while fixing gap-574794 (work/r3-plan-followups, 2026-12-28): `serve_runtime::tests::
the_editor_saves_a_plan_that_reads_what_a_plan_beside_it_writes` pins the refusal of `b` alone with this message.

## Plan

1. When a missing read's task names plans in `depends_on_plan` that are not in the checked set, say so: the file may
   come from them, so run them first or with this plan (`plan run plans`). Knowing whether `a` writes the file needs
   `a`'s outputs, which the check alone does not have: name the plans the task depends on, or have the preflight
   collect the outputs of the plans `depends_on_plan` names from the workspace's plans directory.
2. Keep the rule (`PLAN_CONTEXT_MISSING`) and its blocking: only the words change.
3. Test: `b` checked alone is refused with a message that names plan `a`.

## Done when

The test below passes.
