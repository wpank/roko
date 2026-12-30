+++
id = "gap-b8291a"
kind = "gap"
title = "ModelCallService's cost table counts a model with no price as unknown, not at the fallback rate, so chat's API turns, ACP and distillation refuse where a plan run binds"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-agent/model-call-service"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-28
source = "work/r3-spend-pricing worker, 2026-12-28 (SL-02 follow-up)"
discovered_from = "bug-8793bc"
anchors = ["crates/roko-agent/src/cost_table.rs::calculate", "crates/roko-cli/src/chat_session.rs::send_turn_api"]
links = { depends_on = [], blocks = [], related = ["bug-8793bc", "gap-ad0d39", "bug-6e4288"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn an_unpriced_model_call_counts_at_the_fallback_rate' crates/roko-agent/src && grep -rqw 'fn a_chat_api_turn_on_an_unpriced_model_counts_at_the_fallback_rate' crates/roko-cli/src && grep -rqw 'fn an_unpriced_acp_prompt_counts_at_the_fallback_rate' crates/roko-acp/src && grep -rqw 'fn a_distillation_row_names_the_rates_that_estimated_its_call' crates/roko-neuro/src && cargo test -p roko-agent --lib an_unpriced_model_call_counts_at_the_fallback_rate && cargo test -p roko-acp --lib an_unpriced_acp_prompt_counts_at_the_fallback_rate && cargo test -p roko-neuro --lib a_distillation_row_names_the_rates_that_estimated_its_call && cargo test -p roko-cli --lib a_chat_api_turn_on_an_unpriced_model_counts_at_the_fallback_rate"
+++

## Problem

bug-8793bc (SL-02) made roko-cli's one pricing function count a call on a model with no rate at the rates of the
priciest model the price snapshot knows, so every cap binds on it. `ModelCallService` prices its calls with its
own `CostTable` (`crates/roko-agent/src/cost_table.rs`), which still returns $0 for such a model (gap-ad0d39), so
the paths that run on it count the call as unknown spend instead: chat's API-provider turns
(`chat_session.rs::send_turn_api`), ACP prompts (`unpriced_prompts`), and distillation. Under `max_session_usd`
or `max_daily_usd` their next call is refused after one unpriced call, where a plan run's would bind at the
estimate.

## Why it matters

One rule for unknown cost was Will's 2026-12-28 decision; it holds on the plan, plan-writing and research paths,
not yet on these.

## Where

- `crates/roko-agent/src/cost_table.rs::CostTable::calculate`
- `crates/roko-agent/src/model_call_service.rs` (its callers of `calculate`)
- `crates/roko-cli/src/chat_session.rs::send_turn_api` (`spend.record_call(usage.cost_usd, …)`)
- `crates/roko-acp/src/session.rs` (`unpriced_prompts`)

## Plan

1. Give `CostTable` the run's price snapshot, or the built-in one, and price a model it has no row for at
   `PriceSnapshot::fallback_row` (roko-core), as `dispatch::pricing::fill_usage_cost_from_pricing` does.
2. Carry the marker to the rows those paths write (`CostRecord::priced_as`).
3. Tests: a chat API turn and an ACP prompt on an unpriced model count the fallback estimate toward the session.

## Done when

An unpriced model's call on the chat API path, ACP and distillation is counted at the fallback rate and its cost
row names `priced_as`.
