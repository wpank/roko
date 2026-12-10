+++
id = "find-715782"
kind = "finding"
title = "Runner-v2's conductor mappers (runner_event_to_signal, agent_event_to_signal, feedback_event_to_signal) and ConductorRingSink survived as test-only code in conductor_adapter.rs"
status = "done"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-cli/runner"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "248878988"
source = "audit engine ENG-11 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD4 (engine)"
anchors = ["crates/roko-cli/src/runner/conductor_adapter.rs", "crates/roko-cli/src/runner/types.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["find-06bbc6"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'fn (runner_event_to_signal|agent_event_to_signal|feedback_event_to_signal)|ConductorRingSink' crates/roko-cli/src && cargo test -p roko-cli --lib runner::conductor_adapter::tests::graph_ghost_turns_drive_a_restart_until_the_agent_acts"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T00:15:07Z"
commit = "248878988"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "248878988 on work/refactor-engine. runner_event_to_signal, agent_event_to_signal, feedback_event_to_signal and ConductorRingSink deleted from runner/conductor_adapter.rs with their tests; its module doc and runner/types.rs name the Graph mappers that feed the ring. roko-cli lib runner::conductor_adapter, graph_task_dispatch::supervision and watchdog, run::tests, graph_entry_cells, commands::graph: 79 passed; clippy -p roko-cli clean."
+++

## Problem

roko-cli's `runner/conductor_adapter.rs` kept Runner-v2's conductor mappers (`runner_event_to_signal`,
`agent_event_to_signal`, `feedback_event_to_signal`) and `ConductorRingSink`, about 750 lines with their tests, that
only tests called; `runner/types.rs` still said the event loop registers the sink, though the loop was deleted on
2026-09-06 (6b5da8616). Read alone, they made the watchers that wanted their signals look fed (find-06bbc6).

## Why it matters

Dead code that hides which conductor watchers are unfed on the Graph path. Engine audit ENG-11.

## Where

- `crates/roko-cli/src/runner/conductor_adapter.rs` (the Graph mappers and `ConductorRing` stay)
- `crates/roko-cli/src/runner/types.rs` (the conductor and ring fields' docs)

## Current state

Done on work/refactor-engine: the three mappers, the sink and their tests are deleted; the module doc and
types.rs say the Graph dispatcher feeds the ring through `graph_task_event_to_signal`, `graph_text_turn_signal`,
`gate_verdict_signal` and `compile_diagnostic_signal`.

## Plan

Delete; fix the docs.

## Done when

The verify passes.

## Notes

The unfed watchers themselves are find-06bbc6.
