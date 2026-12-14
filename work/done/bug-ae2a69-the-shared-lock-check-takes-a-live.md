+++
id = "bug-ae2a69"
kind = "bug"
title = "The shared Lock check takes a live PID left in roko.lock for a lock holder, so roko doctor can fail with a conflict and print kill for an unrelated process"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-execution/diagnostics"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "046008c7f"
source = "tmp/refactor-2026-12-09/audit/cli-misc.md#MISC-07 (found while fixing bug-6065db)"
anchors = ["crates/roko-execution/src/diagnostics/checks.rs::check_lock", "crates/roko-cli/src/workspace_lock.rs::workspace_lock_is_held"]
links = { depends_on = [], blocks = [], related = ["bug-6065db", "bug-1f5406"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn lock_check_ignores_a_live_pid_that_holds_no_lock' crates/roko-execution/src && cargo test -p roko-execution --lib lock_check_ignores_a_live_pid_that_holds_no_lock"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T17:09:44Z"
commit = "046008c7f"
forced = false
evidence = "check_lock probes .roko/runtime/roko.lock with a shared lock attempt (lock_holder_finding and held_exclusively in crates/roko-execution/src/diagnostics/checks.rs): a PID in a lock nobody holds is lock_stale with no kill, whatever kill -0 says; a held lock is lock_conflict, with kill only for a live named PID. Red first: lock_check_ignores_a_live_pid_that_holds_no_lock and lock_check_reports_an_exclusive_holder failed before and pass; doctor_beside_serve_says_so_and_leaves_lock_files_alone now expects shared_lock_stale and no kill; roko-execution and roko-cli full suites pass."
+++

## Problem

The shared diagnostic service's Lock check (`roko_execution::diagnostics::checks::check_lock`) decides whether the
workspace lock is held by reading the PID in `.roko/runtime/roko.lock` and probing it with `kill -0`. A live PID is
reported as `lock_conflict`, an error: "another roko process is running (PID n) -- wait for it to finish or kill
it", with the remediation `kill n`.

The PID in the file says nothing about who holds the lock: an exclusive holder writes it after taking the flock, a
clean release truncates it, but a crashed holder leaves it behind, and the OS later reuses the number for an
unrelated process. Then `roko doctor` fails with a conflict and prints `kill n` for a process that has nothing to do
with roko. In `roko doctor` the PID is in fact always stale: doctor holds a shared lock on that file while it runs (or
reads beside a serve, when the Lock check is skipped), so no exclusive holder can exist.
`doctor_beside_serve_says_so_and_leaves_lock_files_alone` even asserts "an unknown live holder is a conflict" for a
lock file naming the test's parent process, which holds no lock.

## Why it matters

A diagnostic that tells a user to kill an unrelated process is worse than none; and a false `lock_conflict` makes
`roko doctor` report unhealthy.

## Where

- `crates/roko-execution/src/diagnostics/checks.rs::check_lock` (and its `is_pid_alive`).
- The authoritative probe exists in roko-cli: `crates/roko-cli/src/workspace_lock.rs::workspace_lock_is_held`
  (`held_exclusively`: a shared `flock` attempt that only an exclusive holder refuses).
- `crates/roko-cli/src/doctor.rs` test `doctor_beside_serve_says_so_and_leaves_lock_files_alone`.

## Current state

Unchanged; found while deduplicating doctor's checks (bug-6065db). roko-cli's own doctor lines already use the lock
probe for the plan runner lock (`check_runner_lock`).

## Plan

In `check_lock`, probe the file with a shared `fs2` lock attempt (as `held_exclusively` does) and report a conflict
only when it is refused and the holder is not this process; a PID in a file nobody holds is stale whatever `kill -0`
says (Info or a Warning without a `kill` remediation: the next exclusive holder replaces it). Update the doctor test
to expect no conflict for a live PID that holds nothing.

## Done when

`lock_check_ignores_a_live_pid_that_holds_no_lock` (a lock file naming a live process that holds no lock gives no
`lock_conflict`) passes.

## Notes

Keep `lock_self` and the beside-serve behaviour of bug-1f5406.
