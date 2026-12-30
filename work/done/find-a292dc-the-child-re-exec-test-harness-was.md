+++
id = "find-a292dc"
kind = "finding"
title = "The child re-exec test harness was hand-rolled at about 28 sites, and a dozen parents never checked that their child ran"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-core", "roko-fs", "roko-graph", "roko-agent", "roko-gate", "roko-serve", "roko-cli"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "3afc4d5cc"
source = "audit test-quality TQ-09 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/test-quality.md#TQ-09"
anchors = ["crates/roko-core/src/test_child.rs", "crates/roko-gate/src/check_env_probe.rs::run_child", "crates/roko-cli/src/orchestrator/worktree/tests.rs::finish_lock_helper", "crates/roko-cli/src/workspace_lock.rs", "crates/roko-serve/src/routes/config.rs"]
links = { depends_on = [], blocks = [], related = ["bug-d62cf8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test \"$(grep -rl --include='*.rs' -- '\"--exact\"' crates | grep -v run_tests.rs)\" = crates/roko-core/src/test_child.rs && grep -rqw 'fn a_check_without_its_environment_does_not_run' crates/roko-core/src/ && cargo test -p roko-core --lib -- a_check_without_its_environment_does_not_run resolve_api_key_returns"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T20:05:14Z"
commit = "3afc4d5cc"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "crates/roko-core/src/test_child.rs (args, command, run, assert_ran; assert_ran wants libtest::counts to read exactly 1 passed, 0 failed, 0 ignored) is compiled by roko-core tests and included by path in roko-fs, roko-graph, roko-agent, roko-gate, roko-serve and roko-cli (lib and bin) and two integration tests; all 28 child re-exec sites use it, check_env_probe run_child included. The time-limit child (forced exit) and the process-registry owner (killed) keep their side-effect checks. --exact now appears only in the helper and roko-std run_tests flag table. CONTRIBUTING.md says when to use it. Red first: a renamed child, bare-name paths and a renamed spawned custody child each failed their parent with the child test did not run. Verify static part passes; final run on the branch: 11345 passed, 0 failed, 63 ignored across 170 test binaries of the eight touched crates; clippy -D warnings and nightly fmt clean."
+++

## Problem

The child re-exec harness, where a test runs its own test binary again with `--exact <path>` so a child test gets a
process of its own (an environment variable, a umask, a resource limit, signal handlers, a forced exit), was
hand-rolled at about 28 sites in roko-core, roko-fs, roko-graph, roko-agent, roko-gate, roko-serve and roko-cli. 18
checked `stdout.contains("1 passed")` themselves; the others relied on what the child left behind (a file, a port in
`roko.toml`, an exit status) or on the exit status alone. bug-d62cf8 (2026-12-28) was this harness with a bare
`--exact` name that matched nothing, which runs no test and exits 0.

## Why it matters

A module move renames every child path. A copy that checks the count fails loudly; one that relies on a side effect
can pass, or fail with a misleading message.

## Where

`crates/roko-core/src/test_child.rs` (new): `args`, `command`, `run` and `assert_ran`, which reads libtest's summary
through `roko_core::libtest::counts` and requires exactly one test passed. roko-core compiles it as a test module;
the other crates' lib (and roko-cli's bin, and the two integration tests that need it) include it by `#[path]`, as
roko-cli includes roko-gate's `check_env_probe.rs`.

## Current state

Audit finding TQ-09 (`tmp/refactor-2026-12-09/r4/audit/test-quality.md`), confirmed at c95f4bfc7. The finding
proposed a roko-core `test-support` feature; a feature enabled through dev-dependencies gives test builds a different
roko-core, and so a second build of every crate above it, so the helper is a file shared by path instead.

## Plan

Add the helper and port every site: `run` where the parent waits for the child's output; `command` and `assert_ran`
where it spawns the child and waits later (custody, the workspace and repository lock helpers); `args` and
`assert_ran` where `/bin/sh` sets a umask first. Two sites cannot read a summary and keep their side-effect checks:
the time-limit test's child is forced out, and the process-registry owner is killed.

## Done when

`"--exact"` appears in `crates/` only in the helper and in roko-std's `run_tests` flag table, a renamed child fails
its parent with "did not run", and the `[[verify]]` passes.
