+++
id = "find-86bcbf"
kind = "finding"
title = "roko-acp (about 27,000 lines) has no README explaining its request flow"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-acp"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "audit compose-acp COMP-18 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-acp/src/lib.rs", "crates/roko-acp/src/bridge_events/mod.rs::handle_session_prompt"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -s crates/roko-acp/README.md && grep -q 'handle_session_prompt' crates/roko-acp/README.md"
+++

## Problem

roko-acp has no README; a new contributor has to reconstruct the request flow from transport.rs, handler.rs,
session.rs and an 840-line function.

## Why it matters

Audit COMP-18 (tmp/refactor-2026-12-09/audit/compose-acp.md). The compose half is done (find-d23ce7: the compose README says how a role's system
prompt is built; `roko explain` names the live path).

## Where

`crates/roko-acp/` (new README.md).

## Current state

No README.

## Plan

Write the flow from the audit's "How this area works" ACP bullets: `roko acp` -> JSON-RPC over stdio
(transport.rs, handler.rs) -> one `AcpSession` per editor session -> `handle_session_prompt` (busy flag, experiment
assignment, workflow template or cascade model choice, context and system prompt through `RoleSystemPromptSpec`,
safety pre-check, one spawned task for a slash command, the workflow pipeline or single-agent dispatch with
failover) -> the editor stream and the learning writes; plus where provider health and the rate limiter come from
and the experiment receipt rules (bug-897879, gap-28ceb9).

## Done when

The verify passes.

## Notes

None.
