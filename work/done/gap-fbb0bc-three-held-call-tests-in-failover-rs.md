+++
id = "gap-fbb0bc"
kind = "gap"
title = "Three held-call tests in failover.rs time their holds on the wall clock, and 35 graph_task_dispatch tests share one 60-calls-a-minute limiter bucket as mock_api, so their results can depend on the runner's speed"
status = "done"
triage = "verified"
severity = "p3"
goal = "release"
size = "M"
subsystem = ["roko-cli/graph-dispatch"]
created = 2026-12-18
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "94d479679"
source = "r2-failover-flake: inventory after bug-db046a (2026-12-18)"
discovered_from = "item:bug-db046a"
anchors = ["crates/roko-cli/src/graph_task_dispatch/failover.rs::tests::a_held_call_waits_for_a_slot_instead_of_a_substitute", "crates/roko-cli/src/graph_task_dispatch/failover.rs::tests::a_call_held_mid_run_waits_and_continues_its_conversation", "crates/roko-cli/src/graph_task_dispatch/failover.rs::tests::a_held_call_that_then_waits_long_keeps_its_queue_and_its_providers_timeout", "crates/roko-cli/src/graph_task_dispatch.rs::tests::spawn_openai_mock"]
links = { depends_on = [], blocks = [], related = ["bug-db046a", "gap-fd15bb"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'fn stand_in_base_url' crates/roko-cli/src/graph_task_dispatch.rs && grep -q 'fn probed_ladder_config' crates/roko-cli/src/graph_task_dispatch/failover.rs && grep -c 'held_at_the_limiter(&dispatcher' crates/roko-cli/src/graph_task_dispatch/failover.rs | grep -qx 3 && grep -qw 'fn a_call_held_mid_run_waits_and_continues_its_conversation' crates/roko-cli/src/graph_task_dispatch/failover.rs && cargo test -p roko-cli --lib -- graph_task_dispatch::failover::tests::a_held_call graph_task_dispatch::failover::tests::a_call_held_mid_run"

[closed]
at = 2026-12-22
at_ts = "2026-12-22T20:04:59Z"
commit = "94d479679"
by = "r3-provider-limits (refactor round 3)"
executor = "claude-agent"
via = "manual"
size = "M"
claimed_at = "2026-12-22T18:19:44Z"
model = "claude-opus-5-5"
forced = false
evidence = "94d479679: the three held-call tests end the other call a set time after the task's call is held (held_at_the_limiter: the run's limiter gave the call its requests-a-minute slot, the stand-in has not got it, and only the other call is in flight), so the hold lasts that long however late the call comes; test 2 holds 9 s against its 8 s try bound, test 3 holds 8 s against a 10 s provider timeout (13 s silent without the queue, 5 s with it). With gap-fd15bb each run takes its requests a minute from its own factory's limiter, so the mock_api tests share no bucket: a probe of the process-wide limiter over all graph_task_dispatch tests at 6 threads saw 6 calls take a slot there, all rung probes, now one provider id per test (probed_ladder_config). Every stand-in has a base path of its own (stand_in_base_url), so no learned limit carries over a reused port. On an instrumented build: the new tests pass with dispatch 4 s late, a first answer 4 s late, and both with a 5.5 s first answer; the old ones passed with the hold broken when dispatch came 7 s late (test 1), failed with a first answer 5.5 s late (test 2), and passed with the queue unsaid when the first answer came 4 s late (test 3); each new test fails with its behaviour broken (test 1: held calls failing at once and no wait for the run's own calls, a substitute ran; test 2: held calls failing at once, the conversation restarted, or the queue unsaid, stopped at its bound; test 3: the queue unsaid, cut at the timeout). rcargo test -p roko-cli --lib 3614 passed, 0 failed, 8 ignored (graph_task_dispatch 519 passed, 1 ignored); clippy -p roko-cli --no-deps -D warnings clean; nightly fmt."
+++

## Problem

After bug-db046a, other graph_task_dispatch tests still depend on when their calls land, or share limiter state with
every other test in the roko-cli lib process:

1. `failover.rs::tests::a_held_call_waits_for_a_slot_instead_of_a_substitute`: "another try's call" holds the
   endpoint from the test's start and is released by a 6 s timer. The task's call is held only if it reaches the
   limiter within those 6 s; later (a slow start on a loaded runner), it goes straight out and the test passes
   without exercising the hold. Its comment ("it ends six seconds in, after the tool loop's own three calls gave up")
   describes held calls before bug-33a61f, which now wait up to `HELD_CALL_WAIT` instead of failing.
2. `failover.rs::tests::a_call_held_mid_run_waits_and_continues_its_conversation`: the other call is released 8 s
   after the first request, and the mid rung bounds the try at 5 s (`max_secs`). Everything in the try outside the
   queued wait (start, two tool calls, three model calls) must fit in 5 s, so a runner that slow fails it. The held
   call is exercised only if it reaches the limiter within the 8 s.
3. `failover.rs::tests::a_held_call_that_then_waits_long_keeps_its_queue_and_its_providers_timeout`: the other call is
   released 4 s after the first request; the held call's answer comes 5 s after it goes out, against
   `timeout_ms = 8000`: 3 s of slack for the stand-in thread and the client, with `task_stall_secs = 2` set.
4. Every graph_task_dispatch test with an OpenAI-compatible stand-in names its provider `mock_api` (35 tests, 106
   calls), so they share one bucket of the process-wide limiter's 60 calls a minute (keyed by provider id). On a fast
   runner it runs dry (measured: 25 s into the module with 6 test threads) and every later `mock_api` call waits for
   a slot a second apart. That wait is not marked queued, so it also counts against try time bounds and stall checks.
   The learned calls at once are kept per endpoint (127.0.0.1 and a port) for 60 s after a 429, so a stand-in that
   gets a recent stand-in's port starts with its learned limit.

## Why it matters

Same class as bug-db046a, which turned main's CI red after PR #90: a test that passes or fails with the runner's
speed, or passes without checking what it is named for.

## Where

The three tests above in `crates/roko-cli/src/graph_task_dispatch/failover.rs`; the `mock_api` stand-ins in
`graph_task_dispatch.rs`, `failover.rs`, `attempt.rs`, `best_try.rs`, `budget.rs`, `checkout_writes.rs` and
`red_flags.rs` tests; `roko-agent/src/openai_compat_backend.rs::shared_rate_limiter`.

## Current state

bug-db046a fixed `three_tasks_at_once_on_one_provider_share_its_rate_limit_and_spend_no_try` (its stand-in decides
by order; its provider id and endpoint path are its own). The others are unchanged. Inventory made 2026-12-18; the
429 tests in failover.rs (`a_429_*`, `a_rung_whose_provider_keeps_answering_429_*`,
`repeated_rate_limit_failovers_count_toward_the_climb`) answer by order and have no window.

## Plan

1. Give each test's stand-in provider an id and a base path of its own (a helper that derives them from the test),
   so no test shares a limiter bucket or learned limit with another.
2. Release the held-call tests' "other call" on an event the test can see (the task's call held), or keep the timer
   and widen the margins against the bounds they test (5 s try bound vs 8 s hold; 5 s answer vs 8 s timeout).

## Done when

- No two graph_task_dispatch tests share a provider id on the process-wide limiter.
- The three held-call tests pass with their dispatch started 4 s late and with a slow first call, or say in their
  doc which window they rely on and why it is safe.

## Notes

- The production side (configured `limits` ignored for OpenAI-compatible providers) is its own item.
