+++
id = "find-b0ab90"
kind = "finding"
title = "ACP reimplements eight agent tools that roko-std already has and keeps their safety in step by hand"
status = "open"
triage = "verified"
severity = "p2"
goal = "core"
size = "L"
subsystem = ["roko-acp"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "audit compose-acp COMP-14 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-acp/src/builtin_tools.rs::execute_acp_builtin_tool"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'fn exec_(bash|read_file|write_file|edit_file|glob|grep|ls|web_fetch)' crates/roko-acp/src/builtin_tools.rs && grep -qw 'fn the_tool_list_keeps_its_names_and_takes_roko_std_definitions' crates/roko-acp/src/builtin_tools.rs && cargo test -p roko-acp --lib the_tool_list_keeps_its_names_and_takes_roko_std_definitions"
+++

## Problem

`crates/roko-acp/src/builtin_tools.rs` (about 1,700 lines) has its own `read_file`, `write_file`, `edit_file`, `glob`,
`grep`, `bash`, `ls` and `web_fetch` handlers beside roko-std's `tool/builtin/` ones, and re-applies roko-std's
key-file refusal, the gate environment and roko-agent's command and git checks by hand. ACP already drives
roko-agent's `ToolDispatcher`/`HandlerResolver` for MCP tools.

## Why it matters

Each tool-safety fix has to land twice and the copies drift, so a model sees different tool semantics in the editor
and in plan runs; bug-24cffc's byte-slicing panics lived in the copy. Audit COMP-14 (tmp/refactor-2026-12-09/audit/compose-acp.md).

## Where

`crates/roko-acp/src/builtin_tools.rs`, `crates/roko-std/src/tool/builtin/`, `crates/roko-acp/src/bridge_events/dispatch.rs`.

## Current state

Unchanged.

## Plan

Serve ACP's tools from roko-std's handlers through the existing `HandlerResolver`, wrapping only what is
ACP-specific (editor permission prompts, tool-call notifications, `format_tool_title`); keep `retrieve` as an ACP
extension or move it to roko-std. Snapshot the tool names and argument schemas first: editors and
`session.always_allowed` key on the names.

## Done when

`cargo test -p roko-acp` (with tests/protocol_conformance.rs) passes with the duplicated handlers deleted and the
tool list snapshot unchanged.

## Notes

None.
