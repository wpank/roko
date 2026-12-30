+++
id = "gap-0bf6c2"
kind = "gap"
title = "ACP's chat bridge runs a session's role on a model that searches the web, in tool loops of its own outside the agent factory, and dispatch paths without a contract keep provider-side search and Gemini grounding"
status = "open"
triage = "verified"
severity = "p2"
goal = "truth"
size = "M"
subsystem = ["roko-acp/dispatch"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "found while fixing bug-cf376b (refactor round 3, 2026-12-28)"
discovered_from = "work:bug-cf376b"
anchors = ["crates/roko-acp/src/bridge_events/dispatch.rs::run_openai_compat_cognitive_task", "crates/roko-agent/src/model_call_service.rs::build_agent_options", "crates/roko-serve/src/dispatch.rs::build_agent"]
links = { depends_on = [], blocks = [], related = ["bug-cf376b", "gap-1149ce", "bug-1c8d6f"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn an_acp_session_off_the_network_never_runs_a_model_that_searches_the_web' crates/roko-acp/src && cargo test -p roko-acp --lib an_acp_session_off_the_network_never_runs_a_model_that_searches_the_web"
+++

## Problem

bug-cf376b keeps a role off the network on the provider's side wherever an agent is built under a contract: the agent
factory, the adapters and Graph dispatch refuse a model that searches the web (Perplexity's, Sonar elsewhere,
OpenAI's search models, OpenRouter's `:online` ones) for every role but the researcher, and the Gemini adapter asks
for Google Search grounding only for a role that may reach the network. Two dispatch paths hold a role but never
reach that check:

- **ACP's chat bridge.** `run_openai_compat_cognitive_task` (`crates/roko-acp/src/bridge_events/dispatch.rs`) runs
  a session under its contract role, but for an OpenAI-compatible, Perplexity or Cerebras model it builds tool loops
  of its own (`run_openai_compat_mcp_tool_loop`, `run_openai_compat_builtin_tool_loop`), outside the factory. A
  strategist or implementer session on `sonar-pro` or an `:online` model searches the web on every turn. Its last
  fallback goes through `ModelCallService`, whose `build_agent_options` passes no contract, so a Gemini grounding
  model grounds for any session role.
- **Paths without a contract.** Serve's template dispatch (`build_agent` in `crates/roko-serve/src/dispatch.rs`),
  the helper calls (`CheapFactoryAgent`) and the `ModelCallService` callers build agents with `agent_contract:
  None`. As a CLI run without a contract keeps the CLI's web tools (bug-1c8d6f's scope), these keep a model's
  provider-side search and grounding.

## Why it matters

Will's decision of 2026-12-17 (gap-1149ce): the network is the researcher's alone. ACP's sessions already hold their
role's network in their own tool loops (`derive_acp_tool_capabilities`), so a Perplexity model is the one way around
it there.

## Where

- `crates/roko-acp/src/bridge_events/dispatch.rs::run_openai_compat_cognitive_task` and its two tool loops.
- `crates/roko-agent/src/model_call_service.rs::build_agent_options` (no contract).
- `crates/roko-serve/src/dispatch.rs::build_agent` (no contract).
- The check to reuse: `roko_agent::provider::unenforced_restriction` with the session role's contract, and
  `searches_the_web`.

## Current state

Found while fixing bug-cf376b (2026-12-28); not reproduced with a live model.

## Plan

1. In ACP's bridge, before either tool loop or the fallback, refuse a model the session role's contract cannot be
   held to (`unenforced_restriction`), with a failure event that names the role, the provider and the model, so the
   editor can pick another model.
2. Give `ModelCallRequest` (or `ModelCallService`) the caller's contract, so the Gemini adapter's grounding check and
   the factory's refusal see the role; ACP passes the session's.
3. Decide with Will whether a dispatch with no contract keeps provider-side search (as CLIs keep their web tools) or
   is held to the restricted fallback's network, as roko's own tool loop is.

## Done when

`an_acp_session_off_the_network_never_runs_a_model_that_searches_the_web` passes (the `[[verify]]`): a strategist
session on a Perplexity model is refused before any request, naming the role and the provider; a researcher session
runs.

## Notes

Touches roko-acp and roko-agent's model call service; the contract-less question (plan step 3) is Will's.

Decided (Will, 2026-12-29, "Hold role paths, leave role-less"): ACP sessions, which run under a role, refuse a model that searches the web on the provider's side and Gemini grounding unless the session's role is the researcher, as contract-built agents already do (bug-cf376b). Paths that run with no role (serve's template dispatch, the helper calls, ModelCallService callers) keep today's behaviour. What remains to build is the ACP half: its own tool loops and its ModelCallService fallback.
