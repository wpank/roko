+++
id = "find-f4155c"
kind = "finding"
title = "ProviderAdapter::classify_error (12 impls), the classify_http_status and classify_cli_error behind them, and provider::RetryAction/should_retry had no production caller: health tracking and failover classify failure text, and the HTTP backends classify_http_failure"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-agent/provider"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "c9a448844"
source = "audit agent-providers PROV-01 and PROV-16 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RB1 (providers)"
anchors = ["crates/roko-agent/src/provider/mod.rs::ProviderAdapter", "crates/roko-agent/src/provider/error_classify.rs::classify_http_failure"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqw 'fn classify_error' crates/roko-agent/src && ! grep -rqw 'RetryAction' crates/roko-agent/src && ! grep -rqw 'RetryAfterSource' crates/roko-agent && ! grep -rqw 'classify_cli_error' crates/roko-agent && ! grep -rqw 'classify_http_status' crates/roko-agent && grep -qw 'fn an_http_failure_is_classified_by_its_status_family' crates/roko-agent/src/provider/error_classify.rs && cargo test -p roko-agent --lib provider::error_classify"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T19:27:36Z"
commit = "c9a448844"
by = "commit trailer"
executor = "unknown"
forced = false
evidence = "c9a448844 on work/refactor-providers. Deleted ProviderAdapter::classify_error (trait method and its 12 impls), error_classify::classify_http_status and classify_cli_error with RetryAfterSource, extract_retry_after, parse_duration_str and classify_bad_request, and provider::RetryAction and should_retry, with the tests that only exercised them (adapter unit tests; tests/anthropic, cerebras, gemini and perplexity integration, provider_parity, retry_chain, fixture_loading). The long Retry-After case moved onto classify_http_failure, which gained an_http_failure_is_classified_by_its_status_family; error_classify's module doc names the live entry points; two v2-depth docs drop the method. cargo test -p roko-agent passes (lib 2386, every integration target, doctests); clippy -p roko-agent clean; the verify's greps find none of the deleted names."
+++

## Problem

roko-agent carried two error-handling vocabularies that nothing in production consulted:

- `ProviderAdapter::classify_error(status, body) -> ProviderError`, a required trait method with 12 implementations
  (Anthropic, Cerebras, Claude CLI, Codex CLI, Cursor ACP, Cursor CLI, Gemini CLI, Gemini API, Hermes, OpenAI-compat,
  OpenClaw, Perplexity). Its doc said "used by health tracking to decide retry vs cooldown vs skip", but only tests
  called it. Health tracking, the circuit breaker and Graph failover classify the rendered failure text
  (`error_classify::classify_failure_text`), and the HTTP backends classify an error answer with
  `error_classify::classify_http_failure`. The two free functions behind the impls, `classify_http_status` and
  `classify_cli_error` (with `RetryAfterSource`, `extract_retry_after`, `parse_duration_str` and
  `classify_bad_request`), had no other caller.
- `provider::RetryAction` and `provider::should_retry`, a third retry vocabulary (`TryFallback`,
  `TryWithSmallerContext`, ...) that no code ran; the live policies are `retry::RetryPolicy` and roko-core's
  error/retry.

## Why it matters

Every new provider had to implement a classifier that was never asked, and readers took health tracking to be typed
when it reads text. A reader looking for "what happens on a 429" found three answers, one of them not what runs.

## Where

- `crates/roko-agent/src/provider/mod.rs::ProviderAdapter` (the trait method), `RetryAction`, `should_retry`
- `crates/roko-agent/src/provider/error_classify.rs` (`classify_http_status`, `classify_cli_error` and helpers)
- the 12 adapter impls and their unit tests; `crates/roko-agent/tests/{anthropic,cerebras,gemini,perplexity}_integration.rs`,
  `provider_parity.rs`, `retry_chain.rs`, `fixture_loading.rs`

## Current state

Deleted on work/refactor-providers, with their tests. `error_classify`'s module doc now names the live entry points.

## Plan

Delete the trait method, every impl, the two free classifiers and their helpers, `RetryAction` and `should_retry`,
and the tests that only exercised them.

## Done when

The verify passes: none of the deleted names is left in roko-agent, and the provider tests pass.

## Notes

Knowledge in the deleted impls that the live path does not have (never consulted, so nothing regresses; file an item
if it is wanted): Z.AI's business codes in the OpenAI-compatible impl (1302 and 1303-1305 rate limits, 1301 content
policy, 1000-1004 auth, 1211 model not found, 1261 context overflow; the live path reads 1113 billing through
`is_billing_message` and maps a 1261 400 to a refusal, not a context overflow), and the body retry hints of Cerebras
(`/error/retry_after`) and Gemini (`/error/details[*]/retryDelay`); the live path reads only the `Retry-After` header.
Source: tmp/refactor-2026-12-09/audit/agent-providers.md, PROV-01 and PROV-16.
