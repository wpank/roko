+++
id = "find-b02607"
kind = "finding"
title = "Nine of roko-primitives' twelve modules (about 4,300 lines of geometry, topology, index and codebook code) had no user anywhere in the workspace"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-primitives"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "a867eb828"
source = "audit core CORE-13 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD1 (core)"
anchors = ["crates/roko-primitives/src/lib.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-primitives/src/manifold.rs && test ! -e crates/roko-primitives/src/sheaf.rs && test ! -e crates/roko-primitives/src/tropical.rs && test ! -e crates/roko-primitives/src/tda.rs && test ! -e crates/roko-primitives/src/robust_stats.rs && test ! -e crates/roko-primitives/src/hdc_migration.rs && test ! -e crates/roko-primitives/src/hnsw.rs && test ! -e crates/roko-primitives/src/lsh.rs && test ! -e crates/roko-primitives/src/codebook.rs && cargo build -p roko-primitives -p roko-neuro --features roko-neuro/hdc"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:42:56Z"
commit = "a867eb828"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "a867eb828 on work/refactor-core. Deleted roko-primitives' manifold, sheaf, tropical, tda, robust_stats, hdc_migration, hnsw, lsh and codebook modules (-4,359 lines) and their lib.rs declarations and re-exports; docs/v3/09-MEMORY.md no longer lists them. rg finds no deleted public name outside the crate. Branch checks: clippy --workspace -D warnings and clippy -p roko-serve --features groups pass; test --workspace --no-fail-fast passed 17104 tests with one failure, the new CORE-15 test, fixed in cb0de2660 (roko-core lib then 1990 of 1990)."
+++

## Problem

Nine of roko-primitives' twelve modules had no user anywhere in the workspace: `manifold` (Riemannian geometry,
TA-06), `sheaf` (cellular sheaves, TA-13), `tropical` (max-plus algebra, TA-14), `tda` (persistence diagrams, TA-09),
`robust_stats` (TA-10), `hdc_migration` (P4-27), `hnsw` (RAG-07), `lsh` (P4-26) and `codebook` (TA-05). A search of
`crates/`, `apps/` and `benchmarks/` for their public names (`MetricTensor`, `CellularSheaf`, `TropicalF64`,
`PersistenceDiagram`, `trimmed_mean`, `MigrationRegistry`, `HnswIndex`, `LshIndex`, `Codebook`, `PatternStore`,
`role_bind`, ...) finds nothing outside their own files; the crate's lib.rs re-exported the codebook items, which
nothing imported (roko-neuro's HDC code uses its own types).

## Why it matters

About 4,300 lines that compile into every build and test run; `hnsw` and `lsh` suggest a vector index that retrieval
does not use.

## Where

`crates/roko-primitives/src/` (the nine modules) and `crates/roko-primitives/src/lib.rs`.

## Current state

Deleted. What remains is what the workspace uses: `HdcVector` and its accumulators (`hdc`), `InferenceTier` and
`TierRouter` (`tier`) and `PadVector` (`pad`).

## Plan

As above.

## Done when

The `[[verify]]` passes.

## Notes

The research these modules came from (TA-05 to TA-14) is in git history; nothing records a plan to wire them.
