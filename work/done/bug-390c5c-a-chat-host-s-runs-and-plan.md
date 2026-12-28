+++
id = "bug-390c5c"
kind = "bug"
title = "A chat host's runs and plan generations over MCP are capped one at a time, never by the day"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-serve/mcp"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "c7cf40b8a"
source = "audit spend-limits SL-10 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/spend-limits.md#SL-10"
anchors = ["crates/roko-serve/src/routes/mcp.rs::mcp_cap"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn mcp_paid_work_is_refused_once_the_day_is_spent' crates/roko-serve/src && cargo test -p roko-serve --lib mcp_paid_work_is_refused_once_the_day_is_spent"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T19:29:22Z"
commit = "c7cf40b8a"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "roko serve MCP run_prompt, plan_run and plan_generate refuse once the day is spent (routes/mcp.rs refuse_spent_day), and the runs and planner calls they start check the day before each model call. mcp_paid_work_is_refused_once_the_day_is_spent passes; roko-serve 959 lib tests and its integration suites pass."
+++

## Problem

A chat host's `run_prompt` and `plan_run` over `/mcp` were capped one at a time (`[serve.mcp] max_run_usd`), and
`plan_generate` by `max_generation_usd`; nothing summed them by day except `max_daily_usd`, which plan generation
never checked.

## Why it matters

A looping chat host could start run after run all day. Audit SL-10 (p3); Will's decision 2026-12-28: the daily
ceiling covers it now; make sure it does.

## Where

`crates/roko-serve/src/routes/mcp.rs::refuse_spent_day`, called by `run_prompt`, `plan_run` and `plan_generate`.

## Current state

Fixed on `work/r3-spend-ceilings`: the three paid tools are refused with the day's stop before anything starts once
today's spend reaches `max_daily_usd`; the runs they start and the generation's planner calls check the day again
before each model call (bug-219ca7).

## Plan

Done as above.

## Done when

With the day spent, all three tools answer an error naming `budget.max_daily_usd` and start nothing; the
`[[verify]]` passes.

## Notes

The refusal keeps the JSON-RPC `invalid_params` shape the Hermes plugin already handles. No per-origin cap was
added (it would need a default from Will).
