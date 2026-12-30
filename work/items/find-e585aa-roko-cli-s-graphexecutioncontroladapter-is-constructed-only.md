+++
id = "find-e585aa"
kind = "finding"
title = "roko-cli's GraphExecutionControlAdapter is constructed only by its own tests: its command bridge and its Cancel branch's ProcessSupervisor shutdown never run in a plan run"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "found while doing find-f00e2a (refactor round 4 wave 3, 2026-12-30)"
discovered_from = "item:find-f00e2a"
anchors = ["crates/roko-cli/src/graph_execution/control_adapter.rs::GraphExecutionControlAdapter"]
links = { depends_on = [], blocks = [], related = ["find-f00e2a"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqw 'GraphExecutionControlAdapter' crates --include='*.rs' && cargo check -p roko-cli --all-targets"
+++

## Problem

roko-cli's `GraphExecutionControlAdapter` (`crates/roko-cli/src/graph_execution/control_adapter.rs`, 958 lines
with tests) is constructed only by its own tests (`test_adapter`, which passes no `ProcessSupervisor`). Its
module doc says it bridges `ExecutionCommand`s to roko-graph's `ExecutionControlService` and, on `Cancel`,
shuts agents down through a `ProcessSupervisor`; neither happens in a run, since no production path builds the
adapter, and `roko plan run` holds no `ProcessSupervisor` at all (only roko-serve's state builds one). It is
re-exported from `graph_execution/mod.rs` with `GraphCommandEffect`, whose only users are the adapter and its
tests.

## Why it matters

Goal `tooling`, CLAUDE.md rule 2: a reader takes it for the plan run's control path, and the Cancel branch's
supervisor shutdown reads as wired. find-f00e2a found the same for the TUI's process metrics (no supervisor in
`roko plan run`), and deleted that mechanism.

## Where

- `crates/roko-cli/src/graph_execution/control_adapter.rs` (`GraphExecutionControlAdapter`, `GraphCommandEffect`)
- `crates/roko-cli/src/graph_execution/mod.rs` (the re-export)
- what a plan run uses instead for pause, resume and cancel: `graph_execution/plan_runner` and
  `execution_control.rs` (check before deleting)

## Current state

Found while doing find-f00e2a (refactor round 4 wave 3, 2026-12-30): `rg -n 'GraphExecutionControlAdapter'
crates/ -g '!target'` finds only the module, its re-export and its tests.

## Plan

1. Confirm type-aware that nothing outside the module's tests constructs the adapter or matches on
   `GraphCommandEffect`.
2. If the run's own control path covers what the adapter does (pause, resume, cancel, approvals), delete the
   module, its re-export and its tests; if a piece of it is missing from the live path (for example receipt
   tracking through `ExecutionControlService`), file that as its own gap first and decide with the lead.

## Done when

The `[[verify]]` passes: the adapter is gone (or wired, with the verify rewritten to name the test that drives it
from a plan run), and roko-cli builds with its tests.
