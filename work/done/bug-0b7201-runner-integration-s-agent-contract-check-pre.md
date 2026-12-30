+++
id = "bug-0b7201"
kind = "bug"
title = "runner_integration's agent_contract_check_pre_execution_rejects_unknown_tool fails on local main: check_pre_execution no longer rejects write_file for the test's role"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-agent/safety"]
created = 2026-12-16
updated = 2026-12-30
last_verified = 2026-12-16
last_verified_rev = "66d1b45e2"
source = "worker R2-5 baseline run of cargo test -p roko-cli at 7af3bd6a6 (refactor round 2, 2026-12-16)"
anchors = ["crates/roko-cli/tests/runner_integration.rs", "crates/roko-agent/src/safety/"]
links = { depends_on = [], blocks = [], related = ["gap-5a09e2"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "cargo test -p roko-cli --test runner_integration agent_contract_check_pre_execution_rejects_unknown_tool"
superseded = "2026-12-30: 66d1b45e2, the item's own closing commit, renamed agent_contract_check_pre_execution_rejects_unknown_tool to a_contract_allowlist_refuses_a_tool_it_does_not_name, so this filter matched no test from the day it closed; verify 2 names the new test"
superseded_by = "66d1b45e2"

[[verify]]
command = "grep -qw 'fn a_contract_allowlist_refuses_a_tool_it_does_not_name' crates/roko-cli/tests/runner_integration.rs && cargo test -p roko-cli --test runner_integration a_contract_allowlist_refuses_a_tool_it_does_not_name"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T18:22:34Z"
commit = "66d1b45e2"
by = "commit trailer"
executor = "unknown"
forced = false
evidence = "Closed by 66d1b45e2: tests: runner_integration checks a contract's allowlist through SafetyLayer, which enforces it since gap-5a09e2"
+++

## Problem

`cargo test -p roko-cli --test runner_integration` fails on local main (7af3bd6a6, a scratch HOME, rcargo's
fence): `agent_contract_check_pre_execution_rejects_unknown_tool` panics at runner_integration.rs:220,
"write_file must be rejected: ()". The test builds an agent contract whose allowed tools leave out
`write_file` and expects `check_pre_execution` to refuse it with rule `AllowedTools`; it now returns `Ok(())`.

## Why it matters

Either the contract's allow-list no longer stops a tool it leaves out (a safety regression), or the test
describes a contract the code replaced. Missing or unknown safety contracts must fail closed.

## Where

`crates/roko-cli/tests/runner_integration.rs` (the test, around line 190-225) and the pre-execution check in
`crates/roko-agent/src/safety/` that R2-1's one-tool-policy change (gap-5a09e2, f5ef05b24) reworked.

## Current state

Seen in worker R2-5's baseline run of `cargo test -p roko-cli --no-fail-fast` at 7af3bd6a6; the other
baseline failure was `agent_serve::roko_agent_serve_honors_roko_config_env_override` (a health-check
timeout). Not investigated further.

## Plan

Find which change made `check_pre_execution` accept `write_file` here (likely the EffectiveToolPolicy merge);
decide whether the contract's `AllowedTools` should still refuse it, and fix the code or the test.

## Done when

The verify passes.

## Notes

Not caused by work/r2-cli: the baseline ran before any of its changes.
