+++
id = "find-3ff068"
kind = "finding"
title = "check_env_probe.rs exists twice (roko-cli and roko-gate), identical but for its first line, so every probe change is made twice"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-gate"]
created = 2026-12-09
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "9370e2728"
source = "audit cli-runner RUN-08 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC2 (runner)"
anchors = ["crates/roko-gate/src/check_env_probe.rs", "crates/roko-cli/src/check_env_probe.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-cli/src/check_env_probe.rs && grep -rqw 'fn rung_and_fix_commands_get_the_check_environment' crates/roko-cli/src && grep -rqw 'fn gate_payload_commands_get_the_check_environment' crates/roko-gate/src && cargo test -p roko-cli --lib runner::gate_dispatch::tests::rung_and_fix_commands_get_the_check_environment && cargo test -p roko-gate --lib gate_env::tests::gate_payload_commands_get_the_check_environment"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T01:51:58Z"
commit = "9370e2728"
by = "agent:refactor-2026-12-09 RG4 (xcut)"
executor = "claude-agent"
forced = false
evidence = "9370e2728 on work/refactor-xcut: roko-cli's tests compile roko-gate's check_env_probe.rs through #[path] in lib.rs and roko-cli's copy is deleted. rung_and_fix_commands_get_the_check_environment (roko-cli) and gate_payload_commands_get_the_check_environment (roko-gate) pass."
+++

## Problem

`crates/roko-cli/src/check_env_probe.rs` and `crates/roko-gate/src/check_env_probe.rs` are identical except line 1
(which says the other crate has the same helper). Both were edited together in `729de18f7`, `930673ae1`,
`82365e310` and again in `0ddfb8744` (find-7600ab, the strict no-wrapper assertion).

## Why it matters

Every probe fix is made twice; a change to one alone would let the two crates' check paths be held to different
rules.

## Where

- `crates/roko-gate/src/check_env_probe.rs` (keep)
- `crates/roko-cli/src/check_env_probe.rs` (delete; its callers: bench, spec_red_on_base, plan_verify, delivery,
  gate_dispatch, audit rerun and b1 tests)

## Current state

Open.

## Plan

Expose roko-gate's copy to roko-cli's tests behind a `test-support` cargo feature (a `[dev-dependencies]` entry
on roko-gate with that feature), or a `#[doc(hidden)] pub mod`; call it from roko-cli's tests; delete roko-cli's
copy. `run_child` re-execs the current test binary, which works from either crate.

## Done when

The verify passes.

## Notes

- Source: tmp/refactor-2026-12-09/audit/cli-runner.md, RUN-08.
