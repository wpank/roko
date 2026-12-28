+++
id = "bug-055ab1"
kind = "bug"
title = "A knowledge entry appended after a torn last line is glued onto it, so retrieval never sees the entry"
status = "open"
triage = "verified"
severity = "p3"
goal = "learning"
size = "S"
subsystem = ["roko-neuro/knowledge_store"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "found while fixing bug-e802ad (refactor round 3, 2026-12-28)"
discovered_from = "item:bug-e802ad"
anchors = ["crates/roko-neuro/src/knowledge_store/crud.rs::ingest", "crates/roko-neuro/src/knowledge_store/mod.rs::append_confirmations"]
links = { depends_on = [], blocks = [], related = ["bug-e802ad"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn an_entry_appended_after_a_torn_line_reads' crates/roko-neuro/src/ && cargo test -p roko-neuro --lib an_entry_appended_after_a_torn_line_reads"
+++

## Problem

When the knowledge store's last line was torn by a crash (no trailing newline), the next `ingest` appends its new
entries straight after the torn bytes (`crud.rs::ingest` opens the file with `append(true)` and writes the entry
lines). The first new entry is glued onto the torn line, and the pair is one line that does not parse: retrieval never
sees the new entry. Since bug-e802ad the store keeps such a line through rewrites instead of deleting it, so nothing
is lost on disk, but the entry stays unreadable.

## Why it matters

Goal learning: a lesson learned after a crash should not vanish from retrieval because of the crash's torn line.
Found while fixing bug-e802ad (round-3 durability audit DUR-03, 2026-12-28).

## Where

- `crates/roko-neuro/src/knowledge_store/crud.rs::ingest`: the append.
- `crates/roko-neuro/src/knowledge_store/mod.rs::append_confirmations` appends the same way to
  `knowledge-confirmations.jsonl`.

## Current state

At main 6cc95ee07 plus bug-e802ad: the torn line is kept and warned about; an entry appended after it is glued to it.

## Plan

Before appending, under the write guard, check whether the file ends with a newline (read its last byte); when it does
not, write one first, so the torn line stays one unreadable line of its own and the new entries are whole lines.
Do the same for the confirmations log.

## Done when

A store whose last line is torn, after an ingest of a new entry, reads that entry; the torn line is still in the file.
The `[[verify]]` runs that test.
