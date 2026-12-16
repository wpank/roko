+++
id = "bug-6a3ff4"
kind = "bug"
title = "roko chat's /changes writes the person's .git/index: its git diff --name-status HEAD refreshes stat data under index.lock (bug-2b0db2's class)"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/chat"]
created = 2026-12-11
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "8568fa4ee"
source = "refactor round 2026-12-09, RH2 policy, while fixing bug-2b0db2"
discovered_from = "bug-2b0db2"
anchors = ["crates/roko-cli/src/chat_inline/commands.rs"]
links = { depends_on = [], blocks = [], related = ["bug-2b0db2", "bug-c206ec"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn chat_changes_writes_nothing' crates/roko-cli/src/chat_inline && cargo test -p roko-cli --lib chat_changes_writes_nothing"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T19:02:54Z"
commit = "8568fa4ee"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:09Z"
forced = false
evidence = "8568fa4ee: /changes runs git -c diff.autoRefreshIndex=false diff --numstat HEAD (content-based, never refreshes the index) and lists each changed file with its line counts; chat_changes_writes_nothing and chat_git_reads_write_nothing (now covering /changes) failed before (index rewritten) and pass after; chat_inline lib tests 92 passed"
+++

## Problem

roko chat's `/changes` runs `git diff --name-status HEAD` in the person's checkout
(`crates/roko-cli/src/chat_inline/commands.rs`, the `/changes` arm). With stale stat data in the index (a file's time
moved, its bytes did not), `git diff` refreshes it through `diff.autoRefreshIndex` and writes `.git/index` back under
`index.lock`, so the person's own git command can fail on the lock while chat shows the list. It is bug-2b0db2's
class (a view never writes, bug-399240); bug-2b0db2 fixed `/git` and `/diff` and the chat host's roko.toml check.

## Why it matters

A read-only view must not write the person's checkout.

## Where

`crates/roko-cli/src/chat_inline/commands.rs`, the `/changes` arm (`git diff --name-status HEAD`).

## Current state

Open. Not fixed with bug-2b0db2 because the simple fix changes the output: with `-c diff.autoRefreshIndex=false`, a
`--name-status` or `--name-only` diff also lists a file whose stat data alone is stale (bug-c206ec's probe, the git
view's `run_git` doc in `crates/roko-cli/src/tui/views/git_view.rs`), so `/changes` would name unchanged files.

## Plan

Pick one: `git --no-optional-locks status --porcelain` (names what changed against the index and the worktree, never
writes), or `git -c diff.autoRefreshIndex=false diff --numstat HEAD` (content-based, like `--stat`) rendered as
names. Add the case to `chat_git_reads_write_nothing` (commands.rs tests).

## Done when

`/changes` leaves `.git/index` unchanged on a checkout with stale stat data and lists only files whose content changed.

## Notes

None.
