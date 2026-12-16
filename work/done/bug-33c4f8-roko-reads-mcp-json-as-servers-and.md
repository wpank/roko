+++
id = "bug-33c4f8"
kind = "bug"
title = "roko reads .mcp.json as {\"servers\": [...]} and hands the same file to the Claude CLI, which reads mcpServers: one file cannot serve both"
status = "done"
triage = "verified"
severity = "p3"
size = "M"
subsystem = ["roko-agent/mcp"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "56713cf8c"
source = "find-7fc5db split (refactor round 2, R2-9 sec, 2026-12-16)"
discovered_from = "find-7fc5db"
anchors = ["crates/roko-agent/src/mcp/config.rs::McpConfig", "crates/roko-agent/src/claude_cli_agent.rs::discovered_mcp_config"]
links = { depends_on = [], blocks = [], related = ["find-7fc5db"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn the_claude_cli_gets_an_mcp_servers_file' crates/roko-agent/src && cargo test -p roko-agent --lib the_claude_cli_gets_an_mcp_servers_file"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T20:31:56Z"
commit = "56713cf8c"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-16T18:24:39Z"
forced = false
evidence = "56713cf8c: McpConfig::to_claude_mcp_servers writes roko servers in the mcpServers shape and ClaudeCliAgent::claude_mcp_config passes a run-scoped temp file of it (a Claude-shaped file passes as is); the_claude_cli_gets_an_mcp_servers_file was red (run got roko own file) and passes; smoke item_05 sees the server in the file the CLI got; rcargo test -p roko-agent --lib claude_cli 103 pass"
+++

## Problem

roko's MCP config is `{"servers": [{"name": ..., "command": ...}]}` (`McpConfig`, `crates/roko-agent/src/mcp/config.rs`).
`ClaudeCliAgent::discovered_mcp_config` (`crates/roko-agent/src/claude_cli_agent.rs`) passes the workspace's
`.mcp.json`, or `[agent] mcp_config`, to the Claude CLI as `--mcp-config` with `--strict-mcp-config`, and Claude Code
reads `{"mcpServers": {"<name>": {...}}}`. A file in roko's format gives a Claude CLI agent no server; one in
Claude's format gives roko's own loops none.

## Why it matters

The MCP setup the docs describe works for one kind of agent at a time (find-7fc5db point 7).

## Where

The anchors.

## Current state

Split out of find-7fc5db.

## Plan

Have the Claude CLI adapter write the run its own `mcpServers` file from roko's parsed config (a scratch file next to
the run, removed with it), so `.mcp.json` keeps roko's format.

## Done when

The verify passes: a test shows a Claude CLI agent given roko's config gets a `mcpServers` file naming the same servers.
