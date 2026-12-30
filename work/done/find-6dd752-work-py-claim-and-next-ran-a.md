+++
id = "find-6dd752"
kind = "finding"
title = "work.py claim and next ran a full git status in every worktree (263 here) to learn about a few files: 11 s of a 12 s claim"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["tools/work"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "0d219fdf5"
source = "audit performance PERF-01 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/performance.md#PERF-01"
anchors = ["tools/work.py::WorktreeScan", "tools/work.py::scan_pathspec", "tools/work.py::pick_next", "tools/test_work.py::TestWorktreeBusy"]
lane = "tracker"
parent = "spec-1e1b45"
links = { depends_on = [], blocks = [], related = ["gap-d1f787", "bug-54880c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "python3 -m unittest tools.test_work.TestWorktreeBusy.test_an_entry_above_an_anchored_path_holds_its_item_back tools.test_work.TestWorktreeBusy.test_a_scan_scoped_to_paths_names_what_a_full_scan_names_near_them tools.test_work.TestWorktreeBusy.test_next_asks_the_worktrees_only_about_the_candidates_it_reaches"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:07:19Z"
commit = "0d219fdf5"
forced = false
evidence = "0d219fdf5: WorktreeScan (tools/work.py) asks each worktree git status only about the paths a caller tests and keeps what it found; next asks about the candidates its loop reaches, max(SCAN_AHEAD 16, 4 x --n) at a time, claim about the claimed items footprints. scan_pathspec puts the shallowest directory above a path that is not plain (a tree in the worktree HEAD, from one cat-file batch, and a directory or nothing on its disk) in the path place; every item holds a file from HEAD, and a staged deletion in the answer sends that worktree a full status, so the answer is the full scan one. Tests: test_an_entry_above_an_anchored_path_holds_its_item_back (characterization, green on main work.py too), test_a_scan_scoped_to_paths_names_what_a_full_scan_names_near_them, test_next_asks_the_worktrees_only_about_the_candidates_it_reaches; knocking out any one part, or the plain pathspec, fails one. Real repo, read-only, main work.py against this one: 402 of 402 candidate paths have the same busy files near them, pick_next n 1, 4, 8, 16 identical; next --n 4 went from 12.3-13.3 s to 3.7-4.7 s at load averages 35-90. python3 -m unittest discover -s tools: 160 OK."
+++

## Problem

`work.py claim` and `next` hold back items whose files another worktree is changing (gap-d1f787). To learn that, they
ran a full `git status` in every worktree of the repo (263 here), though `overlaps()` only ever asks about the paths
of the items being tested: 11 s of a 12 s claim, and the same on every `next`, `/work-next` and `/work-batch`.
Each full status stats every tracked file and walks the untracked tree with fsmonitor off (bug-54880c), so the cost
grows with worktrees times repo size, whatever the item touches.

## Why it matters

Every pick and claim of the work graph paid it, and more so with each worktree a round leaves behind. It is also
what `claim` held the claims lock through (PERF-02).

## Where

- `tools/work.py::WorktreeScan`, `scan_pathspec`, `worktree_files`, `head_paths`: the scan, now scoped.
- `tools/work.py::pick_next`: asks about the candidates it reaches, a batch at a time (`SCAN_AHEAD`).
- `tools/work.py::cmd_claim`: asks about the claimed items' footprints.

## Current state

Fixed on branch work/r4-workpy-perf. The audit's proposal (the footprints as a pathspec, `-uall`) changes answers:
given a path below an untracked directory, git looks inside it and names only what matches, while a full status
names the directory itself (`newdir/`), which `overlaps()` reads as covering every path under it; an anchored path a
worktree has not created yet then looks free. `git status` also takes no `--pathspec-from-file`, and each pathspec
item slows it down (all ~400 candidate paths at once cost more than no pathspec).

## Plan

Done: ask each worktree only about the paths a caller will test, with a pathspec that names at, under and above each
path exactly what a full status names there. A directory above a path stands in for it, whole, unless it is plain:
a tree in the worktree's HEAD (one `git cat-file --batch-check` here for all worktrees) and a directory on its disk
or nothing. Plain needs the index too; the one way it can differ unseen is a directory whose files the index has all
dropped, and then every HEAD file under it is a staged deletion, so each pathspec item holds a file from HEAD (an
item HEAD lacks gives way to its directory) and a staged deletion in the answer sends that worktree a full status.
Paths git cannot be asked about (`../x`, which makes git refuse the whole call) go through their deepest valid
directory or not at all. Committed branch changes still come from one unscoped diff per unmerged worktree. `next`
asks about `max(SCAN_AHEAD, 4 × --n)` candidates at a time, and again only when its loop gets past them.

## Done when

- The `[[verify]]` tests pass: the same items held back, naming the same entry (untracked directory, directory the
  index dropped, a file where the trunk has a directory, a HEAD file with a directory staged), and a scan scoped to
  paths names what a full scan names near each of them, path by path and all at once.
- On the real repo, `next` gives the same answer as before, faster.

## Notes

Discovered by the round 4 performance audit (PERF-01). Related: PERF-02 (the claims lock), PERF-03 (the item index).
