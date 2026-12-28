+++
id = "find-b67883"
kind = "finding"
title = "roko-fs exported MetricsLog, PointerStore and Archiver (about 1,200 lines), which nothing uses"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-fs"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "d2df2c136"
source = "audit orphans ORPH-04 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-04"
anchors = ["crates/roko-fs/src/lib.rs", "crates/roko-fs/README.md"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! test -e crates/roko-fs/src/metrics.rs && ! test -e crates/roko-fs/src/pointer.rs && ! test -e crates/roko-fs/src/archive.rs && ! grep -rqw -e MetricsLog -e PointerStore -e Archiver crates && cargo build -p roko-fs"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T16:55:02Z"
commit = "d2df2c136"
by = "agent:refactor-2026-12-09 r3-orphans-core"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "d2df2c136 on work/r3-orphans-core deletes roko-fs src/metrics.rs (MetricsLog), src/pointer.rs (PointerStore) and src/archive.rs (Archiver, ArchiveEntry, ArchiveKind, ArchiveStats) with their tests, re-exports and README row, and corrects roko-core TaskMetric doc that named MetricsLog: 6 files, -1203/+6 lines. Proof of no caller: rg -w on each name over crates, apps, tests, chain and the other code dirs found only the re-exports, the README and two doc comments; no roko_fs::{archive,metrics,pointer} path exists; nothing else reads or writes their .roko files. rcargo check --workspace --all-targets: 0 warnings; rcargo test -p roko-fs --lib: 152 passed."
+++

## Problem

roko-fs exported three types that nothing uses (audit ORPH-04): `MetricsLog` (`src/metrics.rs`), `PointerStore`
(`src/pointer.rs`) and `Archiver` with `ArchiveEntry`, `ArchiveKind` and `ArchiveStats` (`src/archive.rs`).
`rg -w` over crates, apps and tests finds only lib.rs's re-exports, the crate README (which already says "no caller
outside the crate") and doc comments in roko-core's `metric.rs` and roko-std's `expand_pointer.rs`. `roko knowledge
archive` does not use `Archiver`: its `archive_dir` is roko-neuro's sync layout.

## Why it matters

About 1,200 lines that R2-14 spent review effort moving onto `RokoLayout`, and that the README lists among the
crate's types. `RokoLayout::run_metrics` had `MetricsLog` as its only caller (removed with ORPH-32's accessors).

## Where

`crates/roko-fs/src/{metrics.rs, pointer.rs, archive.rs}`, `crates/roko-fs/src/lib.rs`, `crates/roko-fs/README.md`,
the doc comments in `crates/roko-core/src/metric.rs` and `crates/roko-std/src/tool/expand_pointer.rs`.

## Current state

No reader or writer of `.roko/runs/<run>/metrics.jsonl`, `.roko/runs/<run>/pointers/` or
`.roko/memory/archive/` exists outside these files, so no on-disk format another binary reads depends on them.

## Plan

Delete the three files with their tests, the `pub mod`/`pub use` lines and the README row, and correct the two doc
comments.

## Done when

The `[[verify]]` passes.

## Notes

Audit: tmp/refactor-2026-12-09/r3/audit/orphans.md ORPH-04 (refactor round 3).
