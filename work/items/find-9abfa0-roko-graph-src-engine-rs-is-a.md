+++
id = "find-9abfa0"
kind = "finding"
title = "roko-graph/src/engine.rs is a 7,235-line god file; `default_registry` alone is a 250-line hand-written table mixing gates, operator shell cells, cognitive stubs, security cells and the task executor"
status = "open"
triage = "unverified"
severity = "p3"
goal = "truth"
size = "M"
subsystem = ["roko-graph"]
created = 2026-12-10
updated = 2026-12-10
source = "audit engine ENG-15 (refactor round 2026-12-09)"
discovered_from = "tmp/refactor-2026-12-09/audit/engine.md"
anchors = ["crates/roko-graph/src/engine.rs::default_registry"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'pub fn default_registry' crates/roko-graph/src/engine.rs && cargo build -p roko-graph"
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
