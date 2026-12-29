+++
id = "bug-c0b995"
kind = "bug"
title = "mirage-rs's lock tests slept 20 ms hoping a transaction was mid-execution, then required a lock within 75 ms by the wall clock, so a descheduled test thread failed them and a slow start made them check nothing"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["apps/mirage-rs"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "78158f6eb"
source = "audit flaky-tests FLK-06 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/flaky-tests.md#FLK-06"
anchors = ["apps/mirage-rs/src/provider.rs::hold_mock_reads", "apps/mirage-rs/src/scenario.rs::scenario_runner_releases_writer_gate_during_execution", "apps/mirage-rs/src/rpc.rs::commit_transaction_request_releases_writer_gate_during_blocking_execution"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rn 'from_millis(75)' apps/mirage-rs && grep -q 'fn hold_mock_reads' apps/mirage-rs/src/provider.rs && cargo test --manifest-path chain/Cargo.toml --target-dir target -p mirage-rs --all-features"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T21:26:07Z"
commit = "78158f6eb"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "78158f6eb: UpstreamRpc::hold_mock_reads (apps/mirage-rs/src/provider.rs, test-only) parks each mock read until the test opens or drops the hold, and signals the test when one arrives; the five lock and writer-gate tests in scenario.rs and rpc.rs wait for that signal (the operation is inside its blocking execution) and check state.try_read() or with_state_write(..).now_or_never() without waiting, with no mock delay and a 60 s scenario timeout; no from_millis(75) is left in mirage-rs. Red first: the original tests with an 80 ms stall inside each measured window all failed on started.elapsed() < 75 ms; with commit_transaction_request keeping the writer gate through its execution the new gate test fails at once with its message (variants never committed). The five tests passed 10 of 10 runs at 1 and at 16 threads; rcargo test --manifest-path chain/Cargo.toml --target-dir target -p mirage-rs passes with default features (248, 8, 42, 13) and with --all-features (315, 8, 42, 13, 4 doctests); no compiler warnings."
+++

## Problem

Five mirage-rs tests check that an operation running on a snapshot does not hold the shared state lock or the
writer gate while it executes: `scenario::tests::scenario_runner_sequential_releases_state_write_lock_during_execution`,
`scenario_runner_releases_writer_gate_during_execution`, and in `rpc.rs`
`commit_transaction_request_runs_without_holding_state_write_lock`,
`commit_transaction_request_releases_writer_gate_during_blocking_execution` and
`stage_erc20_mint_releases_writer_gate_during_blocking_reads`. Each gave the mock upstream a 150 ms delay per
read, spawned the operation, slept 20 ms hoping it was then inside its execution, took the lock (or the gate) and
asserted that this took under 75 ms by the wall clock:

```
tokio::time::sleep(Duration::from_millis(20)).await;
let started = std::time::Instant::now(); let read_guard = state.read();
assert!(started.elapsed() < Duration::from_millis(75));
```

That fails whenever the test thread is descheduled for 75 ms after reading the clock, which shared runners do,
and nothing checked that the operation was executing when the lock was taken: on a slow runner the 20 ms could end
before the spawned task started, and the test passed without testing anything. The two scenario tests also gave
their scenario a 1 s timeout against those 150 ms reads.

## Why it matters

The chain workspace's tests run in CI's "Lean CLI + Alloy opt-in" job; a spurious failure there reads as a lock
regression in mirage's executor.

## Where

- `apps/mirage-rs/src/provider.rs`: `UpstreamRpc::maybe_delay_mock`, which every mock read passes, and the
  test-only hold (`hold_mock_reads`, `MockReadHold`).
- The five tests in `apps/mirage-rs/src/scenario.rs` and `apps/mirage-rs/src/rpc.rs`.

## Current state

Fixed with an event instead of a clock. `UpstreamRpc::hold_mock_reads()` (`cfg(test)`) shuts a hold on the
mock's reads: each read that reaches it signals the test (a `tokio::sync::Notify` permit) and blocks its thread
until the test opens the hold. Each test shuts the hold, spawns the operation, waits (30 s at most) for a read to
arrive, which means the operation is inside its execution on its blocking thread, and then checks without waiting:
`state.try_read().is_some()` for the lock tests, `with_state_write(...).now_or_never().is_some()` for the gate
tests. It opens the hold before asserting, and dropping the hold opens it too, so a failed assertion never leaves
a read parked (a dropped tokio runtime waits for its blocking tasks). The mock delays are gone from these tests,
and the scenario timeout is 60 s, so nothing in them races the clock.

## Plan

Done as above (the audit's proposal: a test hook the transaction parks on, then `try_read`).

## Done when

No `from_millis(75)` is left in mirage-rs, the five tests pass repeatedly at 1 and 16 threads, and they fail at
once, with their message, when the operation holds the writer gate through its execution. The `[[verify]]`
runs the mirage-rs suite.

## Notes

Found by the round-3 flakiness audit (FLK-06). The hook is `cfg(test)` only; `set_mock_delay` stays for
`replay.rs`'s test.
