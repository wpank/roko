+++
id = "find-026e25"
kind = "finding"
title = "ModelCallService's cumulative cost budget (BudgetCell, with_cost_budget) has no caller, so every service-based caller runs uncapped"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-agent/model_call_service"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "f5fc16d57"
source = "audit spend-limits SL-03 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/spend-limits.md#SL-03"
anchors = ["crates/roko-agent/src/model_call_service.rs::ModelCallService"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rn 'BudgetCell\\|with_cost_budget' crates/"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T19:28:17Z"
commit = "f5fc16d57"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "ModelCallService BudgetCell, with_cost_budget, its record_cost, the micro-USD helpers and two tests are deleted (crates/roko-agent/src/model_call_service.rs); the per-call max_cost_usd check stays inline, and callers keep to the day and the session through roko_learn::spend_ceilings. Verify: grep finds no BudgetCell or with_cost_budget under crates/. rcargo test -p roko-agent: 2085 lib tests and its integration suites pass; clippy --workspace --no-deps -D warnings clean."
+++

## Problem

`ModelCallService::with_cost_budget` and its `BudgetCell` had no caller, so every service-based caller ran with
`BudgetCell::new(None)`; readers took it for a budget the service enforced.

## Why it matters

Audit SL-03 (p2). Will's decision 2026-12-28: wire it as the place the new caps live, or delete it with its docs.

## Where

`crates/roko-agent/src/model_call_service.rs`.

## Current state

Deleted on `work/r3-spend-ceilings`, with its two tests and its micro-USD helpers; the per-call `max_cost_usd <= 0`
argument check stays inline. It was not the natural home: half the paid paths (Graph attempts, chat's and ACP's
Claude CLI turns, ACP's tool loops, research, plan generation, the vision loop, serve's dispatch) never go through
the service, and a long-lived service would count a unit's calls twice once their rows land. The caps live in
roko-learn's `spend_ceilings`, asked by each caller before the call; the struct doc says so.

## Plan

Done as above.

## Done when

`rg 'BudgetCell|with_cost_budget' crates/` is empty; the `[[verify]]` passes.

## Notes

None.
