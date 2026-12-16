+++
id = "find-d03284"
kind = "finding"
title = "handle_session_prompt_inner is an 840-line function that routes, builds the prompt, launches, streams and writes learning"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-acp"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "audit compose-acp COMP-16 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-acp/src/bridge_events/mod.rs::handle_session_prompt_inner"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "awk '/^(pub(\\(crate\\)|\\(super\\))? )?(async )?fn /{s=FNR} /^}/{if(s&&FNR-s>150){bad=1} s=0} END{exit bad}' crates/roko-acp/src/bridge_events/mod.rs crates/roko-acp/src/bridge_events/prompt.rs crates/roko-acp/src/bridge_events/launch.rs && cargo test -p roko-acp --lib bridge_events"
+++

## Problem

One async function holds experiment assignment, workflow-template and cascade routing, capability checks, context
and system prompt, provenance, 30-odd clones into the spawned task, the safety pre-check, dispatch with failover,
streaming and the learning writes.

## Why it matters

No phase can be tested alone (bridge_events/tests.rs is about 4,800 lines of end-to-end setups) and an early return
can leave an experiment receipt unsettled (bug-897879's comments exist because of that). Audit COMP-16
(tmp/refactor-2026-12-09/audit/compose-acp.md).

## Where

`crates/roko-acp/src/bridge_events/mod.rs`.

## Current state

Unchanged.

## Plan

Pure moves first: `route_prompt` (experiment + cascade + model, returning a `RoutedPrompt`), `build_prompt_messages`,
`launch_dispatch` (JoinHandle and event receiver), `stream_to_editor` and `settle_prompt_outcome` (all learning
writes in one place, which also gives the COMP-12 item its join point).

## Done when

`cargo test -p roko-acp` passes and no function in bridge_events/mod.rs is over about 150 lines.

## Notes

None.
