+++
id = "find-9e9448"
kind = "finding"
title = "roko-agent still allows dead_code crate-wide over 33 dead items, and OpenAiAgent, metamorphosis, task_runner and spawn_persistent stay dead because tests or one live helper still hold them"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-agent"]
created = 2026-12-09
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "a5b26aec2"
source = "agent:refactor-2026-12-09 RB1 (providers), PROV-06 follow-up"
discovered_from = "audit agent-providers PROV-06 (refactor round 2026-12-09)"
anchors = ["crates/roko-agent/src/lib.rs", "crates/roko-agent/src/openai_agent.rs::OpenAiAgent", "crates/roko-agent/src/metamorphosis.rs::MorphableAgent", "crates/roko-agent/src/task_runner.rs::TaskRunner", "crates/roko-agent/tests/provider_proof_matrix.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q '^    dead_code,' crates/roko-agent/src/lib.rs && test ! -e crates/roko-agent/src/openai_agent.rs && ! grep -rqw 'MorphableAgent' crates/roko-agent/src && ! grep -rqw 'TaskRunner' crates/roko-agent/src && cargo clippy -p roko-agent --no-deps -- -D warnings"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T01:52:35Z"
commit = "a5b26aec2"
by = "RG1 providers2"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "roko-agent lib.rs no longer allows dead_code (94d8e26bb). OpenAiAgent deleted; provider_proof_matrix, provider_integration, cerebras_integration and timeout_simulation drive adapter_for_kind(kind).create_agent against scripted servers. metamorphosis.rs keeps role_transition_allowed and its matrix; task_runner.rs deleted with CostTable and ModelPricing moved to cost_table.rs and the checkpoint path to tool_loop::checkpoint; the 33 dead items deleted or cfg(test), NetworkConfinement launchers allow dead code only off their own platform. spawn_persistent, SpawnedChild and run_one_shot cancel parameter deleted in a5b26aec2. rcargo clippy -p roko-agent --no-deps -- -D warnings clean; rcargo test -p roko-agent lib 2067 passed."
+++

## Problem

`crates/roko-agent/src/lib.rs` still allows `dead_code` crate-wide, so rustc reports no dead private item in the
crate, and four pieces of PROV-06's dead code need more than a deletion:

1. **33 dead items the allow hides** (measured 2026-12-09 on work/refactor-providers after the first PROV-06 batch,
   by dropping `dead_code` from the allow and running `cargo clippy -p roko-agent --no-deps`):
   - `claude_cli_agent.rs` and `exec.rs`: `read_pipe_to_string` (one each)
   - `cursor_agent.rs`: `RequestPrompt`, `PromptRequest`, `StreamResponseMetadata`, `capture_stream_metadata`,
     `stream_response_to_json`; `openai_compat_backend.rs`: `StreamResponseMetadata`, `headers`,
     `capture_stream_metadata`, `stream_response_to_json`
   - `DEFAULT_TIMEOUT_MS` in `gemini/compat.rs`, `gemini/native.rs` and `tool_loop/backends/gemini_native.rs`;
     `gemini/native.rs::saturating_u64_to_u32`
   - `harness/acp_client.rs`: field `code`, method `is_notification`
   - `immune_evidence.rs`: `get_evidence_signal`, `query_evidence_signals`
   - `lifecycle.rs`: method `ordinal`
   - `model_call_service.rs`: fields `reason` and `fallback_used`, method `cumulative_cost_usd`
   - `process/limits.rs`: variant `LinuxFirejail`
   - `provider/anthropic_api/stream.rs`: field `started`, method `is_done`
   - `provider/codex_cli/stream.rs`: fields `command`, `exit_code`, `status`
   - `provider/mod.rs`: `tool_loop_max_iterations`, `provider_for_kind`
   - `testutil.rs`: four `turn` fields, method `as_usage`
   - `translate/openai.rs`: `parse_glm_response`
   - `safety/mod.rs::is_git_program` (the safety worker's area in the 2026-12-09 round)
   Some are deserialized fields serde fills: drop the field where the wire format allows, else read it or rename it
   with a leading underscore and say why. The set depends on the platform: `process/limits.rs` builds
   `NetworkConfinement::LinuxFirejail` only on Linux and `MacOsSeatbelt` only on macOS, so the list above (measured on
   macOS) is not CI's (Linux). Run the clippy check on both, and mark a platform-only item with
   `#[cfg_attr(not(target_os = "…"), allow(dead_code))]` rather than deleting it.
2. **`openai_agent.rs` (`OpenAiAgent`)** has no production caller, but `tests/provider_proof_matrix.rs`
   (`hermetic_openai_compat_probe`, `hermetic_openai_compat_tool_probe`, `hermetic_cerebras_api_probe`,
   `hermetic_perplexity_api_probe`, `hermetic_full_proof_matrix`, and the ignored live probes), `provider_integration.rs`,
   `cerebras_integration.rs` and `timeout_simulation.rs` drive it as a stand-in for the OpenAI-compatible, Cerebras
   and Perplexity providers, asserting its own `/chat/completions` path. Those "proof" tests prove nothing about the
   production clients (`OpenAiCompatAdapter` builds `ToolLoopAgent` over `OpenAiCompatLlmBackend`, or `CodexAgent`).
   Port them to `adapter_for_kind(kind).create_agent(..)` against the scripted server, then delete `OpenAiAgent`
   (with PROV-07, which removes `CodexAgent`).
3. **`metamorphosis.rs`**: `MorphableAgent`, `MorphError` and its own `RoleProfile` are dead, but roko-serve's
   `routes/meta.rs` calls `role_transition_allowed` (the audit missed it). Keep that function and the transition
   matrix it reads; delete the rest and the `lib.rs` re-export.
4. **`task_runner.rs`**: `TaskRunner` and its `EventBus`/`ConductorBandit`/anomaly plumbing are dead, but `CostTable`
   and `ModelPricing` are used (`model_call_service.rs`, roko-cli `dispatch_v2.rs` and `serve_runtime.rs`, roko-serve
   `service_factory.rs` and `routes/gateway.rs`, roko-learn `cost_table.rs`, through `roko_agent::CostTable`) and
   `task_id_from_context` is used (`tool_loop/agent_wrapper.rs`, `perplexity/tool_loop.rs`). Move those three first
   (PROV-15 asks whether `CostTable` should exist at all), then delete the rest.
5. **`harness/child_process_runner.rs`**: `spawn_persistent` is called only by tests, and `run_one_shot`'s
   `stdin_data` and `_cancel` parameters are passed `None` by both production callers (Hermes one-shot, OpenClaw infer).
   Its stdin branch swallows write errors outside the timeout (PROV-10).

## Why it matters

The crate-wide allow is why about 5,300 lines of dead code went unnoticed; with it gone rustc keeps the crate honest.

## Where

`crates/roko-agent/src/lib.rs` (the allow) and the files above.

## Current state

The first batch (ollama/, composition, session, harness registry and Claude parser, four dispatcher modules,
streaming.rs's unified parsers) is deleted on work/refactor-providers (see the closed PROV-06 batch item).

Done on work/refactor-providers2 (2026-12-11, RG1): `lib.rs` no longer allows `dead_code`. `OpenAiAgent` is deleted
and the tests that stood it in for real clients (provider_proof_matrix, provider_integration, cerebras_integration,
timeout_simulation) drive the production adapters (`adapter_for_kind`) against scripted servers. `metamorphosis.rs`
keeps `role_transition_allowed` and its matrix. `task_runner.rs` is deleted: `CostTable` and `ModelPricing` live in
`cost_table.rs` (still `roko_agent::CostTable`), the task checkpoint path in `tool_loop::checkpoint`.
`spawn_persistent`, `SpawnedChild` and `run_one_shot`'s unread cancel parameter are deleted. The 33 dead items are
deleted, or `cfg(test)` where only tests use them; `NetworkConfinement`'s launchers allow dead code only off their
own platform.

## Plan

Delete items 1, 3, 4 and 5 (moving what is live first), port the proof-matrix tests and delete `OpenAiAgent`, then
remove `dead_code` from `lib.rs`'s allow and keep `cargo clippy -p roko-agent --no-deps -- -D warnings` clean.

## Done when

The verify passes: `lib.rs` no longer allows `dead_code`, `openai_agent.rs` and `MorphableAgent` are gone, and clippy
is clean.

## Notes

Source: tmp/refactor-2026-12-09/audit/agent-providers.md, PROV-06 (and PROV-10, PROV-15).
