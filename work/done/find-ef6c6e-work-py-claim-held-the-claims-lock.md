+++
id = "find-ef6c6e"
kind = "finding"
title = "work.py claim held the claims lock through its whole worktree scan, so parallel claims, renewals and releases queued behind it"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["tools/work"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "0d219fdf5"
source = "audit performance PERF-02 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/performance.md#PERF-02"
anchors = ["tools/work.py::cmd_claim", "tools/test_work.py::TestClaims"]
lane = "tracker"
parent = "spec-1e1b45"
links = { depends_on = [], blocks = [], related = ["find-6dd752"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "python3 -m unittest tools.test_work.TestClaims.test_claims_scan_the_worktrees_before_they_take_the_claims_lock"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:07:29Z"
commit = "0d219fdf5"
forced = false
evidence = "0d219fdf5: cmd_claim (tools/work.py) runs the worktree scan before claims_lock(); under the lock it loads the claims as they are then, checks each item against the live claims, open dependencies and the scan, and creates the claim file with O_EXCL, so two claimers still cannot both hold overlapping items; --renew scans nothing. test_claims_scan_the_worktrees_before_they_take_the_claims_lock: two claimers of overlapping items both run git status while a third session holds the lock, then exactly one gets its claim and the other is refused for the overlap; red on main work.py (no git status ran under the held lock), green now. Claim scan on the real repo, read-only: 12.8-13.3 s before, all under the lock, 3.4-4.2 s now, before it, at load averages 35-90. python3 -m unittest discover -s tools: 160 OK."
+++

## Problem

`work.py claim` ran its worktree scan inside `claims_lock()`, the lock every `claim`, `claim --renew` and `release`
takes. Two sessions claiming at once waited one scan each in turn (11 s each before PERF-01), and a renewal or a
release, which scans nothing, waited behind someone else's scan.

## Why it matters

`/work-batch` and parallel `/work-next` sessions claim at the same moment; the lock serialized them for nothing: it
never kept the scan's answer current, since a worktree may start changing a file the moment its git status ends.

## Where

`tools/work.py::cmd_claim`: the scan, the claims lock, and the checks under it.

## Current state

Fixed on branch work/r4-workpy-perf.

## Plan

Done: `cmd_claim` scans the worktrees (for the requested items' footprints, PERF-01) before it takes the lock. Under
the lock it loads the claims as they are then and checks each item against the live claims, its open dependencies
and the scan, and creates the claim file with O_EXCL, so two claimers still cannot both hold overlapping items.
`--renew` scans nothing.

## Done when

The `[[verify]]` test passes: two claimers of overlapping items both run their git status while a third session
holds the claims lock, and once it is released exactly one of them gets its claim; the other is refused because its
files overlap.

## Notes

Discovered by the round 4 performance audit (PERF-02). Depends on nothing; PERF-01 made the scan itself short.
