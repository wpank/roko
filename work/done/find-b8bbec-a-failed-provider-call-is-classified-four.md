+++
id = "find-b8bbec"
kind = "finding"
title = "A failed provider call is classified four times by three classifiers, mostly by substring, so its verdict, its next-try note and the ladder can disagree"
status = "done"
triage = "verified"
last_verified = 2026-12-11
last_verified_rev = "ffc943096"
severity = "p2"
size = "M"
subsystem = ["roko-cli/graph_task_dispatch"]
created = 2026-12-09
updated = 2026-12-11
source = "tmp/refactor-2026-12-09/audit/cli-task.md#TASK-09"
anchors = ["crates/roko-cli/src/graph_task_dispatch/call_failure.rs::CallFailure", "crates/roko-cli/src/graph_task_dispatch/ladder.rs::infra_failure_class", "crates/roko-cli/src/graph_task_dispatch/try_run.rs::end_unsuccessful_call"]
links = { depends_on = [], blocks = [], related = ["find-277ced"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_call_matching_two_detectors_leaves_its_one_class_s_note' crates/roko-cli/src/graph_task_dispatch && ! grep -q 'classify_provider_error' crates/roko-cli/src/graph_task_dispatch/ladder.rs && cargo test -p roko-cli --lib -- graph_task_dispatch::call_failure graph_task_dispatch::ladder"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T17:08:59Z"
commit = "ffc943096"
forced = false
evidence = "graph_task_dispatch/call_failure.rs classifies a failed provider call once into a typed CallFailure (detectors once each, turn cap first); Settlement::provider_failure_of (same class: detail words when one detector matches), CallFailure::resume_notes, FailedCall::error, call_bound and the ladder read it, and infra_failure_class matches SettledAttempt::call_failure instead of parsing failure_reason. Red first: a_call_matching_two_detectors_leaves_its_one_class_s_note failed before (output limit plus timeout left a 120000 ms timeout raise) and passes; graph_task_dispatch call_failure and ladder tests and the full roko-cli suite pass. Step 4 filed as gap-4f5adb, harness failures on the ladder as find-b1c7a7."
+++

## Problem

An unsuccessful provider call is classified several times, mostly by substring, and the class decides three things
separately: the verdict, the carry-over to the next try and the error the engine sees.

- `Settlement::provider_failure(&message, ..)` (attempt.rs) runs `provider_failure_outcome` (detect_turn_cap,
  detect_output_limit, detect_provider_exhaustion, detect_attempt_timeout; turn_policy.rs) and then
  `provider_failure_reason`, which runs `provider_failure_outcome` again and `detect_output_limit` again.
- `dispatch()`'s failure path (graph_task_dispatch.rs, after "Detect billing/credit errors") then re-runs
  `is_billing_message` (only to log), `detect_turn_cap` (keeps a turn-cap raise, returns `TurnLimitReached`),
  `detect_attempt_timeout` (keeps a timeout raise), `detect_output_limit` (keeps the output-limit note) and
  `failover::permanent_provider_denial`.
- The ladder re-parses the stored `failure_reason` text with `dispatch_v2::classify_provider_error` and splits it on
  `"denied by immune boundary (reason: "` (`infra_failure_class`, ladder.rs).
- Harness refusals travel as text: `refused_for_no_rung` is `RokoError::Rejected(m) if m.contains(NO_RUNG_CAN_RUN)`;
  a rung-allowance stop is `RokoError::Agent { message: "rung_allowance: …" }` (now built in one place,
  `TryBound::error`, try_allowance.rs, since find-277ced).

Concrete divergence (read from the code): a message that matches both the output limit and the attempt timeout
settles as class `output_limit` (outcome `turn_cap`), while the carry-over keeps both a timeout raise and the
output-limit note. And the engine's `wait_before` (crates/roko-graph/src/cells/task_executor.rs) treats every
`RokoError::Agent` as a provider error and waits a backoff window before the retry: a rung-allowance stop that reaches
the engine as `Agent { "rung_allowance: …" }` waits a provider backoff though no provider failed. Since find-277ced
that can only happen from the watchdog's `AttemptInterrupted::Bound(..).error()` when the bound stopped a call that
had not started streaming (`progress.interrupted_call()` is `None`); `dispatch()`'s own unjudged-rung-bound arm is
unreachable because a rung bound is always judged.

## Why it matters

A change to one classifier, or to a provider's wording, splits the verdict, the next try's note and the ladder's climb
decision apart. Audit finding TASK-09 (tmp/refactor-2026-12-09/audit/cli-task.md).

## Where

`crates/roko-cli/src/graph_task_dispatch.rs::dispatch` (the failure path), `graph_task_dispatch/turn_policy.rs`
(`provider_failure_outcome`, `provider_failure_reason`), `graph_task_dispatch/attempt.rs` (`Settlement`,
`SettledAttempt`), `graph_task_dispatch/ladder.rs` (`infra_failure_class`, `immune_denial`, `refused_for_no_rung`).

## Current state

Not started. The bound side is done (find-277ced: `TryBound`, `Settlement::bounded`, `TryBound::error`).

## Plan

1. Classify once at the call end: `enum CallFailure { TurnCap { num_turns }, OutputLimit, Timeout, ProviderExhausted,
   Billing, PermanentDenial(RokoError), ImmuneDenied { code }, Other }` with the message beside it, built by one
   function from the message and `dispatch` (it calls the `error_classify` detectors once each, in today's order).
2. Derive from it: `Settlement::provider_failure_of(&CallFailure, ..)` (same outcome and the same rendered
   `"class: detail"` reason, byte for byte), the carry-over (`ResumeNote`, see TASK-03's item) and the error.
3. Store the typed class on `SettledAttempt` (not on the wire) so `infra_failure_class` reads a field instead of
   re-parsing `failure_reason`.
4. Give harness refusals a typed `RokoError` variant or kind (no-rung refusal, rung allowance) and have the engine's
   `wait_before` skip the provider backoff for them.

Design choice for the lead: steps 1-2 either keep today's per-detector carry-over exactly (a message matching two
detectors keeps two notes) or make the carry-over follow the one class (output limit + timeout keeps only the
output-limit note). The second is what the audit asks for, and it changes behaviour in that edge case; the refactor
round's rule ("behaviour must not change") left it undone. Step 4 changes the backoff for rung-allowance stops (a fix).

## Done when

One classifier call per failed call; the verdict class, the carry-over and the ladder agree for a message that matches
two detectors (a test with output limit + timeout and one with turn cap + timeout); `infra_failure_class` does not
parse text.

## Notes

`failure_reason` strings are read by `roko diagnose`, run readers and the self-model: keep the rendered
`"class: detail"` text byte-identical.

2026-12-11 (RH2): steps 1-3 done, with the lead's design choice that the carry-over follows the one class
(`graph_task_dispatch/call_failure.rs`). Step 4 (typed harness refusals and the engine's backoff) is gap-4f5adb; that
harness failures still count toward a rung's infra run is find-b1c7a7.
