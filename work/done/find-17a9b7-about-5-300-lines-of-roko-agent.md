+++
id = "find-17a9b7"
kind = "finding"
title = "About 5,300 lines of roko-agent had no caller anywhere in the workspace (ollama/, composition, session, the harness registry and its Claude parser, four dispatcher caches and monitors, streaming.rs's unified parsers), hidden by the crate-wide dead_code allow"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-agent"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "105c1609f"
source = "audit agent-providers PROV-06 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RB1 (providers)"
anchors = ["crates/roko-agent/src/lib.rs", "crates/roko-agent/src/harness/mod.rs", "crates/roko-agent/src/dispatcher/mod.rs", "crates/roko-agent/src/streaming.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["find-9e9448"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-agent/src/ollama && test ! -e crates/roko-agent/src/composition.rs && test ! -e crates/roko-agent/src/session.rs && test ! -e crates/roko-agent/src/harness/registry.rs && test ! -e crates/roko-agent/src/harness/claude_parser.rs && test ! -e crates/roko-agent/src/dispatcher/result_cache.rs && ! grep -rqw 'UnifiedStreamEvent' crates/roko-agent/src && cargo test -p roko-agent --lib streaming::"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T19:44:37Z"
commit = "105c1609f"
by = "commit trailer"
executor = "unknown"
forced = false
evidence = "105c1609f on work/refactor-providers. Deleted ollama/ (OllamaAgent, OllamaLlmBackend, format), composition.rs, session.rs, harness/registry.rs (HarnessRegistry), harness/claude_parser.rs (ClaudeStreamJsonParser), dispatcher/dedup_cache.rs, result_cache.rs, alert.rs and emit_metric.rs, and streaming.rs's UnifiedStreamEvent, StreamJsonParser, OpenAiSseParser and ClaudeCliParser, with their tests, module declarations, lib.rs re-exports and doc mentions (lib.rs header, harness/mod.rs, harness/events.rs, provider/mod.rs, crate README, v3 extensibility docs); 24 files, -5373 lines. cargo test -p roko-agent passes (lib 2251, every integration target, doctests); clippy -p roko-agent clean; a grep over crates, apps and benchmarks finds no use of a deleted item. The rest of PROV-06 (OpenAiAgent, metamorphosis, task_runner, spawn_persistent, the dead_code allow) is find-9e9448."
+++

## Problem

roko-agent carried about 5,300 lines with no caller anywhere in the workspace, hidden by the crate-wide
`#![allow(dead_code)]` in `lib.rs` (and by `pub mod`, which keeps rustc from calling a public item dead):

- `ollama/` (`OllamaAgent`, `OllamaLlmBackend` and its format module): there is no `ProviderKind::Ollama`; an Ollama
  model runs through the OpenAI-compatible adapter. `translate/ollama.rs` (`OllamaTranslator`, the live translator for
  `ToolFormat::OpenAiJson`) is a different module and stays.
- `composition.rs` (`CompositeAgent`, `AgentComposition`, `MergeStrategy`, `SkillSelector`)
- `session.rs` (`AgentInvocationSession`, `WarmReusePolicy`, `validate_resume_request`, ...)
- `harness/registry.rs` (`HarnessRegistry`) and `harness/claude_parser.rs` (`ClaudeStreamJsonParser`, a third Claude
  stream-json parser)
- `dispatcher/dedup_cache.rs`, `result_cache.rs`, `alert.rs`, `emit_metric.rs`
- `streaming.rs`'s `UnifiedStreamEvent`, `StreamJsonParser`, `OpenAiSseParser` and `ClaudeCliParser`

Several describe architectures roko does not run (a harness registry, composite agents, warm session reuse),
which misleads readers and every audit that has to read them.

## Why it matters

About 4% of the crate that every refactor, grep and audit must read for nothing.

## Where

- `crates/roko-agent/src/lib.rs` (module declarations, re-exports, the header's list of implementations)
- `crates/roko-agent/src/harness/mod.rs`, `crates/roko-agent/src/dispatcher/mod.rs`, `crates/roko-agent/src/streaming.rs`

## Current state

Deleted on work/refactor-providers with their tests, re-exports and doc mentions (crate README, lib.rs header,
`harness/mod.rs`'s "adding a harness" steps, `harness/events.rs`, `provider/mod.rs`, the v3 extensibility docs).

Not in this batch (each needs more than a deletion; see the follow-up item): `openai_agent.rs` (tests still drive
it, `provider_proof_matrix.rs` among them), `metamorphosis.rs` (roko-serve calls its `role_transition_allowed`, which
the audit missed), `task_runner.rs` (`CostTable`, `ModelPricing` and `task_id_from_context` must move first), and
`ChildProcessRunner::spawn_persistent` with `run_one_shot`'s unused `stdin_data`/`cancel` parameters.

## Plan

Delete the modules above, their tests and every declaration, re-export and doc that names them.

## Done when

The verify passes: the deleted modules are gone and roko-agent's tests pass.

## Notes

Source: tmp/refactor-2026-12-09/audit/agent-providers.md, PROV-06.
