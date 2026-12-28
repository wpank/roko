# roko-runtime

Generic async infrastructure for roko: event buses, cancellation, process supervision, the dashboard state hub,
runtime-event logs and telemetry lenses.

## What it is

roko-runtime is layer 1 (`[package.metadata.roko] layer = 1`), beside roko-core, and depends only on roko-core and
roko-primitives. roko-cli, roko-serve and roko-acp depend on it, and so does the chain workspace's mirage-rs. It has
no domain logic: it knows nothing about agents, plans or gates, and works on roko-core's types (`DashboardEvent`,
`RuntimeEvent`, `Pulse`), so the CLI, serve and ACP share one implementation of each primitive. The StateHub lives
here rather than in roko-serve because it needs the event bus and only roko-core's types.

## Main types and functions

- `EventBus` (`src/event_bus.rs`): a typed, bounded broadcast channel with a replay ring and monotonic sequence
  numbers. An event takes its number, enters the ring and is broadcast under one lock, so the three orders agree;
  `subscribe_from` takes the retained events and a live receiver at one point, so a late subscriber misses nothing
  and sees nothing twice. `global_event_bus` and `runtime_event_bus` are process-wide buses;
  `emit_runtime_event_with_cursor` publishes a runtime event with the per-run cursor its durable consumer returned.
- `PulseBus` (`src/pulse_bus.rs`): the kernel `Bus` implementation, an `EventBus` of `Pulse`s with topic filters.
- `CancelToken` (`src/cancel.rs`): cooperative, hierarchical cancellation; cancelling a parent cancels its children.
  `is_cancelled_by_ancestor` tells a cancel that came through a parent from one of the token itself: roko serve
  gives each run a child of its own token, and a run stopped by serve's shutdown ends `interrupted`, not `cancelled`.
- `ProcessSupervisor` and `ProcessHandle` (`src/process.rs`): spawn, track, stop with a grace period, and reap child
  processes; `ProcessSessionLedger` persists their sessions. roko-serve runs its agent sidecars with it
  (`crates/roko-serve/src/state.rs`); roko-cli's plan-run control adapter
  (`crates/roko-cli/src/graph_execution/control_adapter.rs`) and dashboard hold one to stop agents. A child's stdin
  is closed and its stdout and stderr go to bounded logs in `SpawnConfig::output_dir`, or nowhere
  (`src/process/output.rs`): never into a pipe nobody reads, where the child would block once ~64 KiB were written.
  Each child belongs to one task from its spawn to its exit (`watch_child`): it reaps the child the moment it exits,
  so an exited child leaves the supervisor's table with its exit recorded, and it stops the child when its handle
  asks or its own cancellation token fires.
- `StateHub`, `SharedStateHub` and `StateHubSender` (`src/state_hub.rs`): `DashboardEvent`s go in; a `watch` channel
  of the folded `DashboardSnapshot`, a broadcast channel of events and a replay ring for late subscribers come out.
  `StateHub::with_event_log` also appends each event to a JSONL log, written by a thread of the log's own
  (`src/event_log.rs`): publishing only queues the line, and `StateHub::flush_event_log` waits until the lines
  queued so far are written. A plan run's hub feeds the run view and the dashboard; serve's feeds `GET /api/events`.
  `SharedStateHub::bootstrap_from_workdir` seeds a hub from the durable stores a dashboard shows before its first
  live event (roko-core's `DashboardSnapshot::load_from_workdir`); run state reaches a hub only as events.
- `RuntimeEventDashboardProjector` (`src/runtime_event_dashboard.rs`): the one mapping from a runtime-event envelope
  to dashboard events, deduplicated by event id.
- `JsonlLogger` (`src/jsonl_logger.rs`): serve's runtime-event log, with a per-run index. `HttpEventSink`
  (`src/http_event_sink.rs`) forwards runtime events over HTTP; `crates/roko-acp/src/event_forward.rs` uses it.
- `WorkflowRunReport` (`src/run_report.rs`): the report of a one-task `roko run`, built by
  `crates/roko-cli/src/run.rs`. It is not a run record.
- `LensExecutor` (`src/lens_executor.rs`), the built-in lenses (`src/builtin_lenses_derived.rs`,
  `src/builtin_lenses_health.rs`, `src/builtin_lenses_performance.rs`) and `TelemetryProjectionAggregator`
  (`src/telemetry_projection_aggregator.rs`): the telemetry projections a graph's lenses compute, for
  `roko graph run` (`crates/roko-cli/src/commands/graph.rs`) and serve.
- `ConnectorRuntime` and `HttpJsonConnector` (`src/connector_runtime.rs`): supervised HTTP JSON transports for
  roko-core's `connector::Connect` contract. Nothing outside this crate's tests starts one.
- `src/lifecycle.rs`: domain-neutral agent lifecycle records, which roko-cli's knowledge helpers use.
- `DemurrageConsumer` (`src/demurrage_consumer.rs`, behind the `knowledge-decay` feature): the tick loop of serve's
  knowledge-demurrage timer, which only roko-serve's parked `knowledge-decay` feature starts.

## Invariants and files

- No domain types and no higher roko crate, not even as a dev-dependency. The `contract_guards` tests in
  `src/lib.rs` fail if the crate defines its own copy of a roko-core foundation contract, or if `JsonlLogger`
  formats events with `Debug` instead of serializing them.
- Every line serve's event logs persist (`JsonlLogger`, a StateHub's event log) goes through
  `roko_core::obs::scrub_secrets_in_jsonl` first, because an event can carry an agent's output.
- `JsonlLogger` opens its log, its writer lease and each run's index without following a link, in directories that
  `roko_core::roko_dir` creates and judges.
- Compacting a StateHub event log rewrites a window of whole lines atomically, so a replay never reads half a line.
- Publishing into a StateHub never does file I/O and never waits for another process: the line is queued under the
  publish lock (so the log is in publish order), and the log's thread takes the file's `.lock` sibling, the one every
  writer of the file takes, for each batch. A queue that holds more than 8 MiB of lines drops lines, counted and
  logged; the log is best-effort. The thread counts the file's lines incrementally and reads the whole file only to
  compact it.
- `ProcessSupervisor` keeps the handles of the tasks that own its children, which also watch their cancellation
  tokens, and reaps them, so a task that panics is logged rather than lost. Each ends with its child.

Files it reads and writes:

- `.roko/runtime-events.jsonl` and `.roko/runtime-events-by-run/`: `JsonlLogger::from_roko_dir`, which roko-serve
  opens (`crates/roko-serve/src/state.rs`, `crates/roko-serve/src/service_factory.rs`).
- `.roko/events.jsonl`: serve's StateHub, built with `StateHub::with_event_log_and_projection_retention`. A plan
  run's events reach the same file through roko-cli's own writer (`crates/roko-cli/src/graph_execution/event_log.rs`).
- `.roko/state/process-sessions.json`: `ProcessSessionLedger`, at `default_process_session_ledger_path`, for serve's
  agent routes.
- A supervised child's `stdout.log` and `stderr.log`, in the `output_dir` its caller names: for serve's agent
  sidecars `.roko/runtime/agents/<id>/`. Each keeps the newest `OUTPUT_LOG_MAX_BYTES` (1 MiB) and the MiB before in
  `<log>.1`; a new start moves the last start's logs there first.

## Cargo features

- `cognitive-clock` (off by default; parked, decision 9201): the modules `heartbeat`, `heartbeat_attention`,
  `heartbeat_probes`, `theta_consumer` and `delta_consumer`: the heartbeat scheduler, `CorticalState`, the theta and
  delta consumers, the attention auction and the heartbeat probes. roko-cli's `cognitive-clock` feature turns it on.
- `channels` (off by default; parked, decision 9201): the modules `platforms` (`ChatBridge`, `PlatformRegistry`),
- `knowledge-decay` (off by default; parked, decision 9201): the module `demurrage_consumer`. roko-serve's
  `knowledge-decay` feature, the one that starts serve's knowledge-demurrage timer, turns it on.
  `adapters` (the stub platform adapters), `channel_binding` (`ChannelBindingRouter`) and the `reactive_agent`
  supervisor they run on. It turns on roko-core's `channels` config types; no other crate forwards it.

## Testing

```bash
cargo test -p roko-runtime
cargo test -p roko-runtime --test process_supervisor
cargo test -p roko-runtime --features knowledge-decay   # the demurrage consumer's tests
cargo check -p roko-runtime --features cognitive-clock
cargo check -p roko-runtime --features channels
```

- `tests/process_supervisor.rs`: spawning, stopping and reaping real child processes.
- `tests/connector_runtime.rs`: connector transports and their supervision, end to end.
- `tests/lens_executor.rs` and `tests/telemetry_projection_aggregator.rs`: routed lens execution and how lens output
  becomes StateHub projections; the `tests/builtin_lenses_*.rs` files cover each built-in lens.
- CI's lean-build job runs the two `cargo check` lines, so parked code keeps compiling (`.github/workflows/ci.yml`).

## Why it looks like this

- A run is persisted by roko-cli's run manifest, the run's `.roko/runs/<run>/attempts.jsonl` and the Graph
  checkpoint, so the crate's own run registry and run ledger, which nothing used, were deleted (find-b9d5b4,
  56202b327, 3f3a05bbd).
- serve's event logs scrub secrets because an agent's output can quote a key, and serve keeps the logs under `.roko/`
  (bug-a9788a, 4fda6db2d).
- `.roko` and the index directories must be private: under umask 002 a `.roko` made 0775 kept a run's events from
  serve's run routes (bug-02f151, 6c0113045).
- `ProcessSupervisor`'s cancellation watchers were fire-and-forget tasks; keeping their handles makes a failure
  visible (gap-7b065c, e6304ffa7).
- Nothing noticed a supervised child exit by itself: it stayed in the table, counted as a running agent by health,
  metrics, the dashboard and the daemon, and its cancellation watcher waited for a token that might never fire. A
  task that owns the child and waits for it fixes both (ASYNC-06, bug-9e4ab2).
- Runtime events become dashboard events in one projector, not in each producer, so two producers cannot map the
  same event differently (#248).
- The cognitive clock and the channel layer are parked because nothing on the plan path, in serve or in the CLI
  drives them (068dfd104; e5f84c149, decision 12, gap-7ebc4f).
