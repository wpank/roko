+++
id = "bug-cb97e2"
kind = "bug"
title = "runner_integration's agent_contract_check_pre_execution_rejects_unknown_tool fails on main: it expects check_pre_execution to refuse a tool outside allowed_tools, which EffectiveToolPolicy decides since gap-5a09e2"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/tests"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "66d1b45e2"
source = "refactor round 2, R2-9 sec final test run, 2026-12-16"
discovered_from = "gap-5a09e2"
anchors = ["crates/roko-cli/tests/runner_integration.rs", "crates/roko-agent/src/safety/contract.rs::check_pre_execution"]
links = { depends_on = [], blocks = [], related = ["gap-5a09e2"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "cargo test -p roko-cli --test runner_integration"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T18:22:42Z"
commit = "66d1b45e2"
forced = false
evidence = "66d1b45e2: the duplicate of bug-0b7201, fixed by the same commit. runner_integration checks the contract allowlist through SafetyLayer::check_pre_execution, which asks EffectiveToolPolicy first since gap-5a09e2; cargo test -p roko-cli --test runner_integration passes 5 of 5."
+++

## Problem

`agent_contract_check_pre_execution_rejects_unknown_tool` (`crates/roko-cli/tests/runner_integration.rs`) fails on
local main: it expects `AgentContract::check_pre_execution` to refuse `write_file` under a contract whose
`allowed_tools` is `["read_file"]` (rule `AllowedTools`), and the call now passes (`write_file must be rejected: ()`).

## Why it matters

`cargo test -p roko-cli` fails on main; a red suite hides new failures.

## Where

`crates/roko-cli/tests/runner_integration.rs` (the test), `crates/roko-agent/src/safety/contract.rs::check_pre_execution`.

## Current state

f5ef05b24 (gap-5a09e2, refactor round 2) moved "which tools the role may call at all" out of `check_pre_execution`
into `EffectiveToolPolicy`, which the dispatcher asks before `check_pre_execution` runs (its doc says so). The
integration test still expects the old behaviour. Seen by R2-9 in its final `rcargo test -p roko-cli` run
(2026-12-16); neither file is changed on that branch.

## Plan

Point the test at the policy that decides it now: `EffectiveToolPolicy` (through `ToolDispatcher` with the contract
in its safety layer, as roko-agent's own tests do), or delete it if roko-agent's tests already cover the allowlist.

## Done when

The verify passes.
