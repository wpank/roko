+++
id = "find-186205"
kind = "finding"
title = "A knowledge entry's distinct_contexts grows by a string per confirming context forever, scanned linearly per confirmation, though promotion reads only its length (performance audit PERF-08)"
status = "done"
triage = "verified"
severity = "p3"
goal = "learning"
size = "M"
subsystem = ["roko-neuro/knowledge_store"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "cacf0aa23"
source = "audit performance PERF-08 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/performance.md#PERF-08"
anchors = ["crates/roko-neuro/src/lib.rs::KnowledgeEntry", "crates/roko-neuro/src/knowledge_store/pending.rs::confirm_by_surfacing", "crates/roko-neuro/src/tier_progression.rs::promotion"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'fn promotion_counts_the_contexts_an_entry_no_longer_lists' crates/roko-neuro/src/knowledge_store/pending.rs && grep -q 'fn an_older_binary_s_long_context_list_reads_and_a_rewrite_bounds_it' crates/roko-neuro/src/knowledge_store/tests.rs && grep -q 'fn an_entry_lists_its_newest_contexts_and_counts_them_all' crates/roko-neuro/src/lib.rs && cargo test -p roko-neuro --lib -- promotion_counts_the_contexts_an_entry_no_longer_lists an_older_binary_s_long_context_list_reads_and_a_rewrite_bounds_it an_entry_lists_its_newest_contexts_and_counts_them_all"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T19:18:49Z"
commit = "e7bde801a"
forced = false
evidence = "KnowledgeEntry keeps distinct_context_count beside distinct_contexts, which lists the newest RECENT_CONTEXTS (32): add_context at the four confirmation sites, PromotionRule reads context_count, and rewrite_all trims a longer list from an older binary and keeps its count (e7bde801a). The verify passes (new tests an_entry_lists_its_newest_contexts_and_counts_them_all, promotion_counts_the_contexts_an_entry_no_longer_lists with working_contexts 64, an_older_binary_s_long_context_list_reads_and_a_rewrite_bounds_it). roko knowledge gc --threshold 0 on a synthetic 2,000-entry store shaped like this workspace: 23.2 MB to 13.0 MB, counts up to 452 kept, recall replies byte-identical. rcargo test -p roko-neuro with and without hdc, -p roko-dreams, -p roko-compose, -p roko-cli --test learning_wiring_census (4 passed) and the roko-cli knowledge and prompt lib tests (147) pass; clippy -D warnings and nightly fmt clean. A context older than the newest 32 would count again if it came back (only when one pass reaches a sink twice): flagged in the body for Will."
+++

## Problem

Each knowledge entry's `distinct_contexts` grew by one string for every new context that confirmed it, forever, and
every confirmation scanned it linearly (`confirm_by_surfacing` and `confirm_by_repeat` in
`crates/roko-neuro/src/knowledge_store/pending.rs`, the failing-pass branch of `promote_runtime_entries` in
`crates/roko-neuro/src/lifecycle.rs`, `reinforce_anti_pattern` in
`crates/roko-neuro/src/knowledge_store/anti_pattern.rs`). Nothing truncated it. In this workspace's store an entry
lists 241 contexts at the median and 452 at most: 42% of the file's bytes. The only reader of its size is the
promotion rule (`PromotionRule::promotion`, `distinct_contexts.len() >= working_contexts`); the list's contents only
stop a context from counting twice.

## Why it matters

Goal `learning`: every read and rewrite of the store (PERF-07's queries, each confirmation's rewrite) got slower with
use, not with the number of lessons. Found by the round 4 performance audit
(`tmp/refactor-2026-12-09/r4/audit/performance.md`, PERF-08).

## Where

- `crates/roko-neuro/src/lib.rs`: `KnowledgeEntry::distinct_contexts`.
- The four push sites above, and `PromotionRule::promotion` in `crates/roko-neuro/src/tier_progression.rs`.

## Plan

1. A count and a bounded sample: `distinct_context_count` counts every context that confirmed the entry, and
   `distinct_contexts` lists the newest `RECENT_CONTEXTS` (32). `KnowledgeEntry::add_context` adds one;
   `context_count` reads the count, or the list's length for a line that keeps no count.
2. Promotion reads `context_count`, so it decides as before for any `[learning.knowledge] working_contexts`, including
   one above 32.
3. Old files still load (`#[serde(default)]`); `rewrite_all` trims a longer list to the newest 32 and keeps its count.
   Older binaries ignore the new field and read a list of at most 32, which is enough for the default threshold (3).

## Done when

- Promotion counts the contexts an entry no longer lists; a context it lists still counts once.
- An older binary's line with 452 contexts reads with a count of 452, and the next rewrite writes the newest 32 and
  `"distinct_context_count": 452`.
- The `[[verify]]` command passes, and `cargo test -p roko-cli --test learning_wiring_census` still passes.

## Notes

- A context older than the newest 32 counts again if it ever comes back. Contexts are episode ids or a pass's
  plan:task:episode, so one comes back only when the same pass reaches a sink twice, moments apart; a guarded run
  (the default `observe`) adds at most one context to an entry per run. The audit left this to the knowledge owner:
  flag it here for Will rather than keep the unbounded list.
- Tiers and admission are unchanged; the HDC encoder never read the contexts.
