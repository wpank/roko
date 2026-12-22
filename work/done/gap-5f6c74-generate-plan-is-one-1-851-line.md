+++
id = "gap-5f6c74"
kind = "gap"
title = "generate_plan is one 1,851-line async function with a branch per incident; split it into five phases"
status = "done"
triage = "verified"
severity = "p2"
size = "L"
subsystem = ["roko-cli/plan_generate"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "fa8eb8bb0"
source = "tmp/refactor-2026-12-09/audit/cli-plan.md#PLAN-06"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/cli-plan.md"
anchors = ["crates/roko-cli/src/plan_generate/pipeline.rs::generate_plan", "crates/roko-cli/src/plan_generate/pipeline.rs::validate_and_fix_generated_plan"]
parent = "spec-9a3131"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -f crates/roko-cli/src/plan_generate/planner_call.rs && test -f crates/roko-cli/src/plan_generate/candidates.rs && ! awk '/^pub async fn generate_plan/{s=NR} s && /^}$/ && NR>s {exit !(NR-s > 300)}' crates/roko-cli/src/plan_generate/pipeline.rs"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T20:04:04Z"
commit = "fa8eb8bb0"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "L"
claimed_at = "2026-12-16T18:23:59Z"
forced = false
evidence = "fa8eb8bb0: generate_plan (pipeline.rs) is a 298-line orchestrator over plan_generate/inputs.rs, planner_call.rs (Planner owns spend cap, clock and progress; PlanEpisode), draft_repairs.rs, candidates.rs (no Mutexes) and write.rs; fix_generated_task takes the per-task body out of validate_and_fix_generated_plan, so no plan_generate fn is over 300 lines. The verify passes; cargo test -p roko-cli: 4,400 passed, the one failure (agent_exec source check of pipeline.rs) fixed in the commit and rerun; plan_generate keeps the same 197 tests, all passing."
+++

## Problem

`plan_generate::generate_plan` (crates/roko-cli/src/plan_generate/pipeline.rs, lines ~1449-3299 on 2026-12-09) is
one 1,851-line async function, and `validate_and_fix_generated_plan` adds 334 more. It grew a branch per incident:
about 60 distinct bug/gap ids are cited inside it (gap-ecafde x6, gap-dc5d7c x5, bug-27f00b x5, bug-187c5c x4, ...).
State shared between its phases lives in local `Mutex`es and closures "because the closure below lives across
awaits".

## Why it matters

Every new planner rule lands in this one scope because there is no seam; a change needs the whole function in view,
and no phase can be tested alone (the ~4,500 lines of tests in the file drive the whole function with fakes). It is
why `plan revise` (PLAN-08) never got these checks: they cannot be called separately.

## Where

`crates/roko-cli/src/plan_generate/pipeline.rs::generate_plan`, `validate_and_fix_generated_plan`.

## Current state

The body already reads as five phases (line numbers from the 2026-12-09 tree):
1. Setup and inputs (~1490-1806): read the source (`ReadSource`), config, the spend cap closures
   (`cap_reached`, `call_limit`, `skip_for_cap`; gap-18bfa2, bug-187c5c), ladder, planner model, progress
   (`emit`/`report`/`report_spend`, gap-11d870), plans root and plan dir, repo context with its
   `has_source_code` gate (bug-27f00b, PLAN-16), known failure patterns (4126), source checks and named documents
   (gap-dc5d7c), the machine probe and runners (gap-ecafde, bug-8fe462), the planner budget and task prompt.
2. The planner call (~1807-2030): `AgentExecOpts`, the call under the cap, crash classification and the hidden or
   empty output paths (bug-09cc5f, bug-59ed90).
3. Draft repairs (~2031-2370): size sources (gap-9e212c), documents every task reads (bug-60ad88), no-new-files
   (bug-7c6f1b), named files and deletions (bug-aa93e9), shorthand pairs (gap-708931), the what-roko-changed ledger.
4. The candidate loop (~2371-2980): `validate_and_fix_generated_plan`, retry and escalate (bug-f0d60c), spec score
   and its regeneration (3218), source-check retention (bug-72dc0d), hidden-output regeneration.
5. Write and validate (~2981-3299): write tasks.toml/plan.md/accept tests (or `write_regenerated_plan`), the final
   `validate_plans_dir_with_workdir` of the written plan (bug-2d06bf), dry-run cleanup, unrunnable plans
   (bug-7a08a8), the generation outcome record.

## Plan

1. Characterize first: the existing pipeline tests are the oracle; record the test count of
   `cargo test -p roko-cli --lib plan_generate` before starting.
2. Introduce explicit state: `PlannerInputs` (phase 1's outputs: source, budget, prompt, checks, documents, probe),
   a `PlanSpend` struct owning the cap closures and the costliest-call atomic, and `PlanProgress` reporting
   (already a type) owned by a small `Reporter`. Replace the shared `Mutex`es with fields of one `CandidateState`.
3. Move each phase verbatim into its own file under plan_generate/ (`inputs.rs`, `planner_call.rs`,
   `draft_repairs.rs`, `candidates.rs`, `write.rs`) as a function taking the structs above, and make
   `generate_plan` a ~100-line orchestrator. Move code verbatim first; rename and simplify in later commits.
4. Then PLAN-08 can route `plan revise` through phases 3-5, and PLAN-15 can turn draft repairs into findings.

## Done when

`cargo test -p roko-cli --lib plan_generate` passes with the same count; no function in plan_generate/ is over
~300 lines (an awk fn-length check).

## Notes

Found by the 2026-12-09 refactor audit (tmp/refactor-2026-12-09/audit/cli-plan.md, PLAN-06); hang it on
spec-9a3131 (hygiene). Risk: retry/escalation ordering drift; keep the tests as the oracle. bug-1861d8 (2026-12-09)
changed `write_regenerated_plan`/`preserve_completed_task_status`, which phase 5 calls.
