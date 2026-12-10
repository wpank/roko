+++
id = "find-96f789"
kind = "finding"
title = "The classified-transcript chain (TranscriptStore, roko-fs's classified persistence and writer) and roko-std's InMemoryTraceSink, about 2,400 lines, had no production writer or reader"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-std"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "1c7fd345d"
source = "audit core CORE-11 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD1 (core)"
anchors = ["crates/roko-core/src/lib.rs", "crates/roko-fs/src/lib.rs", "crates/roko-std/src/lib.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-core/src/transcript_store.rs && test ! -e crates/roko-fs/src/classified_writer.rs && test ! -e crates/roko-fs/src/classified_persistence.rs && test ! -e crates/roko-std/src/trace_sink.rs && ! grep -rqE 'TranscriptStore|ClassifiedRecord|InMemoryTraceSink' crates --include='*.rs' && cargo build -p roko-core -p roko-fs -p roko-std"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:44:07Z"
commit = "1c7fd345d"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "1c7fd345d on work/refactor-core. Deleted roko_core::transcript_store, roko-fs classified_persistence and classified_writer, and roko-std's InMemoryTraceSink with their re-exports, the roko-std README row and doc mentions (about -2,400 lines); roko_core::tool::transcript stays (roko-cli's transcript view uses it). rg finds no deleted name. Branch checks: clippy --workspace -D warnings and clippy -p roko-serve --features groups pass; test --workspace --no-fail-fast passed 17104 tests with one failure, the new CORE-15 test, fixed in cb0de2660 (roko-core lib then 1990 of 1990)."
+++

## Problem

A second transcript format had no production writer or reader: `roko_core::transcript_store` (`TranscriptStore`,
a bounded in-memory store with a replay contract and a priority event channel), roko-fs's
`classified_persistence` (`ClassifiedRecord`, `RedactionMeta`, `PayloadPointer`, its own schema version) and
`classified_writer` (`ClassifiedTranscriptWriter`, `read_classified_jsonl`), plus roko-std's `InMemoryTraceSink`.
`rg` over `crates/` and `apps/` finds their names only in their own files, the crates' lib.rs re-exports, docs and
the secret canary's header, which carved `TranscriptStore` out as "no production writer yet". They came in with the
2026-09-04 engine-convergence batch (01a76dbf6, c5c434e72).

## Why it matters

About 2,400 lines beside the formats roko does write (`.roko/runs/<run>/`, episodes, the JSONL trace sink), with
their own redaction rules; a reader cannot tell which is real.

## Where

`crates/roko-core/src/transcript_store.rs`, `crates/roko-fs/src/classified_persistence.rs`,
`crates/roko-fs/src/classified_writer.rs`, `crates/roko-std/src/trace_sink.rs`, and the lib.rs files that declared
and re-exported them.

## Current state

Deleted, with their re-exports, the roko-std README row and the doc mentions. `roko_core::tool::transcript` (the
transcript record types) stays: roko-cli's transcript view uses it.

## Plan

As above.

## Done when

The `[[verify]]` passes.

## Notes

No `.roko/` file was produced by this code, so no on-disk reader needs it.
