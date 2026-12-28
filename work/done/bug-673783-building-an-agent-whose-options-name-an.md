+++
id = "bug-673783"
kind = "bug"
title = "Building an agent whose options name an MCP config blocks the calling thread for the whole MCP discovery, std::thread::spawn(..).join() inside a tokio runtime: chat, serve's webhook dispatch and a Graph run's current-thread runtime stop while servers start"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-agent/provider"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "2dc1533e4"
source = "audit async-concurrency ASYNC-10 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/async-concurrency.md#ASYNC-10"
anchors = ["crates/roko-agent/src/provider/openai_compat.rs::block_on", "crates/roko-agent/src/provider/mod.rs::create_agent_for_model", "crates/roko-agent/src/model_call_service.rs::ModelCallService::execute", "crates/roko-serve/src/dispatch.rs::build_agent"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn mcp_discovery_leaves_the_callers_runtime_running' crates/roko-agent/src && grep -q 'create_agent_for_model_async' crates/roko-agent/src/model_call_service.rs && cargo test -p roko-agent --lib mcp_discovery_leaves_the_callers_runtime_running"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:31:24Z"
commit = "2dc1533e4"
forced = false
evidence = "2dc1533e4: create_agent_for_model_async builds an agent whose options make it discover MCP tools (mcp_config with no runtime or tools found before) on the tokio blocking pool under the caller thread scoped safety layer, and awaits it; any other agent is built in place. ModelCallService::execute, the Graph dispatcher run_agent_result_bridge_with_tools_and_cli_mcp and serve webhook dispatch (build_agent, now async) use it; discovery keeps its own runtime, owned by the agent. Test mcp_discovery_leaves_the_callers_runtime_running: current-thread runtime, a fake MCP server that answers initialize only once a task beside the build has written a file. Red: built through the sync create_agent_for_model (the path these callers used), the task never ran and initialize timed out after 5 s. Green through the async constructor. rcargo test -p roko-agent lib 2090 passed (and 100 targeted after the final edit), roko-serve lib 963 passed, roko-cli lib 913 passed (dispatch::provider included); clippy roko-agent clean."
+++

## Problem

An agent whose options name an MCP config (`AgentOptions::mcp_config`, with no pre-discovered runtime) discovers
its MCP tools while it is built: `tool_registry_for_options` (roko-agent `provider/openai_compat.rs`, used by the
OpenAI-compatible, Anthropic API, Gemini, Perplexity and Cerebras adapters) starts each server and waits for its
`initialize` and `tools/list`. Construction is synchronous, so inside a tokio runtime the helper `block_on` runs
the discovery on a new OS thread and joins it: the calling thread waits for the whole discovery, up to
`MCP_DISCOVERY_TIMEOUT` per stage and server.

The callers are async: `ModelCallService::execute` (chat sessions and every other model-call service user),
the Graph dispatcher's `run_agent_result_bridge_with_tools_and_cli_mcp` when the factory's one-time discovery
failed and each task retries it, and serve's webhook dispatch (`TemplateAgentDispatcher::dispatch`). Each blocks
a runtime worker, and a Graph run blocks its own current-thread runtime: heartbeats, the conductor ticker and live
output stop for as long as discovery takes.

## Why it matters

A slow or hung MCP server freezes whatever runs beside the agent being built, for seconds at a time.

## Where

- `crates/roko-agent/src/provider/openai_compat.rs`: `block_on`, `tool_registry_for_options`.
- `crates/roko-agent/src/provider/mod.rs::create_agent_for_model` (the one constructor).
- The async callers: `crates/roko-agent/src/model_call_service.rs` (`execute`),
  `crates/roko-cli/src/dispatch/provider.rs` (`run_agent_result_bridge_with_tools_and_cli_mcp`),
  `crates/roko-serve/src/dispatch.rs` (`TemplateAgentDispatcher::dispatch`, `build_agent`).

## Current state

Audit finding ASYNC-10 (`tmp/refactor-2026-12-09/r3/audit/async-concurrency.md`, p3), re-checked against
6cc95ee07: the `Handle::try_current().is_ok()` branch of `block_on` spawns a thread and joins it. Graph runs pass
`pre_discovered_mcp_runtime` when the factory's discovery worked.

## Plan

Give async callers `create_agent_for_model_async`: when the options make construction discover MCP tools, it
builds the agent on tokio's blocking pool and awaits it, with the caller's scoped safety layer carried over;
otherwise it builds it in place. The awaiting task yields, so no runtime worker waits on a server. The three async
callers use it; sync callers keep `create_agent_for_model`. Discovery keeps its own runtime, which the agent owns,
so its MCP clients live as long as the agent, as before.

## Done when

The verify passes: on a current-thread runtime, another task keeps running while an agent is built against an MCP
server whose `initialize` waits for that task.

## Notes

The audit's alternative, making provider construction async, would change all twelve adapters' API.
