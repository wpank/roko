+++
id = "gap-49a306"
kind = "gap"
title = "An Anthropic API call keeps its provider's [providers.<id>.limits] only in part: a streamed call's tokens never count toward tpm, and a wait for an rpm slot is not said queued"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-agent/providers"]
created = 2026-12-22
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "68c69eecd"
source = "r3-provider-limits: gap-fd15bb (2026-12-22)"
discovered_from = "item:gap-fd15bb"
anchors = ["crates/roko-agent/src/provider/anthropic_api/tool_loop.rs::AnthropicMessagesBackend::stream_turn", "crates/roko-agent/src/provider/anthropic_api/tool_loop.rs::create_tool_loop_backend_with_api_key"]
links = { depends_on = [], blocks = [], related = ["gap-fd15bb"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_streamed_anthropic_api_call_counts_its_tokens_on_its_run_limiter' crates/roko-agent/src && grep -rqw 'fn an_anthropic_api_call_past_its_rpm_says_it_is_queued' crates/roko-agent/src && cargo test -p roko-agent --lib -- a_streamed_anthropic_api_call_counts_its_tokens_on_its_run_limiter an_anthropic_api_call_past_its_rpm_says_it_is_queued"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:28:08Z"
commit = "68c69eecd"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "The Anthropic API backend takes the agent live output (create_tool_loop_backend_with_api_key) and its rpm slot wait goes through live_output::wait_said_queued, keeping try_acquire circuit check; its stream task counts the last usage the stream reported on the run limiter (ProviderRateLimiter::record_usage) when the stream ends (crates/roko-agent/src/provider/anthropic_api/tool_loop.rs). The docs of ProviderConfig::limits, AgentOptions::rate_limiter and ProviderDispatcher::with_rate_limiter name no exception. Red first on main: a_streamed_anthropic_api_call_counts_its_tokens_on_its_run_limiter counted 0 of 132 tokens and an_anthropic_api_call_past_its_rpm_says_it_is_queued saw no Queued event; both pass now. rcargo test -p roko-agent: all pass. The permit wait is filed as gap-954742."
+++

## Problem

An Anthropic API call of roko's tool loop keeps a provider's `[providers.<id>.limits]` only in part:

1. A streamed call's tokens never count toward the provider's `tpm`. `AnthropicMessagesBackend::send_turn` records
   them (`record_tokens`); `stream_turn` does not, and a plan attempt's calls stream whenever its progress is tracked
   (bug-3a3b0f). So on the main path `tpm` tracks nothing for an Anthropic API provider.
2. A call that waits for a slot of the provider's `rpm` (`try_acquire` on the run's limiter) waits silently: the
   backend has no live output, so the attempt's watchdog counts the wait as silence and try time.

The OpenAI-compatible backend does both since gap-fd15bb: it counts every call's reported tokens, streamed or not,
and says a slot wait on the live output as queued.

## Why it matters

`ProviderConfig::limits` and `ProviderDispatcher::with_rate_limiter` now say what runs, including these two
exceptions; the config should mean the same on both API kinds. A free-tier Anthropic key with a low `rpm` makes
slot waits common, and each reads as a stalled agent.

## Where

- `crates/roko-agent/src/provider/anthropic_api/tool_loop.rs`: `AnthropicMessagesBackend::send_turn` (records
  tokens), `stream_turn` (does not; its stream task sees the `Usage` events), `create_tool_loop_backend_with_api_key`
  (gives the backend `options.rate_limiter` but not `options.live_output`).
- `crates/roko-agent/src/openai_compat_backend.rs`: `requests_a_minute_slot`, `count_tokens` and the stream task's
  usage count, the shape to follow.
- Docs to update with the fix: `ProviderConfig::limits` (roko-core `config/provider.rs`),
  `ProviderDispatcher::with_rate_limiter` (roko-cli `dispatch/provider.rs`), `AgentOptions::rate_limiter`.

## Current state

Found while doing gap-fd15bb (2026-12-22). The docs above name both exceptions.

## Plan

1. Count the last `Usage` a streamed call reports on the run's limiter when its stream ends, as the
   OpenAI-compatible stream task does.
2. Give the backend the agent's live output and say a slot wait queued on every look, as the OpenAI-compatible
   backend does; keep `try_acquire`'s circuit check.
3. Tests: a streamed call's tokens show in the limiter's `current_tpm`; a call past a low `rpm` says
   `Queued { waiting: true }` and then `waiting: false`.
4. Drop the two exceptions from the docs.

## Done when

- Both tests pass and fail before the change; the `[[verify]]` passes; the docs name no exception.
