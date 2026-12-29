+++
id = "bug-f3cbe1"
kind = "bug"
title = "roko-serve's invalid-config start test compares workdir snapshots while the state hub's log writer threads can still be creating their lock files, so it fails about one run in seventy"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-serve"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "f4a2ae2fd"
source = "found while verifying flaky-tests FLK-04 and FLK-05 (refactor round 3, 2026-12-28)"
anchors = ["crates/roko-serve/src/lib.rs::run_server_with_state_rejects_invalid_config_before_side_effects"]
links = { depends_on = [], blocks = [], related = ["bug-90043a"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'is_none_or(|ext| ext != \"lock\")' crates/roko-serve/src/lib.rs && cargo test -p roko-serve --lib run_server_with_state_rejects_invalid_config_before_side_effects"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:25:00Z"
commit = "f4a2ae2fd"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "f4a2ae2fd: snapshot_tree in run_server_with_state_rejects_invalid_config_before_side_effects (crates/roko-serve/src/lib.rs) leaves out .lock files, which the state hub log writer threads build_app_state started create when they start; every other file and its bytes are still compared. Red first: main lib test binary (72adfe066) failed the test 3 times in 200 runs of the trigger_runtime, terminal and run_server_with_state tests at 4 threads through the cargo runner (events.jsonl.lock or projection-history.jsonl.lock only in the second snapshot). With the change the same 200 runs pass 200 of 200. The verify static part passes."
+++

## Problem

`roko-serve`'s `tests::run_server_with_state_rejects_invalid_config_before_side_effects` snapshots every file in its
workdir after `build_app_state`, starts the server with an invalid config, and requires the workdir unchanged. It
fails now and then:

```
assertion `left == right` failed: workdir was mutated
  left: [(".roko/auth-audit.jsonl", []), (".roko/events.jsonl", []), (".roko/events.jsonl.lock", []), (".roko/projection-history.jsonl", []), (".roko/projection-history.jsonl.lock", [])]
 right: [(".roko/auth-audit.jsonl", []), (".roko/events.jsonl", []), (".roko/events.jsonl.lock", []), (".roko/projection-history.jsonl", [])]
```

`build_app_state` starts the state hub's log writers (`roko-runtime`'s `EventLog`, a thread each for
`events.jsonl` and `projection-history.jsonl`), and a writer thread creates its advisory `.lock` file when it
starts. When a thread starts after the test's first snapshot, its lock file appears between the two, and the test
blames the server start, which returned at validation without touching anything.

Seen on 2026-12-28: main's lib test binary (72adfe066) failed it 3 times in 200 runs of the `trigger_runtime`,
`terminal::tests` and `run_server_with_state` tests at 4 threads, and the `work/r3-flakes-rest` build once in 50.

## Why it matters

A flaky test in a crate every Rust worker tests; its message reads as the server writing to the workspace
before validating its config.

## Where

`crates/roko-serve/src/lib.rs`, the test's `snapshot_tree`.

## Current state

Fixed: `snapshot_tree` leaves out `.lock` files, which only the background writers create; every other file and its
bytes are still compared.

## Plan

Done as above. Waiting for the writer threads to start before the first snapshot would need a signal the writers do
not have.

## Done when

The test passes 200 runs of 200 under the same load; the `[[verify]]` runs it.

## Notes

Found while repeating the roko-serve tests FLK-04 and FLK-05 changed (refactor round 3, 2026-12-28).
