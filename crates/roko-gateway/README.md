# roko-gateway

A provider-neutral inference pipeline: routing, caching, budgets, provider fallback and cost accounting around every
request. Nothing in the workspace runs it today (see below).

## What it is

Layer 3. It depends on roko-core, roko-agent (for the gateway event writer) and roko-learn (for the cascade
router and the cost table); roko-graph is a dev-dependency. No workspace crate depends on it.

roko serve built one gateway over its model-call service and shared cascade router and served it at
`/api/inference/*`, `/api/gateway/*` and `/api/rate-limits`. Those routes had no client and were removed with the
gateway serve built for them (find-83dd18); whether to park this crate behind a feature or delete it is SERVE-07's
open decision. Agent dispatch on the plan path never went through the gateway.

## Main types and functions

- `InferenceGateway` (`src/gateway.rs`): the pipeline. It implements `InferenceClient` (`src/lib.rs`), whose
  `complete` and `stream` run one request through every stage. `spawn_gateway_loop` starts the bounded background
  loop that serves `InferenceHandle`s (`src/handle.rs`), the bounded-channel client `create_handle` gives an agent.
- `PipelineStage` (`src/gateway.rs`): the stages in order: loop detection, cache lookup, tool pruning, output
  budget, thinking cap, convergence detection, provider call, cache store, cost tracking.
- `GatewayConfig::from_model_caller` (`src/gateway.rs`): a configuration over a `roko_core::ModelCaller`, a
  `CascadeRouter` and a `CostTable`, with the options `with_event_writer` and `without_outcome_observation`.
- `ProviderBackend`, `ModelCallerBackend` and `KeyRing` (`src/provider.rs`): the provider contract, the live
  adapter over a `ModelCaller`, and lock-free credential rotation.
- `InferenceCache` (`src/cache.rs`): an exact cache and a SimHash semantic cache. `CostTracker`
  (`src/cost_track.rs`): actual against naive cost per request.
- `BatchQueue` (`src/batch.rs`) and `GatewayHttpState` (`src/http.rs`): the batch queue, and the state an HTTP
  host of the gateway holds.
- `BackpressureGuard` (`src/backpressure.rs`), `LoopDetector` (`src/loop_detect.rs`), `ConvergenceDetector`
  (`src/convergence.rs`), `ToolPruner` (`src/tool_prune.rs`), `OutputBudgeter` (`src/output_budget.rs`) and
  `ThinkingCapper` (`src/thinking_cap.rs`): the per-stage policies.
- `PIPELINE_GRAPH_TOML` (`inference-gateway.toml`): the pipeline written as a graph definition. A unit test loads it
  with roko-graph's loader; the gateway runs its stages in code, not on the Graph engine.

## Invariants and files

- With `without_outcome_observation`, the gateway routes with a cascade router and observes no call's outcome on it.
  roko's model-call recorder observes no router either (`ModelCallFeedbackRecorder::without_cascade_router`,
  find-c4e0f8): only a Graph run trains the cascade router.
- A failed attempt the router chose updates the router's learners with reward 0, as a success updates them.
- A model the cost table does not price has an unknown cost, never a guessed one. A cache write costs the table's
  cache-write rate, and a cache hit is billed at zero.
- A request's thinking setting reaches the provider.
- Channels, caches, the batch queue and the detectors' state are bounded.
- Its state is in memory, except the event log: with an event writer attached (roko-agent's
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

## Why it looks like this

- serve's gateway, feedback and dispatch shared one journaled cascade router, so what the gateway learned was saved
  with the rest (bug-012303, `d32a4609c`).
- `without_outcome_observation` exists because the model-call service already reports every attempt: observing in
  the gateway as well counted one call up to three times (bug-8b0d0a).
- Failures the router chose update its learners as successes do, so LinUCB learns from both (bug-8da8ba).
- An unpriced model has an unknown cost rather than Sonnet's (bug-39d15f), and cache writes use the cost table's
  rate, which matches the built-in prices (bug-0c0747).
- `ModelCallerBackend` passes a request's thinking setting through to the provider (bug-b9cb83).
