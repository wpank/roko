+++
id = "gap-6017c5"
kind = "gap"
title = "Most git-using tests run git with the developer's global config, so settings like commit.gpgsign or core.hooksPath reach their commits on a developer machine but never on CI"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "L"
subsystem = ["roko-cli", "roko-std", "roko-serve", "roko-acp", "roko-gate"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "b3e14bf0d"
source = "audit flaky-tests FLK-10 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/flaky-tests.md#FLK-10"
anchors = ["crates/roko-cli/tests/common/mod.rs", "crates/roko-cli/src/orchestrator/worktree/git_ops.rs", "crates/roko-cli/src/graph_execution/plan_runner.rs"]
links = { depends_on = [], blocks = [], related = ["bug-37a893", "bug-346498"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "h=$(mktemp -d) && mkdir \"$h/hooks\" && printf '#!/bin/sh\\nexit 1\\n' > \"$h/hooks/pre-commit\" && chmod +x \"$h/hooks/pre-commit\" && printf '[core]\\n\\thooksPath = %s\\n' \"$h/hooks\" > \"$h/gitconfig\" && GIT_CONFIG_GLOBAL=\"$h/gitconfig\" cargo test -p roko-cli --lib graph_execution"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:16:03Z"
commit = "b3e14bf0d"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "b3e14bf0d: .cargo/config.toml sets [target.cfg(unix)] runner = tools/cargo_runner.sh; for a binary under <target-dir>/<profile>/deps/ (every unit, integration and bench test binary) the script exports GIT_CONFIG_GLOBAL=/dev/null, GIT_CONFIG_NOSYSTEM=1 and GIT_TERMINAL_PROMPT=0 and unsets the git rev-parse --local-env-vars list, and it runs every other binary (cargo run target/<profile>/roko) as it is. acceptance_honours_the_operators_excludes_file names its .gitconfig with GIT_CONFIG_GLOBAL. Red first, the verify under rcargo with --config env.GIT_CONFIG_GLOBAL pointing at a config whose core.hooksPath holds a pre-commit that exits 1: with the runner bypassed (--config target.aarch64-apple-darwin.runner=env) 57 of 291 roko-cli graph_execution tests fail (global pre-commit hook refuses on their setup commits); through the runner all 291 pass, also with commit.gpgsign, diff.noprefix, color.ui always and init.defaultBranch trunk added. A throwaway crate showed cargo hands the runner the absolute path, test binaries sit in deps/ and cargo run binaries do not."
+++

## Problem

Most tests that build a git repository run `git` with the developer's own configuration. About 50 test files run
`git init` and commit (37 of them in roko-cli); three set `GIT_CONFIG_GLOBAL` or `GIT_CONFIG_NOSYSTEM`
(`worker/cloud.rs`, `orchestrator/worktree/tests.rs` and its `git_ops.rs`). On a developer machine, settings in
`~/.gitconfig` such as `commit.gpgsign`, `core.hooksPath`, `core.autocrlf`, `user.useConfigOnly` or
`init.defaultBranch` reach the tests' commits, diffs and branch names. When `cargo test` runs from a git hook, an
inherited `GIT_DIR`, `GIT_WORK_TREE` or `GIT_INDEX_FILE` points the tests' git at the outer repository. CI has no
global config at all (bug-37a893), and `rcargo`'s scratch `HOME` hides it too, so none of this shows there.

Measured on 2026-12-28 (branch `work/r3-flakes-env`, roko-cli's lib test binary, `graph_execution` filter, 291
tests, `GIT_CONFIG_GLOBAL` pointing at the config): with `core.hooksPath` naming a directory whose `pre-commit`
hook exits 1 (a global secret scanner is the usual real case), plus `diff.noprefix`, `color.ui = always` and
`init.defaultBranch = trunk`, 57 tests fail, nearly all on their own setup commit (`git commit -m base` /
`fixture`: "global pre-commit hook refuses") in `graph_execution::batch`, `delivery` and `plan_runner`. With only
`commit.gpgsign = true` and `core.hooksPath = /nonexistent` (the audit's suggestion) all 291 pass: many of these
helpers turn `commit.gpgsign` off per repository, and git ignores a hooks path that does not exist.

## Why it matters

A "passes on CI, fails on my machine" class that is hard to diagnose: the failure reads as a git or roko bug.

## Where

There is no helper most tests go through: about 160 functions named `git*`, `run_git*` or `init_*repo` in some 55
files each build their own `Command::new("git")`. The biggest clusters are roko-cli's `graph_execution`,
`orchestrator/worktree`, `worker/cloud.rs`, `runner/merge.rs`, `graph_task_dispatch/diff_snapshot.rs` and
`tests/common/mod.rs`; then roko-std's `tool/builtin`, roko-serve's routes, roko-acp and roko-gate's
`tests/compile_real_project.rs`. roko's own managed git already runs with `GIT_CONFIG_NOSYSTEM=1` and
`GIT_CONFIG_GLOBAL=/dev/null` (`crates/roko-cli/src/orchestrator/worktree/git_ops.rs`, bug-346498), so the
exposure is the tests' setup commands, not roko's.

## Current state

Fixed on 2026-12-28 (branch `work/r3-flakes-rest`) at the one place every test binary passes: cargo's runner.
`.cargo/config.toml` sets `[target.'cfg(unix)'] runner = "tools/cargo_runner.sh"`, and cargo starts every target
binary it runs through it. The script gives a binary in `<target-dir>/<profile>/deps/` (every unit, integration
and bench test binary) `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1` and `GIT_TERMINAL_PROMPT=0`, and
unsets the repository variables a git hook exports (the `git rev-parse --local-env-vars` list: `GIT_DIR`,
`GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_OBJECT_DIRECTORY` and the rest); it runs every other binary as it is, so
`cargo run -p roko-cli` (`target/<profile>/roko`) keeps the person's real git config. Every test's git inherits
this, the helpers' own `Command::new("git")` and roko's unmanaged git under test alike, so no helper had to
change. One test reads an operator's global config on purpose (bug-346498's
`acceptance_honours_the_operators_excludes_file`); it now names its `.gitconfig` with `GIT_CONFIG_GLOBAL` rather
than through `HOME`. A test binary run by hand, outside cargo, gets none of this; CONTRIBUTING.md ("The
environment, waits and the clock") says so.

Before the runner, round 3 looked for a small central fix and found none: no shared test helper, and a cargo
`[env]` entry in `.cargo/config.toml` would also apply to `cargo run -p roko-cli`, changing the real git behaviour
of everyone who runs roko through cargo (the self-hosting workflow in CLAUDE.md does). The runner tells the two
apart by the binary's path.

## Plan

Done with the cargo runner instead (Current state), which needs none of the steps below. They were the plan
while no central place was known:

1. One function that builds a test's git command: `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`, fixed
   `GIT_AUTHOR_*`/`GIT_COMMITTER_*` names, emails and dates, `GIT_TERMINAL_PROMPT=0`, and `env_remove` of
   `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE` and `GIT_OBJECT_DIRECTORY`. Where it lives decides the reach: a
   `cfg(test)` module per crate is cheap but copied; a small dev-dependency crate is one copy, but it is a new
   workspace member (README, `docs/README.md` row, Docs Lint).
2. Route each crate's helpers through it, roko-cli first (`tests/common/mod.rs`, then the `graph_execution` and
   `orchestrator/worktree` test helpers), then the rest; one commit per crate.
3. Add a check that fails when a new test runs bare `Command::new("git")`, or accept the residue and say so in
   CONTRIBUTING.md ("Writing tests").

## Done when

With a hostile global config, the git-using tests still pass: the `[[verify]]` points `GIT_CONFIG_GLOBAL` at a
config whose `core.hooksPath` holds a `pre-commit` hook that exits 1, and runs roko-cli's `graph_execution` tests
(57 of 291 fail today). Some of roko's own commits under test (delivery merges, for one) may run unmanaged git
that reads the same config; if any remains after the test helpers are isolated, whether roko's commits honour a
person's global hooks is a product question (bug-346498's area), not this item's.

## Notes

Found by the round-3 flakiness audit (FLK-10); filed with this plan instead of fixed, as no small central fix
exists. Size M to L across crates. Pointing `GIT_CONFIG_GLOBAL` at the hostile file (rather than `HOME`) keeps
cargo and rustup, which look in `HOME`, working.
