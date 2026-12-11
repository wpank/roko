+++
id = "bug-6065db"
kind = "bug"
title = "roko doctor reports five facts twice, fails on an old or unreadable rustc, removes stale lock files under a shared lock, and keeps a check that checks nothing"
status = "done"
triage = "verified"
severity = "p2"
size = "M"
subsystem = ["roko-cli/doctor"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "bb1ece836"
source = "tmp/refactor-2026-12-09/audit/cli-misc.md#MISC-07"
anchors = ["crates/roko-cli/src/doctor.rs::run_doctor", "crates/roko-cli/src/doctor.rs::check_runner_lock", "crates/roko-execution/src/diagnostics/checks.rs::toolchain_finding"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn doctor_reports_each_fact_once' crates/roko-cli/src/doctor.rs && ! grep -qE 'fn (check_rust_version|check_claude_cli|check_dead_conductor_config|check_stale_runtime_locks)[(]' crates/roko-cli/src/doctor.rs && cargo test -p roko-execution --lib diagnostics::checks::tests && cargo test -p roko-cli --lib doctor::tests"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T02:08:32Z"
commit = "4edd54d5f"
executor = "claude-agent"
forced = false
evidence = "4edd54d5f: one line per fact in roko doctor: the shared Toolchain check (toolchain_finding compares major and minor; an old or unreadable rustc is a warning) replaces check_rust_version; check_claude_cli and the conductor no-op are deleted; check_runner_lock reports the plan run holding roko.runner.lock by the lock itself and removes nothing; the shared Disk check is left out and disk_health fails below the same 2 GB floor; the layout audit no longer reads .roko/VERSION. Red first: 3 of the 4 toolchain tests failed on the old logic and pass now; doctor_reports_each_fact_once, an_outdated_layout_version_warns_once and runner_lock_check_names_the_holder_and_removes_nothing pass. rcargo test -p roko-execution --lib (52 passed), -p roko-cli --lib doctor tests pass; clippy -D warnings clean."
+++

## Problem

`roko doctor` (`crates/roko-cli/src/doctor.rs::run_doctor`) first runs roko-execution's shared `DiagnosticService`
over every check id, then about thirty doctor-only checks, and several of those repeat a shared check:

- `check_rust_version` was a verbatim copy of the shared Toolchain check (same `split_whitespace().nth(1)` parse, same
  `minor >= 91`). Both turned an old rustc into a failure, so `roko doctor` reported unhealthy on a machine with an
  old rustc although a prebuilt roko never compiles Rust and a project's own Rust version is its own business; and
  the parse read only the minor number, so a rustc 2.0 (or an unreadable version string) also failed.
- `check_claude_cli` repeated the shared credentials check, which lists `claude-cli` among the credential sources.
- `check_stale_runtime_locks` read `.roko/runtime/roko.lock` like the shared Lock check, added `roko.runner.lock`,
  and removed a lock file whose PID was dead, under only a shared lock: a removal can race the next run that takes
  the lock (the reason bug-1f5406 already skipped it beside serve), and it is never needed, since every lock
  acquisition replaces the PID.
- `disk_health` and the shared Disk check both reported free space, with different thresholds.
- the state-layout audit's `state_layout_version` and the shared `schema_version` check both read `.roko/VERSION`
  and printed the same "storage layout is V3 (current)" line.

MISC-08: `check_dead_conductor_config` ignored its argument and always said the conductor config "is clean
(context_pressure_enabled removed)", and `load_conductor_config` ran only to feed it. (`check_v2_abstractions`, the
other check the audit named, was already gone.)

## Why it matters

Users saw the same fact twice, and the copies could disagree after one is edited; an old rustc failed doctor twice.

## Where

`crates/roko-cli/src/doctor.rs` (`run_doctor`, `check_runner_lock`, `check_disk_health`,
`check_state_layout_audit`); `crates/roko-execution/src/diagnostics/checks.rs` (`check_toolchain`,
`toolchain_finding`, `MIN_FREE_DISK_BYTES`).

## Current state

Fixed by this item's commit: the shared Toolchain check is the one toolchain line, a warning (never an error) for an
older or unreadable rustc, comparing (major, minor); doctor's rustc and claude CLI copies are gone; doctor's lock
line reports only the plan runner lock, by the lock itself (`runner_lock_holder`), and never removes a lock file;
doctor leaves the shared Disk check out and `disk_health` is the one free-space line, failing below the same 2 GB
floor; the layout audit no longer reads `.roko/VERSION`; the conductor no-op is deleted.

## Plan

Done as described.

## Done when

`doctor_reports_each_fact_once` passes (each of the toolchain, the workspace lock, free space and the layout version
has one line, no `claude_cli` line, no check id repeats), and the toolchain tests in roko-execution pass (three of
them failed before the fix).

## Notes

Check ids other code matches on (`serve_health`, `config`, `layout`, `provider_usable`, the `shared_*` credentials
ids) are unchanged.
