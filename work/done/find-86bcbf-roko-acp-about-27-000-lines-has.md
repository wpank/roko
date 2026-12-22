+++
id = "find-86bcbf"
kind = "finding"
title = "roko-acp (about 27,000 lines) has no README explaining its request flow"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-acp"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "c9ddf3c4c"
source = "audit compose-acp COMP-18 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-acp/src/lib.rs", "crates/roko-acp/src/bridge_events/mod.rs::handle_session_prompt"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -s crates/roko-acp/README.md && grep -q 'handle_session_prompt' crates/roko-acp/README.md"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T13:06:29Z"
commit = "c9ddf3c4c"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:25:57Z"
forced = false
evidence = "c9ddf3c4c: crates/roko-acp/README.md (written by the round-1 README worker, which named handle_session_prompt but gave no flow) has a How a request flows section: the transport loop and per-session prompt task, the shared provider health registry and rate limiter, experiment assignment and model choice, context and system prompt, the pre-dispatch safety check, the three dispatch paths with failover, and the learning writes with the bug-897879 receipt rules. The item's verify, check_markdown_links.py and check_member_readmes.py pass"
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
