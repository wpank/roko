+++
id = "find-b0ab90"
kind = "finding"
title = "ACP reimplements eight agent tools that roko-std already has and keeps their safety in step by hand"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "L"
subsystem = ["roko-acp"]
created = 2026-12-10
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "5169bccfb"
source = "audit compose-acp COMP-14 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-acp/src/builtin_tools.rs::execute_acp_builtin_tool"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'fn exec_(bash|read_file|write_file|edit_file|glob|grep|ls|web_fetch)' crates/roko-acp/src/builtin_tools.rs && grep -qw 'fn the_tool_list_keeps_its_names_and_takes_roko_std_definitions' crates/roko-acp/src/builtin_tools.rs && cargo test -p roko-acp --lib the_tool_list_keeps_its_names_and_takes_roko_std_definitions"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:58:52Z"
commit = "5169bccfb"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "L"
claimed_at = "2026-12-16T15:15:30Z"
forced = false
evidence = "5169bccfb: an ACP session offers roko-std's definitions of read_file, write_file, edit_file, glob, grep, bash, ls and web_fetch, run by roko_std::tool::handler_for, plus ACP's retrieve; AcpBuiltinToolHandler keeps only the editor's approval and the tool-call notifications, the dispatcher's EffectiveToolPolicy is the one check of the contract, the call's lists and the capabilities, and acp_tool_context names the session as bash's agent. ACP's copied handlers, glob matcher, grep fallback, fetch cap and derive_tool_permissions are deleted (builtin_tools.rs 1762 to 648 lines). Tool names, kinds and approvals unchanged (the_tool_list_keeps_its_names_and_takes_roko_std_definitions); argument schemas are roko-std's. roko-std's read_file and glob now honour offset/limit and path (new roko-std tests); grep stays literal (gap-a400b5). Safety tests rerun through the session's dispatcher over roko-std's handlers. cargo test -p roko-acp -p roko-std passes. Difference: ACP's bash no longer caps cargo jobs or niceness, as roko-std's bash never did."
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
