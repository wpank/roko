+++
id = "gap-6cbbe6"
kind = "gap"
title = "The Claude CLI's MCP tools are not held to the role's capability grant, and AgentRole::tool_permissions is a second per-role capability table that disagrees with the role profiles"
status = "done"
triage = "verified"
severity = "p2"
size = "M"
subsystem = ["roko-agent/safety"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "1cad67202"
source = "gap-5a09e2 follow-up (refactor round 2026-12-09, R2-1 safety)"
discovered_from = "agent:refactor-2026-12-09 R2-1 (safety)"
anchors = ["crates/roko-agent/src/claude_cli_agent/hook.rs", "crates/roko-core/src/agent.rs::AgentRole", "crates/roko-agent/src/provider/mod.rs::tool_loop_capabilities"]
links = { depends_on = [], blocks = [], related = ["gap-5a09e2"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_cli_researcher_may_not_call_an_mcp_write_tool' crates/roko-agent/src && cargo test -p roko-agent --lib a_cli_researcher_may_not_call_an_mcp_write_tool"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:57:44Z"
commit = "1cad67202"
by = "R2-9 sec (refactor round 2)"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-16T15:15:58Z"
forced = false
evidence = "1cad67202: under a contract the Claude CLI settings add a PreToolUse hook for mcp__.* that runs roko hook pre-tool-use mcp with the contract; mcp_verdict asks EffectiveToolPolicy with the in-process tool def and loop grant. Red first: a_cli_researcher_may_not_call_an_mcp_write_tool failed and passes; checked through the built roko binary (researcher blocked, named tool allowed); claude_hook, safety_funnel, safety_cli pass. The second per-role table (AgentRole::tool_permissions) needs Will's decisions and four crates at once: split out as gap-1149ce."
+++

## Problem

gap-5a09e2 made one tool policy for roko's own tool loops: `EffectiveToolPolicy`
(`crates/roko-agent/src/safety/tool_policy.rs`) decides, once per call in `ToolDispatcher::dispatch`, whether a
role may run a tool, and holds a tool outside roko-std's sixteen (an MCP server's, a plugin's) to the capabilities
the role's roko-std profile grants. Two paths still decide otherwise:

1. **CLI harnesses.** A Claude CLI agent gets its role's restrictions as a tool menu (`--disallowedTools` from the
   contract's `ForbiddenTools`, `crates/roko-agent/src/provider/claude_cli.rs`), by name. Its MCP tools
   (`mcp__<server>__<tool>`) are on no list, and its PreToolUse hook (`crates/roko-agent/src/claude_cli_agent/hook.rs`)
   knows neither the role nor the tool's annotations, so a researcher run by the Claude CLI may call an MCP server's
   write tool that the same researcher in roko's own tool loop is refused.
2. **A second per-role capability table.** `AgentRole::tool_permissions()` (`crates/roko-core/src/agent.rs`) still
   grants capabilities per role, and disagrees with the profiles (the researcher and the scribe get `exec`, which
   their profiles deny by name). It decides the tool loop's network grant (`tool_loop_capabilities` in
   `crates/roko-agent/src/provider/mod.rs`), `introspection.rs` and the delegation check in `safety/recursive.rs`.

## Why it matters

A role should be restricted alike whichever provider runs it (SAFE-10, SAFE-11), and its restrictions written
once. Today the in-process path fails closed for MCP and plugin tools; the CLI path does not.

## Where

`crates/roko-agent/src/claude_cli_agent/hook.rs`, `crates/roko-agent/src/provider/claude_cli.rs`
(`build_settings_json`), `crates/roko-core/src/agent.rs::AgentRole::tool_permissions`,
`crates/roko-agent/src/provider/mod.rs::tool_loop_capabilities`.

## Current state

gap-5a09e2 is done for the in-process path (see its closing commit). The profile-derived role grant is
`EffectiveToolPolicy::role_grant`.

## Plan

1. Give the Claude CLI hook a third check for MCP tools: the settings register a PreToolUse hook for
   `mcp__.*` that passes the role (`roko hook pre-tool-use mcp --role <role>`), and the hook refuses a tool the role's
   grant does not cover. The hook has no annotations, so it must assume the MCP spec's defaults (not read-only, open
   world) unless the workspace's MCP config says otherwise; decide that with Will.
2. Derive the tool loop's grant from `EffectiveToolPolicy::role_grant` (network included) and delete
   `AgentRole::tool_permissions()`, or make it read the profiles, so one table says what each role may do.

## Done when

A Claude CLI researcher's call of an MCP write tool is refused by the hook, with a test, and
`AgentRole::tool_permissions` no longer disagrees with the profiles (a test compares them for every role).

## Notes

Will decides whether roko-std's own tools should also be held to the capability rule (today a researcher may run
`run_tests` and a strategist `task`, by name); `effective_tool_policy_table` in `crates/roko-agent/src/dispatcher/mod.rs`
shows what changes.
