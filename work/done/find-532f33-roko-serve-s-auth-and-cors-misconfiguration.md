+++
id = "find-532f33"
kind = "finding"
title = "roko-serve's auth and CORS misconfiguration tests asserted nothing, and auth enabled with no key had no test"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["roko-serve/auth"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "3afc4d5cc"
source = "audit test-quality TQ-05 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/test-quality.md#TQ-05"
anchors = ["crates/roko-serve/src/lib.rs::warn_if_auth_misconfigured", "crates/roko-serve/src/routes/middleware.rs::cors_unsafe_public_without_auth_logs_error", "crates/roko-serve/src/log_capture.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn warn_if_auth_misconfigured_warns_when_enabled_with_no_keys' crates/roko-serve/src/ && grep -q 'messages_at(tracing::Level::ERROR' crates/roko-serve/src/routes/middleware.rs && cargo test -p roko-serve --lib -- warn_if_auth_misconfigured cors_unsafe_public_without_auth_logs_error"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T20:04:50Z"
commit = "00ffdda5a"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "crates/roko-serve/src/log_capture.rs (test-only) records what a closure logs through tracing on its thread. The three warn_if_auth_misconfigured passes tests assert no warning, the new warn_if_auth_misconfigured_warns_when_enabled_with_no_keys asserts the one no-key warning and its how-to-add-a-key text, and cors_unsafe_public_without_auth_logs_error asserts the unrestricted-AND-auth-disabled error without auth and none with it. Production functions unchanged (middleware.rs is r4-portal-guard territory). Red first: warning only when a key is set failed the no-key and both key tests, dropping the disabled early return failed passes_when_disabled, inverting the CORS auth check failed the CORS test. Verify static part passes; roko-serve lib 975 passed, 0 failed."
+++

## Problem

roko-serve's auth and CORS misconfiguration tests asserted nothing: `warn_if_auth_misconfigured_passes_when_disabled`,
`…_legacy_key_set` and `…_named_keys_present` (`crates/roko-serve/src/lib.rs`) ended with
`warn_if_auth_misconfigured(&auth);`, and `cors_unsafe_public_without_auth_logs_error`
(`crates/roko-serve/src/routes/middleware.rs`) with `let _layer = cors_layer(&policy);`, under comments like "Should
not panic". No test covered auth enabled with no key, the case the warning exists for, and the CORS test's name says
it logs an error while it read no log.

## Why it matters

An exposed control plane with auth on and no keys, or public CORS without auth, is the misconfiguration these
functions report. They could stop reporting it with every test green.

## Where

- `crates/roko-serve/src/lib.rs::warn_if_auth_misconfigured` and its tests.
- `crates/roko-serve/src/routes/middleware.rs::cors_layer` and `cors_unsafe_public_without_auth_logs_error`.
- `crates/roko-serve/src/log_capture.rs` (new, test-only): the messages a closure logs through `tracing` on this
  thread.

## Current state

Audit finding TQ-05 (`tmp/refactor-2026-12-09/r4/audit/test-quality.md`), confirmed at c95f4bfc7. The finding
proposed making the functions return their warnings; another round-4 worker (r4-portal-guard) is changing
middleware.rs, so the fix captures what they log instead and leaves the functions as they are.

## Plan

Capture the functions' `tracing` events in the tests. Assert no warning for the three "passes" cases, the no-key
warning (and how to add a key) for auth on with no credential, and the "unrestricted AND authentication is disabled"
error for public CORS without auth and none with auth.

## Done when

`cargo test -p roko-serve --lib warn_if_auth_misconfigured` runs four tests, one of which asserts the warning; the
CORS test asserts its error; the `[[verify]]` passes.
