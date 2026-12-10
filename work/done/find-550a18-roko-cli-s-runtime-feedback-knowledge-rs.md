+++
id = "find-550a18"
kind = "finding"
title = "roko-cli's runtime_feedback/knowledge.rs was the deleted runner's knowledge ingestor (KnowledgeIngestionSink, NeuroKnowledgeIngestor); nothing constructed it, and the wiring census still accepted its sink name"
status = "done"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-cli/runtime_feedback"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "9c8aa3e7a"
source = "tmp/refactor-2026-12-09/audit/learn.md#LEARN-07"
anchors = ["crates/roko-cli/src/runtime_feedback/mod.rs", "crates/roko-cli/src/graph_task_dispatch/wiring.rs", "crates/roko-cli/tests/dispatch_feedback_projection_e2e.rs"]
links = { depends_on = [], blocks = [], related = ["reg-06ae9f", "bug-fce0a7"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-cli/src/runtime_feedback/knowledge.rs && ! grep -rqE 'NeuroKnowledgeIngestor|KnowledgeIngestionSink|has_sink\\(\"knowledge\"\\)' crates/ && cargo test -p roko-cli --test dispatch_feedback_projection_e2e"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T20:41:01Z"
commit = "9c8aa3e7a"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "9c8aa3e7a: runtime_feedback/knowledge.rs (KnowledgeIngestionSink, NeuroKnowledgeIngestor) deleted; the census component sink.knowledge_ingestion counts only verified_knowledge. dispatch_feedback_projection_e2e 3 passed, learning_wiring_census 4 passed."
+++

## Problem

`crates/roko-cli/src/runtime_feedback/knowledge.rs` (504 lines with tests) held the deleted Runner-v2 loop's knowledge
path: the `KnowledgeIngestor` trait, `NeuroKnowledgeIngestor` and `KnowledgeIngestionSink`, which appended
"candidates" to `.roko/learn/knowledge-candidates.jsonl` for an "offline reinforcement pass" that does not exist, and
promoted an entry through `evaluate_tier_progression_v2` right after admitting it (the band-aid behind bug-fce0a7).
No production path constructed it; reg-06ae9f's `VerifiedKnowledgeSink` replaced it on Graph runs. Its only users were
the module's tests, its `pub use`, `tests/dispatch_feedback_projection_e2e.rs` and the wiring census, which accepted a
sink named either `verified_knowledge` or `knowledge`.

## Why it matters

Dead code carrying a fourth tier-promotion call and a second candidate writer made it unclear which knowledge path
Graph runs use. Audit finding LEARN-07.

## Where

`crates/roko-cli/src/runtime_feedback/{knowledge.rs,mod.rs}`, `crates/roko-cli/src/graph_task_dispatch/wiring.rs`
(`sink.knowledge_ingestion`), `crates/roko-cli/tests/dispatch_feedback_projection_e2e.rs`.

## Current state

Deleted on branch work/refactor-learn. The e2e test keeps its episode and routing sinks; the census component
`sink.knowledge_ingestion` (its id unchanged) is satisfied only by the `verified_knowledge` sink.

## Plan

Done as above.

## Done when

`[[verify]]` passes.

## Notes

roko-neuro's own `DEFAULT_KNOWLEDGE_CANDIDATES_FILE` belongs to its admission pipeline and stays.
