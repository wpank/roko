+++
id = "bug-e802ad"
kind = "bug"
title = "The knowledge store drops the lines it cannot read, and every rewrite deletes them for good, entries a newer binary wrote included"
status = "done"
triage = "verified"
severity = "p2"
goal = "learning"
size = "M"
subsystem = ["roko-neuro/knowledge_store"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "e842ee91a"
source = "audit durability DUR-03 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/durability.md#DUR-03"
anchors = ["crates/roko-neuro/src/knowledge_store/mod.rs::rewrite_all", "crates/roko-neuro/src/knowledge_store/mod.rs::read_all_impl", "crates/roko-neuro/src/lib.rs::KnowledgeKind", "crates/roko-neuro/src/lib.rs::KnowledgeTier"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'Unknown(&.static str)' crates/roko-neuro/src/lib.rs && grep -rqw 'fn rewrites_keep_the_lines_the_store_cannot_read' crates/roko-neuro/src/ && grep -rqw 'fn rewrites_keep_a_line_that_is_not_utf8' crates/roko-neuro/src/ && grep -rqw 'fn an_unknown_kind_and_tier_survive_a_rewrite' crates/roko-neuro/src/ && cargo test -p roko-neuro --lib rewrites_keep && cargo test -p roko-neuro --lib an_unknown_kind_and_tier_survive_a_rewrite"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:08:00Z"
commit = "3ed2a576f"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "3ed2a576f: the knowledge store reads its file as bytes, line by line; a line that does not parse or is not UTF-8 is skipped with a warning, and rewrite_all re-reads the file under the write guard and writes those lines back byte for byte after the entries (crates/roko-neuro/src/knowledge_store/mod.rs). KnowledgeKind and KnowledgeTier gain Unknown(name) with hand-written serde that writes any name back unchanged (interned, at most 64 names of 64 bytes; past that the line is carried unread); an unknown tier decays at the base rate and is never promoted or demoted. Red first: rewrites_keep_the_lines_the_store_cannot_read dropped the torn line, rewrites_keep_a_line_that_is_not_utf8 failed at the decay, an_unknown_kind_and_tier_survive_a_rewrite read no entry; all three pass now. Checks: cargo test on roko-fs, roko-graph, roko-neuro, roko-learn, roko-daimon, roko-dreams, roko-compose, roko-acp and roko-serve: 4122 passed, 0 failed, 6 ignored (lib, integration and doctests); cargo test -p roko-cli, all 80 test binaries: 4426 passed, 0 failed, 23 ignored (learning_wiring_census 4/4); clippy -D warnings on the ten crates and nightly fmt clean."
+++

## Problem

The knowledge store (`.roko/neuro/knowledge.jsonl`) silently skipped every line it could not parse
(`read_all_impl(false)` ended its match with `Err(_) => {}`: no warning, no count), and every write path reads with
that lenient reader and writes the whole file back with `rewrite_all`. So a line this binary does not understand is
deleted for good by its next decay, gc, confidence update, confirmation, anti-knowledge ingest, guarded commit or
dream consolidation. `KnowledgeKind` and `KnowledgeTier` had no fallback for unknown values, so an entry a newer
binary wrote with a new kind or tier was such a line; so was a line a crash tore. A line that was not UTF-8 made every
read fail instead (`BufRead::lines`), so the store could not be written at all.

## Why it matters

Goal learning: the store is the durable knowledge retrieval ranks prompts by, and `.roko/` files are read by older and
newer binaries alike (Hermes runs a prebuilt `roko serve` beside a newer CLI). An older binary must never delete what
a newer one learned. Found by the round-3 durability audit (DUR-03).

## Where

- `crates/roko-neuro/src/knowledge_store/mod.rs::read_all_impl`, `rewrite_all`: the read and the whole-file rewrite
  every write path goes through (`crud.rs`, `gc.rs`, `commit.rs`, `retire.rs`, `backup.rs`).
- `crates/roko-neuro/src/lib.rs::KnowledgeKind`, `KnowledgeTier`: derived serde with no unknown variant.

## Current state

At main 6cc95ee07 as described: `read_all_impl` dropped unparseable lines unlogged, and `rewrite_all` wrote only the
parsed entries. Imports and exports already read strictly (`read_all_strict`) and refuse such a store.

## Plan

1. Keep the lines: read the file as bytes, line by line; a line that does not parse (or is not UTF-8) is an
   `UnreadableLine` (number and bytes). Reads skip it with a warning, once per process for each store and count.
   `rewrite_all` re-reads the file under the caller's write guard and writes those lines back, byte for byte, after the
   entries, so no rewrite path can forget them, and a file it cannot read is not replaced. (Carry, not quarantine: a
   newer binary sharing the store still sees its entries in place.)
2. Give both enums an `Unknown(&'static str)` variant with hand-written serde: known names (and the old aliases
   `fact`, `procedure`, `constraint`, `playbook`) read as before, any other name reads as `Unknown(name)` and is
   written back unchanged. The name is interned (leaked once, at most 64 names of at most 64 bytes per process), so
   the enums stay `Copy`; a name past those bounds fails to parse and its line is kept by step 1.
3. An unknown tier decays at the base rate (multiplier 1.0, rank of consolidated) and this binary neither promotes nor
   demotes it; an unknown kind takes the default half-life and is injected on demand. Matches elsewhere label it by
   its name (`KnowledgeTier::as_str` replaces four copies of the tier names).

## Done when

A store with one entry and a torn line, a line in a shape this binary does not know, or a non-UTF-8 line keeps those
lines byte for byte through a decay, a gc, a confidence update and an anti-knowledge ingest, and retrieval sees only
the entry; an entry with kind `future_kind` and tier `future_tier` reads and a rewrite writes both names back. The
`[[verify]]` runs those tests; `learning_wiring_census` still passes.

## Notes

- Fields a newer binary adds to an entry are still dropped when this binary rewrites the entry (no flatten catch-all
  on `KnowledgeEntry`); only kinds, tiers and whole unreadable lines round-trip.
- The confirmations and pending files are append-only; other rewritten JSONL stores (heuristics) are not covered.
