+++
id = "bug-a0d05b"
kind = "bug"
title = "roko-core's resolve_api_key child tests run no test: --exact with a bare test name matches nothing, and the parent checks only the exit status"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-core/config"]
created = 2026-10-16
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "47a5a478a"
source = "tmp/hermes-roko-v5/findings/roko-credfix.md (roko-credfix, 2026-10-16)"
discovered_from = "bug-3c4600: roko-core lib test output showed two 'running 0 tests' child runs"
anchors = ["crates/roko-core/src/config/schema.rs::run_resolve_api_key_child", "crates/roko-core/src/config/schema.rs::resolve_api_key_returns_env_value", "crates/roko-core/src/config/schema.rs::resolve_api_key_returns_none_when_env_missing"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "sed -n '/^fn run_resolve_api_key_child/,/^}/p' crates/roko-core/src/config/schema.rs | grep -qF '1 passed' && cargo test -p roko-core --lib resolve_api_key_returns"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T21:25:43Z"
commit = "47a5a478a"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "47a5a478a (filed again as bug-d62cf8 on 2026-12-28, fixed and closed with it): run_resolve_api_key_child in crates/roko-core/src/config/schema.rs runs the child test by its full path (config::schema::tests::resolve_api_key_child_present and _missing) with --exact and requires its output to say test result: ok. 1 passed; besides a successful exit. Breaking resolve_api_key to return None now fails resolve_api_key_returns_env_value, and to return Some fails both parents, where on main both passed with their children running 0 tests. The verify static part (1 passed in the helper) passes; the four resolve_api_key tests passed 10 of 10 runs at 16 threads."
+++

## Problem

`crates/roko-core/src/config/schema.rs::run_resolve_api_key_child` re-runs the test binary as
`<exe> <test_name> --exact --nocapture`, with `test_name` a bare name such as `resolve_api_key_child_missing`.
`--exact` matches only a full test path (`config::schema::tests::resolve_api_key_child_missing`), so the child runs
**no test**. It prints `running 0 tests … 0 passed; … 2032 filtered out` and exits 0, and the parent asserts only the
exit status. So the two API-key resolution tests that use it (around `schema.rs:3471` and `3479`) check nothing.

Seen in `cargo test -p roko-core --lib` output on 2026-10-16: two `running 0 tests` blocks among the
`config::serve::tests` lines.

## Why it matters

A test that cannot fail hides a regression in `resolve_api_key`, which decides which provider key roko uses.

## Plan

Pass the full test path, or drop `--exact`. Also make the parent assert that the child ran one test, as
`crate::child_env::tests::a_check_without_its_environment_does_not_run` does: capture stdout and require
`1 passed`.

## Done when

Both children report `1 passed`, and breaking `resolve_api_key` makes the parent tests fail.

## Notes

Found by roko-credfix while fixing bug-3c4600 (hermes-roko-v5 round, 2026-10-16).
