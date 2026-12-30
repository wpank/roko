+++
id = "bug-118d35"
kind = "bug"
title = "A try's same-size rewrite within the checkout's timestamp tick reads as unchanged on Linux"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-std/tools", "roko-cli/graph_task_dispatch"]
created = 2026-12-18
updated = 2026-12-22
last_verified = 2026-12-18
last_verified_rev = "a7d133868"
source = "CI run 50281447883 (PR #91, Test + Clippy, job 155088503982, ubuntu-26.04): roko-cli plan_runner test a_failure_across_two_tasks_goes_back_as_one_try_at_both_files settled already_satisfied"
discovered_from = "worker r2-snapshot-mtime (refactor round 2, 2026-12-18)"
anchors = ["crates/roko-std/src/tool/builtin/checkout_tree.rs::snapshot_tree", "crates/roko-cli/src/graph_task_dispatch/diff_snapshot.rs::attempt_diff"]
links = { depends_on = [], blocks = [], related = ["bug-fc05a3", "gap-56f761", "gap-fefdf5"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'fn copy_index' crates/roko-std/src/tool/builtin/checkout_tree.rs && grep -rqw 'fn a_racily_clean_rewrite_is_in_the_snapshot' crates/roko-std/src && cargo test -p roko-std --lib a_racily_clean_rewrite_is_in_the_snapshot"

[closed]
at = 2026-12-18
at_ts = "2026-12-18T13:13:57Z"
commit = "a7d133868"
forced = false
evidence = "a7d133868: roko-std checkout_tree::snapshot_tree copies the index through copy_index, which stamps the scratch copy with the index file mtime (read before the copy), so the copy racy-git check is the real index one; doc comment says why. Red first: a_racily_clean_rewrite_is_in_the_snapshot failed on the old code on Linux (Docker rust:1.96.1-slim, kernel 6.8, ext4, git 2.47.3; snapshot held bone), passes with the fix (roko-std lib 224/224 there). macOS cannot show it red: std::fs::copy keeps the time through fclonefileat and through its fcopyfile COPYFILE_ALL fallback, also on an HFS+ RAM disk. Checks: rcargo test -p roko-std (lib 224, integration 40/17/14, doc 4) pass; roko-cli --lib graph_task_dispatch + graph_execution::plan_runner 623 pass (1 ignored) incl. a_failure_across_two_tasks_goes_back_as_one_try_at_both_files; clippy -p roko-std -D warnings clean; nightly fmt clean."
+++

## Problem

On Linux, a try that rewrites tracked files moments after its worktree is checked out can read as having
changed nothing. PR #91's CI (run 50281447883, Test + Clippy, job 155088503982, ubuntu-26.04) failed roko-cli's
`graph_execution::plan_runner::tests::a_failure_across_two_tasks_goes_back_as_one_try_at_both_files` in its
worktree-per-task mode:

```
assertion `left == right` failed: worktree per task: true
  left: ["passed", "already_satisfied"]
 right: ["passed", "passed"]      (plan_runner.rs:10422)
```

The hand-back try's fake agent rewrites `look.txt` and `status.txt` from `bone\n` to `rose\n`: the same size,
written in place (same inode), right after the try's fresh worktree is checked out. The pre-verify screen diffs
the try's tree against its base, and the snapshot of the tree still held `bone`. The screen therefore saw no
change (`no_changes_red_flag`). The verify steps passed on what was on disk, so `settle_unchanged_tree` settled
the try `already_satisfied`. The test passes on macOS (65 runs, 8 at once, with CPU burners).

## Why it matters

The screen's diff is how roko judges what a try did. A try whose real change is missed is reported
`already_satisfied` (no learning success, and the hand-back reads wrong) when its checks pass. When they fail, it
is rejected as `pre_verify:no_changes` and told it changed nothing. The same snapshot records the tree a try's
checks judged (`run_checks`, gap-56f761) and the best try's tree that gets put back (gap-fefdf5). CI on Linux
flakes on it.

## Where

- `crates/roko-std/src/tool/builtin/checkout_tree.rs::snapshot_tree`: copies the checkout's index (`git rev-parse
  --git-path index`) to a scratch file, then runs `git add --all` and `git write-tree` against the copy, so the
  repository's own index is never touched.
- Callers: `crates/roko-cli/src/graph_task_dispatch/diff_snapshot.rs` (`record_diff_base`, `attempt_diff`),
  `best_try.rs`, `verification.rs`, and roko-std's `task_checks.rs::run_checks`.

## Current state

Cause, checked on 2026-12-18:

- Git compares a file's stat data (mtime, ctime, size, inode) with its index entry's. The git builds checked here
  compare the times to the whole second: Apple's 2.39.5, Debian trixie's 2.47.3, and the git-core PPA's 2.56.1 on
  Ubuntu 26.04, which is CI's. None is built with `USE_NSEC`. So a same-size, in-place rewrite in the second the
  entry was recorded looks unchanged by stat. Linux 7.0's multigrain timestamps give the rewrite new nanoseconds,
  but git does not read them.
- Git guards against that through the index file's own time. An entry no older than the index file is "racily
  clean", and git rehashes its file (git's `Documentation/technical/racy-git.txt`). A checkout writes its files and
  its index in the same second, so the real index protects them.
- `snapshot_tree` copied the index with `tokio::fs::copy`, which is `std::fs::copy`. On Linux the copy is a new file
  with a fresh mtime. When the snapshot runs in a later second than the checkout, the entries look older than the
  copy, and git trusts their stat data and keeps the old blobs. The CI failure fits this: the try rewrote both files
  moments after its checkout, so a snapshot in a later second kept both old blobs. On Linux in Docker (kernel 6.8,
  ext4, git 2.47.3), the roko-std test below fails on the old code with `bone` in the snapshot.
- On macOS `std::fs::copy` keeps the source's times, both through `fclonefileat` on APFS and through the
  `fcopyfile(COPYFILE_ALL)` fallback elsewhere, whose `COPYFILE_STAT` sets them. So the copy's racy check is the
  real index's, and the race does not happen there, even on an HFS+ disk.
- Git-level repro (macOS and Linux, `core.trustctime=false`): an index entry and the index file both at time T;
  rewrite the file in place to the same size and set its mtime back to T. `git add -A` against a copy with a fresh
  mtime keeps the old blob; against a copy that keeps T, it stages the new one.

## Plan

Have `snapshot_tree` stamp its scratch copy with the index's own modification time, read before the copy. Then
the copy's racy check is exactly the real index's. Add a roko-std test that builds the racy precondition, checks
that a later-stamped copy keeps the stale blob, and expects `snapshot_tree` to see the rewrite.

No other index copy exists. `best_try::restore_tree` and `acceptance::attempt_review_diff` build their scratch
index from `git read-tree`, whose entries carry no stat data, so git rehashes every file they add or check out.
The acceptance commit and the chat and dashboard reads use the checkout's real index, whose time is genuine.

## Done when

The verify passes. On Linux, `a_racily_clean_rewrite_is_in_the_snapshot` fails without the fix and passes with it.

## Notes

On macOS the cargo part of the verify passes without the fix too (`std::fs::copy` keeps the time there), so the
static part checks for the copy that stamps the time (`copy_index`).

2026-12-22, first occurrence (FLK-03 of the round-3 flakiness audit): CI showed this symptom a month before run
50281447883. Run 44574043691, attempt 2 (2026-11-19, PR #89's Test + Clippy, job 135775203214, commit e7bc638e10),
failed `graph_execution::plan_runner::tests::a_failed_plan_check_goes_back_to_the_task_whose_file_it_names` at
plan_runner.rs:11670: `worktree: T1 ran once, and once more for the hand-back`, `left: ["passed",
"already_satisfied"]`. bug-b589fe, closed that day, diagnosed the same test's other failures (line 11662, a missed
completion event). This one went unrecorded, and the next runs passed with no fix. `work/ci-failures.jsonl` now holds
it, and `python3 tools/ci_failures.py` lists such failures after a red run.
