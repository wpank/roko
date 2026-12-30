+++
id = "find-191a3d"
kind = "finding"
title = "build_tool_dispatcher_attaches_scoped_safety_layer asserted nothing, so a dispatcher that ignored the scoped safety layer passed"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["roko-agent/provider"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "3afc4d5cc"
source = "audit test-quality TQ-04 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/test-quality.md#TQ-04"
anchors = ["crates/roko-agent/src/provider/mod.rs::build_tool_dispatcher_attaches_scoped_safety_layer", "crates/roko-agent/src/provider/mod.rs::scoped_tool_dispatcher"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'role .scoped. (ForbiddenTools)' crates/roko-agent/src/provider/mod.rs && cargo test -p roko-agent --lib build_tool_dispatcher_attaches_scoped_safety_layer"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T20:04:49Z"
commit = "4a67b2d2f"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "build_tool_dispatcher_attaches_scoped_safety_layer (crates/roko-agent/src/provider/mod.rs) dispatches a probe tool through dispatchers built under an allowing scope, a forbidding scope and no scope, and asserts the handler ran, the refusal naming the scoped contract ForbiddenTools rule, and the default restricted contract AllowedTools refusal. Red first: with scoped_tool_dispatcher ignoring current_safety_layer() the test failed (layer role default, not scoped). Verify static part passes; roko-agent lib 2091 passed, 0 failed (branch final run, 11345 passed across the eight touched crates)."
+++

## Problem

`build_tool_dispatcher_attaches_scoped_safety_layer` (`crates/roko-agent/src/provider/mod.rs`) built a dispatcher
under `with_safety_layer(Some(SafetyLayer::with_defaults()), …)` and ended with `let _ = dispatcher.safety();`. It
asserted nothing, and the layer it scoped was the same default posture the dispatcher falls back to without a scope,
so a `build_tool_dispatcher` that ignored the scoped layer would have passed.

## Why it matters

The scoped layer is how a run's contract and role rules reach the in-process tool loop. This test's name was the only
claim that the wiring holds.

## Where

`crates/roko-agent/src/provider/mod.rs`: `with_safety_layer`, `build_tool_dispatcher`, `scoped_tool_dispatcher`, and
the test.

## Current state

Audit finding TQ-04 (`tmp/refactor-2026-12-09/r4/audit/test-quality.md`), confirmed at c95f4bfc7.

## Plan

Scope a layer with a distinctive contract and dispatch a call through the built dispatcher: a scope that allows a
`probe` tool lets the call reach its handler; a scope whose contract forbids it refuses it naming that contract's
`ForbiddenTools` rule; with no scope, the default layer's restricted contract refuses it under its own
`AllowedTools` rule.

## Done when

The test asserts the three outcomes and fails when `scoped_tool_dispatcher` ignores `current_safety_layer()`; the
`[[verify]]` passes.
