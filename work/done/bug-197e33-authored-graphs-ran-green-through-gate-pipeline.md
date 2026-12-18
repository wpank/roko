+++
id = "bug-197e33"
kind = "bug"
title = "Authored graphs ran green through gate-pipeline/verify and persist/store-writer cells that check and write nothing, because the registry did not mark them as stubs"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "S"
subsystem = ["roko-graph/cells"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-10
last_verified_rev = "9acf31a2c"
source = "audit engine ENG-02 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD4 (engine)"
anchors = ["crates/roko-graph/src/engine.rs::default_registry", "crates/roko-graph/src/engine.rs::stub_refusal", "crates/roko-graph/src/cells/cognitive.rs::VerifyCell"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn passthrough_verify_and_persist_cells_are_refused_by_production_starts' crates/roko-graph/src/engine.rs && cargo test -p roko-graph --lib engine::tests::graph_validation::passthrough_verify_and_persist_cells_are_refused_by_production_starts"
superseded = "2026-12-15: e731ebc5f moved the Graph engine's tests from roko-graph/src/engine.rs to src/engine/tests.rs (find-9abfa0); the test is unchanged there"
superseded_by = "e731ebc5f"

[[verify]]
command = "grep -qw 'fn passthrough_verify_and_persist_cells_are_refused_by_production_starts' crates/roko-graph/src/engine/tests.rs && cargo test -p roko-graph --lib engine::tests::graph_validation::passthrough_verify_and_persist_cells_are_refused_by_production_starts"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:28:22Z"
commit = "9acf31a2c"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "9acf31a2c on work/refactor-engine. default_registry marks verify, gate-pipeline, persist and store-writer as stubs and VerifyCell/PersistCell return is_stub true, so a production start refuses the graph (stub_refusal names each node and cell type) and roko graph validate reports it. Red first: passthrough_verify_and_persist_cells_are_refused_by_production_starts failed before (a production start ran a passthrough cell) and passes after; default_registry_descriptors_and_cells_agree_on_stubs guards the descriptor/cell agreement; roko-graph lib 500 passed plus integration tests; clippy -p roko-graph clean."
+++

## Problem

roko-graph's `default_registry` registers `verify` and its `gate-pipeline` alias as `VerifyCell`, and `persist`
and its `store-writer` alias as `PersistCell`. Both cells' `execute` is `trace!(...); Ok(input)`: they pass their
input through, check nothing and write nothing. Their descriptors were not marked as stubs, so the stub refusal
in `GraphEngine::validate_for_start` (which `roko graph run`, trigger-fired graphs and resumes go through) let
them run. An authored graph whose gate is `cell_type = "gate-pipeline"` ran green with no check run; one ending
in `persist` reported success with nothing stored. `gate-pipeline`'s descriptor also declares a `GateVerdict`
output the cell never emits, so edge validation passed on a type that never appears.

Seen with a one-node graph `[[nodes]] id = "gate", cell_type = "verify"` (and the other three names): a
production `GraphEngine::execute` returned success.

## Why it matters

"Gates validate" is the core promise; a gate that silently checks nothing fails open. CLAUDE.md: missing or
unknown safety contracts fail closed. Found by the engine audit (ENG-02, `tmp/refactor-2026-12-09/audit/engine.md`).

## Where

- `crates/roko-graph/src/engine.rs::default_registry` (the four registrations), `stub_refusal` (the refusal a
  production start and a resume share), `GraphEngine::validate` (the issue `roko graph validate` prints).
- `crates/roko-graph/src/cells/cognitive.rs::VerifyCell`, `::PersistCell`.

## Current state

Fixed on work/refactor-engine: the four descriptors carry `.with_stub(true)` and both cells return `is_stub() ==
true`, so a production start refuses the graph with "graph uses N stub cell(s), which do not do their job, so a
production start refuses the graph: gate ('gate-pipeline')", `roko graph validate` reports "node 'gate' is a stub
cell ('gate-pipeline'), which does not do its job; production starts refuse it", and `roko graph show` marks the
node (STUB). The refusal text names each node with its cell type (it said "N test-stub node(s): a, b" before).

## Plan

1. Red: a test that a production start of a one-node graph of each of the four kinds is refused.
2. Mark the descriptors and the cells as stubs; share one refusal between start and resume.
3. Guard: every default-registry kind's descriptor and cell agree on `is_stub`.

## Done when

The verify passes. `assess`/`score`/`relevance-scorer` and `compose`/`system-prompt-builder` stay as they are: they
pass input through too, but they claim no check or write, and the example graphs use `compose` as a placeholder
(`parallel-gates.toml`, `task-execution.toml`).

## Notes

Authored graphs that name these four kinds stop running in production (they ran without checking or storing
anything). An authored graph runs a check with `verify.command`.
