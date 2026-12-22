+++
id = "find-5304cc"
kind = "finding"
title = "The chat's streaming turn re-implements the Claude CLI adapter: a hard-coded claude binary and Haiku fallback instead of ClaudeCliAgent"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-cli/chat"]
created = 2026-12-16
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "1137b4847"
source = "worker R2-12 (refactor round 2, 2026-12-16), left by find-ca7ccf (audit MISC-05)"
discovered_from = "find-ca7ccf"
anchors = ["crates/roko-cli/src/chat_session.rs::build_streaming_command", "crates/roko-cli/src/chat_session.rs::send_turn_streaming_with_program", "crates/roko-agent/src/claude_cli_agent.rs::run_streaming"]
links = { depends_on = [], blocks = [], related = ["find-ca7ccf"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'fn (build_streaming_command|send_turn_streaming_with_program)' crates/roko-cli/src/chat_session.rs && ! grep -q 'Path::new(\"claude\")' crates/roko-cli/src/chat_session.rs && cargo test -p roko-cli --lib chat_session"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T12:13:52Z"
commit = "1137b4847"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-17T10:40:59Z"
forced = false
evidence = "ChatAgentSession::send_turn_streaming runs build_agent (ClaudeCliAgent, the provider command, MODEL_FAST fallback) through the new ClaudeCliAgent::run_with_runtime_events and keeps the stream session id for --resume; build_streaming_command and send_turn_streaming_with_program deleted. Verify passes; chat_session streaming tests run a fake claude through the new entry point; rcargo test -p roko-agent --lib claude_cli_agent 79, -p roko-cli --lib chat_ 152 passed"
+++

## Problem

The chat's in-process streaming turn (`ChatAgentSession::send_turn_streaming`, which the inline view and the line view
both use for a `claude_cli` model) builds its own Claude CLI command (`build_streaming_command`) and runs it through
its own loop (`send_turn_streaming_with_program`), with the program hard-coded as `Path::new("claude")` and the
fallback model hard-coded as `claude-haiku-4-5`. The non-streaming one-shot path (`roko "<prompt>"`) uses roko-agent's
`ClaudeCliAgent`, which takes the configured command and `roko_core::defaults::MODEL_FAST` as its fallback.

## Why it matters

A `claude_cli` provider whose `command` is not `claude` (a wrapper, a pinned path) is ignored by bare `roko` and by
`roko agent chat --provider`, which run whatever `claude` is on PATH; every fix made to `ClaudeCliAgent` (isolation,
env scrub, timeouts, usage parsing) has to be made twice; and the fallback slug is a second source of truth beside
`MODEL_FAST`.

## Where

- `crates/roko-cli/src/chat_session.rs`: `build_streaming_command`, `send_turn_streaming_with_program`,
  `send_turn_streaming`.
- `crates/roko-agent/src/claude_cli_agent.rs`: `run_streaming` (forwards `StreamEvent`s; the chat needs
  `AgentRuntimeEvent`s with the stream's `session_id` for `--resume`).

## Current state

Left by find-ca7ccf (refactor round 2, work/r2-chat), which made one chat front end over one turn engine and one
HTTP client; this is that item's plan step 4 (audit MISC-05, tmp/refactor-2026-12-09/audit/cli-misc.md).

## Plan

Give `ClaudeCliAgent` a streaming entry point that forwards `AgentRuntimeEvent`s (it already parses stream-json with
`provider::claude_cli::stream::parse_stream_line`) and reports the stream's session id; call it from
`ChatAgentSession::send_turn_streaming` with the session's agent (`build_agent`, which already honours effort, tools,
MCP config, resume and the timeout); delete `build_streaming_command` and `send_turn_streaming_with_program`; keep
the `session_id` resume.

## Done when

The verify passes, and chat_session's streaming tests run against a fake `claude` through the new entry point.
