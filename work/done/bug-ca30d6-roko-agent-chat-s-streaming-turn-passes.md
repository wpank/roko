+++
id = "bug-ca30d6"
kind = "bug"
title = "roko agent chat's streaming turn passes its MCP config to Claude Code as it is, so a config in roko's servers shape gives the chat no MCP server (bug-33c4f8 fixed ClaudeCliAgent only)"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/chat"]
created = 2026-12-16
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "1137b4847"
source = "R2-15 (mcp), refactor round 2, 2026-12-16, after fixing bug-33c4f8"
discovered_from = "bug-33c4f8"
anchors = ["crates/roko-cli/src/chat_session.rs::build_streaming_command", "crates/roko-agent/src/claude_cli_agent.rs::claude_mcp_config"]
links = { depends_on = [], blocks = [], related = ["bug-33c4f8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_chat_turn_gets_an_mcp_servers_file' crates/roko-cli/src && cargo test -p roko-cli --lib a_chat_turn_gets_an_mcp_servers_file"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T12:13:52Z"
commit = "1137b4847"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-17T10:40:59Z"
forced = false
evidence = "Fixed by find-5304cc: the chat streaming turn is a ClaudeCliAgent run, whose claude_mcp_config writes roko servers shape as mcpServers; a_chat_turn_gets_an_mcp_servers_file passes (a fake claude records the --mcp-config file: mcpServers.github, not roko own file)"
+++

## Problem

bug-33c4f8 (56713cf8c) made `ClaudeCliAgent` hand a Claude CLI run roko's MCP config in Claude Code's own shape:
`ClaudeCliAgent::claude_mcp_config` writes the `servers` of `.mcp.json` (or `[agent] mcp_config`) as `mcpServers`
into a file of the run's own (`McpConfig::to_claude_mcp_servers`), and passes a file already in Claude's shape as it
is. `roko agent chat`'s streaming turn path builds its own `claude` command, `build_streaming_command` in
`crates/roko-cli/src/chat_session.rs`, and still passes `session.mcp_config` as it is (`--mcp-config <path>` with
`--strict-mcp-config`): a config in roko's shape gives that chat no MCP server.

## Why it matters

The same `.mcp.json` gives a plan's Claude CLI agent its servers and the chat none.

## Where

- `crates/roko-cli/src/chat_session.rs`: `build_streaming_command` (the `--mcp-config` argument).
- `crates/roko-agent/src/claude_cli_agent.rs`: `ClaudeCliAgent::claude_mcp_config`, `ClaudeMcpConfig` (private today).

## Plan

Make the translation one function both spawns call (for example a `pub fn claude_mcp_config_file(source: &Path)` in
roko-agent returning the path to pass and the scratch file to keep alive), have `build_streaming_command` hold the
returned file for the turn, and test that a chat turn given roko's shape passes an `mcpServers` file.

## Done when

The verify passes.
