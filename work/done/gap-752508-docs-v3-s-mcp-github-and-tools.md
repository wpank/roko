+++
id = "gap-752508"
kind = "gap"
title = "docs/v3's MCP GitHub and tools pages show config that does not parse ([[agent.mcp_servers]], [agent.mcp_config] config_file), arguments the server ignores, retry jitter the code lacks, and webhook kinds it does not emit"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "89b14658f"
source = "refactor round 2 (R2-N1 docs) while writing docs/v3 pages for gap-de6f67"
discovered_from = "gap-de6f67"
anchors = ["docs/v3/depth/19-tools/mcp-github.md", "docs/v3/19-TOOLS-PLUGINS.md", "docs/v3/depth/19-tools/event-sources.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-de6f67"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'agent[.]mcp_servers|mcp_config\\] *config_file|webhook[.]github[.]' docs/v3 && python3 tools/docs_integrity/check_markdown_links.py"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T15:51:39Z"
commit = "89b14658f"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:16:16Z"
forced = false
evidence = "docs/v3 MCP, GitHub and event-source pages show config that parses (89b14658f): the servers-shaped JSON file [agent] mcp_config names, no server args, each tool argument from roko-mcp-github main.rs, the 429 retry without jitter, roko github status calling GitHubClient directly, <server name>.<tool> namespacing from mcp_to_tool_def, github:* signal kinds and SubscriptionConfig keys, cron and file watch as trigger bindings. The verify grep finds nothing; check_markdown_links.py and the Docs Lint steps pass. Filed bug-d8c742 and gap-e2e181 for what the code and two more pages get wrong."
+++

## Problem

Found while writing docs/v3/depth/19-tools/github-integration.md:

- `docs/v3/depth/19-tools/mcp-github.md` section 4 configures the server with `[[agent.mcp_servers]]`, which does not
  exist (`AgentConfig` denies unknown fields; the key is `[agent] mcp_config`, a path to a JSON file), and passes
  `args = ["--repo", ...]`, which the server ignores; section 5 claims "full jitter" on retries (the code retries a
  429 five times, after `Retry-After` or 1 s doubling to 30 s, without jitter); section 6 says `roko github status`
  goes through the MCP server's configuration (it calls `GitHubClient` directly).
- `docs/v3/19-TOOLS-PLUGINS.md` section 11.1 has the same invalid `[agent.mcp_config] config_file` /
  `[[agent.mcp_servers]]` example, and section 10.4 gives the wrong namespacing (a tool is `<server name>.<tool>`).
- `docs/v3/depth/19-tools/event-sources.md` names webhook kinds `webhook.github.*`; the route emits `github:*`
  (`crates/roko-core/src/signal_kinds.rs`).

## Why it matters

A reader who copies the example gets a config that fails to load.

## Where

The three pages; the facts are in depth/19-tools/github-integration.md (sections 5 and 6) and the code it cites.

## Plan

Rewrite the examples from github-integration.md section 5, drop the jitter claim, and fix the kinds and namespacing.

## Done when

The verify passes and Docs Lint passes.
