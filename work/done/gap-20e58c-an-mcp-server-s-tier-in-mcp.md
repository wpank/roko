+++
id = "gap-20e58c"
kind = "gap"
title = "An MCP server's tier in .mcp.json is parsed and listed but enforced nowhere: McpHandlerResolver::with_server_tiers has no production caller"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-agent/mcp"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "336dda86e"
source = "find-7fc5db split (refactor round 2, R2-9 sec, 2026-12-16)"
discovered_from = "find-7fc5db"
anchors = ["crates/roko-agent/src/mcp/config.rs::McpServerConfig", "crates/roko-agent/src/mcp/handler.rs::McpHandlerResolver"]
links = { depends_on = [], blocks = [], related = ["find-7fc5db"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rn 'with_server_tiers' crates/roko-agent/src crates/roko-cli/src --include='*.rs' | grep -v 'mcp/handler.rs' | grep -q ."

[closed]
at = 2026-12-16
at_ts = "2026-12-16T20:05:28Z"
commit = "336dda86e"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:39Z"
forced = false
evidence = "336dda86e: discover_mcp_runtime records each server tier and McpRuntime::resolver hands them to McpHandlerResolver::with_server_tiers (bridge.rs), which checks every MCP tool, an unknown server sandboxed; a_servers_configured_tier_holds_its_tools spawns a stdio server as untrusted (read refused) and trusted (write runs); rcargo test -p roko-agent all pass; the item verify passes"
+++

## Problem

`McpServerConfig::tier` (`crates/roko-agent/src/mcp/config.rs`) is documented as the server's trust tier ("Lower
tiers are denied secrets and network egress", `PluginTier`), parsed from `.mcp.json` and shown by `roko config mcp
list`, but nothing enforces it: `McpHandlerResolver::with_server_tiers` (`crates/roko-agent/src/mcp/handler.rs`) is called
only by that file's tests. An operator who marks a server `untrusted` gets the same server as one marked `trusted`.

## Why it matters

A safety setting that reads as live but does nothing (find-7fc5db point 2).

## Where

`crates/roko-agent/src/mcp/handler.rs` (`with_server_tiers`), the places roko builds its MCP handler resolver for a
run, `crates/roko-agent/src/mcp/config.rs` (`tier`).

## Current state

Found by R2-N1 docs (gap-de6f67) while writing docs/v3/depth/19-tools/github-integration.md; split out of find-7fc5db.

## Plan

Either pass each server's configured tier to `with_server_tiers` where the resolver is built for a run (and test that
an `untrusted` server is refused what its tier denies), or delete `tier` with its docs and a removal note.

## Done when

The verify passes: a production caller hands the configured tiers to the resolver (or the field is gone, and the verify
is replaced).
