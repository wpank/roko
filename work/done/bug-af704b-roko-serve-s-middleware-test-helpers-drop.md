+++
id = "bug-af704b"
kind = "bug"
title = "roko-serve's middleware test helpers drop the TempDir of the AppState they return, so the state's workspace is deleted before the test uses it and any write recreates it in TMPDIR"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-serve"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "e1a157dee"
source = "R2-8's TMPDIR probe (refactor round 2, 2026-12-16), while fixing bug-6f70e8"
discovered_from = "agent:R2-8 (refactor round 2, 2026-12-16), bug-6f70e8"
anchors = ["crates/roko-serve/src/routes/middleware.rs::make_test_state"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-6f70e8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qF 'fn make_test_state(auth: ServeAuthConfig) -> Arc<AppState> {' crates/roko-serve/src/routes/middleware.rs && ! grep -qF 'fn auth_test_app(auth: ServeAuthConfig) -> Router {' crates/roko-serve/src/routes/middleware.rs && ! grep -qF 'fn make_test_state_with_launch_token(token: &str) -> Arc<AppState> {' crates/roko-serve/src/routes/middleware.rs && cargo test -p roko-serve --lib routes::middleware"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T21:09:34Z"
commit = "e1a157dee"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:39Z"
forced = false
evidence = "e1a157dee: make_test_state, auth_test_app, make_test_state_with_launch_token and showcase_test_state return the TempDir with the state or router and their 31 call sites bind it; a_test_state_s_workspace_lasts_as_long_as_the_test_holds_it; the item verify passes (rcargo test -p roko-serve --lib routes::middleware 116 pass)"
+++

## Problem

Four test helpers in `crates/roko-serve/src/routes/middleware.rs` (`make_test_state`, `auth_test_app`,
`make_test_state_with_launch_token`, and before e616ffc96 `full_auth_app`) create the AppState's workspace with
`tempdir()` and drop the `TempDir` before they return. The state a test then uses points at a directory that no
longer exists, so any write the code under test makes into its workspace creates the directory again in TMPDIR
and leaves it there. Today only the auth fixture tests wrote (the key registry's use record, `.roko/api-keys.json`),
and e616ffc96 fixed `full_auth_app`; the other helpers write nothing yet, but the next test that does will leak.

## Why it matters

Goal tooling. A test whose workspace is already deleted can neither read back what it wrote nor leave TMPDIR clean
(bug-6f70e8's class).

## Where

`crates/roko-serve/src/routes/middleware.rs`: `make_test_state` (about 16 callers), `auth_test_app` (11),
`make_test_state_with_launch_token` (5).

## Plan

1. Have each helper return the `TempDir` with what it builds, `(TempDir, Arc<AppState>)` or `(TempDir, Router)`,
   and bind it at each call site (`let (_dir, state) = …`), or keep it alive inside the router as `full_auth_app`
   does (an `Extension` layer).
2. Done in one change after work/r2-serve's edits to the same test module are merged (c99e07aa4), to avoid
   conflicts on the lines it changed.

## Done when

No helper in the test module drops the workspace of the state it returns before the test ends.
