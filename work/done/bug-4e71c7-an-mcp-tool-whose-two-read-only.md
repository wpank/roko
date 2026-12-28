+++
id = "bug-4e71c7"
kind = "bug"
title = "An MCP tool whose two read-only spellings disagree (readOnly true, readOnlyHint false) read as read-only, the permissive reading, though the doc says conflicting claims take the dangerous one"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-agent/mcp"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "5eef3fdbd"
source = "audit safety-r2 SR2-08 (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/safety-r2.md#SR2-08"
anchors = ["crates/roko-agent/src/mcp/client.rs::McpToolAnnotations::effective", "crates/roko-agent/src/mcp/to_tool_def.rs::mcp_to_tool_def"]
links = { depends_on = [], blocks = [], related = ["gap-dc69ae"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn conflicting_hint_names_take_the_dangerous_reading' crates/roko-agent/src && grep -rqw 'fn mcp_to_tool_def_legacy_and_hint_names_that_disagree_take_the_dangerous_reading' crates/roko-agent/src && cargo test -p roko-agent --lib -- conflicting_hint_names_take_the_dangerous_reading mcp_to_tool_def_legacy_and_hint_names_that_disagree_take_the_dangerous_reading"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T14:27:11Z"
commit = "5eef3fdbd"
by = "r3-policy-rules (refactor round 3)"
executor = "claude-agent"
via = "manual"
model = "claude-opus-5-5"
forced = false
evidence = "5eef3fdbd: McpToolAnnotations::effective gives each hint its dangerous value when its two names disagree (not read-only, destructive, not idempotent, open world): a name that says the dangerous value wins, a name given alone decides, a hint neither name gives takes the MCP spec default. So readOnly true with readOnlyHint false, and the reverse, is a tool that may write (permission.write true) for the tool policy and the tier check. The doc of effective and docs/v3 (12-SAFETY, 19-TOOLS-PLUGINS, depth/05-agent/mcp-integration) say so; mcp_to_tool_def_legacy_and_hint_names_are_disjunctive, which pinned the permissive reading, became mcp_to_tool_def_legacy_and_hint_names_that_disagree_take_the_dangerous_reading. Red first on main: mcp::client::tests::conflicting_hint_names_take_the_dangerous_reading failed (the conflicting pair stayed read-only); green now. On the branch final tree (with the SR2-10 and SR2-05 commits): rcargo test -p roko-agent --no-fail-fast 2250 passed (role_tools, rewritten for SR2-05, and contracts then 9 passed), -p roko-core 2102, -p roko-std 300, -p roko-acp 252; clippy -p roko-core -p roko-std -p roko-agent -p roko-acp -p roko-cli --no-deps -D warnings clean; nightly fmt. ToolDef idempotent has no production reader, so the idempotent half changes no behaviour today."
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
