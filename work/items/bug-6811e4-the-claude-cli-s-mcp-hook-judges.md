+++
id = "bug-6811e4"
kind = "bug"
title = "The Claude CLI's MCP hook judges every MCP tool as unannotated and applies no server tier, so under a contract an implementer may call no MCP tool, not even a read-only one"
status = "open"
triage = "unverified"
severity = "p3"
goal = "truth"
size = "M"
subsystem = ["roko-agent/claude-cli"]
created = 2026-12-28
updated = 2026-12-28
source = "audit safety-r2 SR2-06 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/safety-r2.md#SR2-06"
anchors = ["crates/roko-agent/src/claude_cli_agent/hook.rs::mcp_verdict", "crates/roko-agent/src/claude_cli_agent/mcp_grants.rs::resolve", "crates/roko-agent/src/mcp/config.rs::check_server_names"]
links = { depends_on = [], blocks = [], related = ["gap-6cbbe6", "bug-fce8cc", "gap-20e58c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn an_implementer_may_call_a_read_only_mcp_tool' crates/roko-agent/src && grep -rqw 'fn a_sandboxed_servers_annotated_write_tool_is_refused_by_tier' crates/roko-agent/src && grep -rqw 'fn loading_a_config_refuses_a_server_name_with_a_double_underscore' crates/roko-agent/src && grep -rqw 'fn a_run_under_a_contract_hands_its_mcp_hook_the_servers_tools' crates/roko-agent/src && cargo test -p roko-agent --lib -- an_implementer_may_call_a_read_only_mcp_tool a_sandboxed_servers_annotated_write_tool_is_refused_by_tier loading_a_config_refuses_a_server_name_with_a_double_underscore a_run_under_a_contract_hands_its_mcp_hook_the_servers_tools"
+++

## Problem

The Claude CLI's MCP hook (`crates/roko-agent/src/claude_cli_agent/hook.rs::mcp_verdict`) judged every MCP tool as
`annotations: None`, a tool that may write and reach the network, because Claude Code tells the hook nothing of a
tool. So under a contract an implementer or an auto-fixer, whose loop has no network, could call no MCP tool at
all, not even roko-mcp-code's read-only `search` (red on the warm binary: `roko hook pre-tool-use mcp
'<implementer contract>'` with `mcp__code__search` answered `BLOCKED: ... code.search requires ToolPermission {
read: true, write: true, ..., network: true }`). The hook never applied `check_tool_tier`, so a server's tier did
not reach a Claude CLI run's calls. And it split `mcp__a__b__c` at the first `__` (server `a`), while roko names a
server `a__b`'s tool `a__b.c`, so a `ForbiddenTools` entry for such a server's tool did not match.

## Why it matters

The safety audit's SR2-06 (`tmp/refactor-2026-12-09/r3/audit/safety-r2.md`): fail-closed, but a Claude CLI agent
could not use read-only MCP servers under a contract, and the tier, which roko's own loop applies to every MCP
call, did not hold on the Claude CLI.

## Where

- `crates/roko-agent/src/claude_cli_agent/mcp_grants.rs`: `resolve` (each stdio server's `tools/list`, cached per
  config), `McpToolGrants` (what each tool needs by its annotations, each server's tier; `judge`, `write`,
  `read_verified`).
- `crates/roko-agent/src/claude_cli_agent.rs`: a run under a contract (`with_contract`) resolves the grants
  before it spawns and writes them to a file of its own, which the MCP hook's command names with its SHA-256.
- `crates/roko-agent/src/claude_cli_agent/hook.rs::mcp_verdict`: the role's tool policy, then the server's tier.
- `crates/roko-agent/src/mcp/config.rs::check_server_names`: loading a config refuses a server name with `__`.
- `crates/roko-agent/src/mcp/bridge.rs::list_mcp_server_tools`: one server's tools, its process stopped after.

## Current state

Fixed on `work/r3-adapter-contracts` as the audit proposed. The hook checks the grants file's digest before it
reads it, since the agent it guards can write files: a changed file refuses every MCP call. A tool nobody listed
(an HTTP server's, a server that did not answer) is held to the MCP spec's defaults on its server's tier, or
`sandboxed` for a server the grants do not know. A listing in which a server failed is not cached. The exact-name
rule of bug-fce8cc is unchanged: the contract's own `allowed_tools` lifts the role grant, the tier still holds.

## Plan

As the audit: list at spawn, cache per config, hand the hook a file named on its command line, check
`check_tool_tier` and `EffectiveToolPolicy` with the real bits, refuse `__` in server names at config load.

## Done when

The `[[verify]]` passes: an implementer may call a `sandboxed` server's read-only, closed-world `search`; a
`sandboxed` server's annotated write tool is refused by tier for an implementer, whose own grant covers writing;
loading a config refuses `roko__github`; and a run under a contract hands its hook the grants file with its digest.

## Notes

The listing starts each stdio server once per config in a process (5 s per step at most,
`DEFAULT_MCP_DISCOVERY_TIMEOUT_SECS`); a run without a contract or with an MCP config the caller passes in
Claude Code's shape still works, the latter's servers at the default tier.
