+++
id = "bug-cf376b"
kind = "bug"
title = "A role kept off the network reaches the web on the provider's side: Gemini API grounding and Perplexity's Sonar models (and Sonar, OpenAI's search models or an :online model elsewhere) search the web for every role"
status = "open"
triage = "verified"
severity = "p2"
goal = "truth"
size = "M"
subsystem = ["roko-agent/provider"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "refactor round 3 adapter-contracts worker's report, not filed (2026-12-28)"
discovered_from = "work:bug-1c8d6f"
anchors = ["crates/roko-agent/src/provider/contract_support.rs::searches_the_web", "crates/roko-agent/src/gemini/native.rs::grounding_enabled", "crates/roko-agent/src/perplexity/adapter.rs::PerplexityAdapter", "crates/roko-cli/src/dispatch/provider.rs::validate_contract_support"]
links = { depends_on = [], blocks = [], related = ["gap-1149ce", "bug-1c8d6f", "gap-da31f2", "gap-0bf6c2"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'pub fn searches_the_web' crates/roko-agent/src/provider/contract_support.rs && grep -rqw 'fn only_a_researchers_gemini_run_grounds_in_google_search' crates/roko-agent/src && grep -rqw 'fn the_factory_refuses_a_model_that_searches_the_web_for_a_role_kept_off_the_network' crates/roko-agent/src && grep -rqw 'fn a_model_that_searches_the_web_fails_over_before_any_call' crates/roko-cli/src && cargo test -p roko-agent --lib -- only_a_researchers_gemini_run_grounds_in_google_search a_grounding_model_runs_natively_only_for_a_role_that_may_reach_the_network the_factory_refuses_a_model_that_searches_the_web_for_a_role_kept_off_the_network a_model_that_searches_the_web_is_held_to_no_network_ban perplexity_refuses_a_role_kept_off_the_network && cargo test -p roko-cli --lib -- a_model_that_searches_the_web"
+++

## Problem

The network is the researcher's alone (gap-1149ce, Will's decision of 2026-12-17). bug-1c8d6f applied it to roko's
own tool loop and to the Claude, Codex and Gemini CLIs (`role_network`, `crates/roko-agent/src/safety/tool_policy.rs`).
Two API providers broke it for every role, because their models search the web on the provider's side, where no tool
policy sees it:

- **Gemini API grounding.** `GeminiAdapter::create_agent` sent every model with `supports_grounding` to
  `GeminiNativeAgent`, which set `enable_grounding: model.supports_grounding` and added the `google_search` tool to
  every `generateContent` request (`translate_tools`). No role was checked: an implementer, strategist or auto-fixer
  task routed to such a model searched Google on every call. It also got none of roko's tools, since the native agent
  runs one model call.
- **Perplexity.** Every chat model of Perplexity's API searches the web on every request: `sonar`, `sonar-pro`,
  `sonar-reasoning(-pro)`, and `sonar-deep-research` (the async job API), which runs many searches. The adapter ran
  them for any role, in roko's tool loop when the profile has `supports_tools`. `PerplexityAdapter` reported
  `ContractEnforcement::ALL` (it runs roko's own tool loop), so neither the agent factory
  (`refuse_unenforced_contract`) nor Graph dispatch (`validate_contract_support`) refused a contract that keeps its
  role off the network. Any role reaches these models: a task's `model_hint` (`sonar` and `sonar-pro` are built-in
  models), `--model`, `[agent] default_model`, `[routing] fallback_models`, a ladder rung (a profile with tools),
  failover. The same Sonar models on another provider (OpenRouter's `perplexity/sonar-pro`), OpenAI's search models
  (`gpt-4o-search-preview`, `gpt-5-search-api`) and OpenRouter's `:online` variants search on every request too.

Red on 72adfe066's production code: the factory built `sonar-pro` and OpenRouter's `perplexity/sonar-pro` for an
implementer; `PerplexityAdapter` built `sonar` for one; a grounding model's request for an implementer carried
`google_search`, and the adapter gave it the native agent; Graph dispatch took a Perplexity target for an
implementer, and a Graph attempt with `model_hint = "sonar-pro"` called Sonar.

## Why it matters

Goal `truth` and safety: a role's restrictions are written once (SAFE-10, SAFE-11) and hold on every provider. Missing
safety fails closed. Related: gap-1149ce (the decision), bug-1c8d6f (the CLI half), gap-da31f2 (the tool loop's grant).

## Where

- `crates/roko-agent/src/provider/contract_support.rs`: `searches_the_web` (which models search on the provider's
  side), `unenforced_restriction` and `refuse_unenforced_contract` (now told the model).
- `crates/roko-agent/src/gemini/native.rs::grounding_enabled`, `crates/roko-agent/src/gemini/adapter.rs`.
- `crates/roko-agent/src/perplexity/adapter.rs`, `crates/roko-agent/src/provider/openai_compat.rs`: refuse such a
  contract for a caller that builds through them directly.
- `crates/roko-cli/src/dispatch/provider.rs::validate_contract_support`: Graph dispatch's check, read by failover.

## Current state

Fixed in the commit that closes this item.

## Plan

1. One answer for "this model searches the web on the provider's side": every non-embedding model of Perplexity's
   API; a profile that declares Sonar's web-grounded search (`supports_search`); a Sonar model on any provider
   (`sonar…`, `perplexity/…`); OpenAI's `-search-preview` and `-search-api` models; an OpenRouter `:online` model.
2. Such an agent is held to no network ban, whatever its adapter holds it to. A contract that keeps its role off the
   network is refused before the agent exists, naming the role, the provider and the model, by the factory, by the
   Perplexity and OpenAI-compatible adapters, and by Graph dispatch, whose refusal failover reads
   (`contract_unsupported`) to move the task on.
3. Gemini grounding is the adapter's to switch off: a run whose contract keeps its role off the network gets no
   `google_search`, and a grounding model then runs as any Gemini model does, on roko's tool loop under its contract.
4. The researcher keeps both. A run without a contract keeps its model's grounding and search, as a CLI run without
   one keeps the CLI's web tools (bug-1c8d6f's scope).

## Done when

The `[[verify]]` passes: the Gemini request of an implementer, strategist or auto-fixer carries no `google_search`
and the researcher's does; the factory and the Perplexity adapter refuse a searching model for those roles and build
it for the researcher; Graph dispatch refuses it naming the role, the provider and the model, and a Graph attempt
fails over before any call.

## Notes

Not covered here, as for the CLI paths: dispatch paths that pass no contract (serve's template dispatch, ACP's
chat bridge, helper calls) keep provider-side search, and ACP's bridge runs OpenAI-compatible and Perplexity models
in tool loops of its own, outside the factory: gap-0bf6c2.
