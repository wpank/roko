+++
id = "find-afa3fa"
kind = "finding"
title = "ACP renders the whole conversation history as XML on every prompt and throws it away"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-acp"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "audit compose-acp COMP-04 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-acp/src/bridge_events/mod.rs::handle_session_prompt_inner", "crates/roko-acp/src/session.rs::build_history_context_for_cli"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'build_history_context_for_cli' crates/roko-acp/src && cargo check -p roko-acp --tests"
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
