+++
id = "bug-6c84f4"
kind = "bug"
title = "Setting a checkpoint aside or putting it back renames its files one at a time, unsynced: a crash between two renames splits the manifest from its Activity log, and roko resume <run> can no longer bring the run back"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/graph_checkpoint"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "a25423489"
source = "audit durability DUR-11 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/durability.md#DUR-11"
anchors = ["crates/roko-cli/src/graph_checkpoint/set_aside.rs::archive_checkpoint_files", "crates/roko-cli/src/graph_checkpoint/set_aside.rs::put_back_checkpoint", "crates/roko-cli/src/graph_checkpoint/resume.rs::create_fresh_checkpoint"]
links = { depends_on = [], blocks = [], related = ["bug-cbdb6b", "bug-4026d8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn finish_pending_move' crates/roko-cli/src/graph_checkpoint/set_aside.rs && grep -rqw 'fn a_set_aside_a_crash_cut_short_is_finished_and_the_run_comes_back' crates/roko-cli/src/ && grep -rqw 'fn a_put_back_a_crash_cut_short_is_finished_and_resumes' crates/roko-cli/src/ && grep -rqw 'fn a_fresh_checkpoint_refuses_to_truncate_a_log_left_in_place' crates/roko-cli/src/ && cargo test -p roko-cli --lib -- graph_checkpoint::tests::a_set_aside_a_crash_cut_short_is_finished_and_the_run_comes_back graph_checkpoint::tests::a_put_back_a_crash_cut_short_is_finished_and_resumes graph_checkpoint::tests::a_fresh_checkpoint_refuses_to_truncate_a_log_left_in_place"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T13:58:44Z"
commit = "a25423489"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "a25423489: every move of a checkpoint (set aside, put back) records its stamp and direction in checkpoint.json.moving (atomic, synced) before its first rename, refuses before anything moves when a new name is taken, renames the log and ledger first and the manifest last, syncs the directory and removes the record; prepare_graph_checkpoint_for_run, restore_set_aside_checkpoint and every move first finish a recorded move under the same stamp (finish_pending_move in crates/roko-cli/src/graph_checkpoint/set_aside.rs), and create_fresh_checkpoint refuses to truncate a non-empty Activity log that was not set aside. The set-aside layout and every reader of .bak. names are unchanged (renaming the directory once was ruled out: readers find set-aside checkpoints beside the live ones). Red first on main production code: a_set_aside_a_crash_cut_short_is_finished_and_the_run_comes_back and a_put_back_a_crash_cut_short_is_finished_and_resumes failed (found Graph Activity log or cost ledger without its manifest) and a_fresh_checkpoint_refuses_to_truncate_a_log_left_in_place failed (the log was truncated); all three pass on a25423489, with the existing set-aside and restore tests (bug-cbdb6b) among the 407 roko-cli lib tests matching graph_checkpoint, graph_execution, effects and resume. Clippy -D warnings and nightly fmt clean."
+++

## Problem

Setting a checkpoint aside renamed its files one at a time, with no directory sync:
`graph_checkpoint/set_aside.rs::archive_checkpoint_files` renamed the manifest, then the Activity log, then the old
cost ledger, and `put_back_checkpoint` did the same the other way. A process killed between two renames left the
files split: `checkpoint.json.bak.<ms>` beside a live `activities.jsonl`. The next start then either refused ("found
Graph Activity log ... without its manifest") or, with `--fresh`, set the log aside under a different stamp, so
`roko resume <run>` put back a manifest whose committed records were gone and refused it: the run's passed tasks
were lost to a manual rename. A crash during a put-back (`roko resume <run>`) left the same split the other way, and
a put-back that met a taken name part way through left it split too.

## Why it matters

Goal core. Setting a checkpoint aside instead of deleting it is what makes `--fresh` and `roko resume <run>` safe
(bug-cbdb6b); a split loses that. The window is short (microseconds), but a kill or power loss there costs every
passed task of the run.

## Where

- `crates/roko-cli/src/graph_checkpoint/set_aside.rs` (`archive_checkpoint_files`, `put_back_checkpoint`,
  `restore_set_aside_checkpoint`).
- `crates/roko-cli/src/graph_checkpoint/resume.rs` (`prepare_graph_checkpoint_for_run`, and
  `create_fresh_checkpoint`, which opens the log with `ActivityRecorder::create_fresh`, a truncating open).

## Current state

Found by the round-3 durability audit (DUR-11), re-checked against 552af8dad. Renaming the checkpoint's directory
once is not an option: set-aside checkpoints are found by their `<file>.bak.<ms>` names beside the live ones
(`set_aside_checkpoints`, `plan_of_run`, `latest_archive_ms`, the status views, serve's retention sweep), and a
checkpoint given as `--resume-plan <name>.json` shares its directory with other files.

## Plan

Record intent first:

1. Every move of a checkpoint's files (set aside, put back) writes its record, `checkpoint.json.moving` beside the
   manifest (`{stamp, direction}`), atomically and synced, before the first rename; it refuses before writing
   anything when a new name is taken; it renames the log and ledger first and the manifest last, syncs the
   directory, then removes the record.
2. Whatever acts on the checkpoint next (a run preparing it, another move, a restore) first finishes a recorded move
   with the same stamp (`finish_pending_move`), so the files always travel together.
3. `create_fresh_checkpoint` refuses to truncate a non-empty Activity log that was not set aside, instead of losing
   its records to a logic slip.

## Done when

A set-aside or put-back cut short by a crash is finished by the next run with the files under one stamp,
`roko resume <run>` brings the run back with its passed tasks, and a fresh start never truncates a log left in
place. The `[[verify]]` runs those tests (red first: the next run refused the split checkpoint).

## Notes

The set-aside layout is unchanged; only the `.moving` record is new, and no reader of `.bak.` names matches it.
