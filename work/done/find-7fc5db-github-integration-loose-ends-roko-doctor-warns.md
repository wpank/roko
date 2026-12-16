+++
id = "find-7fc5db"
kind = "finding"
title = "GitHub integration loose ends: roko doctor warns about roko-mcp-github, MCP tier is not enforced, three [github] keys are unread, CI state reads the legacy status API, and roko deploy registers check_run hooks the webhook refuses"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/github"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "d073b2ec4"
source = "refactor round 2 (R2-N1 docs) while writing docs/v3 pages for gap-de6f67"
discovered_from = "gap-de6f67"
anchors = ["crates/roko-agent/src/mcp/config.rs", "crates/roko-core/src/config/serve.rs", "crates/roko-mcp-github/src/lib.rs", "crates/roko-cli/src/commands/server.rs"]
links = { depends_on = [], blocks = [], related = ["gap-cd51b7", "gap-de6f67"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'roko-mcp-github' crates/roko-agent/src/mcp/config.rs && ! grep -qE 'sync_interval_hours|cleanup_merged_branches' crates/roko-core/src/config/serve.rs"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:58:58Z"
commit = "d073b2ec4"
by = "R2-9 sec (refactor round 2)"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:15:58Z"
forced = false
evidence = "d073b2ec4: roko-mcp-github and roko-mcp-code are in DEFAULT_ALLOWED_COMMANDS; [github] auto_update_prs, sync_interval_hours and cleanup_merged_branches deleted with REMOVED_CONFIG_KEYS notes and auto_pr's doc fixed. Points 2, 4, 5, 6, 7 split into gap-20e58c, bug-4076c0, bug-f7d278, find-2c27b2, bug-33c4f8."
+++

## Problem

Found while writing docs/v3/depth/19-tools/github-integration.md (static reading):

1. `roko-mcp-github`, roko's own MCP server, is not in `DEFAULT_ALLOWED_COMMANDS`
   (`crates/roko-agent/src/mcp/config.rs`), so `roko doctor` always warns that it is not on the approved allowlist,
   and never reports it missing from `PATH`.
2. A server's `tier` in `.mcp.json` is parsed and listed but not enforced: `McpHandlerResolver::with_server_tiers`
   has no production caller.
3. `[github] auto_update_prs`, `sync_interval_hours` and `cleanup_merged_branches` are parsed and read nowhere; the
   doc comment on `auto_pr` ("opens a draft PR when a plan starts") describes nothing the code does.
4. `github.get_actions_status` and `roko github status`'s CI state use the combined commit-status API
   (`/commits/{ref}/status`), which reports a commit with only GitHub Actions checks as pending.
5. `roko deploy railway` registers webhooks for `check_run` but not `check_suite` (`commands/server.rs`); the
   webhook route answers `check_run` with 400 and graduates CI failures only from `check_suite`.
6. `resolve_mcp_config_with_autodiscovery` (the generated `.roko/mcp-auto.json`) has no production caller; revived
   as is, it would write the token's value into the file.
7. roko reads `.mcp.json` as `{"servers": [...]}` and hands the same file to the Claude CLI
   (`--mcp-config --strict-mcp-config`), which reads `mcpServers`; one file cannot serve both as documented.

## Why it matters

Each makes the integration's own diagnostics or config say something the code does not do.

## Where

The files in the anchors, plus `crates/roko-agent/src/mcp/handler.rs` (`with_server_tiers`),
`crates/roko-cli/src/commands/mcp.rs` (`resolve_mcp_config_with_autodiscovery`) and
`crates/roko-agent/src/claude_cli_agent.rs` (the MCP config handed to the Claude CLI).

## Plan

Add `roko-mcp-github` to the allowlist; enforce or delete `tier`; delete the unread keys (a config migration note);
read check runs for CI state; register `check_suite`; delete the dead autodiscovery; write the Claude CLI its own
`mcpServers` file from roko's config.

## Done when

The verify passes and each numbered point is either fixed or split into its own item.
