+++
id = "bug-db046a"
kind = "bug"
title = "three_tasks_at_once_on_one_provider_share_its_rate_limit_and_spend_no_try failed on main's CI after PR #90: its stand-in refused only a call landing within 3 s of two others, and the 60-calls-a-minute limiter bucket every mock_api test shares sent the three calls 4 and 5 s apart"
status = "done"
triage = "verified"
severity = "p2"
goal = "release"
size = "S"
subsystem = ["roko-cli/graph-dispatch"]
created = 2026-12-18
updated = 2026-12-18
last_verified = 2026-12-18
last_verified_rev = "bafe2e689"
source = "main's push CI after PR #90: run 49312017890, job 151731826507, commit b8a594ea5 (2026-12-14)"
discovered_from = "ci:49312017890"
anchors = ["crates/roko-cli/src/graph_task_dispatch/failover.rs::tests::spawn_concurrency_limited_mock", "crates/roko-cli/src/graph_task_dispatch/failover.rs::tests::three_tasks_at_once_on_one_provider_share_its_rate_limit_and_spend_no_try", "crates/roko-agent/src/rate_limit.rs::ProviderRateLimiter::acquire"]
links = { depends_on = [], blocks = [], related = ["bug-4b6844", "gap-fbb0bc", "gap-fd15bb"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "sed -n '/fn spawn_concurrency_limited_mock/,/^    }$/p' crates/roko-cli/src/graph_task_dispatch/failover.rs | grep -q 'refused_at' && sed -n '/fn three_tasks_at_once_on_one_provider_share_its_rate_limit_and_spend_no_try/,/^    }$/p' crates/roko-cli/src/graph_task_dispatch/failover.rs | grep -q 'shift_remove(\"mock_api\")' && cargo test -p roko-cli --lib graph_task_dispatch::failover::tests::three_tasks_at_once_on_one_provider_share_its_rate_limit_and_spend_no_try"

[closed]
at = 2026-12-18
at_ts = "2026-12-18T13:47:00Z"
commit = "bafe2e689"
by = "r2-failover-flake (refactor round 2)"
executor = "claude-agent"
via = "manual"
model = "claude-opus-5-5"
forced = false
evidence = "bafe2e689: spawn_concurrency_limited_mock (failover.rs tests) decides by order, not by a time window: the calls it takes stay in flight until it has refused one, then for hold, and a call ends as its answer goes out. The test gives its provider an id of its own (two_at_once_api) and the stand-in a base path of its own, so no other test shares its 60-calls-a-minute slot bucket (the 35 mock_api tests, 106 calls, dried it 25 s into a 6-thread module run in a probe of ProviderRateLimiter::acquire, after which calls went out a second apart) or its learned limit. Red first: with T3 dispatched 4 s late the old stand-in failed as on CI run 49312017890 (one 429 in all: 200, 200, 200; left 0, right 1); the fixed test passes with that delay (7.1 s) and fails against a limiter that never learns a limit (note_refusal a no-op). As committed it passes in 3.2 s, 5 runs of 5; roko-cli graph_task_dispatch 519 passed with 4 and with 8 test threads; rcargo test -p roko-cli 4388 passed, 0 failed, 23 ignored; clippy -p roko-cli clean; nightly fmt."
+++

## Problem

main's push CI after PR #90 (run 49312017890, job 151731826507, commit b8a594ea5) failed one roko-cli lib test on
ubuntu:

```
graph_task_dispatch::failover::tests::three_tasks_at_once_on_one_provider_share_its_rate_limit_and_spend_no_try
panicked at crates/roko-cli/src/graph_task_dispatch/failover.rs:3159:9:
assertion `left == right` failed: one 429 in all: [(Instant { tv_sec: 2648, tv_nsec: 458954692 }, 200),
  (Instant { tv_sec: 2652, tv_nsec: 461584681 }, 200), (Instant { tv_sec: 2653, tv_nsec: 459045999 }, 200)]
  left: 0
 right: 1
```

The three tasks' calls reached the stand-in provider 4.003 s and 5.000 s after the first, so it answered all three
and refused none. The same suite passed on PR #91's CI and locally. Expected: whenever the three calls arrive, the
stand-in refuses one, and the test checks what it is there to check.

## Why it matters

A red main with no defect behind it, and a test whose result depends on how fast the runner is. The test is the only
end-to-end proof of bug-4b6844's fix: three tasks on one provider share its rate limit (the run's limiter holds the
refused task's next call back while the provider is full) and the 429 costs no task a try.

## Where

- `failover.rs` tests, `spawn_concurrency_limited_mock`: the stand-in takes `capacity` (2) calls at once, answers
  each `hold` (3 s) after its own arrival, and answers 429 to a call that arrives while `capacity` are in flight. The
  third call is refused only if it lands within 3 s of the first two: a wall-clock window.
- `roko-agent/src/rate_limit.rs::ProviderRateLimiter::acquire`, on `openai_compat_backend::shared_rate_limiter()`:
  every OpenAI-compatible call first takes a slot of a process-wide governor of `DEFAULT_PROVIDER_RPM` (60) calls a
  minute, burst 60, keyed by provider id. Every graph_task_dispatch test with an OpenAI-compatible stand-in names its
  provider `mock_api` (35 tests, 106 calls in the roko-cli lib suite, no other module), so in the test process they
  all share one bucket.
- The limiter's learned calls at once are kept per endpoint (`chat_endpoint(base_url)`: 127.0.0.1 and a port the OS
  picks) for 60 s after a refusal, also process-wide.

## Current state

Cause, measured on 2026-12-18 with a temporary probe in `acquire` that logged each call's provider id, test and wait:

- 2 test threads under rcargo (niced): the 106 `mock_api` calls spread over 114 s; none waited. The full lib run gave
  the same 106 calls, all from graph_task_dispatch.
- 6 test threads: the module ran in 83 s, the bucket ran dry 25 s in (1.97 calls of slack), and from then on calls
  went out on whole-second marks (24.973, 25.977, 39.976, 40.975 … s), this test's own among them (479 ms).
- On CI the module's `mock_api` tests finished between 15:25:02 and 15:25:48, about 80 of the calls by 15:25:20, so
  the bucket was dry when this test started, and its calls competed with other tests' for one slot a second. T2's
  call got a slot 4 s after T1's, T3's 5 s after: the offsets are whole seconds to within 3 ms and 0.1 ms, the
  governor's schedule. By then the stand-in had answered T1's call, so it never had two in flight when another came.

Red: with T3's dispatch started 4 s late, as a loaded runner made it, the unchanged test fails as on CI (`one 429 in
all: [(…, 200), (…, 200), (…, 200)]`, left 0, right 1).

## Plan

1. The stand-in decides by order, not by a window: it holds the calls it takes until it has refused one, however
   late that call comes, then for `hold`; a call it takes after the refusal is answered at once. A call ends as its
   answer goes out, so the call the run's limiter held back for it finds the slot free. With no refusal at all (a
   regression) it answers after a long guard, so the test fails on what the provider saw instead of hanging.
2. The test's provider gets an id of its own and the stand-in a base path of its own, so no other test's calls share
   its slot bucket or its learned limit. The refused task's next call, a second after the 429, then reaches the
   run's limiter while the stand-in still holds the other two calls, so the test keeps proving the hold.
3. No production code changes.

## Done when

- The test passes, also with T3's dispatch started 4 s late (which fails before the fix).
- The `[[verify]]` passes: the stand-in waits for its refusal, the test's provider is not `mock_api`, and the test
  passes.

## Notes

- The other 34 `mock_api` tests still share one bucket, and so still wait a second a call once the suite runs fast
  enough; three held-call tests in failover.rs still time their holds on the wall clock: gap-fbb0bc.
- Production side: an OpenAI-compatible provider's configured `[providers.<id>.limits]` never reach this limiter, so
  every such provider gets the flat 60 calls a minute: gap-fd15bb.
