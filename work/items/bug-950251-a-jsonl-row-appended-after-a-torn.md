+++
id = "bug-950251"
kind = "bug"
title = "A JSONL row appended after a torn last line is glued onto it by roko_core::io's appenders, so readers drop both: bug-055ab1's fix for the knowledge store, for every log"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-core/io"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "found while fixing bug-055ab1 (work/r3-small-followups, 2026-12-28)"
discovered_from = "item:bug-055ab1"
anchors = ["crates/roko-core/src/io.rs::append_jsonl_line", "crates/roko-fs/src/log_rotation.rs::append_jsonl_line_sync", "crates/roko-neuro/src/knowledge_store/mod.rs::append_rows"]
links = { depends_on = [], blocks = [], related = ["bug-055ab1"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_row_appended_after_a_torn_line_reads' crates/roko-core/src/io.rs && cargo test -p roko-core --lib a_row_appended_after_a_torn_line_reads"
+++

## Problem

A JSONL row appended after a torn last line is glued onto it, so neither parses and readers drop both. bug-055ab1
fixed this for the knowledge store and its logs (`roko-neuro` `knowledge_store::append_rows` starts the write with a
newline when the file ends mid-line). The shared appenders every other JSONL log writes through,
`roko_core::io::append_jsonl_line` / `append_jsonl` / `write_jsonl_line`, and the locked
`roko_fs::log_rotation::append_jsonl_line_sync`, append straight after whatever the file ends with. After a crash
cut a row short, the next row of that log (a cost row, an episode, a run's event, an attempt verdict) is lost to
every reader that skips lines it cannot parse.

## Why it matters

Goal tooling: a crash should cost the row it tore, not the next one too. The readers already tolerate a torn line;
the appenders turn it into two lost rows.

## Where

- `crates/roko-core/src/io.rs::append_jsonl_line` (and `append_jsonl`, `write_jsonl_line`).
- `crates/roko-fs/src/log_rotation.rs::append_jsonl_line_sync`.
- `crates/roko-neuro/src/knowledge_store/mod.rs::append_rows`, the fix to share or generalize.

## Current state

Found while fixing bug-055ab1 (work/r3-small-followups, 2026-12-28). `append_jsonl_line` takes no lock, so checking
the file's last byte and then writing is racy between appenders; at worst two of them both start with a newline and
leave a blank line, which readers skip.

## Plan

1. Before an append, read the file's last byte; when it is not a newline, start the one write with one
   (`append_rows`' rule), in `roko_core::io` so every appender gets it, and have the knowledge store use it.
2. A test: a row appended after a torn last line reads, and the torn line stays a line of its own.

## Done when

The `[[verify]]` test passes.
