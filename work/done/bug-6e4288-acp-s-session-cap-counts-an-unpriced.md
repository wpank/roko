+++
id = "bug-6e4288"
kind = "bug"
title = "ACP's session cap counts an unpriced call as $0 and is checked only between prompts"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-acp/session"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "c7cf40b8a"
source = "audit spend-limits SL-08 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/spend-limits.md#SL-08"
anchors = ["crates/roko-acp/src/session.rs::AcpSession::record_efficiency_cost", "crates/roko-acp/src/bridge_events/prompt.rs::run_prompt_phases"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn an_acp_session_stops_at_its_session_cap' crates/roko-acp/tests && cargo test -p roko-acp --test spend_ceilings an_acp_session_stops_at_its_session_cap"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T19:29:21Z"
commit = "c7cf40b8a"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "ACP holds each prompt to max_session_usd and the day through one SpendGuard: at prompt start, before each tool-loop call (PromptSpend as TurnBudget), on the plain model-call path and before each pipeline step; an unpriced prompt counts in unpricedPrompts and refuses the next one under a cap. crates/roko-acp/tests/spend_ceilings.rs (3 tests) was red on 6cc95ee07 and passes; roko-acp 233 lib tests pass."
+++

## Problem

ACP's session cap (`AcpSession::cost_budget_exceeded`) was checked once when a prompt started, and
`record_efficiency_cost` added only finite positive costs, so a model with no pricing row never reached the cap and
one prompt (a whole tool loop) could spend any amount past it.

## Why it matters

With a session cap set, an editor session could run unbounded. Audit SL-08 (p3); Will's decision 2026-12-28: use
the new `max_session_usd` and check it before each model call.

## Where

`crates/roko-acp/src/session.rs` (`spend_guard`, `session_spend_stop`, `record_prompt_cost`,
`unpriced_prompts`), `crates/roko-acp/src/bridge_events/prompt.rs::run_prompt_phases`,
`crates/roko-acp/src/bridge_events/dispatch.rs` (`PromptSpend`, `prompt_turn_budget`, `admit_model_call`),
`crates/roko-acp/src/bridge_events/launch.rs`, `crates/roko-acp/src/runner.rs`.

## Current state

Fixed on `work/r3-spend-ceilings`. A prompt's `SpendGuard` (session cap plus the day) is checked before the prompt;
roko's three ACP tool loops ask it before each model call as a `TurnBudget` (each call priced by its usage's cost,
else ACP's pricing row); the plain model-call path asks before its call and a workflow pipeline before each step. A
prompt whose model has no pricing row counts in `unpriced_prompts`, which refuses the next prompt under a cap and
survives a resume. Each prompt's cost row (role `acp`) reaches `costs.jsonl`.

## Plan

Done as above.

## Done when

A session stops at `max_session_usd` before its next prompt calls a model; an unpriced prompt leaves a capped
session unknown; the `[[verify]]` passes.

## Notes

A refusal inside a tool loop ends the prompt with the reason, as any `BudgetExhausted` stop does; ACP's stop reasons
have no budget value. A workflow pipeline's phases report no spend (gap-9580c8).
