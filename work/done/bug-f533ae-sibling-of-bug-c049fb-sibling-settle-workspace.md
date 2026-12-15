+++
id = "bug-f533ae"
kind = "bug"
title = "sibling of bug-c049fb: `sibling_settle::workspace_path` strips the workdir prefix without canonicalizing, so absolute error paths (rustc/tsc print canonical `/private/var/...`) never match a sibling's files"
status = "done"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-cli/graph_task_dispatch"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "4f5506a9e"
source = "audit engine ENG-07 (refactor round 2026-12-09)"
discovered_from = "tmp/refactor-2026-12-09/audit/engine.md"
anchors = ["crates/roko-cli/src/graph_task_dispatch/sibling_settle.rs::workspace_path"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["bug-c049fb"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn locates_a_canonical_path_through_a_symlink' crates/roko-cli/src/graph_task_dispatch/sibling_settle.rs && cargo test -p roko-cli --lib graph_task_dispatch::sibling_settle"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T15:11:07Z"
commit = "8b2988e12"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:25:46Z"
forced = false
evidence = "Already fixed by 8b2988e12 (bug-c049fb, 2026-12-09): sibling_settle::workspace_path reads a printed path through relative_to, which compares it as given, then with the root canonical, then both canonical, so an absolute error path printed in canonical form under a symlinked working tree is found in the tree. locates_a_canonical_path_through_a_symlink pins it (red first at e440a3d02). Checked 2026-12-15 on work/r2-engine: rcargo test -p roko-cli --lib graph_task_dispatch::sibling_settle passes (21 tests, in the run after 4f5506a9e moved relative_to to roko_gate::tool_output, which sibling_settle and rust_checks now share); the verify now names that test."
+++

## Problem

`let raw = Path::new(raw.strip_prefix("file://").unwrap_or(raw)); lexical(raw.strip_prefix(workdir).unwrap_or(raw))` — same shape as rust_checks.rs:303 (`path.strip_prefix(root.as_ref()).unwrap_or(path)`), the bug-c049fb defect.

## Why it matters

"blame the sibling" (a verify failure located in a file another task is editing is re-run once that sibling settles) silently stops working when the worktree sits under a symlinked dir (macOS `/var` -> `/private/var`, or any symlinked workspace) and the tool prints absolute paths; the task burns a retry on its sibling's error. Engine audit ENG-07 (`tmp/refactor-2026-12-09/audit/engine.md`).

## Where

crates/roko-cli/src/graph_task_dispatch/sibling_settle.rs:596-601 (called at :493)

## Current state

Fixed by 8b2988e12 (bug-c049fb's commit, 2026-12-09): `workspace_path` reads a path through `relative_to`, which
compares it as given, then with the root canonical, then both canonical; `locates_a_canonical_path_through_a_symlink`
(red first at e440a3d02) pins it. find-03b24a later moved `relative_to` to roko-gate's `tool_output`, which
sibling_settle and rust_checks both call. The verify reads that test, not the word `canonicalize`, which after the
move only the test itself contains (checked 2026-12-15, R2-4).

## Plan

one helper (put it in the ENG-06 module, or `roko_fs`) `fn relative_to(workdir, raw) -> Option<PathBuf>`: try the raw prefix, then `workdir.canonicalize()` as prefix, then canonicalize `raw` when it exists. Use it in both sibling_settle.rs:600 and rust_checks.rs:303 (fixing bug-c049fb by the same change).

## Done when

The verify passes. The audit's check: run `a_verify_failure_left_in_a_sibling_file_blames_the_sibling` (verification.rs:3009) and `rust_task_checks_refuse_an_unformatted_change` with `TMPDIR=/var/folders/.../T/x` (a non-canonical path); add a unit test feeding `--> /private<workdir>/src/lib.rs:1:1` with workdir `/var/...`.

## Notes

Risk: none known.. Existing: bug-c049fb (the fmt instance; fix both together)        reverses: none.
