+++
id = "gap-4f5adb"
kind = "gap"
title = "Harness refusals reach the Graph engine as text in provider-shaped errors, so a rung-allowance stop waits a provider backoff before its retry"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/graph_task_dispatch"]
created = 2026-12-11
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "904173a2b"
source = "find-b8bbec step 4 (refactor round 2026-12-09, RH2 policy)"
discovered_from = "find-b8bbec"
anchors = ["crates/roko-cli/src/graph_task_dispatch/ladder.rs::refused_for_no_rung", "crates/roko-cli/src/graph_task_dispatch/try_allowance.rs::TryBound", "crates/roko-graph/src/cells/task_executor.rs"]
links = { depends_on = [], blocks = [], related = ["find-b8bbec", "find-277ced"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_rung_allowance_stop_retries_without_a_provider_backoff' crates/roko-graph/src && cargo test -p roko-graph --lib a_rung_allowance_stop_retries_without_a_provider_backoff"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T14:05:31Z"
commit = "904173a2b"
by = "commit trailer"
executor = "unknown"
forced = false
evidence = "904173a2b on work/r2-engine: roko-core's RokoError gains Harness { stop: HarnessStop, message } (NoRung, not retryable; RungAllowance, retryable), ErrorKind::Harness, never transient. TryBound::error and GraphTaskDispatcher::unroutable build it; refused_for_no_rung matches the type and returns the refusal's message, which settles as all_rungs_skipped with its own words. roko-graph's wait_before gives a harness stop no backoff and the task cell retries it only when its stop says another attempt can pass. Red first: a_rung_allowance_stop_retries_without_a_provider_backoff failed with the stop as the harness made it before (Agent rung_allowance text: wait_before 1 s, 0 due) and passes typed; the verify passes (rcargo test -p roko-graph --lib a_rung_allowance_stop_retries_without_a_provider_backoff). roko-core lib 1975, roko-graph lib 496 and roko-cli's ladder, try_allowance, attempt, watchdog and supervision tests pass."
+++

## Problem

Two refusals the harness makes reach roko-graph's task cell as text inside provider-shaped errors:

- the no-rung refusal is `RokoError::Rejected(m)` recognised by `m.contains(NO_RUNG_CAN_RUN)`
  (`crates/roko-cli/src/graph_task_dispatch/ladder.rs::refused_for_no_rung`);
- a rung-allowance stop is `RokoError::Agent { message: "rung_allowance: …" }` (`TryBound::error`,
  `crates/roko-cli/src/graph_task_dispatch/try_allowance.rs`).

The engine's `wait_before` (`crates/roko-graph/src/cells/task_executor.rs`) treats every `RokoError::Agent` as a
provider error and waits a backoff window before the retry, so a rung-allowance stop that reaches the engine as
`Agent { "rung_allowance: …" }` waits a provider backoff though no provider failed. Since find-277ced that happens only
from the watchdog's `AttemptInterrupted::Bound(..).error()` when the bound stopped a call that had not started
streaming (`progress.interrupted_call()` is `None`).

## Why it matters

Step 4 of find-b8bbec (audit TASK-09), left out of that item because it changes roko-core's error type and
roko-graph's retry wait, outside the 2026-12-09 refactor round's `graph_task_dispatch` scope. find-b8bbec made a failed
provider call one typed class (`graph_task_dispatch/call_failure.rs`); the harness's own refusals are the remaining
classification by text.

## Where

- `crates/roko-cli/src/graph_task_dispatch/ladder.rs::refused_for_no_rung` and its `NO_RUNG_CAN_RUN` text.
- `crates/roko-cli/src/graph_task_dispatch/try_allowance.rs::TryBound::error`.
- `crates/roko-graph/src/cells/task_executor.rs` (`RetryBackoff::wait_before`).
- `roko_core::error::RokoError`.

## Current state

Open. The provider side is typed (find-b8bbec); the bound side has one constructor (find-277ced).

## Plan

1. Give harness refusals a typed `RokoError` variant or kind (no-rung refusal, rung allowance), built where they are
   made today.
2. Have `refused_for_no_rung` match the type, not the text.
3. Have `wait_before` skip the provider backoff for them (a fix: no provider failed).

## Done when

A rung-allowance stop retries without a provider backoff (a test on `wait_before`), and `refused_for_no_rung` reads no
text.

## Notes

`RokoError` is `#[non_exhaustive]` and crosses crates: check its Display text where run readers or `roko diagnose`
print it.
