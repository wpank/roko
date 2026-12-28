+++
id = "bug-568f22"
kind = "bug"
title = "Held provider calls each poll for a slot every 250 ms in no order, so the call that waited longest can time out as rate-limited while calls that came later take the slots"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-agent/rate-limit"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "84e0dc8a9"
source = "audit async-concurrency ASYNC-12 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/async-concurrency.md#ASYNC-12"
anchors = ["crates/roko-agent/src/openai_compat_backend.rs::OpenAiCompatLlmBackend::admit", "crates/roko-agent/src/rate_limit.rs::ProviderRateLimiter::admit", "crates/roko-agent/src/rate_limit.rs::AdmittedCall"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn held_calls_are_admitted_in_the_order_they_came' crates/roko-agent/src && cargo test -p roko-agent --lib held_calls_are_admitted_in_the_order_they_came"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T17:57:23Z"
commit = "84e0dc8a9"
forced = false
evidence = "84e0dc8a9: the process-wide limiter keeps a first-come queue of held calls per endpoint beside the learned calls at once; admit lets a call go only when a slot is free and nobody waits, else returns its HeldCall place at the end of the queue; when a call in flight ends or the learned limit lapses, hand_off gives each open slot to the call that waited longest (sent outside the lock, and a call whose holder has gone frees its slot for the next); HeldCall::admitted waits for the turn and a held call that gives up leaves the queue. The backend waits on its turn under held_call_wait, saying queued every HELD_CALL_POLL. own_calls, the learned limit and the gap-fd15bb requests-a-minute wait unchanged. Red first: held_calls_are_admitted_in_the_order_they_came failed as a newcomer took the freed slot ahead of five held calls. Green: it, a_held_call_that_gives_up_leaves_the_queue, parallel_calls_share_a_providers_rate_limit; rcargo test -p roko-agent lib 2090 passed, every integration binary passed."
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
