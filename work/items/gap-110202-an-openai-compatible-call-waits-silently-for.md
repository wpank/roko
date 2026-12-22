+++
id = "gap-110202"
kind = "gap"
title = "An OpenAI-compatible call waits silently for its provider's max_concurrent permit: unlike the Claude CLI's wait (bug-eba31d) and the backend's own slot waits (gap-fd15bb), it is not said queued, so the watchdog counts it as silence and try time"
status = "open"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-agent/providers"]
created = 2026-12-22
updated = 2026-12-22
last_verified = 2026-12-22
source = "r3-provider-limits: gap-fd15bb (2026-12-22)"
discovered_from = "item:gap-fd15bb"
anchors = ["crates/roko-agent/src/openai_compat_backend.rs::OpenAiCompatLlmBackend::concurrency_permit", "crates/roko-agent/src/claude_cli_agent.rs::ClaudeCliAgent::provider_permit"]
links = { depends_on = [], blocks = [], related = ["gap-fd15bb", "bug-eba31d"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn an_openai_compatible_call_waiting_for_its_permit_says_it_is_queued' crates/roko-agent/src && cargo test -p roko-agent --lib an_openai_compatible_call_waiting_for_its_permit_says_it_is_queued"
+++

## Problem

An OpenAI-compatible call that waits for one of its provider's `max_concurrent` permits waits silently. The backend
takes the permit first (`OpenAiCompatLlmBackend::concurrency_permit`, `semaphores.acquire(provider_id).await`) and
says nothing on the agent's live output, so the attempt's watchdog counts the wait as silence and as try time: a try
queued behind a long call on a provider with `max_concurrent = 1` can be cut as stalled or stopped at its rung's time
bound while it has not called the provider yet.

The Claude CLI agent says the same wait queued (`ClaudeCliAgent::provider_permit`, bug-eba31d), and the
OpenAI-compatible backend says its two other waits queued: a slot of the provider's requests a minute and a place
among the calls at once a 429 taught (`requests_a_minute_slot`, `admit`; gap-fd15bb, bug-33a61f).

## Why it matters

Same class as bug-eba31d and gap-fd15bb: a wait the run imposes on itself reads as a stalled agent, and the try can
be cut or spent without a model ever being called. `max_concurrent` is the knob a person sets for exactly the
providers that take few calls at once.

## Where

- `crates/roko-agent/src/openai_compat_backend.rs::OpenAiCompatLlmBackend::concurrency_permit`: called first by
  `send_turn` and `stream_turn`.
- `say_queued` in the same file, and `requests_a_minute_slot`, which says a wait on every look.
- `crates/roko-cli/src/graph_task_dispatch/watchdog.rs::AttemptProgress::observe`: reads `Queued` events.

## Current state

Found while doing gap-fd15bb (2026-12-22). The permit is taken before the requests-a-minute slot and the
calls-at-once admission; only those two waits are said queued.

## Plan

1. In `concurrency_permit`, try the permit first (`ProviderSemaphores::try_acquire`); when none is free, say queued
   on every look (as `requests_a_minute_slot` does, since a late event from the immune boundary's buffer can end the
   queue) until the permit comes, then say the wait ended.
2. A test: two calls through one backend with `max_concurrent = 1`, the first gated in flight; the second says
   `Queued { waiting: true }` and, once the first ends, `Queued { waiting: false }`, then goes out.

## Done when

- The test passes and fails with the wait unsaid; the `[[verify]]` passes.

## Notes

- Keep the order of the three waits (permit, requests a minute, calls at once) unless there is a reason to change it.
