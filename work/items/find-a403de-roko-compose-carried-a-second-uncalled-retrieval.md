+++
id = "find-a403de"
kind = "finding"
title = "roko-compose carried a second, uncalled retrieval design: the bidding context provider, its Graph cells, the unified retrieval bidder, reranker and dense embeddings, and five more modules with no caller (about 11,000 lines)"
status = "open"
triage = "verified"
severity = "p2"
goal = "core"
size = "L"
subsystem = ["roko-compose"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "audit compose-acp COMP-10 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-compose/src/lib.rs", "crates/roko-compose/src/context_assembler.rs", "crates/roko-execution/src/prompt/mod.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["gap-ff152d", "gap-7e2039", "gap-fbcd13", "gap-e891a5"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-compose/src/graph_cells && test ! -e crates/roko-compose/src/context_provider.rs && test ! -e crates/roko-cli/tests/rag_demo_proof.rs && ! grep -rqE 'register_compose_cells|UnifiedRetrievalContextBidder|build_cognitive_workspace|compress_section|ContextBidderRegistry|TaskBriefGenerator|SymbolResolver|reranker_for_config|dense_embedding_adapter_for_config' crates --include='*.rs' && cargo check -p roko-cli --features cognitive-clock && cargo check -p roko-compose -p roko-execution --tests"
+++

## Problem

roko-compose carried a second retrieval design that no run uses: a bidding/auction context provider and a layer of
Graph cells around it. The plan path's prompt is built by roko-cli's `dispatch::prompt_builder::PromptAssembler`
(`RoleSystemPromptSpec` + `SystemPromptBuilder` + `PromptComposer`, with `MultiPatchForager` and roko-neuro's
`ContextSource`); none of the following is called from it or from anywhere else in production:

- `graph_cells/` (twelve files: the `compose.*@1` provider cells, `AggregateCell`, `RetrievalCell`) and
  roko-execution's `prompt/graph_registry.rs` (`register_compose_cells`, `COMPOSE_CELL_COUNT`), whose only caller
  was its own re-export;
- `context_provider.rs` (3,513 lines: `ContextProvider`, `ContextBidderRegistry`, the four bidders,
  `LearningContextBidder`, `ContextBudgets`, `PlanArtifacts`, `ContextTier`, ...), and the two modules only it used,
  `task_brief.rs` (`TaskBriefGenerator`) and `symbol_resolver.rs` (`SymbolResolver`);
- `unified_retrieval_bidder.rs` (RAG-09) and `reranker.rs` (RAG-22, used only by the bidder and the retrieval cell);
- `dense_embedding.rs` (RAG-08), `cognitive_workspace.rs` (the live `CognitiveWorkspace` is roko-core's),
  `section_compressor.rs`, `prompt_hints.rs` and `group_context_bidder.rs` (the live `GroupContextBidder` is
  roko-core's), each with no caller at all;
- `crates/roko-cli/tests/rag_demo_proof.rs`, which "proved" the unused bidder against mock dispatchers.

## Why it matters

About 11,000 lines in two competing retrieval designs, the duplicate-implementation pattern CLAUDE.md's rule 1
warns about: RAG work could land in code no run uses, and readers of compose could not tell which design runs.
Audit finding COMP-10 (tmp/refactor-2026-12-09/audit/compose-acp.md); Will approved the deletion (the plan path's
retrieval is canonical).

## Where

`crates/roko-compose/src/lib.rs` (the modules and re-exports), the files above, and
`crates/roko-execution/src/prompt/mod.rs` (the graph_registry re-export).

## Current state

Deleted. The audit expected a slim `context.rs` to keep `ContextBidder`, `ContextCandidate`, `ContextRequest`,
`ContextTier`, `PriorTaskOutput` and `SiblingTask` for task_brief.rs, foraging.rs and the parked cognitive-clock
feature. None of them is needed: task_brief.rs was itself used only by `ContextProvider`, foraging.rs needs only
roko-neuro's `ContextChunk`, `ContextSource` and `TaskInput` (now re-exported from `context_assembler.rs`, as
`ContextChunk` already was), and roko-runtime's `heartbeat_attention.rs` (cognitive-clock) defines its own
`ContextBidder` trait and `ContextCandidate` type.

The plan path's live retrieval keeps its tests in `crates/roko-cli/src/dispatch/prompt_builder.rs`
(`cached_prompt_surfaces_matching_durable_knowledge`, `knowledge_section_ignores_id_and_path_word_matches`, ...).

## Plan

Done as above. Follow-ups filed separately: the `[retrieval]` config section has no reader left.

## Done when

The verify passes: none of the deleted names is left in the workspace, and roko-compose, roko-execution and
roko-cli build and test, the latter also with `--features cognitive-clock`.

## Notes

The parked items gap-ff152d (SymbolResolver), gap-7e2039 (RAG-09), gap-fbcd13 (RAG-22) and gap-e891a5 (attention
bidder persistence) anchor code this deletes.
