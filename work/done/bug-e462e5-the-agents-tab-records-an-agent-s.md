+++
id = "bug-e462e5"
kind = "bug"
title = "The Agents tab records an agent's first output lines twice: the snapshot's task-output ring is taken in before the AgentOutput events that filled it"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/tui"]
created = 2026-12-16
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "fc1586100"
source = "agent:refactor-2026-12-09 R2-13 (tui), while fixing bug-3587b3"
discovered_from = "bug-3587b3"
anchors = ["crates/roko-cli/src/tui/state/mod.rs::AgentOutputHistory::ingest_ring", "crates/roko-cli/src/tui/app/channels.rs::App::drain_background_channels", "crates/roko-cli/src/tui/state/signals.rs::TuiState::ingest_agent_output"]
links = { depends_on = [], blocks = [], related = ["bug-2ee275", "gap-aabeff", "bug-3587b3"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn first_agent_output_line_is_recorded_once' crates/roko-cli/src/tui && cargo test -p roko-cli --lib first_agent_output_line_is_recorded_once"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T11:21:37Z"
commit = "fc1586100"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-17T10:40:59Z"
forced = false
evidence = "AgentOutputHistory keeps the ring lines taken in since the last live line (ring_unmatched); TuiState::ingest_agent_output goes through ingest_live_line, which takes a matching line as already recorded. first_agent_output_line_is_recorded_once (red first: two records for hello) passes; rcargo test -p roko-cli --lib tui:: 697 passed"
+++

## Problem

In a TUI on a hub (`roko plan run --tui`, a dashboard on `.roko/runtime/hub.sock`, or a standalone dashboard
following the event log), the first lines an agent streams after the TUI opened appear twice in the Agents tab
transcript (`agent_output_history`).

Each loop turn `App::drain_background_channels` applies the hub's snapshot before taking its events
(`drain_snapshot_channel`, then `drain_state_events`). The snapshot's task-output ring for the agent's task already
holds the new lines (`DashboardSnapshot::apply` pushes every `AgentOutput` line into `task_outputs`), and
`AgentOutputHistory::ingest_ring` takes a ring in whole for an agent whose history is empty. Then the same lines
arrive as `AgentOutput` events and `TuiState::ingest_agent_output` records them again. From the next snapshot on,
`ingest_ring` sees that the event path moved the sequence and leaves the agent to it, so only the first batch
doubles.

Seen while fixing bug-3587b3 (work/r2-tui): `bridge.agent_spawned(..)`, a drain, `bridge.agent_text_delta(..,
"hello")`, one `drain_background_channels()`: two identical records for "hello".

## Why it matters

Every agent's transcript in the dashboard starts with doubled lines. bug-2ee275 noted the overlap ("a ring taken in
before the first event can still overlap it, as it could before") but nothing tracks it. Related: gap-aabeff (one
typed transcript model), gap-836ae9 (live and replayed streams agree).

## Where

- `crates/roko-cli/src/tui/state/mod.rs::AgentOutputHistory::ingest_ring` (takes the ring for an empty history);
- `crates/roko-cli/src/tui/state/snapshot.rs`, the `ingest_ring` call when the snapshot's agents are applied;
- `crates/roko-cli/src/tui/app/channels.rs::App::drain_background_channels` (snapshot before events);
- `crates/roko-cli/src/tui/state/signals.rs::TuiState::ingest_agent_output` (the live path).

## Current state

Unchanged since bug-2ee275. Rings are still needed for output that reaches the TUI only through them: lines from
`TaskOutputAppended` events (serve's job and run routes) and the snapshot taken before the TUI subscribed.

## Plan

1. Have the live path skip what a ring already took in: keep, per agent, the ring lines taken in since the last
   live line; when an `AgentOutput` line arrives and matches one of them, drop it and the ones before it instead of
   recording it again; forget them once the live path records a line of its own. Exact, and keeps rings for the
   output that arrives only through them.
2. Or take the event batch off the subscription before applying the snapshot, mark the agents it carries output
   for, and skip their rings. Simpler, but leaves a narrow race: `StateHub::publish` updates the snapshot before it
   broadcasts the event.

Option 1 is recommended. Test `first_agent_output_line_is_recorded_once`: an agent spawned, one
`agent_text_delta`, one `drain_background_channels()`: one record.

## Done when

The verify passes.

## Notes

The bug-3587b3 test `agents_tab_records_hub_output_once` measures one line after the first, around this bug.
