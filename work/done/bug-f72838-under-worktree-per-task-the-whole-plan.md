+++
id = "bug-f72838"
kind = "bug"
title = "Under --worktree-per-task the whole-plan check ignores each step's timeout and fail_msg, so a hung [meta] verify step hangs the run"
status = "done"
triage = "verified"
severity = "p1"
size = "S"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "583a2bc99"
source = "tmp/refactor-2026-12-09/audit/cli-exec.md#EXEC-08"
anchors = ["crates/roko-cli/src/graph_execution/delivery.rs::regression_output", "crates/roko-cli/src/graph_execution/plan_verify.rs::run_plan_verify", "crates/roko-cli/src/graph_execution/plan_runner.rs::deliver_plan_to_batch"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_plan_check_step_past_its_timeout_fails_the_plan' crates/roko-cli/src/ && grep -rqw 'fn a_regression_step_past_its_timeout_fails_the_delivery' crates/roko-cli/src/ && cargo test -p roko-cli --lib past_its_timeout_fails_the"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:39:39Z"
commit = "583a2bc99"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "583a2bc99: plan_verify::run_steps runs the whole-plan check's steps for both the shared tree and the delivery's regression (gate env, own process group, timeout, stop, events); the backend takes VerifySteps and the receipt error carries fail_msg. Red first: a_plan_check_step_past_its_timeout_fails_the_plan passed the plan in worktree mode after the 8 s step despite its 1 s timeout; green in both modes. rcargo test -p roko-cli --lib (plan_verify, delivery, batch, meta_verify, plan_check filters) 73 passed; clippy -p roko-cli clean"
+++

## Problem

Under `--worktree-per-task` (`[runner] worktree_per_task`, on by default) a plan's whole-plan check (its `[meta] verify`
steps, or the default `cargo fmt`/`clippy`/`test` of the crates it writes) runs as the post-merge regression check of the
plan's delivery into the run's batch branch. `deliver_plan_to_batch` handed the backend only each step's command
string (`with_regression_steps(checks.iter().map(|step| step.command.clone()).collect())`), so
`GitDeliveryBackend::regression_output` awaited every step with no time bound and built its failure text without the
step's `fail_msg`. A step that hangs (a test waiting on a socket, a watch-mode runner) held the plan's delivery, the
regression checkout's lock and the run until a person stopped it or `[timeouts] plan_total_secs` fired; a step that
ran past its timeout and then exited 0 passed the plan. The same plan in the shared working tree
(`check_plan_in_place` -> `plan_verify::run_plan_verify`) fails cleanly with "timed out after Ns".

## Why it matters

The worktree path is the default, so authored step timeouts (and the default plan check's `default_verify_timeout()`)
were dead in normal runs. Two step loops (plan_verify's and delivery's) did the same job; every plan-check fix
(stop handling bug-7b62ff, env G09, heartbeats gap-6b6ec1) had to be made twice, and this one missed the second copy.
Audit finding EXEC-08 (and the runner half of EXEC-09).

## Where

- `crates/roko-cli/src/graph_execution/plan_verify.rs`: `run_steps`, the one step runner of a plan's check.
- `crates/roko-cli/src/graph_execution/delivery.rs`: `GitDeliveryBackend::with_regression_steps`, `regression_output`,
  `run_regression`.
- `crates/roko-cli/src/graph_execution/plan_runner.rs`: `deliver_plan_to_batch`, `deliver_partial_to_batch`.

## Current state

Fixed on branch work/refactor-exec: the backend takes the plan's `VerifyStep`s, and both the shared-tree check and the
delivery's regression run them through `plan_verify::run_steps` (gate env, own process group, timeout, stop, events).
A timed-out step is a failed `DeliveryCheck` (`exit_code: None`, `output_tail: "timed out after Ns"`); the receipt's
error and the in-place failure both carry the step's `fail_msg`. A timed-out step wrote nothing a hand-back can use, in
either mode, so it is not handed back. The unused default regression (`cargo check --workspace`) and
`with_regression_command` are gone: production always passes the plan's steps.

## Plan

Done.

## Done when

`a_plan_check_step_past_its_timeout_fails_the_plan` (plan_runner tests, both check modes) and
`a_regression_step_past_its_timeout_fails_the_delivery` (delivery tests) pass.

## Notes

Plans whose check relied on running past its step timeout under worktree mode now fail at the authored (or default
900 s) timeout, as they already did in the shared tree. The typed plan-check record (the other half of EXEC-09) is a
separate item.
