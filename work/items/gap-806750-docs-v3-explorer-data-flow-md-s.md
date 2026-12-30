+++
id = "gap-806750"
kind = "gap"
title = "docs/v3/explorer/data-flow.md's Knowledge Query scenario draws a retrieval plan prompts do not use: SystemPromptBuilder querying the store, HDC lookup, a decay filter and mood-congruent retrieval"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "refactor round 4 wave 3 worker r4-docs-site, closing gap-a076c8, 2026-12-30"
discovered_from = "gap-a076c8"
anchors = ["docs/v3/explorer/data-flow.md:228", "crates/roko-cli/src/dispatch/prompt_builder.rs::collect_neuro_knowledge_cached", "crates/roko-neuro/src/knowledge_store/query.rs::query"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-a076c8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'Compose->>Neuro|contrarian|Filter by decay curve' docs/v3/explorer/data-flow.md"
+++

## Problem

docs/v3/explorer/data-flow.md's "4. Knowledge Query" scenario says it shows "how knowledge is retrieved, scored,
and used during prompt composition", and draws a retrieval that a plan task's prompt does not use:

- `SystemPromptBuilder (roko-compose)` calls `query("rate limiting", context)` on the `KnowledgeStore` (line 242).
  The builder reads nothing itself ("no `std::fs`. All content arrives via builder methods", its module doc).
- The store encodes the query as a 10,240-bit HDC vector and ranks by cosine similarity, filters by a decay curve
  with "4 variants" (roko-core), by validation tier, and asks `DaimonState` for "85% standard / 15% contrarian
  retrieval" (lines 245-260).

What a plan prompt does (`crates/roko-cli/src/dispatch/prompt_builder.rs::collect_neuro_knowledge_cached`): it
reads the knowledge entries of the run's prompt-cache snapshot (taken once when the run starts,
`dispatch/prompt_cache.rs`), keeps those with at least `MIN_TOPIC_OVERLAP` (2) of the task's topic terms as whole
words and at least `MIN_KNOWLEDGE_CONFIDENCE`, ranks them by that overlap and then confidence, shows the best
`KNOWLEDGE_SLOTS` (3), and withholds a dream's entry no run has confirmed. No HDC vector, decay curve or affect
enters it. `KnowledgeStore::query` (`crates/roko-neuro/src/knowledge_store/query.rs`), which `roko knowledge
query` uses, scores keyword overlap times confidence, recency and a confirmation boost, adding HDC similarity
only with the `hdc` feature.

## Why it matters

Goal tooling: gap-a076c8 redrew this page's Plan Execution and Agent Dispatch scenarios from the code and fixed
this scenario's "Layer 8 of the 9-layer prompt" note; the rest of the scenario still contradicts them.

## Where

- `docs/v3/explorer/data-flow.md`, "4. Knowledge Query" (line 228 on), and its "Knowledge Tier Progression"
  state diagram (not checked: its tiers and transitions against roko-neuro's `KnowledgeTier`).
- The code: `crates/roko-cli/src/dispatch/prompt_builder.rs` (`collect_neuro_knowledge_cached`,
  `scored_knowledge`), `crates/roko-cli/src/dispatch/prompt_cache.rs`, `crates/roko-neuro/src/knowledge_store/`.

## Current state

Unchanged by gap-a076c8 apart from the line-271 note. Not checked: whether roko-neuro's `context.rs` contrarian
slots and roko-core's decay variants run anywhere a reader of this page would reach; the 5. Dream Consolidation
scenario was not checked either.

## Plan

1. Redraw the scenario as a plan prompt's knowledge read: the run's snapshot, the topic-term ranking, the three
   slots, the dream screen, the section in the task context's domain notes.
2. If `roko knowledge query` deserves a diagram too, draw `KnowledgeStore::query` apart from it, from the code.
3. Check the tier-progression diagram against `KnowledgeTier` and its promotion code.
4. Run `python3 tools/docs_integrity/check_mermaid.py` and look at the page in a browser.

## Done when

The `[[verify]]` passes and the scenario matches the code.
