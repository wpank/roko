+++
id = "gap-da31f2"
kind = "gap"
title = "In-process tool loops never grant the network capability, so web_fetch, web_search and open-world MCP tools are refused for every role"
status = "done"
triage = "verified"
last_verified = 2026-12-10
last_verified_rev = "9d091d4a8"
severity = "p2"
size = "M"
subsystem = ["roko-agent/tool_loop"]
created = 2026-12-09
updated = 2026-12-10
source = "work/refactor-safety (RB2) while fixing bug-c973f7"
anchors = ["crates/roko-agent/src/tool_loop/agent_wrapper.rs::ToolLoopAgent", "crates/roko-agent/src/dispatcher/mod.rs::ToolDispatcher"]
links = { depends_on = [], blocks = [], related = ["bug-c973f7"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn researcher_tool_loop_context_grants_network' crates/roko-agent/src && cargo test -p roko-agent --lib researcher_tool_loop_context_grants_network"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T20:16:40Z"
commit = "9d091d4a8"
forced = false
evidence = "9d091d4a8 on work/refactor-services. provider::tool_loop_capabilities grants the network per role (AgentRole::tool_permissions has it, the researcher alone, and the contract permits_network) and every in-process adapter applies it through with_tool_call_settings; read/write/exec/git unchanged. researcher_tool_loop_context_grants_network and only_a_researchers_loop_passes_a_network_tool_through_the_capability_check pass; roko-agent lib 2190 passed; clippy -p roko-agent clean."
+++

## Problem

In-process tool loops (AnthropicApi, OpenAI-compatible, Gemini native, Cerebras) build each call's `ToolContext`
from `ToolLoopAgent`'s capabilities, which default to read/write/exec/git with `network: false`
(`tool_loop/agent_wrapper.rs`, `tool_loop/context_factory.rs`), and no production caller ever calls
`ToolLoopAgent::with_capabilities` (only `roko graph run` sets context capabilities). The dispatcher's step 4
(`def.permission.satisfied_by(ctx.capabilities)`, dispatcher/mod.rs) therefore refuses every tool whose definition
needs the network: `web_fetch`, `web_search` and, since bug-c973f7 gave MCP tools the MCP spec's open-world default,
every MCP tool that does not declare `openWorldHint: false` (GitHub's included), whatever the role, a researcher too
(`AgentRole::Researcher.tool_permissions()` grants network).

## Why it matters

The role's capabilities are meant to decide this (SAFE-10's layer 5), but the context never carries them, so the
check is a constant "no network" for in-process loops while CLI agents use the network freely. Either the loops
should carry the role's `ToolPermissions` (network for researchers), or network tools should not be advertised to
them.

## Where

`crates/roko-agent/src/tool_loop/agent_wrapper.rs::ToolLoopAgent` (`capabilities`, `with_capabilities`),
`crates/roko-agent/src/dispatcher/mod.rs` step 4, the provider adapters that build `ToolLoopAgent`
(`provider/openai_compat.rs`, `provider/cerebras.rs`, `gemini/adapter.rs`).

## Current state

Open. Found while fixing bug-c973f7 (refactor round 2026-12-09, RB2).

## Plan

Thread the dispatching role's `AgentRole::tool_permissions()` (or the contract's network grant) into
`ToolLoopAgent::with_capabilities` where the provider adapters build the agent; add a test that a researcher's
in-process loop may call `web_fetch` and an implementer's may not. Decide (Will) whether implementers may use
open-world MCP tools such as GitHub's.

## Done when

The verify passes: a named test shows an in-process researcher loop's context grants network.

## Notes

Touches the dispatcher and the provider adapters (RB1's area in the 2026-12-09 round).

- 2026-12-10 (RE3, work/refactor-services): Will's decision is to grant the network per role.
  `provider::tool_loop_capabilities` grants it to a role whose `AgentRole::tool_permissions()` has it (the
  researcher alone) and whose contract `permits_network()`; read, write, exec and git stay granted to every role,
  whose contract governs those tools by name. No bundled contract lists GitHub tools, so no other role gets the
  network for them; implementers stay off it while q-d5b61d waits for Will.
