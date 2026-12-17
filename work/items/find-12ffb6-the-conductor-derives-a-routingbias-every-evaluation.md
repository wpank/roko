+++
id = "find-12ffb6"
kind = "finding"
title = "The conductor derives a RoutingBias every evaluation and logs it, but nothing outside roko-conductor calls Conductor::routing_bias, so the bias never reaches a routing decision"
status = "open"
triage = "unverified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-conductor"]
created = 2026-12-16
updated = 2026-12-16
source = "refactor round 2, R2-14 layout, 2026-12-16 (while doing find-a2f66a)"
discovered_from = "find-a2f66a"
anchors = ["crates/roko-conductor/src/conductor.rs::Conductor::routing_bias", "crates/roko-conductor/src/conductor.rs::derive_routing_bias"]
links = { depends_on = [], blocks = [], related = ["find-a2f66a"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'pub fn routing_bias' crates/roko-conductor/src/conductor.rs || grep -rq '\\.routing_bias()' crates/roko-cli/src"
+++

## Problem

`roko_conductor::Conductor` derives a `RoutingBias` on every evaluation (`update_routing_bias`: the model of a stream
whose ghost-turn, iteration-loop, test-failure-budget or compile-fail-repeat watcher fired is to be deprioritized), and
`Conductor::routing_bias()` returns it, but nothing outside roko-conductor calls `routing_bias()`. The bias never
reaches a routing decision. (Its other half, `prefer_cheaper` from the cost-overrun watcher, went with that watcher in
find-a2f66a.)

## Why it matters

The conductor computes and logs ("conductor routing bias updated") advice that no router reads, so the log claims an
effect that does not happen.

## Where

`crates/roko-conductor/src/conductor.rs` (`RoutingBias`, `derive_routing_bias`, `update_routing_bias`,
`routing_bias`); the Graph run's router (`crates/roko-cli/src/dispatch/`, roko-learn's `cascade_router`, which has a
`RoutingBias` of its own).

## Plan

Either feed the bias to the cascade router's own `RoutingBias` for the next attempt of the task (the conductor is
ticked by `graph_task_dispatch/supervision.rs`), or delete `RoutingBias`, its derivation and the log line.

## Done when

The verify passes: the method is gone, or roko-cli reads it.
