# Engine Convergence

> Depth file for [04-EXECUTION.md](../../04-EXECUTION.md) section 16.
> Documents the three-phase convergence from Runner-v2 through WorkflowEngine
> to the sole Graph engine.

---

## Overview

The execution engine went through three phases of convergence. Understanding
this history is important for interpreting code comments and git blame. The
`--engine` flag that chose an engine was removed on 2026-12-09 (`fa909619c`).

---

## Timeline

### Phase 1: Runner-v2 (original)

The original execution engine was a monolithic event loop in `roko-cli`.
It directly managed plan phases, agent dispatch, gate invocation, snapshot
persistence, and the merge queue from a single `PlanRunner` struct with
30+ fields.

**Characteristics:**

- All orchestration logic in one file (`orchestrate.rs`)
- `ParallelExecutor` state machine emitting `ExecutorAction` values
- Runtime harness (`PlanRunner`) dispatching actions to real subsystems
- Tight coupling between scheduling, dispatch, and state persistence
- Tested via end-to-end tests with real filesystem operations

**Strengths:** simple mental model, everything in one place, easy to trace
control flow through a single file.

**Weaknesses:** difficult to test individual stages in isolation, hard to
share service construction with other execution surfaces (serve, ACP,
agent sidecar), monolithic snapshot format that captured entire plan state
rather than per-node state, no way to resume at enrichment-stage
granularity.

### Phase 2: Graph engine introduced (#260)

PR #260 made `PlanEngine::Graph` the default execution engine. Plans were
converted to `Graph` values via `plan_to_graph()` and executed by the
`GraphEngine`. Runner-v2 remained available as `--engine legacy`.

**Key changes:**

- `plan_to_graph()` converter translating `tasks.toml` into a `Graph`
- `GraphEngine` with topological sorting, bounded parallel waves, and
  conditional routing
- `ActivityRecorder` and `ActivityReplayer` for deterministic replay
- `GraphSnapshotV2` with BLAKE3 fingerprinting for drift detection
- Cell-based execution model where each node type is a `Cell` implementation
- `CellRegistry` mapping `cell_type` strings to `Cell` implementations
- `ProductionPlanTopology` building per-task subgraphs (11 nodes then, 5 since 9206 removed the passthrough enrichers)

**Coexistence:** the plan (#243) was for both engines to consume one
`RuntimeServices` value, so that provider health, rate limiters, cost
tables, prompt caches and process supervisors would be shared whatever the
engine; no production path ended up building it (see "The shared builder"
below).
This was critical -- without shared services, the two engines would have
maintained separate health registries and rate limiters, causing incorrect
rate limiting and divergent health views.

### Phase 3: WorkflowEngine retired (#276)

PR #276 deleted the intermediate `WorkflowEngine` entirely. This was a
separate abstraction that had been introduced between Runner-v2 and the
Graph engine but never gained traction. Its responsibilities were fully
absorbed by the Graph engine.

**After #276:**

- `GraphEngine` is the sole execution engine
- Runner-v2 kept as `--engine legacy` until its deletion (phase 4)
- `ProductionPlanTopology` builds the canonical per-task subgraph (5 nodes since 9206)
- A `GuaranteedFinallyController` was drafted but never compiled; it was deleted on
  2026-10-01 (gap-ff6e83)

### Phase 4: Runner-v2 deleted (2026-09-06)

The Runner-v2 event loop was deleted on 2026-09-06 (`6b5da8616`).
`--engine legacy` and `--engine runner-v2` then exited with an error until
the flag itself was removed on 2026-12-09 (`fa909619c`); clap now rejects
it as an unknown argument. All plan execution runs on the Graph engine.

---

## What Changed Architecturally

| Aspect | Runner-v2 | Graph Engine |
|---|---|---|
| Execution model | Event loop with tick/apply | DAG of Cells in topological waves |
| Enrichment | Controller-side, opaque | In-graph nodes (6 parallel enrichers) |
| Gate invocation | Controller-side | In-graph `GateCell` nodes |
| Prompt composition | Controller-side | In-graph `ComposeCell` |
| Resume granularity | Per-plan phase | Per-node status + per-Activity replay |
| Snapshot format | `ExecutorSnapshot` (JSON) | `GraphSnapshotV2` (JSON + BLAKE3) |
| Parallelism | `JoinSet` + semaphore | Topological waves + semaphore |
| Conditional routing | Not supported | `EdgeCondition` on edges |
| Budget tracking | `plan_costs` HashMap | Atomic microdollar tracker |
| Process isolation | Manual tracking | `ProcessSupervisor` |
| Observability | Action/Event logs | Per-node lifecycle events |

---

## Why Convergence Was Necessary

The Runner-v2 architecture had several structural problems that motivated
the transition:

1. **Testing difficulty.** Enrichment, composition, and gating were opaque
   controller-side operations. Testing them required end-to-end runs with
   real filesystems. The Graph engine expresses these as cells that can be
   tested individually with mock inputs.

2. **Service duplication.** Without a shared builder, each execution
   surface (CLI, serve, ACP, sidecar) independently constructed providers,
   rate limiters, and caches. `RuntimeServicesBuilder` (#243) was meant to
   solve this.

3. **Coarse resume.** Runner-v2 snapshots captured per-plan phase, not
   per-node status. A crash during enrichment required re-running the
   entire enrichment phase. The Graph engine tracks per-node status and
   replays only failed/interrupted nodes.

4. **No conditional routing.** Runner-v2 could not skip enrichment stages
   based on cached results. The Graph engine's `EdgeCondition` enables
   conditional routing, allowing enricher nodes to be skipped when their
   outputs are already available.

---

## The shared builder

The `RuntimeServicesBuilder` (#243) was designed as the enabling abstraction
for convergence: a profile-driven builder from which both engines would
consume identical provider health registries, rate limiters, cost tables,
prompt caches and process supervisors. No production path ended up calling
it (refactor audit ENG-08, 2026-12-09): plan runs assemble their services in
`crates/roko-cli/src/graph_execution/plan_runner.rs`, serve in
`crates/roko-serve/src/service_factory.rs` and ACP in
`crates/roko-acp/src/session.rs`.

The risks it was meant to remove remain the reason to keep one construction
path per surface. Separate construction leads to:

- Duplicate provider health tracking (health status divergence between
  engines would cause confusing behavior)
- Separate rate limiters (double the actual API rate, risking provider
  throttling)
- Inconsistent cost accounting (each engine would report different costs
  for the same run)
- Separate prompt caches (double memory usage)

Now that Graph is the only engine, each surface has exactly one construction
path.

---

## Migration Path for Existing Code

Code that references Runner-v2 concepts should be updated:

| Runner-v2 | Graph Engine | Notes |
|---|---|---|
| `ParallelExecutor` | `GraphEngine` | Different execution model |
| `PlanState` | `NodeStatus` per node | More granular |
| `ExecutorAction` | Cell execution | Cells are the action vocabulary |
| `ExecutorEvent` | Node completion | Status propagation replaces events |
| `ExecutorSnapshot` | `GraphSnapshotV2` | Different format, BLAKE3 fingerprint |
| `PlanRunner::run()` | `drive_controller()` | Different entry point |
| `tick()` loop | `execute()` on engine | One-shot vs. tick-based |
| `PlanStateMachine` | Flow lifecycle | Controller-managed transitions |

---

## Remaining Runner-v2 Code

It doesn't run a plan; it outlived the event loop's deletion:

- the reader of Runner-v2's snapshot, `.roko/state/state-snapshot.json`
  (`crates/roko-runtime/src/state_snapshot.rs`), still read when an older run
  left one

New features should not target them.

---

## Verification

```bash
# Confirm Graph is the default engine
cargo run -p roko-cli -- plan run plans/<dir>
# This uses GraphPlan profile and GraphEngine

# Confirm the removed flag is rejected
cargo run -p roko-cli -- plan run plans/<dir> --engine legacy
# Exits 2: clap reports --engine as an unexpected argument
```
