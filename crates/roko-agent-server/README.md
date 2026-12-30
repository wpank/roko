# roko-agent-server

The per-agent HTTP sidecar: a small axum server that puts one long-running agent's messaging, predictions, research
and task queue behind REST and a WebSocket.

## What it is

A layer 4 library over roko-core, roko-agent, roko-fs, roko-learn, roko-neuro and agent-relay, with roko-chain
only under its `chain` feature. roko-cli and roko-serve depend on it, both with default features off.

- `roko agent serve` (`crates/roko-cli/src/agent_serve.rs`) runs a sidecar with messaging and predictions, a
  dispatcher built from the agent's model, and bearer auth when a token is given. On start it records its URL in
  `.roko/runtime/agents.json` and serves; beside its routes it registers at roko serve's
  `POST /api/agents/register` (three tries, which never hold the routes) and posts heartbeats to
  `POST /api/heartbeats`.
- roko serve starts sidecars with `POST /api/agents/{id}/start`, which spawns `roko agent serve` under its
  `ProcessSupervisor` (`crates/roko-serve/src/routes/agents.rs`). Its aggregation routes
  (`crates/roko-serve/src/routes/aggregator.rs`: `GET /api/agents`, `/api/agents/topology`,
  `/api/agents/{id}/stats` and more) read the registered sidecars. Its parked relay bridge reuses this crate's
  relay client.

A sidecar is not a control plane or a scheduler: it knows nothing about other agents or plans, and work reaches it
only through its routes or the relay.

## Main types and functions

- `AgentServer` and `AgentServerBuilder` (`src/lib.rs`): `AgentServer::builder()`, then `agent_id` (required),
  `bind`, `auth`, the feature switches `messaging`, `predictions`, `research` and `tasks`, `with_message_dispatcher`,
  `spend`, `knowledge_store`, `state_store_path`, `serve_url` and `registration`; `build` returns the server and
  `serve` runs it. `router` builds the routes without binding, for tests.
- `SidecarSpend` (`src/spend.rs`): holds every turn the dispatcher serves to the workspace's daily spend ceiling,
  `[budget] max_daily_usd` (`roko_learn::spend_ceilings`), asked before the agent is called, and writes each turn's
  cost row, role `sidecar`, to `.roko/learn/costs.jsonl`. `roko agent serve` attaches one for its workspace.
- `AgentState` (`src/state.rs`): the shared state: metrics, predictions, tasks, the log and the optional
  dispatcher, knowledge store and state store. `DispatchLike` is the seam a dispatcher implements, for one turn and
  for a streaming turn; `FileStateStore` persists predictions and tasks.
- Routes (`src/features/`):
  - always: `GET /health` and `GET /capabilities` (public); `GET /stats` and `GET /logs` (behind bearer auth when it
    is set);
  - `messaging`: `POST /message`, one turn through the dispatcher, and `GET /stream`, a WebSocket where each text
    message is one turn;
  - `predictions`: `GET` and `POST /predictions`, `GET /predictions/residuals`, `GET /predictions/{id}`;
  - `research`: `POST /research`, answered from the attached knowledge store (`local_knowledge` mode only);
  - `tasks`: `GET` and `POST /tasks`, `POST /tasks/{id}/accept`, `POST /tasks/{id}/complete`.
- `BearerAuth` (`src/auth/bearer.rs`): the token check on every route but `/health` and `/capabilities`.
- `AgentRegistration` and `AgentCard` (`src/registration.rs`): the agent card a sidecar publishes, and best-effort
  ERC-8004 identity-registry updates under `chain`.
- `RelayClientConfig` and the relay client (`src/features/relay_client.rs`): presence, card hosting and messaging
  through an agent-relay (`apps/agent-relay`).

`POST /message` answers `{"response", "reasoning", "usage", "session", "finish_reason", "signal_id", "context"}`,
or `503` when no dispatcher is attached, `502` when the turn fails and `402` when the day's spend ceiling refused it
before the agent was called. `/stream` sends `chunk`, `reasoning`,
`tool_call`, `tool_call_delta`, `tool_call_end` and `usage` frames with `"done": false`, then one
`{"done": true, "session", "usage", "finish_reason"}` frame, or `{"error", "done": true}`.

## Invariants and files

- A route group that is not switched on is absent and answers `404`; `503` means the group is on but cannot serve,
  such as messaging without a dispatcher. `GET /capabilities` lists only the groups that are on.
- `/stream` holds a bounded number of events (`STREAM_EVENT_CAPACITY`): when the socket falls behind, the dispatcher
  waits instead of queueing without limit.
- `GET /logs` returns a bounded tail of the log, scrubbed of secrets.
- State is restored from the state store before the server accepts a request.

Files, relative to the process's working directory: the log at `.roko/agents/<agent_id>/log` (`with_log_path`
overrides it), and the prediction and task state at the path `state_store_path` names. `roko agent serve` also adds
the agent to `.roko/runtime/agents.json` and removes it on shutdown.

## Cargo features

- `chain` (default): ERC-8004 registration and a chain client in the state, through roko-chain and
  alloy-primitives. roko-cli and roko-serve take the crate without it and turn it on from their parked `chain`
  features (decision 9201).

## Testing

```bash
cargo test -p roko-agent-server
cargo test -p roko-agent-server --test sidecar_integration
```

- `tests/sidecar_integration.rs`: every route and method over a real listener with fake services: features off
  answering `404`, the capability list, the auth boundary, messaging and stream errors, prediction math, the task
  lifecycle, research modes, and the log tail's scrubbing and bounds. No provider or network credentials.
- `tests/relay_registration.rs`: relay registration with and without a wallet: the relay hosts the card, the direct
  routes keep working, and a wallet-backed registration submits the card URI.

## Why it looks like this

- roko-cli and roko-serve depend on the sidecar without its default `chain` feature, which would otherwise pull
  roko-chain into every build (gap-425d9e, `242115dfe`).
- The stream channel is bounded because the sidecar's `/stream` queue grew without limit when a client read slowly
  (bug-97c2dc, `ca379a448`).
