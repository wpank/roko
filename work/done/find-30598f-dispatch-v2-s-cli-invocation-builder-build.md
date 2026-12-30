+++
id = "find-30598f"
kind = "finding"
title = "dispatch_v2's CLI invocation builder (build_invocation, CliDispatchRequest, CliInvocation, about 650 lines) is test-only since agent_stream.rs went: its tests check invocations nothing runs"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli/dispatch"]
created = 2026-12-09
updated = 2026-12-30
last_verified = 2026-12-15
last_verified_rev = "78d6a68f5"
source = "found doing RUN-11 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC2 (runner)"
anchors = ["crates/roko-cli/src/dispatch_v2.rs::CliDispatchProvider", "crates/roko-cli/src/dispatch_v2.rs::CliInvocation"]
links = { depends_on = [], blocks = [], related = ["find-4cc978"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'fn build_invocation|struct CliInvocation|struct CliDispatchRequest' crates/ && cargo test -p roko-cli --lib -- dispatch_v2::tests dispatch::provider::tests chat_session::tests::claude_spawns_carry_the_isolation_flags"
superseded = "2026-12-30: ca111eb0c moved dispatch_v2's tests into dispatch::provider and dispatch::pricing, and 1137b4847 replaced claude_spawns_carry_the_isolation_flags with a_chat_turn_runs_as_every_claude_cli_run when chat turns began to run through ClaudeCliAgent; verify 2 names where they are"
superseded_by = "1137b4847"

[[verify]]
command = "! grep -rqE 'fn build_invocation|struct CliInvocation|struct CliDispatchRequest' crates/ && cargo test -p roko-cli --lib -- dispatch::provider::tests dispatch::pricing::tests chat_session::tests::a_chat_turn_runs_as_every_claude_cli_run"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T13:27:01Z"
commit = "78d6a68f5"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-15T12:25:36Z"
forced = false
evidence = "The CLI invocation builder (CliDispatchProvider, build_invocation, CliDispatchRequest, CliInvocation, the shared-target grant, the Gemini settings) and its tests are deleted; each builder test was checked against roko-agent's live adapter tests first, and what has no live counterpart was filed (gap-499894, find-f855ec). chat_session's isolation test checks roko chat's own spawn."
+++

## Problem

dispatch_v2.rs still holds the CLI invocation builder that built Runner-v2's agent subprocesses
(`runner/agent_stream.rs`, deleted with RUN-11): the `CliDispatchProvider` trait and its `build_invocation`,
`CliProviderConfig::build_claude_invocation` / `build_gemini_invocation`, `CliDispatchRequest`, `CliInvocation`,
`CliEphemeralConfig`, `CliSecretEnv`, `shared_target_dir`, the Claude and Gemini tool-policy and MCP-config helpers
and `gemini_system_settings_json` (about 650 lines, plus about ten tests in dispatch_v2.rs and the dispatcher half
of chat_session.rs's `claude_spawns_carry_the_isolation_flags`). Nothing in production calls `build_invocation`:
every agent, CLI providers included, runs through roko-agent's provider adapters
(`run_agent_result_bridge_with_tools_and_cli_mcp` -> `create_agent_for_model`).

## Why it matters

Its tests check isolation flags, tool allowlists, MCP binding and Gemini settings on invocations nothing runs, so
they can pass while the live adapters regress; readers take it for how CLI agents are spawned.

## Where

- `crates/roko-cli/src/dispatch_v2.rs::CliDispatchProvider`
- `crates/roko-cli/src/dispatch_v2.rs::CliInvocation`
- `crates/roko-cli/src/chat_session.rs` (test `claude_spawns_carry_the_isolation_flags`)

## Current state

Open. What stays live of the CLI types: `CliProviderConfig` with its descriptor and protocol (the resolver's
`ProviderRuntime::Cli`, read by failover and the plugin MCP bridge) and `CliPluginMcpConfig` (the per-call MCP
endpoint the live bridge passes).

## Plan

1. Before deleting, check each builder test against the live adapter (roko-agent `claude_cli_agent.rs`,
   `gemini_cli.rs`) and move any property only the builder test covers (allowlist and forbidden tools, plugin MCP
   binding, the Gemini system settings, cache-marker stripping) to a test of the adapter.
2. Delete the builder, its types and its tests; keep `CliProviderConfig`'s classification; trim `CliProtocol` to
   the methods the resolver uses.
3. Reduce chat_session's isolation test to `roko chat`'s own spawn.

## Done when

The verify passes: no `build_invocation` left, and the live adapters' tests cover what the builder's did.

## Notes

- Found while doing RUN-11 (refactor round 2026-12-09); its `CliInvocation::new` takes its cargo variables from
  `child_env::cargo_child_env` since RUN-07.
- 2026-12-15: the verify also names the tests' module after find-16c32b moves dispatch_v2.rs into
  dispatch/provider.rs, so it keeps running them there.
