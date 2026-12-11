+++
id = "gap-38e879"
kind = "gap"
title = "Four OpenAI-compatible chat clients with two URL rules: a model without tools on base_url https://api.openai.com/v1/ posts to /v1/v1/chat/completions (and z.ai's base to .../v4/v1/...), and its 429s bypass the shared rate limiter, circuit breaker and provider health"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "L"
subsystem = ["roko-agent/provider"]
created = 2026-12-09
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "3bc73b928"
source = "audit agent-providers PROV-07 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RB1 (providers)"
anchors = ["crates/roko-agent/src/openai_compat_backend.rs::OpenAiCompatLlmBackend", "crates/roko-agent/src/codex_agent.rs::CodexAgent", "crates/roko-agent/src/provider/openai_compat.rs::base_url_for_codex", "crates/roko-agent/src/gemini/compat.rs::GeminiCompatAgent", "crates/roko-agent/src/hermes/http_adapter.rs::HermesHttpAgent"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["find-9e9448", "bug-cdf0a9"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqw 'fn base_url_for_codex' crates/roko-agent/src && grep -rqw 'fn a_no_tools_model_on_a_v1_base_with_a_trailing_slash_posts_to_v1_chat_completions' crates/roko-agent/src && cargo test -p roko-agent --lib a_no_tools_model_on_a_v1_base_with_a_trailing_slash_posts_to_v1_chat_completions"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T01:48:50Z"
commit = "3bc73b928"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "OpenAiCompatLlmBackend is the one OpenAI-compatible client with one URL rule (chat_endpoint): OpenAiCompatAdapter builds the same ToolLoopAgent for models without tools (no tools, one iteration); CodexAgent, GeminiCompatAgent, base_url_for_codex and base_url_for_tool_loop are deleted; tool_loop::backends::openai_compat_client configures every OpenAI-wire kind; Perplexity chat and tool loop call through it; the client holds the provider max_concurrent permit. Red first: a_no_tools_model_on_a_v1_base_with_a_trailing_slash_posts_to_v1_chat_completions failed with POST /v1/v1/chat/completions and the no-v1 case with POST /api/paas/v4/v1/chat/completions; both pass. rcargo test -p roko-agent: lib 2067 passed, integration targets pass; clippy -D warnings clean."
+++

## Problem

roko has four live OpenAI-compatible chat clients with two URL rules:

| Client | Path it posts to | Shared limiter, circuit breaker, Retry-After |
|---|---|---|
| `OpenAiCompatLlmBackend` (openai_compat_backend.rs), for models with `supports_tools` | `{base}/chat/completions` | yes |
| `CodexAgent` (codex_agent.rs), for models without tools; also wrapped by `GeminiCompatAgent` (gemini/compat.rs) | `{base}/v1/chat/completions` | no |
| `HermesHttpAgent` (hermes/http_adapter.rs), Hermes with `base_url` set | `/v1/chat/completions` | no |
| Perplexity (perplexity/wire.rs, chat.rs) | `{base}/chat/completions` | no |

`provider/openai_compat.rs::base_url_for_codex` patches between the rules by stripping a literal `/v1` suffix, so
the same `[providers.x] base_url` means two things depending on a model flag, and two shapes break on a no-tools
model (checked by reading the code, 2026-12-09):

- `https://api.openai.com/v1/` (trailing slash): the suffix strip fails, `CodexAgent::with_base_url` then trims the
  slash, and the call goes to `https://api.openai.com/v1/v1/chat/completions`;
- a base without `/v1`, such as z.ai's `https://api.z.ai/api/paas/v4`: the call goes to
  `.../paas/v4/v1/chat/completions`.

A 429 on the no-tools path never reaches the process-wide `shared_rate_limiter()` that bug-4b6844 and bug-62ae1e
built, and provider health learns nothing from it. Four copies of request building, usage parsing and error
mapping drift independently (find-f4155c and bug-cdf0a9 unified the HTTP error rule only for the tool-loop
backends).

## Why it matters

Configuration means different things per model; a no-tools model on a common base URL 404s; rate limiting and
provider health cover only the tool-loop path.

## Where

- `crates/roko-agent/src/openai_compat_backend.rs::OpenAiCompatLlmBackend` (the client to keep)
- `crates/roko-agent/src/codex_agent.rs::CodexAgent`, `crates/roko-agent/src/provider/openai_compat.rs::base_url_for_codex`
- `crates/roko-agent/src/gemini/compat.rs::GeminiCompatAgent`, `crates/roko-agent/src/hermes/http_adapter.rs::HermesHttpAgent`
- `crates/roko-agent/src/perplexity/wire.rs`

## Current state

Done on work/refactor-providers2 (2026-12-11, RG1). `OpenAiCompatLlmBackend` is the one OpenAI-compatible
client and `chat_endpoint` its one URL rule. The OpenAI-compatible (and Cerebras) adapter builds the same
`ToolLoopAgent` for every model; a model without tools gets no tools, one iteration and no hand-off check.
`CodexAgent`, `GeminiCompatAgent` (its Gemini no-tools path is `gemini_tool_loop_agent` with no tools, at the same
`/v1beta/openai/v1/chat/completions`), `base_url_for_codex` and `base_url_for_tool_loop` are deleted.
`tool_loop::backends::openai_compat_client` configures the client for every OpenAI-wire kind; Perplexity's chat and
tool-loop backend call through it; the client holds the provider's `max_concurrent` permit per call. Hermes HTTP
already wrapped the backend (the table above was wrong about its limiter). Red first: the verify's test failed with
`POST /v1/v1/chat/completions` and a z.ai-shaped base with `POST /api/paas/v4/v1/chat/completions`.

Left for later: `PerplexityChatAgent` and `PerplexityToolLoopAgent` could become `ToolLoopAgent` plus a
`pplx_meta` post-processor (bug-3e0482 is a no-tools system-prompt drop found on the way).

## Plan

1. Characterise first: port `CodexAgent`'s tests (request body: `max_completion_tokens` switch, `extra_body_params`,
   input messages with images, usage parsing, error mapping) to run against the backend, and add a red test that a
   `supports_tools = false` model on `base_url = "https://api.openai.com/v1/"` posts to `/v1/chat/completions` (and
   one for a base without `/v1`).
2. Give `OpenAiCompatLlmBackend` a single-call entry (`complete_once`, or run `ToolLoopAgent` with no tools and
   `max_iterations = 1`) so the no-tools path goes through the same limiter, circuit breaker, Retry-After and
   `classify_http_failure`.
3. `provider/openai_compat.rs` builds that for no-tools models; `GeminiCompatAgent` and `HermesHttpAgent` construct
   the same backend with their base URL and headers; Perplexity keeps only its citation and search-result parsing,
   as a response post-processor over the backend's reply.
4. Delete `CodexAgent` and `base_url_for_codex`: one URL rule, `{base}/chat/completions`, where the base includes
   `/v1`. Note in the config docs that a no-tools model's `base_url` now means the same as a tool model's (a base
   configured without `/v1` for a no-tools model, which only worked through the patch, must add it).
5. Delete the test-only `OpenAiAgent` with it once `provider_proof_matrix.rs` is ported (see the PROV-06 follow-up).

## Done when

The verify passes: a no-tools model on a trailing-slash `/v1` base posts to `/v1/chat/completions`, and the
codex-style `{base}/v1/chat/completions` endpoint is gone from production code.

## Notes

- The Hermes HTTP tier is a user-facing transport (provider `base_url` set); check its headers and auth survive.
- `CodexAgent`'s name is historical: it is the plain OpenAI-compatible chat agent, not the Codex CLI.
- Source: tmp/refactor-2026-12-09/audit/agent-providers.md, PROV-07 (size L, about -2,500/+200 lines).
