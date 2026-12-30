+++
id = "find-c893ec"
kind = "finding"
title = "MCP recall and every ranked knowledge query parse the whole knowledge.jsonl on every call, HDC vectors and context lists included (performance audit PERF-07)"
status = "done"
triage = "verified"
severity = "p3"
goal = "hermes"
size = "M"
subsystem = ["roko-neuro/knowledge_store", "roko-serve/mcp"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "cacf0aa23"
source = "audit performance PERF-07 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/performance.md#PERF-07"
anchors = ["crates/roko-neuro/src/knowledge_store/query.rs::query_hits_filtered", "crates/roko-neuro/src/knowledge_store/snapshot.rs::snapshot", "crates/roko-serve/src/routes/neuro.rs::query_knowledge"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'fn a_settled_store_is_parsed_once_until_one_of_its_files_changes' crates/roko-neuro/src/knowledge_store/snapshot.rs && grep -q 'fn mcp_recall_answers_the_same_from_the_store_s_snapshot' crates/roko-serve/src/routes/mcp.rs && cargo test -p roko-neuro --features hdc --lib knowledge_store::snapshot && cargo test -p roko-serve --lib mcp_recall_answers_the_same_from_the_store_s_snapshot"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T19:18:54Z"
commit = "a3b12ad74"
forced = false
evidence = "Ranked queries and hot_entries read KnowledgeStore::snapshot (knowledge_store/snapshot.rs): kept per store path, reused while knowledge.jsonl and the retirement ledger keep their stamps (device, inode, length, mtime), kept only for files last written 3 s or more before the read, dropped by the writes of the store itself; the query topic is encoded once per query (a3b12ad74). Through roko serve and MCP recall, old and new debug binaries back to back on synthetic stores: 205 entries 16 ms to 2.7 ms per call, 2,000 entries 160 ms to 9 ms per call, every reply result byte-identical. The verify passes (snapshot.rs tests and roko-serve mcp_recall_answers_the_same_from_the_store_s_snapshot); rcargo test -p roko-neuro with and without hdc, -p roko-serve (lib 976 and every integration test), -p roko-compose and the learning_wiring_census test pass; clippy -D warnings and nightly fmt clean."
+++

## Problem

Every ranked knowledge query read and parsed the whole `.roko/neuro/knowledge.jsonl`, and the retirement ledger, on
every call: MCP `recall` (a Hermes plugin contract, called on chat turns), `GET /api/knowledge`,
`POST /api/neuro/query`, `GET /api/retrieval/query`, ACP's knowledge lookups, the compose functors and admission's
anti-knowledge checks all reach `KnowledgeStore::query_hits_filtered` (or `query_similar`), which called `read_all()`.
Nothing in `roko serve` kept a parse between calls, and most of each line is the entry's HDC vector (1,280 bytes as a
JSON array) and its context list (PERF-08), which the ranking hardly needs.

Measured through `roko serve` and MCP `recall` (debug build, synthetic stores shaped like this workspace's, which has
205 entries in 1.95 MB): 11 ms per call at 205 entries (2.4 MB) and 97 ms per call at 2,000 entries (23 MB), on every
call, whether or not the store had changed.

## Why it matters

Goal `hermes`: `recall` is the plugin's way into roko's knowledge, and its cost grew with the store's history, not
with the question. Found by the round 4 performance audit (`tmp/refactor-2026-12-09/r4/audit/performance.md`,
PERF-07).

## Where

- `crates/roko-neuro/src/knowledge_store/query.rs`: `query_hits_filtered` (behind `query`, `query_hits`, `query_kind`,
  `query_kind_hits`), `query_similar` and `hot_entries`.
- `crates/roko-serve/src/routes/neuro.rs::query_knowledge`, which `recall` and `/api/knowledge` answer with.

## Plan

1. A per-process snapshot of the store's entries (`crates/roko-neuro/src/knowledge_store/snapshot.rs`): the entries as
   `read_all` gives them, kept per store path (the last 8 stores) and reused while `knowledge.jsonl` and the
   retirement ledger keep their stamps (device, inode, length, modification time).
2. Keep a snapshot only when both files were last written at least 3 seconds before the read began, so that a later
   write cannot leave a stamp as it was on a filesystem with a coarse clock (git's "racily clean" rule); the store's
   own writes (`rewrite_all`, ingest's append, the ledger's append) drop it too. Write paths keep reading the file
   under the write lock.
3. Rank by reference and copy out only the hits a query returns.

## Done when

- A settled store is parsed once for any number of queries and again after any write to it or to its ledger, by this
  process or another; a store written moments ago is read by every query.
- `recall` answers byte for byte as before (a serve test pins its reply shape: `results` of `id`, `content`, `kind`,
  `tier`, `relevance`, `created_at`, and `total`).
- The `[[verify]]` command passes.

## Notes

- Option (2) of the audit, moving HDC vectors to a sidecar file, is not done: it changes the file format older
  binaries read, and with the snapshot and PERF-08 the parse is paid once per version of the store.
- The one-shot CLI (`roko knowledge query`) still parses the store once per process; PERF-08 makes that file smaller.
