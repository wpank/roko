+++
id = "bug-2b0db2"
kind = "bug"
title = "roko chat's /git and /diff and chat_host's roko.toml check write the person's .git/index: their git status and git diff refresh its stat data under index.lock (bug-c206ec's class)"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/chat"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "a4888fdde"
source = "refactor round 2026-12-09, cross-cutting worker RG4 (xcut), 2026-12-11"
discovered_from = "agent:refactor-2026-12-09 RG4 (xcut)"
anchors = ["crates/roko-cli/src/chat_inline/commands.rs::shell_output", "crates/roko-cli/src/chat_host.rs::roko_toml_uncommitted"]
links = { depends_on = [], blocks = [], related = ["bug-c206ec", "bug-62760a"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q -- '--no-optional-locks' crates/roko-cli/src/chat_host.rs && grep -q -- '--no-optional-locks' crates/roko-cli/src/chat_inline/commands.rs && grep -q 'diff.autoRefreshIndex=false' crates/roko-cli/src/chat_inline/commands.rs"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T17:09:13Z"
commit = "a4888fdde"
forced = false
evidence = "roko chat /git and /diff run git through git_status_short (--no-optional-locks) and git_diff_stat (-c diff.autoRefreshIndex=false) in chat_inline/commands.rs, and chat_host::roko_toml_uncommitted passes --no-optional-locks. Red first: chat_git_reads_write_nothing (stale stat data; .git/index bytes, inode and time compared after each read) failed with all three reads rewriting .git/index and passes; the full roko-cli suite passes. /changes, which needs an output choice, is bug-6a3ff4."
+++

## Problem

roko chat's `/git` (`git status --short`) and `/diff` (`git diff --stat`) in
`crates/roko-cli/src/chat_inline/commands.rs`, and `roko_toml_uncommitted` in `crates/roko-cli/src/chat_host.rs`
(`git status --porcelain -- roko.toml`), read the person's checkout but let git write `.git/index`: with stale stat
data, `git status` refreshes it and writes it back under `index.lock`, and `git diff` does the same through
`diff.autoRefreshIndex`. `--no-optional-locks` stops `git status`; `-c diff.autoRefreshIndex=false` stops `git diff`
(which ignores `--no-optional-locks`).

## Why it matters

A view never writes (bug-399240); the person's own git command can fail on `index.lock` while chat shows status.

## Where

`crates/roko-cli/src/chat_inline/commands.rs::shell_output` (its `/git` and `/diff` callers) and
`crates/roko-cli/src/chat_host.rs::roko_toml_uncommitted`.

## Current state

The other read-only views were fixed on work/refactor-xcut (see the related item). These files belonged to RG3 in
the 2026-12-09 refactor round, so they were left alone there.

## Plan

Pass `--no-optional-locks` to the two `git status` calls and `-c diff.autoRefreshIndex=false` to `git diff --stat`.
A test like `crates/roko-cli/src/tui/dashboard.rs::dashboard_git_reads_write_nothing` (stale stat data, compare
`.git/index` before and after) proves it.

## Done when

The `[[verify]]` passes and a test shows `.git/index` unchanged.

## Notes

`--stat` output still leaves out a file whose stat data alone is stale.
