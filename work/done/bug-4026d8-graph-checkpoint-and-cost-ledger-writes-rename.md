+++
id = "bug-4026d8"
kind = "bug"
title = "The Graph checkpoint manifest is committed by renaming a temp file that was never synced: a power cut can leave checkpoint.json empty and the plan unresumable"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-cli/graph_checkpoint"]
created = 2026-10-26
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "a25423489"
source = "round-v7 roko-recovery kill matrix (tmp/hermes-roko-v7/findings/roko-recovery.md, tmp/hermes-roko-v7/roko-recovery/runs/roko-main-4d22b94e8), the lead's ask; audit durability DUR-01 (refactor round 3, 2026-12-22)"
discovered_from = "agent:roko-recovery (round v7, 4d22b94e8)"
anchors = ["crates/roko-cli/src/graph_checkpoint/commit.rs::write_manifest_atomic", "crates/roko-cli/src/graph_checkpoint/commit.rs::mark_interrupted", "crates/roko-core/src/io.rs::atomic_write_bytes"]
links = { depends_on = [], blocks = [], related = ["gap-36f3fb", "bug-95c38a", "bug-6c84f4"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "awk '/fn write_manifest_atomic/,/^}/' crates/roko-cli/src/graph_checkpoint/commit.rs | grep -q 'roko_core::io::atomic_write_bytes' && ! grep -qE 'std::fs::(write|rename)\\(' crates/roko-cli/src/graph_checkpoint/commit.rs && grep -q 'F_FULLFSYNC' crates/roko-core/src/io.rs && grep -rqw 'fn a_mark_whose_write_failed_is_written_by_the_next_one' crates/roko-cli/src/ && cargo test -p roko-cli --lib graph_checkpoint::tests::a_mark_whose_write_failed_is_written_by_the_next_one"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T13:58:30Z"
commit = "a25423489"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "a25423489: write_manifest_atomic (crates/roko-cli/src/graph_checkpoint/commit.rs) writes through roko_core::io::atomic_write_bytes (unique staging file, sync_all, rename, directory sync, staging file removed on error), and each commit builds the next manifest on a copy that becomes the committed manifest only once it is on disk, so a forced-exit mark whose write failed is written by the next mark instead of being skipped. Rust std already issues fcntl(F_FULLFSYNC) for File::sync_all and File::sync_data on Apple targets (toolchain 1.96.1, library/std/src/sys/fs/unix.rs fsync and datasync, read in the toolchain docs source), so roko needs no F_FULLFSYNC of its own; recorded in the roko-core io module docs and in this item. The stale cost-ledger half and the old paths are gone from the item, and its verify checks the shared writer, the F_FULLFSYNC note and a test. Red first on main production code with the new test: graph_checkpoint::tests::a_mark_whose_write_failed_is_written_by_the_next_one failed (staging file checkpoint.json.tmp.<uuid> left behind); it passes on a25423489. Checks on a25423489: roko-cli lib tests matching graph_checkpoint, graph_execution, effects and resume 407/407; integration files graph_budget_resume, graph_timeout_matrix, plan_branch_integration, default_engine, attempt_diff_canary, honest_verdicts_canary, supervision_canary and scheduler_canary 22/22; all roko-graph tests (lib 499); roko-core io tests 16/16; clippy -D warnings on roko-core, roko-graph, roko-cli and roko-serve, and nightly fmt, clean."
+++

## Problem

A plan's Graph checkpoint manifest (`.roko/state/graph/<plan>/checkpoint.json`) is the commit point of every
generation: Activity records, spend, holds and status (gap-dc1d16). `graph_checkpoint/commit.rs::write_manifest_atomic`
wrote it with `std::fs::write` of a `json.tmp.<uuid>` file and `std::fs::rename` over the manifest, with no `sync_all`
of the temp file and no sync of the directory, and left the temp file behind when the rename failed.

A SIGKILL keeps the page cache, so roko's kill tests never see a problem. A real power loss is different: the
2026-10-26 reboot, or a laptop running out of battery. The filesystem can then persist the rename and lose the data,
leaving an empty or torn `checkpoint.json` that `read_manifest` cannot parse. The resume then fails, and the only way
on is `--fresh`, which sets aside every passed task.

A second defect sat in the same commit point: `CheckpointCommits::mark_interrupted` (a forced exit's mark) set
`status = interrupted` in the shared state before writing it. When the write failed, the next call saw `interrupted`,
returned "nothing to mark" and never wrote it, so the checkpoint stayed `running` on disk.

## Why it matters

Goal core. The manifest is what a resume reads. The round-v7 kill matrix (`tmp/hermes-roko-v7/findings/roko-recovery.md`)
shows that resume works when the kill lands outside a task's flight; that only holds if the manifest survives.

## Where

- `crates/roko-cli/src/graph_checkpoint/commit.rs::write_manifest_atomic`: the manifest write.
- `crates/roko-cli/src/graph_checkpoint/commit.rs::CheckpointCommits` (`write`, `commit_manifest`,
  `mark_interrupted`): how a commit applies its changes.
- `crates/roko-core/src/io.rs::atomic_write_bytes`: the shared atomic writer (unique staging file, `sync_all`,
  rename, directory sync, staging file removed on error).

## Current state

- 2026-12-10 (104109cd7, find-b6a2af): checkpoints are schema v5 and write no `costs.json`; the plan's cost is in the
  manifest's committed generation, so the cost ledger's writer (`write_cost_ledger_atomic`) is gone. Only the manifest
  write remained.
- `write_manifest_atomic` moved from `graph_checkpoint.rs` to `graph_checkpoint/commit.rs` (1c6d50f1e).
- roko-graph's `hot.rs` has its own manifest writer, which syncs the file and the directory already; replacing it with
  the shared helper is DUR-05's (duplicate writers), not this item's.

## Plan

1. `write_manifest_atomic` writes through `roko_core::io::atomic_write_bytes`.
2. Build each commit's next manifest on a copy and make it the manifest as last committed only once it is on disk, so a
   failed write leaves nothing half applied and the next call (the next forced-exit mark, or the run's next
   `commit_manifest`) writes it again. What the committed generation counts stays counted: an Activity record's
   bytes are in the log already, and the plan's spend is spent.

## Done when

The manifest write syncs the file and its directory through the shared helper, a mark whose write failed is written by
the next one, and the `[[verify]]` passes. Its test makes the write fail by putting a non-empty directory where the
manifest goes (the rename fails on macOS and Linux alike, as root too), checks no staging file is left, then clears the
way and marks again.

## Notes

Does `File::sync_all` reach the disk on macOS? A plain `fsync` there leaves data in the drive's cache; only
`fcntl(F_FULLFSYNC)` flushes it. Rust's std already issues `F_FULLFSYNC` for both `File::sync_all` and
`File::sync_data` on Apple targets: in the pinned toolchain (1.96.1, `rust-toolchain.toml`),
`library/std/src/sys/fs/unix.rs` has `fn fsync` -> `os_fsync` and `fn datasync` -> `os_datasync`, each
`libc::fcntl(fd, libc::F_FULLFSYNC)` under `#[cfg(target_vendor = "apple")]` (read in the toolchain's
`share/doc/rust/html/src/std/sys/fs/unix.rs.html`, lines 1391-1442). `File::sync_all` is `self.inner.fsync()` and
`sync_data` is `self.inner.datasync()` (`std/fs.rs`). So roko needs no `F_FULLFSYNC` of its own; every `sync_all` and
`sync_data` in roko, the directory sync in `atomic_write_bytes` included, is a full flush on macOS. The answer is
recorded in `roko-core/src/io.rs`'s module docs.

This can't be shown by SIGKILL; the sync is by inspection, the retry by test. Related: the roko-recovery p1,
gap-36f3fb, the Activity log's part-way writes (bug-95c38a) and the set-aside's renames (bug-6c84f4).

## Original notes

A plan's Graph checkpoint manifest (`.roko/state/graph/<plan>/checkpoint.json`) and its cost ledger (`costs.json`)
are written by `fs::write` of a temp file followed by `rename`. Neither the file nor its directory is synced:
`graph_checkpoint.rs::write_manifest_atomic` and `::write_cost_ledger_atomic`.

Roko already syncs where it matters elsewhere: the workspace and runner lock files (`sync_data`); the worktree
manager's journal (`orchestrator/worktree/git_ops.rs::write_new_synced_file`, `sync_directory`); serve's run-end index
rows (`run_end::append`, `sync_data`). The checkpoint's own atomic writes don't.

Plan then: `sync_all` the temp file before the `rename`, then sync the parent directory. Reuse
`write_new_synced_file` and `sync_directory`, or move them where both can use them. On macOS a plain `fsync` does not
flush the drive's cache (`F_FULLFSYNC` does): check what `sync_all` does on the toolchain in use.

2026-12-10 (104109cd7, find-b6a2af): checkpoints are schema v5 now and write no `costs.json`; the plan's cost is in
the manifest's committed generation. What remains is the manifest write (`write_manifest_atomic`), whose temp file is
still renamed unsynced.

Checked 2026-12-22 at 0fce7fe60: write_manifest_atomic moved to crates/roko-cli/src/graph_checkpoint/commit.rs:120 (1c6d50f1e) and still renames an unsynced temp file into checkpoint.json with no directory sync. The cost ledger write went with schema v5 (104109cd7), so only the manifest write remains. The [[verify]] reads graph_checkpoint.rs and matches only `^fn`, so it can never pass; point it at commit.rs and drop the cost-ledger half.
