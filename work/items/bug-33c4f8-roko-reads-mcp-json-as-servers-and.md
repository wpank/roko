+++
id = "bug-33c4f8"
kind = "bug"
title = "roko reads .mcp.json as {\"servers\": [...]} and hands the same file to the Claude CLI, which reads mcpServers: one file cannot serve both"
status = "open"
triage = "verified"
severity = "p3"
size = "M"
subsystem = ["roko-agent/mcp"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
source = "find-7fc5db split (refactor round 2, R2-9 sec, 2026-12-16)"
discovered_from = "find-7fc5db"
anchors = ["crates/roko-agent/src/mcp/config.rs::McpConfig", "crates/roko-agent/src/claude_cli_agent.rs::discovered_mcp_config"]
links = { depends_on = [], blocks = [], related = ["find-7fc5db"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn the_claude_cli_gets_an_mcp_servers_file' crates/roko-agent/src && cargo test -p roko-agent --lib the_claude_cli_gets_an_mcp_servers_file"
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
