# roko-graph

The Graph engine: roko's only plan executor, which runs a DAG of Cells that pass `Signal`s to each other.

## What it is

Layer 2. It depends only on roko-core, so the engine knows nothing about agents, providers or git: the host
injects live work through the `TaskDispatcher` trait and the workspace, delivery and control ports below.

- roko-cli runs every plan through it (`run_graph_plan` in `crates/roko-cli/src/graph_execution/plan_runner.rs`,
  reached from `roko run`, `roko plan run`, serve, the MCP tools and trigger cells) and runs authored graphs
  (`roko graph run`, `validate`, `show`). `roko agent serve`'s hidden `--allow-stub-cognitive-loop` flag runs a
  hot graph of stub cells. Its tests also use the `test-support` feature.
- roko-execution builds its authored-graph controller on the engine and the profile module.
- roko-agent runs its immune and corrigibility checks as fixed graphs from this crate: `ImmunePipelineGraph`
  (`src/cells/immune.rs`) and `CorrigibilityPipelineGraph` (`src/cells/corrigibility.rs`).
- roko-serve uses it in tests only.

## Main types and functions

- `GraphEngine` (`src/engine.rs`): sorts the nodes and starts each node's cell as soon as the nodes it depends on
  have settled, within the graph's parallelism bound. `start` returns a `FlowHandle` the host watches and cancels;
  `execute` runs to the end. Every entry point needs the `ValidatedGraph` token from `validate_for_start`.
- `Graph`, `Node`, `Edge`, `GraphPolicy` (`src/types.rs`); `loader::load_from_str` and `load_from_file`
  (`src/loader.rs`) parse graph TOML; `topo` (`src/topo.rs`) orders nodes and finds cycles.
- `Cell` and `CellContext` (`src/cell.rs`); `CellRegistry` and `CellDescriptor` (`src/registry.rs`) map a
  `cell_type` to a factory; `default_registry` (`src/builtin_cells.rs`) holds the cell types authored graphs can
  name.
- `TaskExecutorCell` and `TaskDispatcher` (`src/cells/task_executor.rs`): the `task-executor` cell calls the host's
  `dispatch` once per try and runs the task's retry loop. `TaskGateVerdict` is the verified outcome a task's output
  carries.
- `plan_to_graph` (`src/convert.rs`): one `task-executor` node per task, one edge per `depends_on`, the task's
  `files` as the node's exclusive paths. `ProductionPlanTopology` (`src/topology.rs`) builds the per-task subgraph
  of `roko plan run --rich-topology`: task context, compose, executor, gate and success boundary.
- `ActivityRecorder` and `ActivityReplayer` (`src/replay.rs`): record each settled Activity node's output, and
  substitute recorded outputs on resume instead of running those nodes again.
- `start_hot_resumable` and `HotGraphHandle` (`src/hot.rs`): a graph that runs once per tick until cancelled.
- `CheckpointFiles` and `PendingMove` (`src/checkpoint_files.rs`): set a checkpoint's files aside
  (`<file>.bak.<unix ms>`) and put them back together, journaled in `<manifest>.moving` and finished by whatever acts
  on the checkpoint next. Hot Graph checkpoints and roko-cli's plan checkpoints (`graph_checkpoint/set_aside.rs`)
  both move their files through it.
- Host ports: `ExecutionWorkspaceProvider` (`src/workspace.rs`), `CompletionDeliveryService` (`src/delivery.rs`)
  and `ExecutionControlService` (`src/control.rs`). roko-cli implements them in `crates/roko-cli/src/graph_execution/`.
  The engine publishes no event stream of its own: a run's events reach the dashboard through roko-cli's event log.
- `AuthoredGraphProfile` (`src/profile.rs`): the capability matrix of `roko graph run`. `ShellExecCell`
  (`src/cells/shell_exec.rs`) is the `shell.exec` and `verify.command` cells, and the `gate.compile`, `gate.test`
  and `gate.clippy` cells that `register_cargo_gates` registers (`CARGO_GATES`: each runs its cargo command unless
  its node names one).

## Invariants and files

- A registry with no dispatcher fails closed (`TaskExecutorCell::unconfigured`): synthetic output is never
  reported as work that was done.
- A production start refuses a graph that uses a stub cell (`stub_refusal`, `CellDescriptor::is_stub`). Only tests
  pass `with_allow_test_stubs(true)`.
- A task output is a pass only when its `TaskGateVerdict` says so. `ForcedAccept` is never a pass, and a missing
  verdict is never read as one.
- Retries belong to the cell. A `Rejected` error, a non-retryable gateway error and a cancellation end the task at
  once; a provider error waits (`RetryBackoff::wait_before`) before its retry.
- Two ready nodes whose exclusive paths overlap never run at the same time (`src/exclusion.rs`).
- An event sink observes a run and never stops it: an event it fails to take is reported as a reliable `Gap`.
- The Activity log is append-only. Every reader parses it with `activity_records`, and a resume refuses a bad
  record by its line number instead of rewriting the log.
- A record whose write or sync fails leaves nothing in the Activity log: `ActivityRecorder` cuts it back off before
  it returns the error, so the records a host commits are exactly the bytes the log holds (bug-95c38a).
- The crate names no `.roko/` path. It writes where the host points it: the Activity log at
  `.roko/state/graph/<plan>/activities.jsonl` (`crates/roko-cli/src/graph_checkpoint.rs`), hot-graph checkpoints
  under `.roko/state/hot/` (`crates/roko-cli/src/agent_serve.rs`), and a `shell.exec` node's input as a JSON file
  whose path is in `ROKO_CELL_INPUT`.

## Cargo features

- `test-support` (off by default): exposes `workspace::fake`, an in-memory `ExecutionWorkspaceProvider`, to other
  crates' tests. roko-cli turns it on as a dev-dependency.

## Testing

```bash
cargo test -p roko-graph
cargo test -p roko-graph --test example_graphs
cargo test -p roko-graph --test crash_resume_equivalence
```

- `tests/example_graphs.rs`: every `examples/graphs/*.toml` loads, and each example keeps its shape.
- `tests/crash_resume_equivalence.rs`: a run resumed from its Activity log after a crash ends in the same state as
  a clean run, and finished nodes do not run again.
- `tests/engine_convergence_contract.rs`: the frozen fixtures in `tests/fixtures/engine_convergence/` load as graph
  TOML and through plan conversion.
- `tests/plan_conversion.rs` and `tests/fanout_condition.rs`: plan conversion with dry-run execution, and
  conditional edges, budgets and loading.

## Why it looks like this

- Graph is the only plan executor: the engine-convergence merge made it the default and retired `WorkflowEngine`
  (#260, #276, `15307ca59`), and the Runner-v2 event loop was deleted (`6b5da8616`).
- A node starts as soon as its own dependencies finish, not when its whole wave has (gap-4d835d).
- Stub cells are refused so that an authored graph cannot run green through a cell that does nothing: `act` and
  `claude-agent` (bug-91a34e, bug-147b45), and `verify`, `gate-pipeline`, `persist` and `store-writer` (bug-197e33).
- The host's checkpoint manifest is the only commit point of the Activity log (gap-dc1d16).
- Exclusive paths keep tasks that share a working tree apart (gap-439794). With a worktree per task the host drops
  them (gap-19e596), and tasks that each add a line to a build-registration file still take turns in a shared tree
  (bug-daa54e).
- The rich topology has no enricher nodes: they were passthrough stubs, and the dispatcher's prompt builder enriches
  the prompt (decision 9206).
- `shell.exec` takes its command from the node's config alone, and a trigger's payload reaches it only as a file
  (decision 9126).
- A failed event delivery is reported, not only logged (bug-4ba581), and a cancellation reaches cells that are
  already running (bug-ceb581).
- `TaskDispatcher` has one method, `dispatch`, which the task cell calls once per attempt; the cell owns the
  retries and their backoff (`RetryBackoff`).
