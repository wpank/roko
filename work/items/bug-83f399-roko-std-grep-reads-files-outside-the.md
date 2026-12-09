+++
id = "bug-83f399"
kind = "bug"
title = "roko-std grep reads files outside the worktree through a file symlink in the searched tree"
status = "open"
triage = "verified"
last_verified = 2026-12-09
severity = "p3"
size = "S"
subsystem = ["roko-std/tools"]
created = 2026-12-09
updated = 2026-12-09
source = "work/refactor-safety (RB2) while fixing bug-b9c232"
anchors = ["crates/roko-std/src/tool/builtin/grep.rs::search"]
links = { depends_on = [], blocks = [], related = ["bug-b9c232"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn grep_skips_a_symlink_out_of_the_worktree' crates/roko-std/tests/builtin_handlers.rs && cargo test -p roko-std --test builtin_handlers grep_skips_a_symlink_out_of_the_worktree"
+++

## Problem

roko-std's `grep` walks the tree with `read_dir` and reads every regular-looking entry with `std::fs::read`, which
follows symlinks. `DirEntry::metadata` does not follow links, so a symlinked directory is skipped, but a symlink to a
file outside the worktree (`notes -> ~/.ssh/id_rsa`) is read and its matching lines are printed. Key files are still
skipped (`refuse_key_file` judges the resolved form), so provider keys stay out.

## Why it matters

The file tools judge a path argument by where it resolves (bug-b9c232); grep's per-file reads skip that check.
Defense in depth only: `bash` has no path confinement at the policy layer (gap-8f8544), so it widens nothing an
in-process agent with bash can already do.

## Where

`crates/roko-std/src/tool/builtin/grep.rs::search`.

## Current state

Open.

## Plan

In `search`, for an entry whose `file_type()` is a symlink, resolve it with `sandbox::resolve_path` and skip it unless
`within(worktree)` holds; add `grep_skips_a_symlink_out_of_the_worktree` to `crates/roko-std/tests/builtin_handlers.rs`.

## Done when

The verify passes: a link to a file outside the worktree contributes no lines.

## Notes

roko-acp's grep runs `rg`, which does not follow links by default.
