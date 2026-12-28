+++
id = "bug-4e71c7"
kind = "bug"
title = "An MCP tool whose two read-only spellings disagree (readOnly true, readOnlyHint false) read as read-only, the permissive reading, though the doc says conflicting claims take the dangerous one"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-agent/mcp"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "audit safety-r2 SR2-08 (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/safety-r2.md#SR2-08"
anchors = ["crates/roko-agent/src/mcp/client.rs::McpToolAnnotations::effective", "crates/roko-agent/src/mcp/to_tool_def.rs::mcp_to_tool_def"]
links = { depends_on = [], blocks = [], related = ["gap-dc69ae"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn conflicting_hint_names_take_the_dangerous_reading' crates/roko-agent/src && grep -rqw 'fn mcp_to_tool_def_legacy_and_hint_names_that_disagree_take_the_dangerous_reading' crates/roko-agent/src && cargo test -p roko-agent --lib -- conflicting_hint_names_take_the_dangerous_reading mcp_to_tool_def_legacy_and_hint_names_that_disagree_take_the_dangerous_reading"
+++

## Problem

`McpToolAnnotations::effective` (`crates/roko-agent/src/mcp/client.rs`) merges a hint's two spellings with
`hint([read_only, read_only_hint], false)`, which returned `true` when either name said `true`. So
`{"readOnly": true, "readOnlyHint": false}` (or the reverse) read as read-only: the permissive reading. The doc says
conflicting claims take the dangerous one (as they do for `destructiveHint`), and `EffectiveHints::permission`
says the same. The same closure gave `idempotent` the permissive reading too.

## Why it matters

The read-only bit decides whether an MCP tool needs `write`, which the role's tool policy and the server's trust tier
(`check_tool_tier`, gap-dc69ae) both read. No bypass: a server can claim `readOnlyHint: true` anyway; this is the
doc's rule not holding.

## Where

- `crates/roko-agent/src/mcp/client.rs::McpToolAnnotations::effective`.
- `crates/roko-agent/src/mcp/to_tool_def.rs`, test `mcp_to_tool_def_legacy_and_hint_names_are_disjunctive`, which
  pinned the permissive reading.

## Current state

Found by the round 3 safety audit (`tmp/refactor-2026-12-09/r3/audit/safety-r2.md#SR2-08`).

## Plan

Give `hint` the dangerous value of each hint: when a name says it, it wins; else a name given decides; else the
spec's default. Dangerous: not read-only, destructive, not idempotent, open world. Fix the doc line, the pinned test
and the docs/v3 passages on annotations.

## Done when

- `{"readOnly": true, "readOnlyHint": false}` and the reverse read as not read-only (the tool may write), and the
  same for idempotent; a name given alone still decides.
- The `[[verify]]` passes.

## Notes

- `ToolDef::idempotent` has no production reader today, so the idempotent half changes no behaviour.
