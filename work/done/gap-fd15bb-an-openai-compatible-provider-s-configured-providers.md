+++
id = "gap-fd15bb"
kind = "gap"
title = "An OpenAI-compatible provider's configured [providers.<id>.limits] never reach its calls: every one waits on the process-wide limiter's flat 60 calls a minute per provider id, though the config docs say the configured rpm and tpm are enforced"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-agent/providers"]
created = 2026-12-18
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "94d479679"
source = "r2-failover-flake: cause analysis of bug-db046a (2026-12-18)"
discovered_from = "item:bug-db046a"
anchors = ["crates/roko-agent/src/openai_compat_backend.rs::shared_rate_limiter", "crates/roko-agent/src/rate_limit.rs::ProviderRateLimiter::acquire", "crates/roko-cli/src/dispatch/provider.rs::ProviderDispatcher::with_rate_limiter", "crates/roko-core/src/config/provider.rs::ProviderLimits"]
links = { depends_on = [], blocks = [], related = ["bug-db046a", "bug-4b6844"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn an_openai_compatible_call_takes_its_providers_configured_rpm' crates/roko-agent/src && cargo test -p roko-agent --lib an_openai_compatible_call_takes_its_providers_configured_rpm"

[closed]
at = 2026-12-22
at_ts = "2026-12-22T20:04:58Z"
commit = "63196727d"
by = "r3-provider-limits (refactor round 3)"
executor = "claude-agent"
via = "manual"
size = "M"
claimed_at = "2026-12-22T18:19:32Z"
model = "claude-opus-5-5"
forced = false
evidence = "63196727d (option 2): OpenAiCompatLlmBackend keeps two limiters apart. rate_limiter holds the provider's requests and tokens a minute: the run's limiter when the agent's options carry one (tool_loop::backends::observed_client, shared by the OpenAI-compatible, Cerebras and Perplexity adapters; roko-acp's session limiter through with_rate_limiter), else shared_rate_limiter()'s default of 60 per provider id. calls_at_once is always shared_rate_limiter(), so the learned calls at once stay process-wide and keyed by endpoint, and provider::openai_compat::own_calls still sees every run's calls. A wait for a requests-a-minute slot is said queued on every look (requests_a_minute_slot); every call's reported tokens, answered whole or streamed, count toward tpm (count_tokens). ProviderConfig::limits, ProviderLimits (its doc sat on ProviderNetworkPolicy), AgentOptions::rate_limiter and ProviderDispatcher::with_rate_limiter say what runs and name the one exception left (gap-49a306). Red first, the new tests on HEAD's production code: rpm 30 let its 31st call straight out, the default's 61st call waited unsaid, 0 tokens were counted against 120, and a held call from another run's limiter reached the provider. Green: tool_loop::backends::tests::an_openai_compatible_call_takes_its_providers_configured_rpm (the verify), an_openai_compatible_provider_without_limits_takes_the_default_rpm, an_openai_compatible_call_counts_its_tokens_on_its_run_limiter, and openai_compat_backend::tests::parallel_calls_share_a_providers_rate_limit. rcargo test -p roko-agent 2247 passed, 0 failed, 28 ignored; -p roko-core 2100 passed; -p roko-cli --lib 3614 passed, 0 failed, 8 ignored; clippy -p roko-agent -p roko-core -p roko-cli --no-deps -D warnings clean; nightly fmt. Filed gap-110202 (the permit wait is silent) and gap-49a306 (Anthropic API streamed tokens, silent slot wait)."
+++

## Problem

A provider's `[providers.<id>.limits]` (`rpm`, `tpm`) never reach an OpenAI-compatible call. Every such call first
waits for a slot of the process-wide limiter, `openai_compat_backend::shared_rate_limiter()`, which is built once as
`ProviderRateLimiter::new(DEFAULT_PROVIDER_RPM)`: 60 calls a minute per provider id, a burst of 60 and then one a
second, with no per-provider limits and so no TPM tracking. A provider configured with `rpm = 500` still gets 60; one
configured with `rpm = 10` (a free tier) gets 60 too.

The config says otherwise. `ProviderConfig::limits` (roko-core `config/provider.rs`): "When set, the runtime enforces
these limits across all concurrent agents that share this provider". `ProviderDispatcher::with_rate_limiter`
(roko-cli `dispatch/provider.rs`): "built once per run from `[providers.<name>].limits` ... shared by every
concurrent task dispatch". That limiter is built (`SharedAgentFactory`, `dispatch/factory.rs`,
`ProviderRateLimiter::from_provider_configs`) and handed to the adapters as `AgentOptions.rate_limiter`, but only the
Anthropic API tool loop reads it; the OpenAI-compatible backend (`OpenAiCompatLlmBackend`, every OpenAI-compatible,
Cerebras, Perplexity, Gemini-compatible and Hermes path) always takes `shared_rate_limiter()`.

## Why it matters

- Throughput: a plan with parallel tasks on one OpenAI-compatible provider is held to one call a second once it has
  made 60 calls in a minute, whatever the account allows. The wait is silent (no log, not marked queued), so it
  counts as silence and try time, not as a queue.
- A limit set to stay under a provider's own cap (a free tier) is not kept, so the provider answers 429s instead.
- Tests: every graph_task_dispatch stand-in named `mock_api` shares one 60-a-minute bucket in the test process; on a
  fast runner it runs dry and calls go out a second apart (bug-db046a).

## Where

- `crates/roko-agent/src/openai_compat_backend.rs::shared_rate_limiter`: the static limiter, `DEFAULT_PROVIDER_RPM`.
- `OpenAiCompatLlmBackend::send_turn` / `stream_turn`: `self.rate_limiter.acquire(&self.provider_id)` before
  `admit()`.
- `crates/roko-agent/src/rate_limit.rs::ProviderRateLimiter::acquire`: keyed default governor for providers without
  their own state.
- `crates/roko-cli/src/dispatch/factory.rs` (`from_provider_configs`) and `dispatch/provider.rs` (`rate_limiter` in
  `AgentOptions`): the configured limiter that the OpenAI-compatible adapter never uses.

## Current state

Found while finding the cause of bug-db046a (2026-12-18). The static limiter is also where the run's learned calls
at once live (bug-4b6844, bug-62ae1e, bug-33a61f): that part must stay process-wide and keyed by endpoint, because
`graph_task_dispatch::failover` reads it through `provider::openai_compat::own_calls`.

## Plan

Options:
1. Give the static limiter per-provider RPM/TPM state from the config when the factory is built (one call that
   installs `limits` for each configured provider id), keeping its learned concurrency as it is.
2. Have the OpenAI-compatible adapter take `options.rate_limiter` for RPM/TPM and keep `shared_rate_limiter()` for
   learned concurrency only.
Either way, say a slot wait on the live output (queued) as a held call does, so the watchdog does not count it as
silence.

## Done when

- A test shows an OpenAI-compatible call held to its provider's configured `rpm`, and an unconfigured provider to the
  default; the `[[verify]]` passes.
- The two doc comments above describe what runs.

## Notes

- Do not split the learned-concurrency state per run or per factory: the held-call behaviour depends on one shared
  view of the calls in flight.
