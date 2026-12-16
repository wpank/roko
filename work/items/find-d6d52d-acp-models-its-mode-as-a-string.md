+++
id = "find-d6d52d"
kind = "finding"
title = "ACP models its mode as a string matched in four places, each sending an unknown mode to code mode silently"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-acp"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "audit compose-acp COMP-13 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-acp/src/bridge_events/cost.rs::acp_role_for_mode", "crates/roko-acp/src/bridge_events/cost.rs::acp_contract_role_for_mode", "crates/roko-acp/src/runner.rs::safety_layer_for_mode"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn test_session_set_mode' crates/roko-acp/tests/protocol_conformance.rs && cargo test -p roko-acp --test protocol_conformance test_session_set_mode"
+++

## Problem

The session's `agent_mode` is a string. `acp_role_for_mode`, `acp_contract_role_for_mode`, `session_safety_layer` and
the workflow pipeline's `safety_layer_for_mode` each match it; an unknown mode becomes code mode (or, for the
contract, a deny-all fallback) without a word.

## Why it matters

A new mode means editing four places. Audit COMP-13 (tmp/refactor-2026-12-09/audit/compose-acp.md). The identity half is done: the session's
system prompt now takes its identity from roko-compose's role_identity.rs through `acp_role_for_mode`
(find-abe4be), so session.rs has no identity table of its own.

## Where

`crates/roko-acp/src/bridge_events/cost.rs`, `crates/roko-acp/src/bridge_events/mod.rs::session_safety_layer`,
`crates/roko-acp/src/runner.rs::safety_layer_for_mode`, `crates/roko-acp/src/session.rs` (`set_mode`).

## Current state

The mode-to-role mapping is one function; the string still flows through the rest.

## Plan

Parse the mode once into an `AcpMode` enum (wire strings unchanged: `session/set_mode` ids are editor protocol) with
`fn role(self) -> AgentRole`, and derive the contract role and safety layer from it.

## Done when

`rg -n '"plan" =>' crates/roko-acp/src` returns only the enum's parser; `cargo test -p roko-acp` passes.

## Notes

The workflow pipeline (runner.rs) may be replaced by find-8dbd5b's work; coordinate.
