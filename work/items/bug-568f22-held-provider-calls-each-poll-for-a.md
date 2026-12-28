+++
id = "bug-568f22"
kind = "bug"
title = "Held provider calls each poll for a slot every 250 ms in no order, so the call that waited longest can time out as rate-limited while calls that came later take the slots"
status = "open"
triage = "unverified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-agent/rate-limit"]
created = 2026-12-28
updated = 2026-12-28
source = "audit async-concurrency ASYNC-12 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/async-concurrency.md#ASYNC-12"
anchors = ["crates/roko-agent/src/openai_compat_backend.rs::OpenAiCompatLlmBackend::admit", "crates/roko-agent/src/rate_limit.rs::ProviderRateLimiter::admit", "crates/roko-agent/src/rate_limit.rs::AdmittedCall"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn held_calls_are_admitted_in_the_order_they_came' crates/roko-agent/src && cargo test -p roko-agent --lib held_calls_are_admitted_in_the_order_they_came"
+++

## Problem

When a provider's rate limits showed it takes only so many calls at once (bug-4b6844), roko holds a call back
until one in flight ends (bug-33a61f). Each held call waits on its own: it sleeps 250 ms, asks the limiter again,
and sleeps again, for at most `held_call_wait` (5 minutes by default), then fails as rate-limited without calling
the provider. Nothing orders the held calls: whichever looks first after a slot frees takes it. A call that has
waited longest can lose every race and fail, while calls that came later go out, and each hand-off leaves the
slot idle for up to 250 ms.

## Why it matters

Under a parallel plan set against one provider, the failure lands on the try that waited longest, counted against
the provider and feeding failover, although the provider had slots for it.

## Where

- `crates/roko-agent/src/openai_compat_backend.rs`: `OpenAiCompatLlmBackend::admit` (the poll loop,
  `HELD_CALL_POLL`), `shared_rate_limiter`.
- `crates/roko-agent/src/rate_limit.rs`: `ProviderRateLimiter::admit`, `AdmittedCall`, `HeldCall`,
  `LearnedConcurrency`.

## Current state

Audit finding ASYNC-12 (`tmp/refactor-2026-12-09/r3/audit/async-concurrency.md`, p3), re-checked against
6cc95ee07: the loop at `admit` polls `calls_at_once.admit` every `HELD_CALL_POLL`. gap-fd15bb's requests-a-minute
wait (`requests_a_minute_slot`) uses the same interval only to say the call is queued, and is not changed here.

## Plan

Hold calls in a first-come queue per endpoint, kept with the learned calls at once on the process-wide limiter. A
call that finds no slot, or finds others already waiting, joins the queue; when a call in flight ends, or the
learned limit lapses, the limiter hands the slot to the first call in the queue. A held call waits for its turn
(still saying it is queued, so the stall watchdog skips the wait) and fails as rate-limited after
`held_call_wait`; one that gives up or is dropped leaves the queue. `own_calls` and the learned limit keep their
meaning: failover still reads the calls in flight per endpoint.

## Done when

The verify passes: with a learned limit of one call, five held calls are admitted in the order they came, and a
new call does not go ahead of them.

## Notes

The limiter is process-wide; its tests use endpoints of their own (bug-62ae1e).
