+++
id = "gap-dc69ae"
kind = "gap"
title = "MCP tier checks read a tool's capability from words in its name: merge_pr, close_issue and comment_pr read as reads, so a sandboxed server may merge"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-agent/mcp"]
created = 2026-12-16
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "094617008"
source = "R2-15 (mcp), refactor round 2, 2026-12-16, while enforcing MCP server tiers (gap-20e58c)"
discovered_from = "gap-20e58c"
anchors = ["crates/roko-agent/src/mcp/handler.rs::capability_for_tool", "crates/roko-agent/src/mcp/to_tool_def.rs"]
links = { depends_on = [], blocks = [], related = ["gap-20e58c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_sandboxed_server_may_not_merge' crates/roko-agent/src && cargo test -p roko-agent --lib a_sandboxed_server_may_not_merge"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T11:06:26Z"
commit = "094617008"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-17T10:41:09Z"
forced = false
evidence = "An MCP tool needs what its annotations say (EffectiveHints::permission, the bits mcp_to_tool_def gives it), and check_tool_tier holds each of those capabilities to its server tier in McpHandlerResolver (given the tools by McpRuntime::resolver) and in ACP session servers; capability_for_tool is gone. a_sandboxed_server_may_not_merge (roko-mcp-github merge_pr, close_issue and comment_pr on a sandboxed server are refused before they reach it; a standard one merges) failed first and passes: rcargo test -p roko-agent --lib mcp:: 123 passed, -p roko-acp --lib 231 passed."
+++

## Problem

`capability_for_tool` (`crates/roko-agent/src/mcp/handler.rs`) reads the capability an MCP tool needs from
words in its name: `write`, `edit` or `create` is a write, `bash`, `exec`, `run`, `shell` or `command` runs
commands, `fetch`, `http` or `request` reaches the network, and anything else is a read. Since gap-20e58c
every MCP tool roko's own tool loops call is held to its server's tier through it, so its misses now decide
what a server may do:

- roko-mcp-github's `github.merge_pr`, `github.close_issue`, `github.comment_pr`, `github.comment_issue`,
  `github.add_labels` and `github.review_pr` change GitHub but read as reads, so a `sandboxed` server (the
  default tier) may merge a pull request while it may not create one.
- `github.get_pr` or any `list_pull_requests` contains `request` only by accident of naming; a tool named
  `pull_request_comments` reads as network, a `run_status` as exec.

The MCP tool annotations say what a tool does: roko-mcp-github sends `readOnlyHint`, `destructiveHint`,
`idempotentHint` and `openWorldHint` for every tool, and `mcp_to_tool_def` keeps them
(`crates/roko-agent/src/mcp/to_tool_def.rs`).

## Why it matters

The tier check is only as good as the capability it checks; a destructive tool that reads as a read slips
through the default tier.

## Where

- `crates/roko-agent/src/mcp/handler.rs`: `capability_for_tool`, `McpHandlerResolver::resolve`.
- `crates/roko-agent/src/mcp/to_tool_def.rs`: the annotations a discovered tool keeps.
- `crates/roko-acp/src/bridge_events/tools.rs`: ACP's MCP tools use the same function.

## Plan

Decide a tool's capability from its annotations when the server sends them (`readOnlyHint: true` a read,
otherwise a write, `openWorldHint` adding network), falling back to the name for a server that sends none,
and test it with roko-mcp-github's own `tools/list`: `merge_pr` and `close_issue` need a write tier.

## Done when

The verify passes: a sandboxed server's `github.merge_pr` is refused.
