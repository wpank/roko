# roko-gateway

A provider-neutral inference pipeline that `roko serve` puts in front of its model calls: routing, caching,
budgets, provider fallback and cost accounting around every request.

## What it is

Layer 3. It depends on roko-core, roko-agent (for the gateway event writer) and roko-learn (for the cascade
router and the cost table). Only roko-serve depends on it; roko-graph is a dev-dependency.

roko serve builds one gateway in `crates/roko-serve/src/state.rs`, over its model-call service and its shared
cascade router, starts the gateway's loop in `crates/roko-serve/src/lib.rs`, and serves it from
`crates/roko-serve/src/routes/gateway.rs` (synchronous inference, batches and stats). Agent dispatch on the plan
path does not go through the gateway.

## Main types and functions

- `InferenceGateway` (`src/gateway.rs`): the pipeline. It implements `InferenceClient` (`src/lib.rs`), whose
  `complete` and `stream` run one request through every stage. `spawn_gateway_loop` starts the bounded background
  loop that serves `InferenceHandle`s (`src/handle.rs`), the bounded-channel client `create_handle` gives an agent.
- `PipelineStage` (`src/gateway.rs`): the stages in order: loop detection, cache lookup, tool pruning, output
  budget, thinking cap, convergence detection, provider call, cache store, cost tracking.
- `GatewayConfig::from_model_caller` (`src/gateway.rs`): a configuration over a `roko_core::ModelCaller`, a
  `CascadeRouter` and a `CostTable`. `with_event_writer` and `without_outcome_observation` are the options serve
  sets.
- `ProviderBackend`, `ModelCallerBackend` and `KeyRing` (`src/provider.rs`): the provider contract, the live
  adapter over a `ModelCaller`, and lock-free credential rotation.
- `InferenceCache` (`src/cache.rs`): an exact cache and a SimHash semantic cache. `CostTracker`
  (`src/cost_track.rs`): actual against naive cost per request.
- `BatchQueue` (`src/batch.rs`) and `GatewayHttpState` (`src/http.rs`): the batch queue, and the state serve's
  routes hold.
- `BackpressureGuard` (`src/backpressure.rs`), `LoopDetector` (`src/loop_detect.rs`), `ConvergenceDetector`
  (`src/convergence.rs`), `ToolPruner` (`src/tool_prune.rs`), `OutputBudgeter` (`src/output_budget.rs`) and
  `ThinkingCapper` (`src/thinking_cap.rs`): the per-stage policies.
- `PIPELINE_GRAPH_TOML` (`inference-gateway.toml`): the pipeline written as a graph definition. A unit test loads it
  with roko-graph's loader; the gateway runs its stages in code, not on the Graph engine.

## Invariants and files

- Each call is observed once on serve's shared cascade router: the gateway routes with the router and
  `without_outcome_observation` leaves observing to the model-call service, which already reports every attempt.
- A failed attempt the router chose updates the router's learners with reward 0, as a success updates them.
- A model the cost table does not price has an unknown cost, never a guessed one. A cache write costs the table's
  cache-write rate, and a cache hit is billed at zero.
- A request's thinking setting reaches the provider.
- Channels, caches, the batch queue and the detectors' state are bounded.
- Its state is in memory, except the event log: with an event writer attached (serve attaches roko-agent's
  `GatewayEventWriter::for_workdir`), each call appends one line to `.roko/learn/gateway.jsonl`.

## Cargo features

None.

## Testing

```bash
cargo test -p roko-gateway
cargo test -p roko-gateway --test pipeline_contract
```

- `tests/pipeline_contract.rs`: the public `InferenceGateway` API with fake `ProviderBackend`s: stage order,
  metadata, provider timeout and fallback, budget denial, the streaming shape and cleanup. No credentials.
- serve's own tests in `crates/roko-serve/src/service_factory.rs` check that a gateway call moves the shared router
  by exactly one observation.

## Why it looks like this

- serve's gateway, feedback and dispatch share one journaled cascade router, so what the gateway learns is saved
  with the rest (bug-012303, `d32a4609c`).
- `without_outcome_observation` exists because the model-call service already reports every attempt: observing in
  the gateway as well counted one call up to three times (bug-8b0d0a).
- Failures the router chose update its learners as successes do, so LinUCB learns from both (bug-8da8ba).
- An unpriced model has an unknown cost rather than Sonnet's (bug-39d15f), and cache writes use the cost table's
  rate, which matches the built-in prices (bug-0c0747).
- `ModelCallerBackend` passes a request's thinking setting through to the provider (bug-b9cb83).
