+++
id = "bug-275361"
kind = "bug"
title = "roko-serve's queue_skip_and_parallel_policies_are_bounded fails under load: it asserts four runs active at once, which holds only while none of its 150 ms runs ends first"
status = "open"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-serve/triggers"]
created = 2026-12-31
updated = 2026-12-31
last_verified = 2026-12-31
source = "work/r4-tasks-reading (refactor round 4, wave 3): a full cargo test -p roko-serve on a loaded machine"
anchors = ["crates/roko-serve/src/trigger_runtime.rs::queue_skip_and_parallel_policies_are_bounded"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'queue_skip_and_parallel_policies_are_bounded' crates/roko-serve/src/trigger_runtime.rs && ! grep -A3 'fn queue_skip_and_parallel_policies_are_bounded' crates/roko-serve/src/trigger_runtime.rs | grep -q 'with_delay(150)' && cargo test -p roko-serve --lib queue_skip_and_parallel_policies_are_bounded"
+++

## Problem

`trigger_runtime::tests::queue_skip_and_parallel_policies_are_bounded` (crates/roko-serve/src/trigger_runtime.rs)
failed once in a full `cargo test -p roko-serve` on a loaded machine (round 4 wave 3, ten workers building): the
assertion `assert_eq!(runtime.max_active.load(Ordering::SeqCst), 4)` at line 3288 did not hold. Run alone three times
right after, it passed each time.

## Why it matters

A test that fails under load and passes alone is a flake: CI on a busy runner can go red with no change, and a red
full run makes workers chase it (work/README.md, rule 8).

## Where

`crates/roko-serve/src/trigger_runtime.rs::tests::queue_skip_and_parallel_policies_are_bounded`, and its
`RecordingRuntime::with_delay(150)`: each run it starts lasts 150 ms.

## Current state

The test submits four events that start runs (one queued binding's first, one skipped binding's first, two of the
parallel binding's), then asserts the runtime saw four active at once. That holds only if none of the first three
runs finished before the fourth started: under load, submitting the six events in between can take longer than
150 ms.

## Plan

Make the runs it starts last until the test releases them (a gate the recording runtime waits on), or wait for the
fourth run to start before asserting, so `max_active` reaches four however slow the machine is; keep what the test
proves (each policy's bound).

## Done when

The test cannot depend on timing: its runs end only when it lets them, and it passes under a loaded full run.
