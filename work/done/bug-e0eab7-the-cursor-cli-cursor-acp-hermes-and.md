+++
id = "bug-e0eab7"
kind = "bug"
title = "The Cursor CLI, Cursor ACP, Hermes and OpenClaw adapters read no agent contract, so a role's forbidden tools, its allowlist and the researcher-only network never reach those agents"
status = "done"
triage = "verified"
severity = "p1"
goal = "truth"
size = "M"
subsystem = ["roko-agent/provider"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "f8d1d157b"
source = "refactor round 3 cli-agent-policy worker, bug-1c8d6f Notes (2026-12-28)"
discovered_from = "work:bug-1c8d6f"
anchors = ["crates/roko-agent/src/provider/contract_support.rs::unenforced_restriction", "crates/roko-agent/src/provider/cursor_cli.rs::CursorCliAdapter", "crates/roko-agent/src/provider/cursor_acp.rs::CursorAcpAdapter", "crates/roko-agent/src/provider/hermes.rs::HermesProviderAdapter", "crates/roko-agent/src/provider/openclaw.rs::OpenClawProviderAdapter", "crates/roko-cli/src/dispatch/provider.rs::validate_contract_support"]
links = { depends_on = [], blocks = [], related = ["bug-1c8d6f", "gap-baab0a", "gap-499894", "gap-e44df9", "gap-637817", "gap-bafc59", "bug-cc24e9"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'pub fn unenforced_restriction' crates/roko-agent/src/provider/contract_support.rs && grep -rqw 'fn cursor_cli_adapter_refuses_a_contract_it_cannot_enforce' crates/roko-agent/src && grep -rqw 'fn cursor_acp_adapter_refuses_a_contract_it_cannot_enforce' crates/roko-agent/src && grep -rqw 'fn hermes_adapter_refuses_a_contract_it_cannot_enforce' crates/roko-agent/src && grep -rqw 'fn openclaw_adapter_refuses_a_contract_only_its_acp_session_cannot_enforce' crates/roko-agent/src && grep -rqw 'fn the_factory_refuses_a_contract_its_provider_cannot_enforce' crates/roko-agent/src && grep -rqw 'fn agents_held_to_no_restriction_cannot_take_a_restricting_contract' crates/roko-cli/src && cargo test -p roko-agent --lib -- cursor_cli_adapter_refuses_a_contract_it_cannot_enforce cursor_acp_adapter_refuses_a_contract_it_cannot_enforce hermes_adapter_refuses_a_contract_it_cannot_enforce openclaw_adapter_refuses_a_contract_only_its_acp_session_cannot_enforce the_factory_refuses_a_contract_its_provider_cannot_enforce && cargo test -p roko-cli --lib agents_held_to_no_restriction_cannot_take_a_restricting_contract"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:29:32Z"
commit = "f8d1d157b"
executor = "claude-agent"
via = "manual"
model = "claude-opus-5-5"
forced = false
evidence = "f8d1d157b: provider/contract_support.rs says what a contract restricts in an agent that runs its own tools (allowlist, forbidden tools, network via role_network) and ProviderAdapter::contract_enforcement what each adapter holds its agent to (default: all for a roko tool-loop adapter, none otherwise). Claude and Gemini CLIs hold all three, Codex all but an allowlist (its ToolAllowlistUnsupported check is now this one), an OpenClaw infer run all three (no tool); the Cursor CLI, the Cursor ACP fallback, Hermes on every transport and an OpenClaw ACP session hold none, so create_agent_for_model, each such adapter and roko-cli validate_contract_support refuse a contract that restricts anything, naming the restriction (AgentCreationError::ContractUnenforceable, ProviderDispatchError::ContractUnsupported), and failover passes over them. Red first: the four adapter tests failed on HEAD adapters, each building its agent under the implementer contract; green after. rcargo test -p roko-agent 2274 passed 0 failed 28 ignored; -p roko-acp 253 passed; -p roko-cli --lib dispatch 717 passed 1 ignored; failover 32 passed; clippy on the three crates -D warnings clean; nightly fmt. Mapping the Cursor CLI and Hermes one-shot is gap-bafc59 and gap-637817; bug-cc24e9 filed."
+++

## Problem

Dispatch accepts a contract for the Cursor CLI, Cursor's ACP fallback, Hermes and OpenClaw
(`crates/roko-cli/src/dispatch/provider.rs::validate_contract_support` listed every kind as able to take one),
and every Graph attempt carries one (`graph_task_dispatch/try_run.rs`, `agent_contract: Some(task_contract(..))`).
But none of those four adapters reads `AgentOptions::agent_contract`
(`crates/roko-agent/src/provider/{cursor_cli,cursor_acp,hermes,openclaw}.rs`). So a role's forbidden tools, its
allowlist (the restricted fallback's empty one included), its role grant and the researcher-only network
(Will's decision of 2026-12-17, `safety::role_network`) never reach those agents: an implementer, a reviewer or a
role roko ships no contract for runs with every tool the agent runtime has, the web included. Found by round 3's
CLI-agent-policy worker (bug-1c8d6f's Notes).

What each one runs:

- Cursor CLI: `agent --force --approve-mcps ... acp`; its own shell, file and web tools, every command approved,
  and the MCP servers of the user's own Cursor configuration.
- Cursor ACP fallback: one `/v1/prompt` request runs Cursor's remote agent loop; the request names no tool.
- Hermes: its own agent loop and toolsets on all three transports. The HTTP gateway and an ACP session take their
  toolsets from Hermes' own configuration; the one-shot CLI is given none.
- OpenClaw: an ACP session runs the gateway's own loop, with the gateway's MCP servers and permission requests
  roko approves wholesale. `openclaw infer model run` is one model call with no tool.

## Why it matters

Goal `truth`: missing or unknown safety contracts fail closed (CLAUDE.md, "Architecture"). These adapters failed
open. The Claude, Codex and Gemini CLI adapters map the contract (bug-1c8d6f, gap-499894, gap-baab0a); these four
did nothing.

## Where

- `crates/roko-agent/src/provider/contract_support.rs`: what a contract restricts (`ContractRestriction`: the
  allowlist, the forbidden tools, the network) and what an adapter holds its agent to (`ContractEnforcement`,
  `ProviderAdapter::contract_enforcement`); `unenforced_restriction`, `refuse_unenforced_contract`.
- `crates/roko-agent/src/provider/mod.rs::create_agent_for_model`: refuses before any adapter builds an agent.
- The four adapters, which refuse in their own `create_agent` too, for a caller that builds through them directly.
- `crates/roko-cli/src/dispatch/provider.rs::validate_contract_support`: asks the same question before a call, so
  Graph failover passes over the provider (class `contract_unsupported`).

## Current state

Fixed on `work/r3-adapter-contracts`: each adapter declares what it enforces. roko's own tool loops and the Claude
and Gemini CLIs hold every restriction; Codex holds forbidden tools and the network but no allowlist (its old
`ToolAllowlistUnsupported` refusal is now this check); an OpenClaw `infer` run holds every one by construction (no
tool); the Cursor CLI, the Cursor ACP fallback, Hermes on every transport and an OpenClaw ACP session hold none, so a
contract that restricts anything is refused for them, naming the restriction, and one that restricts nothing (a
researcher's with no denials) runs as before. A new adapter holds none unless it runs roko's tool loop.

## Plan

1. One function says what a contract restricts and one per adapter what it holds its agent to.
2. Refuse at the agent factory, in each adapter that cannot hold all three, and in dispatch before the call.
3. Map what the adapters' CLIs could take later, each verified against the real CLI: Hermes one-shot's
   `--toolsets` (gap-637817), and the Cursor CLI's permission rules and sandbox (gap-bafc59; gap-e44df9 is its
   command guard).

## Done when

The `[[verify]]` passes: per adapter, a contract with forbidden tools (and one that keeps its role off the network,
and the restricted fallback's empty allowlist) is refused with the restriction named, an OpenClaw `infer` run takes
it, the factory refuses it for every caller, and dispatch refuses it before any call.

## Notes

A Graph task always carries a contract and every bundled role's restricts something (every role but the
researcher is kept off the network, and the researcher may not edit or run commands), so these providers take no
Graph task until a mapping lands; failover moves the task to a provider that can enforce it. A Hermes one-shot
run also starts in roko's own directory rather than the attempt's (bug-cc24e9, found here).
