+++
id = "bug-950251"
kind = "bug"
title = "A JSONL row appended after a torn last line is glued onto it by roko_core::io's appenders, so readers drop both: bug-055ab1's fix for the knowledge store, for every log"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-core/io"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "82a7c207b"
source = "found while fixing bug-055ab1 (work/r3-small-followups, 2026-12-28)"
discovered_from = "item:bug-055ab1"
anchors = ["crates/roko-core/src/io.rs::append_jsonl_line", "crates/roko-fs/src/log_rotation.rs::append_jsonl_line_sync", "crates/roko-neuro/src/knowledge_store/mod.rs::append_rows"]
links = { depends_on = [], blocks = [], related = ["bug-055ab1"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_row_appended_after_a_torn_line_reads' crates/roko-core/src/io.rs && cargo test -p roko-core --lib a_row_appended_after_a_torn_line_reads"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T15:49:13Z"
commit = "82a7c207b"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-30T13:36:42Z"
forced = false
evidence = "82a7c207b: roko_core::io::append_jsonl_rows is the one append: on a file open for reading and appending it reads the last byte and, when a crash tore the last row, starts the one write with a newline, so the torn bytes stay a line of their own and the rows after them read. append_jsonl_line and append_jsonl go through it; roko-fs append_jsonl_line_sync and append_jsonl_line_relaxed_sync share one locked append_record that writes record and newline in one write through it (the newline was a second write); the knowledge store append_rows uses it (its ends_mid_line copy deleted), roko-neuro admission, lifecycle and heuristic logs append through append_rows instead of three hand copies, and the TUI confirm signal through append_jsonl_rows; write_jsonl_line is deleted. Red first: a_row_appended_after_a_torn_line_reads (roko-core), a_record_appended_after_a_torn_line_reads (roko-fs, both locked appends) and a_candidate_submitted_after_a_torn_line_reads (roko-neuro) read the torn line glued to the next row; all pass now. rcargo test: roko-core, roko-fs, roko-neuro, roko-learn, roko-gate, roko-dreams 4360 passed 0 failed; roko-cli 4426 passed 0 failed 23 ignored (learning_wiring_census 4/4); roko-serve 1170 passed 0 failed; clippy -D warnings and nightly fmt clean. Follow-up filed: bug-551c64 (the Graph path hand-rolled appender of rotated learn logs)."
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
