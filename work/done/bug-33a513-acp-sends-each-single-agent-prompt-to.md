+++
id = "bug-33a513"
kind = "bug"
title = "ACP sends each single-agent prompt to the model twice: the prompt is pushed into the session history before build_messages_array appends it again"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-acp"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "96e1cdc12"
source = "found by R2-6 (acp) while splitting handle_session_prompt_inner (find-d03284), refactor round 2, 2026-12-16"
discovered_from = "agent:R2-6 acp (refactor round 2, 2026-12-16)"
anchors = ["crates/roko-acp/src/bridge_events/prompt.rs::run_prompt", "crates/roko-acp/src/session.rs::build_messages_array"]
links = { depends_on = [], blocks = [], related = ["find-d03284"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_prompt_reaches_the_model_once' crates/roko-acp/ && cargo test -p roko-acp a_prompt_reaches_the_model_once"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T18:47:08Z"
commit = "96e1cdc12"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:38Z"
forced = false
evidence = "96e1cdc12: settle_prompt records the prompt with its answer (AcpSession::push_exchange) and run_prompt no longer pushes it first; a_prompt_reaches_the_model_once (crates/roko-acp/tests/telemetry_integration.rs) was red with two user messages carrying the prompt and passes; rcargo test -p roko-acp all pass"
+++

## Problem

An ACP single-agent prompt reaches the model twice. `run_prompt` (`crates/roko-acp/src/bridge_events/prompt.rs`;
before find-d03284 the same lines were in `handle_session_prompt_inner`) pushes the prompt into the session's history
(`AcpSession::push_user_turn`) and only then builds the messages with
`AcpSession::build_messages_array(system, prompt)`, which sends every history turn and then the prompt as the last
user message. The model therefore gets two consecutive user messages with the same text, and an image block is
attached to the last one only (`inject_image_parts`). The order dates from before the bridge_events split
(`fb27bdea3`, 2026-05-05).

A prompt refused after the push (an image that fails the wire check in `build_prompt_messages`) also leaves its user
turn in the history with no answer: `settle_prompt` pops the turn only for a prompt that ran.

## Why it matters

Every editor turn pays for its prompt twice and shows the model a doubled user turn. Goal core.

## Where

- `crates/roko-acp/src/bridge_events/prompt.rs`: `run_prompt`, `build_prompt_messages`, `settle_prompt`.
- `crates/roko-acp/src/session.rs`: `AcpSession::push_user_turn`, `AcpSession::build_messages_array`.

## Plan

Build the messages from the history as it was before the prompt: record the user turn and the answer together in
`settle_prompt` once the prompt is answered (nothing on a refusal or a failure), so the history never holds a turn
without its answer. Red first: a test that sends a prompt through `handle_session_prompt` to a mock
OpenAI-compatible provider that captures the request, and finds the prompt in one user message.

## Done when

The verify passes: `a_prompt_reaches_the_model_once` finds one user message carrying the prompt in the request the
mock provider received.
