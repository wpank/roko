+++
id = "bug-c973f7"
kind = "bug"
title = "MCP annotation defaults contradict each other: unannotated tools are offline for the sandbox but open-world for effects, and every GitHub read is an outbound effect"
status = "done"
triage = "verified"
last_verified = 2026-12-09
last_verified_rev = "7d4f86d06"
severity = "p2"
size = "S"
subsystem = ["roko-agent/mcp"]
created = 2026-12-09
updated = 2026-12-09
source = "tmp/refactor-2026-12-09/audit/agent-safety.md#SAFE-12"
anchors = ["crates/roko-agent/src/mcp/client.rs::McpToolAnnotations", "crates/roko-agent/src/mcp/to_tool_def.rs::mcp_to_tool_def", "crates/roko-agent/src/safety/effects.rs::mcp_outbound", "crates/roko-mcp-github/src/main.rs::handle_tools_list", "crates/roko-std/src/tool/builtin/github.rs::github_read_tool"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn mcp_hints_mean_the_same_to_the_sandbox_and_to_effects' crates/roko-agent/src/safety/effects.rs && grep -qw 'fn tools_list_declares_each_tools_hints' crates/roko-mcp-github/src/main.rs && cargo test -p roko-agent --lib -- safety::effects::tests::mcp_hints_mean_the_same_to_the_sandbox_and_to_effects safety::effects::tests::github_reads_are_not_outbound_and_its_writes_are && cargo test -p roko-mcp-github tools_list_declares_each_tools_hints"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T19:33:29Z"
commit = "7d4f86d06"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "7d4f86d06: McpToolAnnotations::effective (spec defaults) is the one reader for mcp_to_tool_def permission bits and effects::mcp_outbound; roko-mcp-github declares hints per tool and roko-std GitHub catalog carries them plus the network bit. Red-first tests pass: roko-agent mcp_hints_mean_the_same_to_the_sandbox_and_to_effects, github_reads_are_not_outbound_and_its_writes_are; roko-mcp-github tools_list_declares_each_tools_hints"
+++

## Problem

An MCP tool's annotations meant two opposite things. `mcp_to_tool_def` read a missing `openWorldHint` as `false`, so
an unannotated tool got `permission.network = false` and `SandboxLevel::Isolate`'s network block never applied to it
(a fail-open), while `effects::mcp_outbound` read the same missing hint with the MCP spec's default (`true`), so the
tool was an outbound effect. roko-mcp-github declared no hints and roko-std's GitHub catalog carried none, so every
GitHub tool, reads included, counted as outbound and was staged or refused under a `stage`/`deny` outbound policy;
the catalog also gave GitHub tools no network bit although each one calls GitHub.

## Why it matters

One tool, two classifications, and the fail-open one is in the sandbox. Audit finding SAFE-12
(tmp/refactor-2026-12-09/audit/agent-safety.md).

## Where

- `crates/roko-agent/src/mcp/client.rs::McpToolAnnotations::effective` (new) and `EffectiveHints`.
- `crates/roko-agent/src/mcp/to_tool_def.rs::mcp_to_tool_def`, `crates/roko-agent/src/safety/effects.rs::mcp_outbound`.
- `crates/roko-mcp-github/src/main.rs::handle_tools_list`, `crates/roko-std/src/tool/builtin/github.rs`.

## Current state

Fixed on branch work/refactor-safety: `McpToolAnnotations::effective` merges both spellings and fills the spec's
defaults (not read-only, destructive unless read-only, not idempotent, open world); the converter and the effects
classifier both read through it. roko-mcp-github declares `readOnlyHint`/`destructiveHint`/`idempotentHint`/
`openWorldHint` per tool (reads read-only; only merge and close destructive); roko-std's catalog carries the same
hints in `metadata.mcp_annotations` and the network bit.

## Plan

Done. Not done: letting a server's `tier` cap what its hints may claim (the audit's optional step).

## Done when

`mcp_hints_mean_the_same_to_the_sandbox_and_to_effects` and `github_reads_are_not_outbound_and_its_writes_are`
(roko-agent) and `tools_list_declares_each_tools_hints` (roko-mcp-github) pass.

## Notes

Behaviour change: an MCP tool that does not say `openWorldHint: false` now needs the network capability. In-process
tool loops build their tool contexts with `network: false` and nothing grants it, so the dispatcher's capability
check refuses such tools there (GitHub's included), as it already refuses `web_fetch` and `web_search`:
gap-da31f2. roko-mcp-code's tools declare `openWorldHint: false` and are unaffected.
