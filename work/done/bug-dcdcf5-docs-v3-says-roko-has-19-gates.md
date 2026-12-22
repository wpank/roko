+++
id = "bug-dcdcf5"
kind = "bug"
title = "docs/v3 says roko has 19 gates in 36 files (home page, crate tables, 07-GATES.md); nine gates were deleted on 2026-12-10"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "c93d21880"
source = "found during bug-3413ba (RE6, refactor round 2026-12-09)"
discovered_from = "bug-3413ba"
anchors = ["docs/v3/index.md", "docs/v3/07-GATES.md", "docs/v3/00-INDEX.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["bug-3413ba"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! git grep -q -i -E -e '19 gates|19-gate' -- docs/v3"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T13:04:03Z"
commit = "c93d21880"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:25:57Z"
forced = false
evidence = "c93d21880: every 19-gates count in docs/v3 (36 files, two VitePress components, the home page) says what is true without a number and points at roko-gate's README map; 07-GATES.md's banner, sources table and section 2 list only gates that exist, with GateComposition modes for the deleted wrappers and sections 7 and 14 marked not implemented; gate-implementations-19.md is gate-implementations.md with the same fixes. The verify (no 19 gates or 19-gate in docs/v3), check_markdown_links.py, the Docs Lint steps and the sidebar file check pass. CLAUDE.md's roko-gate row already had no count. The other depth pages naming deleted gate modules are filed as gap-068a5d"
+++

## Problem

36 `docs/v3` files say roko has 19 gates ("19 gates", "19-Gate Pipeline", "19 gate rung implementations"), among
them the site's home page (`docs/v3/index.md`), `00-INDEX.md`'s crate table, `04-EXECUTION.md`'s crate table,
`07-GATES.md` and the newcomer pages. Nine gates with no caller were deleted on 2026-12-10 (find-c9245c, merged in
`e8c1c0339`), and roko-gate now documents which gates run where. CLAUDE.md's key-crates row ("19 gates, 7-rung
pipeline") has the same count.

## Why it matters

Goal `tooling`: `docs/v3` is the canonical tree; the gate count is on its home page. Counts rot, which is why the
docs rules say to name the file or command instead.

## Where

`git grep -n -i -E '19 gates|19-gate' -- docs/v3` lists the lines; the code facts are in `crates/roko-gate/src/`
(its module docs say which gates run where) and `crates/roko-cli/src/graph_task_dispatch/verification.rs`.

## Current state

Found while sweeping `docs/v3` for the round's removals (bug-3413ba), which left gate counts alone.

## Plan

Replace each count with what is true without a number ("the gates", "the gate ladder"), or name the gates that
plan runs use, citing roko-gate's module docs; fix `07-GATES.md`'s gate list against the code.

## Done when

The `[[verify]]` passes and the Docs Lint steps still pass.

## Notes

CLAUDE.md is the lead's file: its key-crates row needs the same change.
