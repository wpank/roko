+++
id = "find-cd3998"
kind = "finding"
title = "The dispatch Dispatcher forwards fourteen ModelRouter methods one for one; the factory configures the router through them"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/dispatch"]
created = 2026-12-15
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "237536f7f"
source = "refactor round 2026-12-15, R2-3 dispatch: step 2 of find-16c32b's plan, left for after find-f7160c"
discovered_from = "find-16c32b"
anchors = ["crates/roko-cli/src/dispatch/mod.rs::Dispatcher", "crates/roko-cli/src/dispatch/factory.rs::SharedAgentFactory"]
links = { depends_on = [], blocks = [], related = ["find-16c32b", "find-f7160c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'pub fn (with_provider_health|with_disabled_providers|with_tool_capability_filter|with_explore_epsilon|with_rung_exploration|with_default_slug|with_routing_ladder|with_knowledge_store)\\b' crates/roko-cli/src/dispatch/mod.rs && cargo test -p roko-cli --lib dispatch::"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T14:50:14Z"
commit = "237536f7f"
by = "commit trailer"
executor = "unknown"
forced = false
evidence = "Dispatcher::new takes a ModelRouter that SharedAgentFactory::new builds with the router's own builders; twelve forwarders are gone (two had no caller). The two read accessors Graph dispatch and the plan runner use (routing_ladder, cascade_router_arc) stay, so no caller outside dispatch/ changed and find-f7160c's plan-runner move is not touched. rcargo check -p roko-cli --tests (and with --features fault-injection) is clean; dispatch, graph_task_dispatch and loop_canary unit tests (867) and the dispatch_feedback_projection_e2e and smoke tests pass; clippy -D warnings is clean."
+++

## Problem

`dispatch::Dispatcher` (crates/roko-cli/src/dispatch/mod.rs) re-exposes fourteen of `ModelRouter`'s methods one for one:
the builders `with_provider_health`, `with_disabled_providers`, `with_tool_capability_filter`, `with_explore_epsilon`,
`with_rung_exploration`, `with_default_slug`, `with_routing_ladder` and `with_knowledge_store`, and the accessors
`routing_ladder`, `replace_routing_ladder`, `provider_health`, `replace_provider_health`, `knowledge_store` and
`cascade_router_arc`. `SharedAgentFactory::new` (dispatch/factory.rs) configures the router through the builder
forwarders, and Graph dispatch reads it through the accessors (`factory.dispatcher().routing_ladder()` in
graph_task_dispatch's ladder.rs, failover.rs and self_model.rs, `cascade_router_arc()` in routing_context.rs, and the
rung-probe setup of graph_execution's plan runner).

## Why it matters

Every new router knob needs a second, identical method on the facade; readers look for logic in the forwarders.

## Where

- crates/roko-cli/src/dispatch/mod.rs::Dispatcher
- crates/roko-cli/src/dispatch/factory.rs::SharedAgentFactory (`new`, `drop_failed_rungs`, `keep_tool_loop_rungs`,
  `with_health_registry`, `with_knowledge_routing`)

## Current state

find-16c32b (2026-12-15) moved dispatch_v2.rs into dispatch/ and deleted the facade's test-only `dispatch` method and
its `AgentResultBridge` trait, but left this step: the plan runner's rung-probe block that reads
`dispatcher().routing_ladder()` was being moved by another worker (find-f7160c) in the same round.

## Plan

1. `Dispatcher::new(router: ModelRouter, prompt_assembler, warm_pool)`: the factory builds the `ModelRouter` with its
   own builders, then hands it over.
2. Replace the accessors with `Dispatcher::router()` (and a `router_mut()` for the factory's ladder and health
   replacements, or a `pub(super)` field), and update the readers (`.router().routing_ladder()`).
3. Update the tests that construct a `Dispatcher` (dispatch/mod.rs, tests/dispatch_feedback_projection_e2e.rs,
   tests/loop_audit_faults.rs).

## Done when

The verify passes: no `with_*` forwarder is left on `Dispatcher`.

## Notes

Pure refactor; no behaviour change. Do it after find-f7160c's plan-runner move has merged.
