+++
id = "gap-954742"
kind = "gap"
title = "An Anthropic API call waits silently for its provider's max_concurrent permit, and a streamed call gives the permit back as its stream starts, so the cap holds only while a call is sent"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-agent/providers"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "3b3a1d899"
source = "r3-cost-accounting: gap-49a306 (2026-12-28)"
discovered_from = "item:gap-49a306"
anchors = ["crates/roko-agent/src/provider/anthropic_api/tool_loop.rs::AnthropicMessagesBackend::stream_turn", "crates/roko-agent/src/provider/anthropic_api/tool_loop.rs::AnthropicMessagesBackend::send_turn"]
links = { depends_on = [], blocks = [], related = ["gap-49a306", "gap-110202"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn an_anthropic_api_call_waiting_for_its_permit_says_it_is_queued' crates/roko-agent/src && grep -rqw 'fn a_streamed_anthropic_api_call_holds_its_permit_until_its_stream_ends' crates/roko-agent/src && cargo test -p roko-agent --lib -- an_anthropic_api_call_waiting_for_its_permit_says_it_is_queued a_streamed_anthropic_api_call_holds_its_permit_until_its_stream_ends"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T15:30:22Z"
commit = "09f3eff6b"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-30T13:37:18Z"
forced = false
evidence = "09f3eff6b: AnthropicMessagesBackend takes its provider max_concurrent permit through concurrency_permit, which waits through live_output::wait_said_queued as the OpenAI-compatible backend does (gap-110202), and stream_turn moves the permit into its stream task, which holds it until the stream ends. Red first: an_anthropic_api_call_waiting_for_its_permit_says_it_is_queued failed (the second call waited silently: Elapsed) and a_streamed_anthropic_api_call_holds_its_permit_until_its_stream_ends failed (the permit was free while the first stream was open). Both pass after, 5 of 5 runs, and the anthropic_api tests pass at 16 threads; no sleeps, the tests wait on their stand-ins signals under 30 s deadlines. cargo test -p roko-agent: 2264 passed, 0 failed (41 binaries). clippy (CI form) and nightly fmt clean. The verify static part passes."
+++

## Problem

An Anthropic API call of roko's tool loop keeps its provider's `max_concurrent` only in part:

1. A call that waits for one of the provider's permits waits silently. `AnthropicMessagesBackend::send_turn` and
   `stream_turn` take the permit with `provider_semaphores.acquire(..).await` and say nothing on the agent's live
   output, so the attempt's stall watchdog counts the wait as silence and try time, as gap-110202 found for the
   OpenAI-compatible backend.
2. A streamed call gives its permit back as soon as its stream starts. `stream_turn` holds the permit in a local
   (`_permit`) that drops when `stream_turn` returns the stream, so a provider with `max_concurrent = 1` can have
   any number of streams in flight. A plan attempt's calls stream whenever its progress is tracked (bug-3a3b0f), so
   on the main path the cap holds only for the moment a call is sent.

The OpenAI-compatible backend does both: its permit wait is said as queued
(`OpenAiCompatLlmBackend::concurrency_permit`, gap-110202), and its stream task holds the permit until the stream
ends.

## Why it matters

`[providers.<id>] max_concurrent` is the knob a person sets for a provider that takes few calls at once; it should
mean the same on both API kinds. A queued try read as stalled can be cut, or stopped at its rung's time bound,
before it calls its model.

## Where

- `crates/roko-agent/src/provider/anthropic_api/tool_loop.rs`: `AnthropicMessagesBackend::send_turn`,
  `stream_turn` (the `_permit` locals; the stream task spawned at the end of `stream_turn`).
- `crates/roko-agent/src/live_output.rs::wait_said_queued`: what the OpenAI-compatible backend's permit and slot
  waits, and the Anthropic backend's slot wait (gap-49a306), say their waits through.

## Current state

Found while doing gap-49a306 (2026-12-28), which gave the Anthropic backend the agent's live output and says its
`rpm` slot wait as queued; the permit wait was left as it was.

## Plan

1. Take the permit through `wait_said_queued` in both `send_turn` and `stream_turn`.
2. Move the permit into `stream_turn`'s stream task, so it is held until the stream ends, as the OpenAI-compatible
   stream task holds it.
3. Tests: with `max_concurrent = 1`, a second call says `Queued { waiting: true }` while the first is in flight and
   `waiting: false` when it gets the permit; a second streamed call goes out only after the first stream has ended.

## Done when

Both tests pass and fail before the change; the `[[verify]]` passes.
