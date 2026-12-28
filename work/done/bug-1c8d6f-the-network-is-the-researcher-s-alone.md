+++
id = "bug-1c8d6f"
kind = "bug"
title = "The network is the researcher's alone in roko's tool loop but not on the CLI providers: a Claude, Codex or Gemini CLI strategist, architect or auto-fixer reaches the web, and a Codex run calls the user's MCP servers unchecked"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "S"
subsystem = ["roko-agent/provider"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "87822ef9b"
source = "audit safety-r2 SR2-03 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/safety-r2.md#SR2-03"
anchors = ["crates/roko-agent/src/safety/tool_policy.rs::role_network", "crates/roko-agent/src/provider/claude_cli.rs::codex_sandbox_args", "crates/roko-agent/src/provider/claude_cli.rs::codex_network_pins", "crates/roko-agent/src/provider/gemini_cli.rs::permitted_gemini_tools", "crates/roko-agent/src/exec.rs::CodexOperationPolicy", "crates/roko-cli/src/dispatch/provider.rs::tool_policy_record"]
links = { depends_on = [], blocks = [], related = ["gap-1149ce", "gap-da31f2", "gap-baab0a", "gap-499894"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'pub fn role_network' crates/roko-agent/src/safety/tool_policy.rs && grep -rqw 'fn only_a_researchers_claude_run_keeps_the_web_tools' crates/roko-agent/src && grep -rqw 'fn only_a_researchers_codex_sandbox_reaches_the_network' crates/roko-agent/src && grep -rqw 'fn codex_web_search_is_the_researchers_and_mcp_calls_are_nobodys' crates/roko-agent/src && grep -rqw 'fn a_gemini_cli_run_reaches_the_web_only_as_a_researcher' crates/roko-agent/src && grep -rqw 'fn a_codex_attempt_records_the_network_as_the_researchers_alone' crates/roko-cli/src && cargo test -p roko-agent --lib -- only_a_researchers_claude_run_keeps_the_web_tools only_a_researchers_codex_sandbox_reaches_the_network codex_web_search_is_the_researchers_and_mcp_calls_are_nobodys a_gemini_cli_run_reaches_the_web_only_as_a_researcher && cargo test -p roko-cli --lib a_codex_attempt_records_the_network_as_the_researchers_alone"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T13:35:18Z"
commit = "87822ef9b"
executor = "claude-agent"
via = "manual"
model = "claude-opus-5-5"
forced = false
evidence = "87822ef9b: role_network (roko-agent safety, the network of tool_loop_grant) is the one network answer the CLI adapters read. Under a contract the Claude CLI adds WebFetch,WebSearch to --disallowed-tools unless the role is the researcher; Codex gets web search and sandbox network off (codex_sandbox_args, codex_network_pins), and its broker denies web_search unless role_network and every mcp_tool_call unless the role grant covers write and network, which none does (roko pins no Codex mcp_servers, so Codex calls the user own MCP servers, which roko never ranks); the Gemini CLI settings drop web_fetch and google_web_search and are written for an auto-fixer too; the Codex attempt record network_off reads the same answer. Red first on HEAD production code (the strategist kept WebFetch, network_access=true, web search and web_fetch, and its record said the network was on), green after: the five tests of the verify, the researcher keeping its web access in each. rcargo test -p roko-agent 2251 passed 0 failed 28 ignored; -p roko-acp 253 passed; -p roko-cli --lib dispatch 716 passed 1 ignored; -p roko-learn --lib 1240 passed; clippy on the four crates -D warnings clean; nightly fmt."
+++

## Problem

The network is the researcher's alone in roko's own tool loop: `tool_loop_grant` grants it only when
`role_reads_the_web(role) && contract.permits_network()` (gap-da31f2, and Will's decision of 2026-12-17 on
gap-1149ce: "the network stays the researcher's"). The CLI adapters test `contract.permits_network()` alone,
which is true for any contract that neither forbids both web tools nor holds `NoNetworkAccess`: the strategist and
the architect (their profile denies the destructive tools only) and the auto-fixer (no profile; its contract
forbids nothing). So on a CLI provider those roles reach the web:

- Claude CLI (`provider/claude_cli.rs`): `--disallowed-tools` names only the contract's forbidden tools, so a
  strategist or auto-fixer keeps WebFetch and WebSearch.
- Codex (`codex_sandbox_args`, `codex_network_pins`): a strategist gets
  `sandbox_workspace_write.network_access=true` and web search; the operation broker (`exec.rs`,
  `CodexOperationPolicy::from_contract`) lets its `web_search` run.
- Gemini CLI (`permitted_gemini_tools`): a strategist keeps `web_fetch` and `google_web_search`, and an auto-fixer
  gets no settings at all, so every built-in tool and the user's own Gemini MCP servers.
- The attempt record (`crates/roko-cli/src/dispatch/provider.rs::tool_policy_record`) said `network_off = false`
  for those Codex runs.

Codex MCP (checked, as the audit asked): roko passes Codex no `mcp_servers` override and ignores
`AgentOptions::mcp_config` for it, so Codex calls the MCP servers of the user's own Codex configuration. The broker
permits every `mcp_tool_call` unless the contract forbids an `mcp__` name, so any role can call those servers'
write tools, with no annotation or tier check.

## Why it matters

Will's decision and gap-da31f2 hold only for roko's own loop: the same role on a CLI provider can fetch from and
send to the network what it reads (exfiltration), and on Codex call MCP write tools roko never ranked.

## Where

- `crates/roko-agent/src/safety/tool_policy.rs::role_network`: the one answer (the network of `tool_loop_grant`).
- `crates/roko-agent/src/provider/claude_cli.rs`: `ClaudeCliAdapter::create_agent` (`--disallowed-tools`),
  `codex_sandbox_args`, `codex_network_pins`.
- `crates/roko-agent/src/exec.rs::CodexOperationPolicy::from_contract`: the Codex broker's policy.
- `crates/roko-agent/src/provider/gemini_cli.rs::permitted_gemini_tools`.
- `crates/roko-cli/src/dispatch/provider.rs::tool_policy_record`.

## Current state

Found by the round-3 safety audit (`tmp/refactor-2026-12-09/r3/audit/safety-r2.md`, SR2-03) and re-checked against
552af8dad: as described.

## Plan

1. `role_network(&AgentContract) -> bool` in roko-agent's safety, the network of `tool_loop_grant`, used at every
   site in place of `permits_network()`.
2. When it is false: the Claude adapter adds `WebFetch,WebSearch` to `--disallowed-tools`; Codex gets
   `web_search="disabled"` and `sandbox_workspace_write.network_access=false` and its broker denies `web_search`;
   the Gemini CLI's settings leave out the web tools and are written even for a contract that restricts no tool
   (which also shuts out the user's Gemini MCP servers); the attempt record says the network was off.
3. Codex MCP: the broker denies `mcp_tool_call` unless the role's grant (its role grant within its tool loop's,
   what `role_permissions` reports) covers writing and the network, the capabilities an MCP tool needs by the
   spec's defaults, which is how the Claude CLI's hook judges an MCP call it knows no annotations for. No bundled
   role's grant covers both, so a Codex run under a contract calls no MCP tool, as a Gemini CLI run under one
   reaches no MCP server.

## Done when

Per adapter, a strategist's and an auto-fixer's contract lose web access and a researcher's keeps it: Claude's
`--disallowed-tools`, Codex's sandbox arguments and broker policy, the Gemini CLI's `tools.core`, and the Codex
attempt record; and the broker denies Codex MCP calls for every bundled role. The `[[verify]]` runs those tests.

## Notes

Keep `tool_policy.rs`'s edit to adding `role_network` (another round-3 worker changes its allow-list rules,
SR2-05). The Cursor CLI, Cursor ACP, Hermes and OpenClaw adapters, which the audit did not reach, read no contract
at all (`provider/{cursor_cli,cursor_acp,hermes,openclaw}.rs` never look at `agent_contract`), so this item does
not change them; Cursor's command guard is gap-e44df9.
