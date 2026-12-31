+++
id = "bug-282b00"
kind = "bug"
title = "A tree snapshot fails when any file the work tree does not ignore vanishes while git add reads the tree, as a sibling task's sed -i or an editor's temporary file does in a shared tree"
status = "open"
triage = "unverified"
severity = "p3"
goal = "golden-path"
size = "S"
subsystem = ["roko-std/checkout-tree"]
created = 2026-12-30
updated = 2026-12-30
source = "found while fixing bug-5c77d6 (round 4 wave 3, work/r4-flake-logs, 2026-12-30)"
discovered_from = "item:bug-5c77d6"
anchors = ["crates/roko-std/src/tool/builtin/checkout_tree.rs::snapshot_tree"]
links = { depends_on = [], blocks = [], related = ["bug-5c77d6", "bug-118d35"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_file_that_vanishes_mid_snapshot_does_not_fail_it' crates/roko-std/src/tool/builtin/checkout_tree.rs && cargo test -p roko-std --lib a_file_that_vanishes_mid_snapshot_does_not_fail_it"
+++

## Problem

`roko_std::tool::builtin::checkout_tree::snapshot_tree` hashes the work tree with `git add --all` into a scratch index,
and `git add` dies (`fatal: unable to stat '<path>'`) on any file it listed that is gone before it stats it. bug-5c77d6
took roko's own `.roko/` out of the snapshot, which removed roko's own writes from that race, but any other writer in
the tree can still fail it: in a shared working tree (`[runner] worktree_per_task = false`), a sibling task's agent
editing with `sed -i` (a temporary file beside the target, then a rename), an editor's swap file, or a check that
writes and removes a file the tree does not ignore (`.pytest_cache`, coverage files).

Reproduce: the shape of bug-5c77d6's `a_snapshot_leaves_roko_state_out`, with the unstat-able file under `build/`
instead of `.roko/`: the snapshot is `None`.

## Why it matters

A failed snapshot costs the attempt the pre-verify screen's diff checks, its changed files (a red base's own failure
judged `Unverified`, as in bug-5c77d6), the hand-back's changed-nothing count, the audit's trees and a best-try
restore. Shared-tree runs with parallel tasks are where it bites.

## Where

`crates/roko-std/src/tool/builtin/checkout_tree.rs::snapshot_tree` and its `git` helper.

## Current state

Found while fixing bug-5c77d6 (round 4 wave 3, work/r4-flake-logs, 2026-12-30). `git add --ignore-errors` does not
help: a vanished path is a `die`, not an error it skips. A file that shrinks while git reads it is an error
(`short read`) that `--ignore-errors` would skip.

## Plan

Options:
1. Retry the snapshot a bounded number of times when `git add` fails, since the file that vanished is gone on the
   next pass (simple; a busy tree may need several tries).
2. Snapshot from a list git makes once (`git ls-files -z --cached --others --exclude-standard`), hashing each path
   that still exists (`git update-index --add --remove -z --stdin`), so a path that vanished drops out instead of
   failing the whole snapshot; check first how `update-index` treats a path that is in neither the index nor the
   tree by the time it reads it.

## Done when

A file that vanishes during a snapshot does not fail it, and the `[[verify]]` passes.
