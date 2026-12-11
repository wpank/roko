+++
id = "q-2f6253"
kind = "question"
title = "Two knowledge tier movers still promote outside PromotionRule: maybe_adjust_tier makes an entry Consolidated at confidence 0.9, and falsifier immunity at IMMUNITY_OBSERVATIONS survived checks"
status = "open"
triage = "unverified"
severity = "p3"
goal = "learning"
size = "S"
subsystem = ["roko-neuro/tier-progression"]
created = 2026-12-11
updated = 2026-12-11
source = "refactor round 2026-12-09 (RH1, closing find-d03fcd)"
anchors = ["crates/roko-neuro/src/knowledge_store/mod.rs::maybe_adjust_tier", "crates/roko-neuro/src/knowledge_store/crud.rs"]
links = { depends_on = [], blocks = [], related = ["find-d03fcd", "bug-fce0a7"], supersedes = [], duplicate_of = "" }
+++

## Problem

Will's decision on find-d03fcd (2026-12-11, "spec everywhere") says an entry enters the knowledge store at the tier it
arrives with and only `PromotionRule` promotes. find-d03fcd's change removed the kind-inferred starting tier from
ingest. Two tier movers still promote outside `PromotionRule`:

- `KnowledgeStore::maybe_adjust_tier` (`crates/roko-neuro/src/knowledge_store/mod.rs`): an entry whose confidence
  reaches 0.9 becomes Consolidated, and one at 0.2 or below becomes Transient. It runs from `update_confidence`,
  `record_usage` / `batch_record_usage` (roko-compose's memory functor and natural transforms) and anti-pattern
  reinforcement (`anti_pattern.rs`).
- Falsifier immunity (`crates/roko-neuro/src/knowledge_store/crud.rs`, the falsifier check): an entry that survives
  `IMMUNITY_OBSERVATIONS` observations gets confidence 0.9 and becomes Consolidated.

## Why it matters

A run-time lesson enters Transient now, but a usage burst that lifts its confidence to 0.9 makes it Consolidated
with no confirmation from another context, which `PromotionRule` would ask for. The demotion half of
`maybe_adjust_tier` is a decay-side rule. Goal: learning.

## Where

The two functions above.

## Current state

Unchanged by find-d03fcd: they move tiers on confidence changes, next to the decay rules Will holds, so they were
left for this question.

## Plan

A decision (Will): keep both as they are; make the promotion half of each go through `PromotionRule` (or drop it),
keeping the demotion; or drop both.

## Done when

The decision is recorded here, and the code follows it.

## Notes

Knowledge decay and dreams are held by Will.
