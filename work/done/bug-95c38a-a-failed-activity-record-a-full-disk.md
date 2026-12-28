+++
id = "bug-95c38a"
kind = "bug"
title = "A failed Activity record (a full disk) leaves bytes that the next record's commit does not count, so the resume refuses the checkpoint and every passed task is lost to --fresh"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-graph/replay"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "a25423489"
source = "audit durability DUR-02 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/durability.md#DUR-02"
anchors = ["crates/roko-graph/src/replay.rs::ActivityRecorder", "crates/roko-cli/src/graph_checkpoint/commit.rs::commit_record", "crates/roko-cli/src/graph_checkpoint/resume.rs::select_generation"]
links = { depends_on = [], blocks = [], related = ["gap-dc1d16", "bug-4026d8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn cut_back' crates/roko-graph/src/replay.rs && ! grep -qE 'BufWriter(<|::new)' crates/roko-graph/src/replay.rs && grep -rqw 'fn a_failed_record_leaves_no_bytes_behind' crates/roko-graph/src/ && grep -rqw 'fn a_failed_activity_record_keeps_the_checkpoint_resumable' crates/roko-cli/src/ && cargo test -p roko-graph --lib replay::tests::a_failed_record_leaves_no_bytes_behind && cargo test -p roko-cli --lib graph_checkpoint::tests::a_failed_activity_record_keeps_the_checkpoint_resumable"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T13:58:37Z"
commit = "a25423489"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "a25423489: ActivityRecorder (crates/roko-graph/src/replay.rs) appends each record with one write_all on a File opened for appending instead of through a BufWriter, syncs it, and on a failed write or sync cuts the log back to its last synced length (set_len, sync_all) before returning the error, retrying the cut before the next record if it failed. The committed prefix stays exactly the records whose writes succeeded, so the resume hash check keeps its guarantee; counting the bytes on disk instead would have committed a half record that the replay cannot parse. Red first on main production code with a real part-way write failure (a child test process under RLIMIT_FSIZE with SIGXFSZ ignored writes what fits, then fails with EFBIG, as on a full disk): roko-graph replay::tests::a_failed_record_leaves_no_bytes_behind failed (the failed record left 10 bytes, 605 vs 595) and roko-cli graph_checkpoint::tests::a_failed_activity_record_keeps_the_checkpoint_resumable failed (the resume refused: changed after generation 4 committed them; use --fresh); both pass on a25423489. The verify matches the BufWriter type, not the word, which the recorder docs use to say why it is gone. Checks on a25423489: all roko-graph tests (lib 499, integration, doctests); roko-cli lib tests matching graph_checkpoint, graph_execution, effects and resume 407/407 and the 8 checkpoint and resume integration files 22/22; clippy -D warnings and nightly fmt clean."
+++

## Problem

When the disk fills during a parallel plan run, one task's Activity record can fail part way while the next task's
record still commits. `ActivityRecorder::record_timed` (roko-graph `replay.rs`) wrote through a `BufWriter<File>`:
`write_all`, `flush`, `sync_data`. A flush that fails part way (ENOSPC, EIO) leaves the written prefix in the file
and keeps the unwritten tail in the buffer; a record of 8 KiB or more bypasses the buffer and leaves its prefix. The
engine turns the error into `NodeFailed` for that node alone (`engine.rs::record_activity`), so parallel nodes keep
recording through the same recorder. The next record that succeeds writes the old tail first, but the checkpoint's
commit hook (`graph_checkpoint/commit.rs::commit_record`) counts and hashes only the new record.

Concretely: node A's record fails, node B's commits `activity_bytes = |C| + |B|` and `blake3(C || B)` while the file
holds `C || A || B`. On resume `select_generation` hashes the committed prefix, finds a mismatch and bails: "the
committed records ... changed after generation N committed them; use --fresh to archive it". Every passed task of
the run is set aside.

## Why it matters

Goal core: a resume must survive a full disk, this project's known limit. The hash check is what makes a resume
trustworthy (gap-dc1d16), so the fix must keep its guarantee rather than loosen it.

## Where

- `crates/roko-graph/src/replay.rs::ActivityRecorder` (`record_timed`, `create`, `create_fresh`): the writer.
- `crates/roko-cli/src/graph_checkpoint/commit.rs::commit_record`: the hook that counts each record.
- `crates/roko-cli/src/graph_checkpoint/resume.rs::select_generation`: the check that refuses the checkpoint.

## Current state

Found by the round-3 durability audit (DUR-02), re-checked against 552af8dad: the `BufWriter` path is as described,
and nothing cut a failed record back.

## Plan

There are two ways to keep the log and the commit in step: (a) make the commit count what is on disk, or (b) make a
failed append leave the file as the last commit counted it. (a) would have the commit hash bytes it never decided to
commit: a half record, or a tail a later record wrote first, would become part of the committed prefix and fail to
parse on resume, so the hash check would pass where the replay then fails. (b) keeps "the committed prefix is exactly
the records whose writes succeeded", so choose (b):

1. Drop the `BufWriter`: every record is flushed and synced anyway. Keep the log as a `File` opened for appending
   and its durable length (the length after the last synced record; `create` takes the file's length, `create_fresh`
   0).
2. On a failed `write_all` or `sync_data`, `set_len(durable_len)` and `sync_all` before returning the error; if that
   cut fails too, the next record cuts first, and fails rather than append after stray bytes.
3. Document on `with_commit_hook` that a hook error leaves a synced record, which the checkpoint's hook counted
   before its manifest write could fail, so the next generation commits it and a resume replays it as done.

## Done when

A record whose write fails part way leaves no bytes in the log, the next record's commit matches the file, and the
checkpoint resumes with both committed tasks. Red first with a real part-way write failure: a child test process
lowers `RLIMIT_FSIZE` (SIGXFSZ ignored), which writes what fits and then fails with EFBIG, as a full disk does (seen
on macOS; Linux does the same). The `[[verify]]` runs the roko-graph unit test and the roko-cli resume test.

## Notes

The on-disk format is unchanged. A record that failed is not in the log, so its node runs again on resume, as before.
