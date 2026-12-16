+++
id = "find-9abfa0"
kind = "finding"
title = "roko-graph/src/engine.rs is a 7,235-line god file; `default_registry` alone is a 250-line hand-written table mixing gates, operator shell cells, cognitive stubs, security cells and the task executor"
status = "done"
triage = "verified"
severity = "p3"
goal = "truth"
size = "M"
subsystem = ["roko-graph"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "d25192f5f"
source = "audit engine ENG-15 (refactor round 2026-12-09)"
discovered_from = "tmp/refactor-2026-12-09/audit/engine.md"
anchors = ["crates/roko-graph/src/engine.rs::default_registry"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'pub fn default_registry' crates/roko-graph/src/engine.rs && cargo build -p roko-graph"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T14:37:32Z"
commit = "d25192f5f"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-15T12:25:46Z"
forced = false
evidence = "e731ebc5f and d25192f5f on work/r2-engine: default_registry and NoopCell moved from engine.rs to the new builtin_cells.rs, and the engine's 3,700-line test module to engine/tests.rs (still engine::tests), as a pure move; then default_registry calls one register function per family (shell cells and cargo gates, test stubs, cognitive cells, cognitive aliases, task executor) beside the corrigibility and immune registrations. engine.rs is 3,221 lines. default_registry_offers_its_kinds pins the 32 kinds (what roko graph show lists), written and run green before the move and passing after both steps. The verify passes (no pub fn default_registry in engine.rs; roko-graph builds); rcargo test -p roko-graph lib 497 passed with integration suites and doctests; three closed items' verifies that grepped engine.rs for moved tests are retired and re-pointed at engine/tests.rs."
+++

## Problem

`wc -l` 7,235; `#[cfg(test)]` module starts at :3637; `default_registry` carries `#[allow(clippy::too_many_lines)]`.

## Why it matters

every new cell kind edits the engine file; the registry (what an authored graph can name) is the most-read part for operators and the hardest to find. Engine audit ENG-15 (`tmp/refactor-2026-12-09/audit/engine.md`).

## Where

crates/roko-graph/src/engine.rs:3223-3477 (`default_registry`), :3480-3636 (`NoopCell`, `ShellCell`), :3637-7235 (tests, ~3,600 lines in the same file)

## Current state

Not started: the 2026-12-09 refactor round's engine worker (RD4) did not reach it.

## Plan

move `default_registry`, `NoopCell` and `ShellCell` into crates/roko-graph/src/registry.rs (or a new `builtin_cells.rs`), one `register_*` function per family (gates, operator shell, task executor, security, and whatever survives ENG-02); move the engine tests into crates/roko-graph/src/engine/tests.rs (or tests/). No behaviour change.

## Done when

The verify passes. The audit's check: `cargo test -p roko-graph`; `roko graph show` lists the same kinds before and after (diff the output).

## Notes

Risk: merge conflicts with concurrent engine work; do it as a pure move commit.. Existing: none        reverses: none.
