+++
id = "find-74e0d3"
kind = "finding"
title = "roko-compose still carries modules nothing calls: the 12-step enrichment pipeline (about 4,800 lines with its step prompts), agents_md.rs, context_mesh.rs and compaction.rs"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-compose"]
created = 2026-12-10
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "8bcc7da29"
source = "agent:refactor-2026-12-09 RE2 (compose), census while deleting find-a403de and find-d23ce7"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-compose/src/enrichment/mod.rs", "crates/roko-compose/src/agents_md.rs", "crates/roko-compose/src/context_mesh.rs", "crates/roko-compose/src/compaction.rs"]
links = { depends_on = [], blocks = [], related = ["find-a403de", "find-d23ce7"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-compose/src/enrichment && test ! -e crates/roko-compose/src/context_mesh.rs && ! grep -rqE 'EnrichmentPipeline|ContextMesh|AgentsMd|compact_history' crates apps --include='*.rs' && cargo check -p roko-compose --tests && cargo check -p roko-compose --features cross-cut-functors --tests"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T20:03:55Z"
commit = "8bcc7da29"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-16T18:24:19Z"
forced = false
evidence = "8bcc7da29 deletes roko-compose's enrichment/ (EnrichmentPipeline, its LLM clients, estimates, selection, validation, step prompts), agents_md.rs, context_mesh.rs and compaction.rs with their re-exports, ComposeError::Enrichment and the toml dependency, after a fresh census found no caller (no clap command, config key, registration or feature gate); docs/v3 06-COMPOSITION, the architecture rows, crate dependency graph and composition depth pages follow, and the enrichment depth page goes. The verify's static part passes; rcargo test -p roko-compose (lib 172, cache_stability 1, property_tests 12, system_prompt_snapshot 3) and --features cross-cut-functors --lib (187) pass; clippy -D warnings clean."
+++

## Problem

A census of roko-compose's public items against the rest of the workspace (crates and apps) finds no caller outside
the crate for:

- `enrichment/` (`EnrichmentPipeline`, the batch and direct LLM clients, estimates, validation; about 4,400 lines)
  and its step prompts (`enrichment/step_prompts.rs`, moved from `templates/prompts.rs` by find-d23ce7);
- `agents_md.rs` (`AgentsMd`, `AgentsSection`);
- `context_mesh.rs` (`ContextMesh`, `SharedContextEntry`);
- `compaction.rs` (`CompactionPolicy`, `compact_history`; roko-agent has its own compaction).

## Why it matters

More of the "built but never connected" pattern in the prompt crate: readers looking for how a plan is enriched or
how history is compacted land in code no run uses. `roko research enhance-plan` does not use the enrichment
pipeline.

## Where

The files above and their `pub mod`/`pub use` lines in `crates/roko-compose/src/lib.rs`.

## Current state

Unchanged; the audit's coverage skimmed enrichment/ and did not list the other three.

## Plan

Confirm with a fresh census, then delete them with their tests and re-exports; if the enrichment pipeline is meant to
come back for plan authoring, file that as a decision instead.

## Done when

`cargo test -p roko-compose` passes with the modules gone and `rg -n 'EnrichmentPipeline|ContextMesh|AgentsMd|compact_history' crates apps` is empty.

## Notes

Check docs/v3/06-COMPOSITION.md, which still lists the enrichment pipeline as shipping.
