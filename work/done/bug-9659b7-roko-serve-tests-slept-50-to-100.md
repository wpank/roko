+++
id = "bug-9659b7"
kind = "bug"
title = "roko-serve tests slept 50 to 100 ms and then asserted that a run's, a trigger's or a terminal session's background work had already happened"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-serve/plans", "roko-serve/triggers", "roko-serve/terminal"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "e74c61c67"
source = "audit flaky-tests FLK-05 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/flaky-tests.md#FLK-05"
anchors = ["crates/roko-serve/tests/plan_run_set.rs", "crates/roko-serve/src/trigger_runtime.rs::startup_arms_and_manual_submit_executes_with_durable_evidence", "crates/roko-serve/src/trigger_runtime.rs::debounce_keeps_only_last_event_and_rate_drop_suppresses_excess", "crates/roko-serve/src/terminal.rs::terminal_command_event_lifecycle_records_started_output_and_exited"]
links = { depends_on = [], blocks = [], related = ["bug-5eb605", "bug-7a89a9"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -nE 'sleep\\(std::time::Duration::from_millis\\((50|100)\\)\\)' crates/roko-serve/tests/plan_run_set.rs && grep -q 'fn holds_within_wait' crates/roko-serve/src/trigger_runtime.rs && grep -q 'fn child_exited' crates/roko-serve/src/terminal.rs && cargo test -p roko-serve --test plan_run_set -- --test-threads 16 && cargo test -p roko-serve --lib -- --test-threads 16 trigger_runtime::tests::startup_arms_and_manual_submit_executes_with_durable_evidence trigger_runtime::tests::debounce_keeps_only_last_event_and_rate_drop_suppresses_excess terminal::tests::terminal_command_event_lifecycle_records_started_output_and_exited"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T22:17:35Z"
commit = "e74c61c67"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "e74c61c67: every sleep-then-assert in crates/roko-serve/tests/plan_run_set.rs, the trigger_runtime tests and the PTY test is a wait for its condition, every 10 ms under a 30 s deadline: the recorded call or the second one, the stub seeing its cancel token, GET /api/plans/a/status saying finished (the no-conflict test now also requires the second run not to be queued, which it never checked), the three evidence files, the excess event rate_limited lifecycle line, reorg_invalidated lines (chain-gated), and the shell being waitable (SessionManager::child_exited, test-only); wait_for_calls gives 30 s. Red first: with the stub starting 200 ms late, 5 of the original 12 plan_run_set tests fail and all 12 new ones pass (delay never committed). The PTY race does not show on macOS (EOF comes with the session end; a pty.fork probe), so no red was seen for that test. Repeats through the cargo runner: plan_run_set 10 of 10 at 4 and at 16 threads; the trigger_runtime, terminal, jwks and run_server_with_state lib tests 10 of 10 at 4 threads bar one run_server_with_state failure (bug-f3cbe1, pre-existing: main fails it 3 in 200) and, at 16 threads, 6 jwks proactive-refresh failures (bug-904a1c, a test not changed here); with --features chain the 14 trigger_runtime tests 10 of 10 at 16 threads."
+++

## Problem

roko-serve tests slept for a fixed time and then asserted that work a background task does had already happened:

- `tests/plan_run_set.rs`: after the 202, the route's spawned run task records the stub's call. Five tests slept
  50 ms and two slept 100 ms before reading the recorded calls, and the cancel test slept 100 ms before requiring
  that the stub had seen its token cancelled (multi-thread runtimes; the task runs on another worker).
- `execute_plans_no_conflict_after_run_finishes` slept 100 ms "for the run to finish" and then only checked that
  a second execute answered 202. Since decision 9105 a second execute while a run is live is queued with 202 too,
  so the test passed whether or not the first run had finished: it checked nothing.
- `src/trigger_runtime.rs`: `startup_arms_and_manual_submit_executes_with_durable_evidence` slept 50 ms and then
  required the lifecycle log, the fired event's file and the signal log on disk;
  `debounce_keeps_only_last_event_and_rate_drop_suppresses_excess` slept 100 ms after a fourth event and then
  checked one call was recorded, which passes before the rate limiter has even seen the event; the chain-gated
  reorg tests (`bundled_watcher_block_reorg_invalidates_delivered_log`,
  `chain_log_decodes_abi_waits_for_finality_and_handles_reorgs`) slept 30-50 ms and then required
  `reorg_invalidated` in the lifecycle log. `RecordingRuntime::wait_for_calls` gave a call 3 s to arrive.
- `src/terminal.rs`: `terminal_command_event_lifecycle_records_started_output_and_exited` slept 100 ms after the
  PTY's EOF and then destroyed the session, which records `Exited` only if the shell can already be waited for,
  and `Cancelled` otherwise. On Linux the master reports EOF (EIO) once the last slave descriptor closes, which an
  exiting shell does before the kernel makes it waitable; on macOS the EOF comes with the end of the shell's
  session (a probe with `pty.fork` saw EOF and a waitable child together), so this race does not show there.

A loaded 4-vCPU runner (about 1,100 roko-serve lib tests at 4 threads) can start the spawned task, or the blocking
write, later than the sleep.

## Why it matters

Spurious failures in a crate every Rust worker tests, and tests that pass vacuously (bug-7a89a9 showed the cost:
a 100 ms sleep made a gateway test check nothing for months).

## Where

`crates/roko-serve/tests/plan_run_set.rs`, `crates/roko-serve/src/trigger_runtime.rs` (tests module),
`crates/roko-serve/src/terminal.rs` (tests module and the `cfg(test)` `SessionManager::child_exited`).

## Current state

Fixed: each sleep is a wait for the condition, polling every 10 ms under a 30 s deadline that ends as soon as the
condition holds:

- plan_run_set waits for the recorded call (or the second one), for the stub to see its cancel token, and for
  `GET /api/plans/a/status` to say `finished`; the no-conflict test then also requires the second run not to be
  queued, so it tests what it says.
- The trigger tests wait for the three evidence files, for the excess event's `rate_limited` line in the
  lifecycle log (then check the call count), and for a `reorg_invalidated` line; `wait_for_calls` gives 30 s.
- The PTY test waits until the shell can be waited for (`child_exited`, which keeps the reaped status for the
  destroy), then destroys the session.

The short negative checks (`sleep(30)` then "nothing fired") stay short, as CONTRIBUTING.md says.

## Plan

Done as above.

## Done when

No sleep-then-assert is left in those tests, the plan_run_set tests pass when the stub starts 200 ms late (where
five of the originals fail), and the changed tests pass repeatedly at 4 and 16 threads. The `[[verify]]` checks it.
The PTY test's race could not be shown on macOS (above); its fix waits for exactly what the destroy needs.

## Notes

Found by the round-3 flakiness audit (FLK-05), which named the plan_run_set sleeps and the two trigger tests; the
other sleeps in plan_run_set, the chain-gated trigger tests and the PTY test have the same shape. bug-5eb605 (the
disk reloader race in `cancel_running_and_disable_reload_cancel_active_flow`) is a different mechanism and stays
open.
