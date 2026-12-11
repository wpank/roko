+++
id = "find-d03fcd"
kind = "finding"
title = "Every runtime lesson enters the knowledge store Working whatever its confirmations: ingest lifts each entry to a kind-inferred tier (a StrategyFragment Working, Persistent at 3 sources; a Warning Working or Consolidated), so the memory spec's Transient stage never happens"
status = "done"
triage = "verified"
severity = "p2"
goal = "learning"
size = "M"
subsystem = ["roko-neuro/tier-progression"]
created = 2026-12-10
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "2f42005af"
source = "refactor round 2026-12-09 (RE1, while fixing bug-fce0a7)"
anchors = ["crates/roko-neuro/src/knowledge_store/scoring.rs::normalize_entry_tier", "crates/roko-neuro/src/knowledge_store/scoring.rs::inferred_retention_tier", "crates/roko-neuro/src/knowledge_store/mod.rs::maybe_adjust_tier"]
links = { depends_on = [], blocks = [], related = ["bug-fce0a7"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_lesson_admitted_on_its_own_pass_stays_transient' crates/roko-neuro/src && cargo test -p roko-neuro a_lesson_admitted_on_its_own_pass_stays_transient"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T17:42:32Z"
commit = "2f42005af"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "2f42005af, Will decision of 2026-12-11 (spec everywhere): knowledge_store/scoring.rs normalize_entry_for_ingest keeps the tier an entry arrives with for every source; normalize_entry_tier and inferred_retention_tier are deleted, kind still sets the half-life, PromotionRule alone promotes. Red first: a_lesson_admitted_on_its_own_pass_stays_transient (Transient on its own pass, its warning too, Working after a later run confirmation) and ingest_keeps_the_tier_an_entry_arrives_with failed on the old ingest (Working, Consolidated) and pass. Green: rcargo test -p roko-neuro (232 lib, 15 integration), roko-dreams, roko-acp, roko-compose, roko-serve --lib, roko-cli --lib and its learning tests (learning_wiring_census 4 passed); clippy -D warnings. Replay on read-only copies: main checkout store 56 of 205 entries start lower (54 dream, 2 distilled), Undertow v7 copy 44 of 51 (41 run-time lessons). Existing stores keep their tiers. The two other tier movers are asked of Will in q-2f6253."
+++

## Problem

The knowledge store raises an entry's tier on ingest by its kind, whatever its confirmations:
`knowledge_store/scoring.rs::normalize_entry_tier` (from `prepare_entries_for_ingest` and every `add`/`ingest`) lifts the
tier to `inferred_retention_tier`:

- `StrategyFragment`: Working, Persistent at 3+ source episodes;
- `Warning`: Working, Consolidated at 2+ sources or confidence >= 0.85;
- `AntiKnowledge`: Working;
- any other kind: Working at 2+ sources or confidence >= 0.7, Consolidated at 4+ sources or confidence >= 0.9.

A Graph run's lesson is a `StrategyFragment` (`lifecycle.rs::build_runtime_entry`) and its failure note a `Warning`, so
every runtime lesson is Working at admission, on its own pass. The memory spec (`docs/v3/09-MEMORY.md`, the tier diagram;
`docs/v3/depth/09-memory/four-validation-tiers.md`) starts knowledge Transient and promotes it by confirmations and
contexts only. bug-fce0a7 attributed "Working at admission" to the surfacing rule; with that rule unified (one
`PromotionRule`, the spec's, read from `[learning.knowledge]`), this mechanism alone still does it, so bug-fce0a7's
lead-call test "a lesson admitted on its own pass stays Transient" cannot pass yet. `lifecycle.rs`'s test
`an_observation_confirms_its_own_entry_once_and_context_entries_once` asserts Working after the first pass for this
reason.

Two more tier movers exist beside confirmations: `KnowledgeStore::maybe_adjust_tier` (from `update_confidence` and
`record_usage`: confidence >= 0.9 makes an entry Consolidated, <= 0.2 Transient) and falsifier immunity
(`crud.rs`, `IMMUNITY_OBSERVATIONS` survived observations make it Consolidated).

## Why it matters

Tier sets an entry's half-life (`KnowledgeTier::multiplier`: Transient 0.1, Working 0.5, Consolidated 1.0, Persistent
5.0), and freshness drives retrieval: a one-pass lesson keeps five times the half-life the spec gives it. Goal:
learning. Related: bug-fce0a7.

## Where

`crates/roko-neuro/src/knowledge_store/scoring.rs::normalize_entry_tier`, `::inferred_retention_tier`;
`crates/roko-neuro/src/knowledge_store/mod.rs::maybe_adjust_tier`.

## Current state

Found while fixing bug-fce0a7 (refactor round 2026-12-09, branch work/refactor-learn). No recorded decision covers
the kind-based tiers; they date from the knowledge store's early checkpoints.

## Plan

A design call first (the lead, or Will if it touches retention policy he owns):
1. Spec everywhere: ingest keeps the tier an entry arrives with (Transient for a runtime lesson), and only
   `PromotionRule` promotes; kind keeps setting the half-life (`KnowledgeKind::default_half_life_days`), not the tier.
2. Keep kind-based starting tiers for some sources (imports, dreams) and exempt runtime lessons.
Then a test `a_lesson_admitted_on_its_own_pass_stays_transient` (bug-fce0a7's lead call) and a replay on a copy of a
real store to count how many entries would change tier.

## Done when

`[[verify]]` passes: a runtime lesson admitted on its own pass is Transient, and a second confirmation from another run
makes it Working.

## Notes

Existing stores keep their tiers unless a migration is decided separately.
