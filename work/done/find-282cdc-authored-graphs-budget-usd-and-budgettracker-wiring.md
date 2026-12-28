+++
id = "find-282cdc"
kind = "finding"
title = "Authored graphs' budget_usd and BudgetTracker wiring are dead, and their docs promise a --budget flag"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-execution/authored_graph"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "f5fc16d57"
source = "audit spend-limits SL-09 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/spend-limits.md#SL-09"
anchors = ["crates/roko-execution/src/authored_graph.rs::AuthoredGraphConfig", "crates/roko-cli/src/commands/graph.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rn 'budget_usd' crates/roko-execution/src crates/roko-cli/src/commands/graph.rs"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T19:28:18Z"
commit = "f5fc16d57"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "AuthoredGraphConfig budget_usd, the BudgetTracker built from it, the report budget fields, PreflightCategory BudgetInvalid, ControllerError BudgetExceeded and their tests are deleted (crates/roko-execution/src/authored_graph.rs, its README, roko-cli commands/graph.rs); agent.task and plan.run cells keep their own max_usd and run as Graph plan runs under the daily ceiling. Verify: grep finds no budget_usd in roko-execution/src or commands/graph.rs; roko-execution 53 and roko-cli 4420 tests pass."
+++

## Problem

`AuthoredGraphConfig::budget_usd` was always `None` in production (`commands/graph.rs`), its `BudgetTracker` was
built but never attached to the engine, `ControllerError::BudgetExceeded` was never constructed, and the doc
promised a `--budget` flag `roko graph run` does not have.

## Why it matters

Readers believed graph runs had a total cap. Audit SL-09 (p3); Will's decision 2026-12-28: wire it as the place the
new caps live, or delete it with its docs.

## Where

`crates/roko-execution/src/authored_graph.rs`, `crates/roko-cli/src/commands/graph.rs`,
`crates/roko-execution/README.md`.

## Current state

Deleted on `work/r3-spend-ceilings`: `budget_usd`, the report's budget fields, `PreflightCategory::BudgetInvalid`,
`ControllerError::BudgetExceeded`, the tracker, their tests and the `--budget` claim. A graph's spend is bounded where
it is made: each entry cell that reaches a model names its own `max_usd`, and its run checks the daily ceiling
before each model call (bug-219ca7).

## Plan

Done as above.

## Done when

`rg budget_usd crates/roko-execution/src crates/roko-cli/src/commands/graph.rs` is empty; the `[[verify]]` passes.

## Notes

A trigger binding with no `rate_limit` still re-fires its graph on every event; the day's ceiling now bounds that
when it is set.
