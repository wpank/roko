+++
id = "find-8d08f1"
kind = "finding"
title = "roko-graph's AgentCell and ComposeCell are constructed only by their own tests: no cell registry registers them and nothing else builds them"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-graph"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "found while doing find-1a0e9b (refactor round 4 wave 3, 2026-12-30)"
discovered_from = "item:find-1a0e9b"
anchors = ["crates/roko-graph/src/cells/agent.rs::AgentCell", "crates/roko-graph/src/cells/compose.rs::ComposeCell"]
links = { depends_on = [], blocks = [], related = ["find-1a0e9b", "find-089c1b"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqwE 'AgentCellConfig|ComposeCellConfig' crates --include='*.rs' && cargo check -p roko-graph --all-targets"
+++

## Problem

roko-graph's `AgentCell` (`src/cells/agent.rs`) and `ComposeCell` (`src/cells/compose.rs`), with their
`AgentCellConfig` and `ComposeCellConfig`, are constructed only by their own unit tests. No `CellRegistry`
registers an `agent` or `compose` cell type, and nothing else calls `AgentCell::new` or `ComposeCell::new`
(checked with `rg -n '\bAgentCell\b|\bComposeCell\b' crates/ apps/ tests/ -g '!target'` at 9d6877e56 plus
find-1a0e9b's branch). Their production constructors were the `from_node` rows round 3's orphans audit listed,
deleted in find-089c1b (2839f019d), and their configs' `from_node_config` parsers went in find-1a0e9b; the cell
types themselves were left because the audit's token scan counts their own tests as uses.

docs/v3/02-CELL.md still lists both as built-in cells (`agent`, `compose`) and names their files, and
roko-graph's crate doc and `cells/mod.rs` describe them the same way. Plan runs build a task's prompt in
roko-cli (`dispatch/prompt_builder.rs`) and dispatch it through `TaskExecutorCell`, not through these cells.

## Why it matters

Goal `tooling`, CLAUDE.md rule 2: each reads as a working graph cell a graph author can use, and none can be
reached from a graph file. The same masked-dead pattern as ORPH-20/21 and find-1a0e9b.

## Where

- `crates/roko-graph/src/cells/agent.rs` (`AgentCell`, `AgentCellConfig`, the `AgentDispatcher` trait it takes)
- `crates/roko-graph/src/cells/compose.rs` (`ComposeCell`, `ComposeCellConfig`)
- their re-exports in `crates/roko-graph/src/cells/mod.rs` and the crate doc in `src/lib.rs`
- docs/v3/02-CELL.md (the built-in cell table and the source table), docs/v3/35-ARCHITECTURE.md's diagram labels

## Current state

Found while doing find-1a0e9b (refactor round 4 wave 3, 2026-12-30). `AgentDispatcher` may have other
implementors or users: check it type-aware before deleting it with `AgentCell`.

## Plan

1. Re-check with rg that nothing outside the two files' tests constructs either cell or config.
2. Delete both modules with their tests and re-exports, and anything only they used.
3. Fix docs/v3/02-CELL.md and the roko-graph docs that list them; keep `CognitiveComposeCell` (a different type).

## Done when

The `[[verify]]` passes: neither config type is named in Rust code, and roko-graph builds with its tests.
