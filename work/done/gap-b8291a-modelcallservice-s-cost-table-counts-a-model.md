+++
id = "gap-b8291a"
kind = "gap"
title = "ModelCallService's cost table counts a model with no price as unknown, not at the fallback rate, so chat's API turns, ACP and distillation refuse where a plan run binds"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-agent/model-call-service"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "69f573a43"
source = "work/r3-spend-pricing worker, 2026-12-28 (SL-02 follow-up)"
discovered_from = "bug-8793bc"
anchors = ["crates/roko-agent/src/cost_table.rs::calculate", "crates/roko-cli/src/chat_session.rs::send_turn_api"]
links = { depends_on = [], blocks = [], related = ["bug-8793bc", "gap-ad0d39", "bug-6e4288"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn an_unpriced_model_call_counts_at_the_fallback_rate' crates/roko-agent/src && grep -rqw 'fn a_chat_api_turn_on_an_unpriced_model_counts_at_the_fallback_rate' crates/roko-cli/src && grep -rqw 'fn an_unpriced_acp_prompt_counts_at_the_fallback_rate' crates/roko-acp/src && grep -rqw 'fn a_distillation_row_names_the_rates_that_estimated_its_call' crates/roko-neuro/src && cargo test -p roko-agent --lib an_unpriced_model_call_counts_at_the_fallback_rate && cargo test -p roko-acp --lib an_unpriced_acp_prompt_counts_at_the_fallback_rate && cargo test -p roko-neuro --lib a_distillation_row_names_the_rates_that_estimated_its_call && cargo test -p roko-cli --lib a_chat_api_turn_on_an_unpriced_model_counts_at_the_fallback_rate"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T15:53:24Z"
commit = "69f573a43"
executor = "claude-agent"
via = "manual"
size = "M"
claimed_at = "2026-12-30T13:35:54Z"
forced = false
evidence = "69f573a43: one rule for unknown cost on the model-call paths. roko-core holds the fallback row (pricing_snapshot::fallback_row, the snapshot priciest row else the built-in one) and TokenCounts::of_usage, which roko-cli now uses too; ModelCallResponse and FeedbackEvent::ModelCall carry priced_as. roko-agent CostTable::price: table rate, else the provider figure, else free at a rate of 0, else the price snapshot row, else the fallback rate naming its model; ModelCallService prices every attempt with it against its workspace snapshot and its response, cache and feedback event say priced_as. The model-call cost row (roko-learn) and the distillation row (roko-neuro) name priced_as and are priced. ACP AcpPricing prices prompts by the same rule (usage figure first, then the workspace [models.*] and built-in rates, the snapshot, the fallback), its cost row names priced_as and the session counts the estimate; calculate_cost_for_model_slug and acp_cost_is_priced are gone. Tests (the added verify): an_unpriced_model_call_counts_at_the_fallback_rate, a_chat_api_turn_on_an_unpriced_model_counts_at_the_fallback_rate (the session cap counts the estimate and admits the next turn), an_unpriced_acp_prompt_counts_at_the_fallback_rate, a_distillation_row_names_the_rates_that_estimated_its_call, plus a_cost_row_names_the_rates_that_estimated_its_call. Suites: core, agent, learn, neuro, dreams, acp lib+integration 6100 passed (19 ignored); roko-cli lib 3644, bin 424; roko-serve lib 968; clippy -D warnings clean."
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
