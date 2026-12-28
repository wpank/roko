+++
id = "bug-36cceb"
kind = "bug"
title = "Plan generation's spend cap never tripped on a planner model with no price"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/plan-generate"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "598045fd3"
source = "audit spend-limits SL-07 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/spend-limits.md#SL-07"
anchors = ["crates/roko-cli/src/plan_authoring.rs::AuthoringSpend", "crates/roko-cli/src/agent_exec.rs::AgentCapture", "crates/roko-cli/src/plan_generate/planner_call.rs::cap_reached"]
links = { depends_on = [], blocks = [], related = ["bug-8793bc", "gap-143b5c", "gap-0b7478"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn plan_generation_stops_on_an_unpriced_planner' crates/roko-cli/ && cargo test -p roko-cli --lib plan_generation_stops_on_an_unpriced_planner"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T22:35:29Z"
commit = "598045fd3"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "598045fd3: plan generation counts a planner call on a model with no price at the fallback rate (bug-8793bc), in the run SpendLimit (PricedLimit) and in AuthoringSpend, whose cost row says priced_as, so cap_reached stops further calls. plan_generation_stops_on_an_unpriced_planner (10000 input and 1000 output tokens with no cost on an unlisted slug cost 0.15 USD a call at Fable rates, so a 0.25 USD cap makes no retry, and without a cap the retry runs) was red on 72adfe066 and passes; roko-cli all targets pass."
+++

## Problem

Plan generation's spend cap (`[authoring] max_generation_usd`, $2 by default, or the cap a chat host passes to MCP
`plan_generate`) never tripped on a planner model without a price (audit SL-07): `AuthoringSpend::record` added
the call's $0, and `SpendLimit` and `cap_reached` compared $0 sums, so a generation ran every pass it has (first
call, crash retries, validation retries, unhide, source-check and spec-quality passes) at whatever it cost.

## Why it matters

The cap a person or a chat host sets on a plan write did not hold for local, new or OpenAI-compatible planner
models.

## Where

- `crates/roko-cli/src/dispatch/pricing.rs::fill_usage_cost_from_pricing` (the fallback rate, SL-02).
- `crates/roko-cli/src/agent_exec.rs` (`AgentCapture::priced`, `priced_as`; `PricedLimit::record_turn`).
- `crates/roko-cli/src/plan_authoring.rs::AuthoringSpend::record`.
- `crates/roko-cli/src/plan_generate/planner_call.rs::cap_reached` (unchanged: it now sees the estimate).

## Current state

Fixed on `work/r3-spend-pricing`, on Will's 2026-12-28 decision, through the fallback price of SL-02 (bug-8793bc):
a planner call on a model with no price is counted at the priciest snapshot model's rates, both in the run's
`SpendLimit` (each tool-loop turn) and in the generation's `AuthoringSpend`, so `cap_reached` stops further calls.
The authoring cost row says `priced_as`. No up-front refusal of an unpriced planner: the cap binds on the
estimate instead.

## Plan

Done. Test `plan_generation_stops_on_an_unpriced_planner` (pipeline.rs): a planner reporting 10,000 + 1,000 tokens
and no cost on an unlisted slug costs $0.15 a call at Fable's rates; under a $0.25 cap the retry is not made, and
without a cap it runs. Red on 72adfe066 (the retry ran), green after.

## Done when

The `[[verify]]` command passes.
