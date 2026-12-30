+++
id = "spec-c3abc8"
kind = "spec"
title = "Backlog Phase 7 — M4 random deep audits (S05)"
status = "open"
triage = "verified"
severity = "p2"
goal = "cybernetic"
subsystem = ["unknown"]
created = 2026-10-02
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "tmp/backlog/2026-10-02-complete-and-wire/PACKAGES.md"
anchors = []
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "python3 tools/work.py list --parent spec-c3abc8 --status open | grep -qx '0 items'"
+++

## Problem

Phase 7: M4 random deep audits (S05): 8 work packages from the backlog `tmp/backlog/2026-10-02-complete-and-wire/` (its `README.md`, `00-INDEX.md` and `PACKAGES.md`).

## Why it matters

The backlog's order is safe runs, then honest measurement, then the golden-path proof, then the cybernetic loops (S02, M2, M3, M4, M1), then domains, cleanup and deploy, with the papers alongside.

## Where

- PK53: M4 deep audits: Both LLM judges read a list number, a scale echo or a 0–10 score as their 0–1 score (+3 more)
- PK54: M4 deep audits: Python: B1 hidden suites written from the spec by another model family, and validated…
- PK55: M4 deep audits: Python: the gold-task planter and a per-check sensitivity and specificity report (S05…
- PK56: M4 deep audits: First slice: audit at least 60 recorded cheap-arm passes and publish the replay report…
- PK57: Specs a cheap model can execute: H3 pilot: 10 instances under the locked pre-registration (+2 more)
- PK58: M4 deep audits: roko-core: resolve the audit vault outside every workdir, and define the shared audit… (+9 more)
- PK59: M4 deep audits: Audit worktree and the A2 clean re-run, off the critical path (S05 task 8, part 1) (+8 more)
- PK60: M4 deep audits: Window close: per-stratum estimates of false greens, gaming and weak oracles, and the… (+4 more)

## Current state

Filed 2026-10-02 by the coordinator.

## Plan

Work the packages through `/work-batch`, following `BUILD-RULES.md`.

## Done when

Every package of this phase is done.

## Notes

- Held tasks and deferred decisions are not filed; see the backlog folder.

Checked 2026-10-27: 3 of 8 packages remain open: PK54 (gap-3d37e8, Python B1 hidden-suite validation), PK56 (gap-fd96c8, first-slice audit of >=60 cheap-arm passes), PK57 (gap-4a5109, H3 pilot under locked pre-registration).

Checked 2026-12-22 at 0fce7fe60: unchanged since 2026-10-27. PK54 (gap-3d37e8) and PK56 (gap-fd96c8) are open with no hold; PK57 (gap-4a5109) is held on Will's deferred decision 3346. The other 5 packages are closed.
