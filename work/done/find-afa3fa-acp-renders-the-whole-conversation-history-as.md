+++
id = "find-afa3fa"
kind = "finding"
title = "ACP renders the whole conversation history as XML on every prompt and throws it away"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-acp"]
created = 2026-12-10
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "b6c7860fd"
source = "audit compose-acp COMP-04 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-acp/src/bridge_events/mod.rs::handle_session_prompt_inner", "crates/roko-acp/src/session.rs::build_history_context_for_cli"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'build_history_context_for_cli' crates/roko-acp/src && cargo check -p roko-acp --tests"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:37:07Z"
commit = "e433e59af"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:15:30Z"
forced = false
evidence = "e433e59af: the unused _history_context binding, AcpSession::build_history_context_for_cli and its two tests are deleted; history reaches the model only through build_messages_array. Verify passes: no build_history_context_for_cli in crates/roko-acp/src; cargo test -p roko-acp passes (252 lib, 12 protocol, 3 failover, 5 telemetry)."
+++

## Problem

`handle_session_prompt_inner` computes `let _history_context = if should_resolve_context {
session.build_history_context_for_cli() } else { String::new() };` and never reads it. History reaches the model
through `session.build_messages_array(..)`. The only other callers of `build_history_context_for_cli` are its own two
tests in session.rs.

## Why it matters

A per-prompt XML rendering of the whole history that nobody uses, and a second, divergent history format that
suggests CLI providers get history this way (they don't). Audit COMP-04 (tmp/refactor-2026-12-09/audit/compose-acp.md).

## Where

The binding in `crates/roko-acp/src/bridge_events/mod.rs` (just after the system prompt is built) and
`AcpSession::build_history_context_for_cli` with its two tests in `crates/roko-acp/src/session.rs`.

## Current state

Unchanged; the refactor round's compose worker (RE2) did not reach it.

## Plan

Delete the binding, the method and its two tests.

## Done when

The verify passes.

## Notes

session.rs is also edited by the services worker (SessionManager::new); the method is far from that block.
