+++
id = "bug-d62cf8"
kind = "bug"
title = "Two resolve_api_key tests re-run the test binary with --exact and a bare test name, which matches no test, so they pass without checking anything"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-core/config"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "47a5a478a"
source = "seen in a roko-core test run's output by the r3-worker-followups worker (refactor round 3, 2026-12-28)"
anchors = ["crates/roko-core/src/config/schema.rs::run_resolve_api_key_child"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'config::schema::tests::resolve_api_key_child' crates/roko-core/src/config/schema.rs && grep -q '1 passed' crates/roko-core/src/config/schema.rs && grep -rqw 'fn resolve_api_key_returns_env_value' crates/roko-core/ && cargo test -p roko-core --lib resolve_api_key_returns_env_value && grep -rqw 'fn resolve_api_key_returns_none_when_env_missing' crates/roko-core/ && cargo test -p roko-core --lib resolve_api_key_returns_none_when_env_missing"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T21:25:38Z"
commit = "47a5a478a"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "47a5a478a: run_resolve_api_key_child in crates/roko-core/src/config/schema.rs passes the full test path (config::schema::tests::resolve_api_key_child_present and _missing) with --exact, captures the child output and requires test result: ok. 1 passed; besides a successful exit. Red first on main: with resolve_api_key broken to return None both parents still passed, their children running 0 tests (1918 filtered out). After the fix that break fails resolve_api_key_returns_env_value, and a break to Some fails both parents; the breaks were never committed. Under rcargo the four resolve_api_key tests pass, and 10 of 10 runs of the roko-core lib test binary at 16 threads. Same defect as bug-a0d05b, closed with it."
+++

## Problem

Two roko-core tests check `ProviderConfig::resolve_api_key` in a child process, so that the variable they set never
touches the test process's environment: `config::schema::tests::resolve_api_key_returns_env_value` and
`resolve_api_key_returns_none_when_env_missing` re-run the test binary through `run_resolve_api_key_child`
(`crates/roko-core/src/config/schema.rs`) with `<name> --exact --nocapture`, where `<name>` is the bare test name
(`resolve_api_key_child_present`, `resolve_api_key_child_missing`). `--exact` matches the full path
(`config::schema::tests::resolve_api_key_child_present`), so the child runs no test, prints
`test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 1992 filtered out`, and exits 0; the parent checks only
the exit status, so both pass whatever `resolve_api_key` does. Seen on 2026-12-28 in a full `cargo test -p roko-core
--lib` run: the child's two `0 passed … filtered out` lines reach the run's own output (the child inherits stdout).

## Why it matters

`resolve_api_key` (reading the key from the variable `api_key_env` names) has no working test here; a regression
would pass. The sibling in `child_env.rs` (`a_check_without_its_environment_does_not_run`) shows the safe form: the
full path, and an assert that the child's output says `1 passed`.

## Where

- `crates/roko-core/src/config/schema.rs::run_resolve_api_key_child` and its two callers.

## Current state

Read from the code at 6cc95ee07 and seen in the run's output; the helper dates from e7ac87d3c (2026-04-11).

## Plan

1. Pass the full path (`config::schema::tests::resolve_api_key_child_present`, `..._missing`) and capture the
   child's output (`output()`, not `status()`).
2. Assert the child's stdout says `1 passed`, as the child_env test does.
3. Check it red: break `resolve_api_key` for a moment, or name a missing test, and see the parent fail.

## Done when

Both parents fail when their child runs no test or fails, and pass now; the `[[verify]]` passes.

## Notes

Found by the r3-worker-followups worker while reading its roko-core run's output; not fixed there (out of scope).
