+++
id = "find-485382"
kind = "finding"
title = "roko-serve builds ServiceBundle.affect_policy (a DaimonPolicy that may copy a legacy affect file into place) on every start and nothing reads it"
status = "open"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-serve"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "found by RE3 while deleting ServiceBundle.prompt_assembler (COMP-08, refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE3 (services)"
anchors = ["crates/roko-serve/src/service_factory.rs::ServiceFactory::build"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["find-f02fd0", "find-b2f845"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'pub affect_policy' crates/roko-serve/src/service_factory.rs || grep -rq 'bundle.affect_policy' crates/roko-serve/src"
+++

## Problem

`ServiceFactory::build` (crates/roko-serve/src/service_factory.rs) builds `ServiceBundle.affect_policy`, a
`DaimonPolicy` over `.roko/daimon/affect.json`, and nothing reads the field: `AppState::new` (state.rs) takes only
`model_call_service`, `provider_health_registry`, `cascade_router` and `cascade_journal` from the bundle. Building it
still has a side effect: when `.roko/daimon/affect.json` is missing and `.roko/state/daimon.json` exists, it copies
the legacy file into place, on every serve start.

## Why it matters

A reader takes the field for serve's affect wiring; the copy runs for a value nobody uses. Found while deleting
`ServiceBundle.prompt_assembler` (find-b2f845); `gate_runner` is the same pattern (find-f02fd0).

## Where

`crates/roko-serve/src/service_factory.rs::ServiceFactory::build` (the `affect_policy` block),
`crates/roko-serve/src/state.rs` (`AppState::new`, the bundle's one consumer).

## Current state

Open. `rg -n 'affect_policy' crates/roko-serve/src` finds only service_factory.rs.

## Plan

Delete the field and its block (with `ServiceConfig::affect_enabled` if nothing else reads it), or wire it to
whatever serve path should modulate dispatch by affect. Check roko-daimon's own readers first.

## Done when

The verify passes: serve's bundle has no `affect_policy`, or something reads it.

## Notes

`ServiceBundle.feedback_sink` is read only inside service_factory.rs too (it is handed to the model-call service
there); check it at the same time.
