+++
id = "gap-4f26d6"
kind = "gap"
title = "tools/ keeps four one-off scripts with no caller: two diverged mori-parity-check entry points with verify.py, mori-paths-rewrite.sh, and run-status-quo-remediation.sh, which drives a July checklist with 30 parallel codex agents by default"
status = "done"
triage = "verified"
severity = "p3"
goal = "release"
size = "S"
subsystem = ["tools"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "9f98c3fed"
source = "refactor round 2026-12-09, worker NB1 (repo audit REPO-23)"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/repo.md#REPO-23"
anchors = ["tools/"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -z \"$(git ls-files tools/mori-parity-check.sh tools/mori-parity-check tools/mori-paths-rewrite.sh tools/run-status-quo-remediation.sh)\" && test -n \"$(git ls-files tools/work.py)\""

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:39:41Z"
commit = "9f98c3fed"
forced = false
evidence = "9f98c3fed: git rm of tools/mori-parity-check.sh, tools/mori-parity-check/ (mori-parity-check.sh, verify.py, README.md), tools/mori-paths-rewrite.sh and tools/run-status-quo-remediation.sh (30 parallel codex agents by default); rg -F finds no caller outside tmp, work, docs/v1 and the files themselves. tools/coverage.sh, scripts/coverage.sh and scripts/demo-knowledge-feedback.sh stay (task-runner cleanup; IMPLEMENTATION_ORDER.md describes the last). The verify fails at f042f6fac and passes at 9f98c3fed."
+++

## Problem

Four one-off tools sit in `tools/` with no caller:

- `tools/mori-parity-check.sh` and `tools/mori-parity-check/` (`mori-parity-check.sh`, `verify.py`,
  `README.md`; 2026-04-17): regenerate an untracked `tmp/mori-parity-verified.md` from the read-only
  `bardo-backup/` checklist. The two entry scripts differ.
- `tools/mori-paths-rewrite.sh`: rewrites paths inside that checklist.
- `tools/run-status-quo-remediation.sh` (`9d5290e31`, 2026-07-15): drives the July status-quo checklist
  (`tmp/status-quo/MASTER-EXECUTION-CHECKLIST.md`) with up to 30 parallel codex agents by default
  (`ROKO_MAX_AGENTS:-30`).

On 2026-12-09, `rg -F` for each name outside `tmp/`, `work/`, `docs/v1/` and the files themselves
found nothing (hidden files, `.claude/` skills included).

## Why it matters

`tools/` holds the work-graph and CI tooling that matters; dead one-offs hide it. The remediation
script is also a hazard to run: 30 agents at once is the load that once panicked this machine's kernel.

## Where

`tools/`.

## Current state

Deleted on branch `work/refactor-ci` (refactor round 2026-12-09, worker NB1).

## Plan

`git rm` the four entries; git history keeps them.

## Done when

None of them is tracked, and the verify command passes.

## Notes

The repo audit's REPO-23 also named `tools/coverage.sh` (no caller) and `scripts/demo-knowledge-feedback.sh`.
Both stay here: which local coverage script to keep is the task-runner cleanup's call (REPO-06, REPO-07;
`make coverage` runs `scripts/coverage.sh`), and `plans/_meta/IMPLEMENTATION_ORDER.md` describes what
`demo-knowledge-feedback.sh` does today.
