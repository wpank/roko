+++
id = "find-7d4430"
kind = "finding"
title = "Two runners and an untyped record for the same whole-plan check: plan_verify and the delivery each looped the steps, and the shared-tree record is read back by JSON indexing"
status = "done"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "9b1504a19"
source = "tmp/refactor-2026-12-09/audit/cli-exec.md#EXEC-09"
anchors = ["crates/roko-cli/src/graph_execution/plan_verify.rs::PlanVerifyRecord", "crates/roko-cli/src/graph_checkpoint.rs::recorded_plan_check_failure"]
links = { depends_on = [], blocks = [], related = ["bug-f72838"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'value\"\\]\\[\"failure\"\\]' crates/ && grep -rqw 'fn the_plan_check_record_keeps_its_on_disk_shape' crates/roko-cli/src/ && cargo test -p roko-cli --lib the_plan_check_record_keeps_its_on_disk_shape"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T00:14:41Z"
commit = "9b1504a19"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "9b1504a19 with 583a2bc99: one step runner (plan_verify::run_steps) for both places; PlanVerifyRecord is written by check_plan_in_place and read by recorded_plan_check_failure through serde (on-disk JSON unchanged). the_plan_check_record_keeps_its_on_disk_shape passes; rcargo test -p roko-cli --lib plan_verify/graph_checkpoint/meta_verify/plan_check/diagnose/plan_status 145 passed; golden_path_acceptance, pause_canary, plan_branch_integration, operator_checkout_clean pass"
+++

## Problem

The whole-plan check had two runners (plan_verify's step loop for the shared tree, delivery's `regression_output` for
the worktree delivery) that differed in timeout handling, failure text and how they recorded; every fix had to be made
twice (bug-7b62ff, G09, gap-6b6ec1), and bug-f72838 (EXEC-08) was the copy that missed one. The shared-tree record
(`roko.plan.verify@1`) was written as an ad-hoc `json!` and read back by untyped indexing
(`extensions[PLAN_VERIFY_EXTENSION]["value"]["failure"]`, then the batch record's `["state"]`), which breaks silently
when either writer renames a field.

## Why it matters

One runner and typed records keep the two places a plan's check runs in step, and make a field rename a compile error
instead of a silently missing `roko plan status` / `roko diagnose` line. Audit finding EXEC-09.

## Where

- `crates/roko-cli/src/graph_execution/plan_verify.rs`: `run_steps` (the one runner), `PlanVerifyRecord`.
- `crates/roko-cli/src/graph_checkpoint.rs`: `record_plan_verify`, `recorded_plan_check_failure`,
  `canonical_extensions`, `extension_value`.
- `crates/roko-cli/src/graph_execution/plan_runner.rs`: `check_plan_in_place`.

## Current state

The runner half landed with bug-f72838 (583a2bc99). This item types the shared-tree record: `PlanVerifyRecord` is
written by `check_plan_in_place` and read by `recorded_plan_check_failure` through serde, with the on-disk JSON
unchanged (a record written before the type reads, and `failure` stays `null` once the check passed).

## Plan

Done, except one deliberate deviation from the audit's proposal: the delivery stage's checks stay in the delivery
receipt (`roko.delivery.checks@1` inside `roko.delivery@1`, summarised in `roko.batch@1`), which serve's run summary
(`routes/run_result.rs`) and `recorded_batch_delivery` read. A second copy under a common plan-check key would be a new
duplicate store of the same checks; each place keeps one typed record instead.

## Done when

`rg '\["value"\]\["failure"\]' crates/` is empty, `the_plan_check_record_keeps_its_on_disk_shape` passes, and the plan
check, checkpoint and diagnose tests pass.

## Notes

No reader outside roko-cli reads `roko.plan.verify@1`.
