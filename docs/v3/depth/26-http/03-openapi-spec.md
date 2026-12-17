# 26.03 -- OpenAPI Specification

> Depth file for [26-HTTP-API.md](../../26-HTTP-API.md).

---

## Serving the Spec

The OpenAPI document is served at:

```
GET /api/openapi.json
```

The route is registered in `crates/roko-serve/src/openapi.rs` and merged into
the main API router before all domain route groups.

## Generation Approach

The spec is generated at compile time using the `utoipa` crate's derive macros.
A single `ApiDoc` struct carries the `#[derive(OpenApi)]` attribute with all
paths and schemas declared inline:

```rust
#[derive(OpenApi)]
#[openapi(
    info(
        title = "roko-serve API",
        version = env!("CARGO_PKG_VERSION"),
        description = "HTTP API exposed by roko-serve."
    ),
    servers((url = "/api")),
    tags(...),
    paths(...),
    components(schemas(...))
)]
struct ApiDoc;
```

The version field is populated from `CARGO_PKG_VERSION` at compile time, so the
OpenAPI document always reflects the built binary version.

## Tags

The `tags(...)` block declares these tags, with these descriptions:

| Tag | Description |
|---|---|
| `status` | Health, metrics, and dashboard endpoints |
| `plans` | Plan CRUD and execution |
| `run` | Single prompt execution endpoints |
| `run-observability` | Bounded read-only run evidence and event indexes |
| `deployments` | Cloud deployment endpoints |
| `agents` | Agent registration and lifecycle endpoints |
| `config` | Configuration endpoints |
| `subscriptions` | The relay subscription consumer's status |
| `webhooks` | Webhook ingress endpoints |
| `providers` | Provider and routing endpoints |
| `learning` | Learning and cascade endpoints |
| `aggregator` | Aggregation and knowledge endpoints |
| `diagnosis` | Diagnosis endpoints |
| `extensions` | Loaded extension metadata and health |
| `arenas` | Arena lifecycle, attempt execution, and settlement |
| `registries` | Passport and knowledge registry endpoints |
| `meta` | Meta-agent lineage proposal and activation |
| `feeds` | Feed descriptor CRUD and runtime status |
| `groups` | Persistent group membership, knowledge, and event APIs |
| `jobs` | Marketplace job lifecycle and matching |
| `neuro` | Neuro knowledge query endpoint |

A documented path can name a tag the block does not declare, such as `auth`, `team`,
`showcase` or `terminal`.

## Documented Paths

The `paths(...)` block lists the documented operations, each a `utoipa::path`
stub. Representative documented operations:

### Status and Health

- `health` -- `GET /health`
- `session_status` -- `GET /status`
- `dashboard` -- `GET /dashboard`
- `episodes` -- `GET /episodes`
- `signals` -- `GET /signals`
- `operation_status` -- `GET /operations/{id}`

### Plans

- `list_plans` / `get_plan` / `create_plan` / `execute_plan` / `plan_status`
- `generate_plan` -- `POST /plans/generate` (body `{"prompt": "..."}`)

### Run and Observability

- `start_run` / `run_status`
- `run_observability_detail` / `run_observability_events` /
  `run_observability_event_stream`
- `run_observability_tasks` / `run_observability_attempts` /
  `run_observability_gates`
- `run_observability_logs` / `run_observability_metrics`

### Agents and Lifecycle

- Agent lifecycle observation types are registered as OpenAPI schemas:
  `AgentObservationCommit`, `AgentRuntimeObservation`, `ObservedLifecycleState`,
  `ObservedVitalityPhase`, `ObservedAgentMode`, `ObservedAgentRegime`,
  `CompletedAgentTick`

### Relay and Subscriptions

- `relay_subscription_status` -- `GET /subscriptions/relay/status`. In a build with
  the `relay` feature its response is `SubscriptionRelayStatus`, which brings the
  relay state types it holds into the document; without the feature the path
  documents its 501 answer and the document carries none of them.

## Path Documentation Macros

Helper macros reduce boilerplate for the documented paths: `doc_get!`,
`doc_get_param!` and `doc_post_value!` below, and `doc_put_value!`, `doc_delete!`
and `doc_delete_param!` for PUT and DELETE routes. A path that needs more, such as
the relay status route, writes its `#[utoipa::path]` attribute directly.

### `doc_get!`

For simple GET endpoints with no path parameters:

```rust
doc_get!(health, "/health", "status");
```

Generates standard 200/400/404/500 responses with `body = Value`.

### `doc_get_param!`

For GET endpoints with a single path parameter:

```rust
doc_get_param!(get_plan, "/plans/{id}", "plans", "id");
```

### `doc_post_value!`

For POST endpoints accepting arbitrary JSON:

```rust
doc_post_value!(create_plan, "/plans", "plans");
```

Generates 200/201/202/400/401/404/409/500 responses.

## Schema Components

The `components(schemas(...))` block registers typed request/response schemas.
Key schema types include:

- `ApiErrorResponse` -- Standard error envelope
- `HealthResponse` -- Health check response
- `RunRequest` / `PlanCreateRequest` -- Execution inputs
- `AgentRegisterRequest` -- Agent registration body
- `AgentRuntimeObservation` / `AgentObservationCommit` -- Lifecycle observations
- `AgentSlotObservation` / `ObservedSlotState` -- Slot manager state
- `SubscriptionCreateRequest` / `SubscriptionUpdateRequest`
- `DeploymentCreateRequest` / `DeploymentCreateResponse`
- `ReconciliationRecord` / `SubscriptionRelayStatus` -- Relay state
- `WebhookPayload` -- Generic webhook ingress
- `SearchQueryRequest` -- Knowledge search parameters

## Server Base URL

The spec declares a single server entry:

```json
{
  "servers": [{ "url": "/api" }]
}
```

All documented paths are relative to `/api`. For example, the documented path
`/health` resolves to `GET /api/health` at runtime.

## Validation

The generated OpenAPI spec can be validated with standard tooling:

```bash
curl -s http://localhost:6677/api/openapi.json | python3 -m json.tool > /dev/null
```

The spec follows OpenAPI 3.0 conventions.

## Limitations

Every method route whose path is under `/api` is documented: the test
`openapi_documents_every_registered_route` in `openapi.rs` fails when a route
registered in roko-serve's source is neither in the document nor listed in
`openapi_undocumented.txt`, and that list is empty. Routes registered with
`any(...)`, such as the parked groups' 501 answers and the RPC proxy's
passthrough, have no single method and are left out. The document does not
depend on the build's features, apart from the relay status route's response
schema: the chain-family and `/chain/*` routes are in it in every build,
including a default build, where they answer 501.

Response schemas default to `Value` (arbitrary JSON) for most endpoints rather
than fully typed schemas. This is a documentation-level limitation; the runtime
handlers use concrete Rust types for serialization.

## Source

- `crates/roko-serve/src/openapi.rs` -- OpenAPI assembly and route handler stubs
