+++
id = "q-2f6253"
kind = "question"
title = "Two knowledge tier movers still promote outside PromotionRule: maybe_adjust_tier makes an entry Consolidated at confidence 0.9, and falsifier immunity at IMMUNITY_OBSERVATIONS survived checks"
status = "done"
triage = "verified"
severity = "p3"
goal = "learning"
size = "S"
subsystem = ["roko-neuro/tier-progression"]
created = 2026-12-11
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "c10fc44bc"
source = "refactor round 2026-12-09 (RH1, closing find-d03fcd)"
anchors = ["crates/roko-neuro/src/knowledge_store/mod.rs::maybe_adjust_tier", "crates/roko-neuro/src/knowledge_store/crud.rs"]
links = { depends_on = [], blocks = [], related = ["find-d03fcd", "bug-fce0a7"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_usage_burst_promotes_a_lesson_only_by_the_promotion_rule' crates/roko-neuro/src && grep -rqw 'fn falsifier_immunity_promotes_only_by_the_promotion_rule' crates/roko-neuro/src && cargo test -p roko-neuro --lib promotion_rule"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T19:22:48Z"
commit = "c10fc44bc"
executor = "claude-agent"
via = "manual"
size = "S"
claimed_at = "2026-12-16T18:23:50Z"
forced = false
evidence = "Decision recorded on the item (Will, 2026-12-15, Promote via PromotionRule). crates/roko-neuro/src/knowledge_store/mod.rs maybe_adjust_tier takes the store PromotionRule and applies it instead of making an entry Consolidated at confidence 0.9 (update_confidence, record_usage, batch_record_usage, anti-pattern reinforcement all pass self.promotion); crud.rs check_falsifier immunity raises confidence to 0.9 and moves the tier only by self.promotion.apply. Demotion (0.2 makes it Transient, 0.05 a one-day half-life) unchanged. Red first: four tests failed with Consolidated before. Verify: cargo test -p roko-neuro --lib promotion_rule passes; roko-neuro lib 234, hdc lib 257, knowledge_workflows 8, property_tests 7; roko-cli learning_wiring_census 4, phase0_wiring 6, learn_paths 7, tier_ladder_canary 1; clippy and fmt clean."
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

## Decision

Will, 2026-12-15: "Promote via PromotionRule". The promotion half of both movers goes through `PromotionRule`, so
an entry needs the confirmations and contexts the memory spec asks for whatever raised its confidence; the demotion
half stays as it is, beside the decay rules Will holds.

Done on 2026-12-16 (work/r2-learn): `KnowledgeStore::maybe_adjust_tier` takes the store's rule and applies it in
place of "confidence 0.9 makes it Consolidated" (`update_confidence`, `record_usage`, `batch_record_usage` and
anti-pattern reinforcement all pass `self.promotion`); `check_falsifier`'s immunity still raises confidence to 0.9
but moves the tier only by `self.promotion.apply`. Confidence at 0.2 or below still makes an entry Transient, and at
0.05 or below its half-life one day.

## Done when

The decision is recorded here, and the code follows it: `[[verify]]` passes (a usage burst to confidence 0.9 leaves
a run-time lesson Transient until it has the rule's confirmations, then moves it one tier; a confirmed falsifier
survivor becomes Working, not Consolidated).

## Notes

Knowledge decay and dreams are held by Will.
