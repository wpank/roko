+++
id = "bug-cdf0a9"
kind = "bug"
title = "The Anthropic API tool-loop backend retried a streamed 429 that said the credit was spent as a transient rate limit, and flattened every other refused call into an untyped network string, so a too-long prompt was never a context overflow and a 5xx never a server error"
status = "done"
triage = "verified"
severity = "p1"
goal = "core"
size = "S"
subsystem = ["roko-agent/provider"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "fda785c4a"
source = "audit agent-providers PROV-02 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RB1 (providers)"
anchors = ["crates/roko-agent/src/provider/anthropic_api/tool_loop.rs::AnthropicMessagesBackend", "crates/roko-agent/src/provider/error_classify.rs::classify_http_failure", "crates/roko-agent/src/openai_compat_backend.rs::classify_http_error"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_streamed_call_s_error_answer_is_classified_by_its_status_and_words' crates/roko-agent/src/provider/anthropic_api/tool_loop.rs && grep -qw 'fn an_answered_call_s_error_answer_is_classified_by_its_status_and_words' crates/roko-agent/src/provider/anthropic_api/tool_loop.rs && cargo test -p roko-agent --lib provider::anthropic_api::tool_loop::tests::a_streamed_call_s_error_answer && cargo test -p roko-agent --lib provider::anthropic_api::tool_loop::tests::an_answered_call_s_error_answer"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:12:10Z"
commit = "fda785c4a"
forced = false
evidence = "fda785c4a on work/refactor-providers. error_classify::classify_http_failure is the one rule for an HTTP error answer (429/529 via classify_rate_limited, 5xx ServerError, 401 AuthFailure, other 4xx via classify_http_refusal); the OpenAI-compatible backend wraps it and AnthropicMessagesBackend::classify_failure applies it on send_turn and stream_turn; is_context_overflow_text recognises Anthropic prompt is too long. Red first: a_streamed_call_s_error_answer_is_classified_by_its_status_and_words and an_answered_call_s_error_answer_is_classified_by_its_status_and_words failed before (streamed 429 with a credit-balance body was RateLimit; answered 400 prompt too long was a Network string) and pass after; cargo test -p roko-agent passes (lib 2450 and every integration target); clippy -p roko-agent clean."
+++

## Problem

The Anthropic Messages tool-loop backend (`AnthropicMessagesBackend`) classified a refused call differently on its
two paths, and mostly not at all:

- streaming (`stream_turn`, the path the tool loop opens first through `open_stream`): a 429/529 became
  `ProviderError::RateLimit` directly, discarding the body it had just read, so a 429 saying "Your credit balance
  is too low" (or naming an exhausted usage window) was retried as a transient rate limit;
- both paths: every other status became `LlmError::Network(<map_provider_error prose>)`, an untyped string. A 400
  "prompt is too long: N tokens > M maximum" was never `ContextOverflow`, a 5xx never `ServerError`, a 401 never
  `AuthFailure`.

## Why it matters

An Anthropic API key that is out of credit, or a spent usage window, was retried instead of quarantined; roko-learn's
cascade fallback on `ProviderError::ContextOverflow` could never fire for Anthropic; the non-streaming retry
(`send_turn_with_retry`) retries only typed provider errors, so an Anthropic 5xx was never retried. The
OpenAI-compatible backend already classified these through `classify_http_refusal`.

## Where

- `crates/roko-agent/src/provider/anthropic_api/tool_loop.rs::AnthropicMessagesBackend` (`classify_failure`,
  `send_turn`, `stream_turn`)
- `crates/roko-agent/src/provider/error_classify.rs::classify_http_failure` (the one rule for an HTTP error answer)
- `crates/roko-agent/src/openai_compat_backend.rs::classify_http_error` (now a thin wrapper over it)

## Current state

Fixed on work/refactor-providers: `error_classify::classify_http_failure(provider, status, body, retry_after_ms)`
is the rule (429/529 through `classify_rate_limited`, 5xx `ServerError`, 401 `AuthFailure`, other 4xx through
`classify_http_refusal`); the OpenAI-compatible backend and both Anthropic paths use it. `is_context_overflow_text`
also recognises Anthropic's "prompt is too long". A call that got no answer keeps `map_provider_error`'s words.

## Plan

1. Red: a table of Anthropic error answers (429 with a credit-balance body, 400 prompt too long, 500, 401, 404),
   run through the streaming path (a local server) and the answered path (a mock poster).
2. One shared classifier; both Anthropic paths and the OpenAI-compatible backend call it.

## Done when

The verify passes: both named tests exist and pass.

## Notes

- The audit proposed keeping `AnthropicApiAdapter::classify_error`'s `content_policy_violation` check in front:
  that is not an Anthropic error type (its types are invalid_request, authentication, billing, permission,
  not_found, request_too_large, rate_limit, api, timeout and overloaded), so it is not carried over.
- `map_provider_error`'s duplicate billing classifier and bare-substring status matching are PROV-03 (same audit).
- Source: tmp/refactor-2026-12-09/audit/agent-providers.md, PROV-02.
