+++
id = "gap-4eece8"
kind = "gap"
title = "ACP's check phase runs a declared cargo rung without the per-repository compile lock that a plan's verify steps take"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-gate"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "a13f5f4b5"
source = "R2-6 (acp), find-8dbd5b: the Graph path's compile lock lives in roko-cli, which roko-acp cannot call (refactor round 2, 2026-12-16)"
discovered_from = "agent:R2-6 acp (refactor round 2, 2026-12-16)"
anchors = ["crates/roko-acp/src/runner.rs::run_gates", "crates/roko-cli/src/runner/gate_dispatch.rs::acquire_compile_ownership"]
links = { depends_on = [], blocks = [], related = ["find-8dbd5b"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'compile_ownership\\|compile_permit' crates/roko-acp/src/runner.rs && cargo build -p roko-acp"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T21:26:38Z"
commit = "a13f5f4b5"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-16T18:24:38Z"
forced = false
evidence = "a13f5f4b5: the compile coordinator, build slots and acquire_compile_ownership moved to roko-gate (compile_lock.rs); ACP run_gates takes the lock before each cargo check (CompileLockWait, up to its timeout); a_cargo_check_waits_for_the_compile_lock holds the lock and finds the check waiting, then running once it is dropped; the verify passes (grep + cargo build -p roko-acp)"
+++

## Problem

ACP's workflow pipeline runs the workspace's required `[[gates.rungs]]` in its check phase
(`check_phase_checks` in `crates/roko-acp/src/runner.rs`, find-8dbd5b), each through `ShellGate::verify_step` as a
plan's verify step runs. A plan's verify step that runs cargo first queues on the per-repository compile lock
(`verify_compile_permit` in `crates/roko-cli/src/graph_task_dispatch/verification.rs`, through
`acquire_compile_ownership` in `crates/roko-cli/src/runner/gate_dispatch.rs`), shared with every roko process that
builds in the repository. roko-acp cannot call it: roko-cli depends on roko-acp, not the other way round. So an
editor session's cargo rung builds beside a plan's and can time out on cargo's own lock, or slow both.

## Why it matters

Goal core. An editor session and a plan run in the same repository are the common case when a person works
beside roko; a check that times out because another build held cargo's lock reads as a failed check.

## Where

- `crates/roko-acp/src/runner.rs`: `run_gates`, `check_phase_checks`.
- `crates/roko-cli/src/runner/gate_dispatch.rs`: `acquire_compile_ownership`, `compile_coordinator`,
  `acquire_build_slot`.
- `crates/roko-cli/src/graph_task_dispatch/verification.rs`: `verify_compile_permit`.

## Plan

Move the compile coordinator (the in-process semaphore and the cross-process build slots) to a crate both depend
on, roko-gate beside `ShellGate` or roko-fs, keep roko-cli's callers on it, and take the permit in ACP's check phase
for a rung whose command runs cargo, as `verify_compile_permit` decides.

## Done when

ACP's check phase takes the compile permit before a cargo rung's timeout starts, and the verify passes.
