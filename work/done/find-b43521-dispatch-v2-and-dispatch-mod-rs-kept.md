+++
id = "find-b43521"
kind = "finding"
title = "dispatch_v2 and dispatch/mod.rs kept a dead second agent bridge: run_agent_streaming with reasoning text framed into message deltas, the _with_mcp/_with_tools wrappers, a test-only copy of the bridge, dispatch_via_model_call_service, plan_logged and the runtime launch facade"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/dispatch"]
created = 2026-12-09
updated = 2026-12-30
last_verified = 2026-12-09
last_verified_rev = "3d2f215ea"
source = "audit cli-runner RUN-12 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC2 (runner)"
anchors = ["crates/roko-cli/src/dispatch_v2.rs::AgentDispatcherV2", "crates/roko-cli/src/dispatch/mod.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'REASONING_DELTA_PREFIX|dispatch_via_model_call_service|spawn_agent_result_bridge|run_agent_streaming|fn run_agent_result_bridge\\(|run_agent_result_bridge_with_mcp|resolve_agent_runtime|plan_logged' crates/ && cargo test -p roko-cli --lib dispatch_v2::tests"
superseded = "2026-12-30: ca111eb0c moved dispatch_v2.rs into dispatch/ as the provider, cli_provider and pricing modules, with its tests; verify 2 runs them there"
superseded_by = "ca111eb0c"

[[verify]]
command = "! grep -rqE 'REASONING_DELTA_PREFIX|dispatch_via_model_call_service|spawn_agent_result_bridge|run_agent_streaming|fn run_agent_result_bridge\\(|run_agent_result_bridge_with_mcp|resolve_agent_runtime|plan_logged' crates/ && cargo test -p roko-cli --lib -- dispatch::provider::tests dispatch::pricing::tests"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T22:01:14Z"
commit = "3d2f215ea"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "3d2f215ea on work/refactor-runner. Deleted run_agent_streaming with REASONING_DELTA_PREFIX/StreamChunk and its chunk conversions, run_agent_result_bridge_with_mcp/_with_tools, the test-only run_agent_result_bridge/create_agent/CreatedAgent copy (its 5 tests drive run_agent_result_bridge_with_tools_and_cli_mcp now), dispatch_via_model_call_service, Dispatcher::plan_logged, dispatch::resolve_agent_runtime/ResolvedAgentRuntime/spawn_agent_result_bridge and SharedAgentFactory::resolve_runtime. roko-cli lib dispatch_v2::, dispatch:: and chat_session:: (787) pass; clippy -p roko-cli clean."
+++

## Problem

dispatch_v2.rs and dispatch/mod.rs held a second, dead agent bridge beside the live one
(`run_agent_result_bridge_with_tools_and_cli_mcp`, which every Graph attempt goes through `dispatch::factory`):

- `AgentDispatcherV2::run_agent_streaming`, reached only from `dispatch::spawn_agent_result_bridge`, which nothing
  called. Its `agent_event_from_chunk` turned a reasoning delta into `MessageDelta { text: REASONING_DELTA_PREFIX +
  text }`, whose remover went with the Runner-v2 loop (`6b5da8616`): reviving it would put `\x1f`-framed reasoning
  text into agent messages, the TUI and retry feedback.
- `run_agent_result_bridge_with_mcp` (no caller) and `run_agent_result_bridge_with_tools` (called only by it).
- `run_agent_result_bridge` and `create_agent`: a copy of the live bridge without tool runtimes, called only by
  tests.
- `dispatch_via_model_call_service` (no caller; its doc names the retired WorkflowEngine and it loaded the config
  with `unwrap_or_default()`).
- `Dispatcher::plan_logged`, `resolve_agent_runtime` and `ResolvedAgentRuntime`, and `SharedAgentFactory::resolve_runtime`:
  no caller.

## Why it matters

About 500 lines that looked live; one agent path is easier to reason about than two.

## Where

- `crates/roko-cli/src/dispatch_v2.rs::AgentDispatcherV2` (the one bridge left)
- `crates/roko-cli/src/dispatch/mod.rs`, `crates/roko-cli/src/dispatch/factory.rs`

## Current state

Removed on work/refactor-runner. The tests that drove `run_agent_result_bridge` drive the live bridge with no tool
runtimes, which is what the copy did.

## Plan

Delete the items; point the copy's tests at the live function.

## Done when

The verify passes.

## Notes

- `Dispatcher::dispatch` and its `AgentResultBridge` trait are reached only from dispatch/mod.rs's tests (a stub
  bridge); left for a later pass.
- If a streaming bridge comes back, give `AgentRuntimeEvent` a reasoning variant instead of in-band framing.
- Source: tmp/refactor-2026-12-09/audit/cli-runner.md, RUN-12.
