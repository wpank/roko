+++
id = "gap-4f5adb"
kind = "gap"
title = "Harness refusals reach the Graph engine as text in provider-shaped errors, so a rung-allowance stop waits a provider backoff before its retry"
status = "open"
triage = "unverified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/graph_task_dispatch"]
created = 2026-12-11
updated = 2026-12-11
source = "find-b8bbec step 4 (refactor round 2026-12-09, RH2 policy)"
discovered_from = "find-b8bbec"
anchors = ["crates/roko-cli/src/graph_task_dispatch/ladder.rs::refused_for_no_rung", "crates/roko-cli/src/graph_task_dispatch/try_allowance.rs::TryBound", "crates/roko-graph/src/cells/task_executor.rs"]
links = { depends_on = [], blocks = [], related = ["find-b8bbec", "find-277ced"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_rung_allowance_stop_retries_without_a_provider_backoff' crates/roko-graph/src && cargo test -p roko-graph --lib a_rung_allowance_stop_retries_without_a_provider_backoff"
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
