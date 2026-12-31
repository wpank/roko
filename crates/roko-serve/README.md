# roko-serve

The Roko HTTP control plane. Single port (6677 by default), a broad REST surface,
SSE + WebSocket streams, and webhook ingestion. Designed so a dashboard,
CLI, or external integration can talk to one base URL and reach every agent,
plan, metric, and learning signal.

## Start it

```bash
roko serve                                     # default 127.0.0.1:6677
roko serve --bind 0.0.0.0 --port 9090
```

Or embed it:

```rust
use roko_serve::{RokoServer, ServerConfig};

let server = RokoServer::new(ServerConfig {
    bind: "0.0.0.0:6677".parse()?,
    data_dir: Some(".roko".into()),
    ..Default::default()
}).await?;
server.serve().await?;
```

## Stop it

A signal (SIGINT, SIGTERM, SIGHUP), `roko serve stop` or `restart`, and `--idle-exit` all stop serve
through `AppState::shutdown` (`src/state.rs`), in one order:

1. It cancels the server's token. Every plan run and gated prompt run serve holds takes a child of that
   token (`src/routes/plans/run_control.rs`, `src/routes/run.rs`), so the cancel reaches each of them:
   the run stops as `interrupted`, with `interrupted_runs::SERVE_STOPPED_REASON` as its reason, and its
   checkpoint can be resumed. A run that was cancelled itself (`run_cancel`) ends `cancelled`.
2. It waits up to `RUN_SETTLE_GRACE` (10 s) for those runs to settle: their work runs on a blocking
   thread, which the process cannot end while it goes on. A run asked for meanwhile is refused (409).
3. It stops the agent sidecars it supervises, and the HTTP listener drains.

serve keeps its workspace lock until then. When a run has not settled within the grace, or a second
signal comes, `roko serve` kills every process it started, marks the running plans' checkpoints
`interrupted` and exits still holding the lock, so `roko serve stop` and `restart` (roko-cli's
`serve_lifecycle`) see it go only once nothing of it runs. `stop` waits `--timeout` seconds (20) for the
process to exit before it sends SIGKILL and says so (`killed`); `restart` starts the new serve only once
the old process is gone.

## Embedded UIs

roko-serve embeds two front ends at compile time, and its build script never runs npm for either:

- the portal (`/`): `npm ci && npm run build:export` in `apps/portal` writes `apps/portal/out/`;
- the demo app (`/demo`): `npm ci && npm run build` in `demo/demo-app` writes `demo/demo-app/dist/`.

When one is missing, the build embeds `assets/frontend-fallback/` in its place (cfg `roko_portal_fallback` or
`roko_demo_fallback`), and a release build warns; with `ROKO_REQUIRE_EMBEDDED_UI=1`, which the release workflow
and the Dockerfiles set, it fails instead. After building a UI into a tree compiled without it, rebuild
roko-serve once (`touch crates/roko-serve/build.rs`).

## Route surface

### Health + metrics

| Method | Path | What |
|--------|------|------|
| `GET` | `/api/health` | liveness probe |
| `GET` | `/api/status` | full status JSON |
| `GET` | `/metrics` (no `/api/`) | Prometheus text exposition |
| `GET` | `/api/dashboard` | pre-rolled dashboard payload |
| `GET` | `/api/gates/summary`, `/api/gates/{name}/history` | gate stats |
| `GET` | `/api/episodes`, `/api/signals`, `/api/operations/{id}` | event-log views |

### Plans

| Method | Path | What |
|--------|------|------|
| `GET` | `/api/plans` | list |
| `POST` | `/api/plans` | create |
| `POST` | `/api/plans/generate` | agent-driven plan generation from `{"prompt": "..."}`; poll `/api/operations/{id}` |
| `GET` | `/api/plans/{id}` | detail |
| `GET/PUT` | `/api/plans/{id}/source` | read or replace the plan's `tasks.toml` (validated before it is saved) |
| `POST` | `/api/plans/{id}/validate` | validate the plan, or a `{"toml": "..."}` draft, without saving |
| `POST` | `/api/plans/{id}/execute` | start execution |
| `GET` | `/api/plans/{id}/status` | progress |

### Run

| Method | Path | What |
|--------|------|------|
| `POST` | `/api/run` | execute a single prompt through the universal loop |
| `GET` | `/api/run/{id}/status` | progress |

### Agents — registration + management

| Method | Path | What |
|--------|------|------|
| `POST` | `/api/agents/register` | register an external agent |
| `POST` | `/api/agents/{id}/stop` | graceful shutdown |
| `POST` | `/api/agents/{id}/message` | proxied to sidecar `POST /message` |
| `POST` | `/api/agents/{id}/observation` | durably commit a canonical lifecycle sample, then emit Agent-scoped Lens events |
| `GET` | `/api/agents/{id}` | detail |
| `GET` | `/api/agents/{id}/episodes` | per-agent episode log |
| `GET/POST` | `/api/agents/{id}/token` | agent auth token |

Agent observations use a per-Agent monotonic `sequence`. Exact retries remain idempotent
across server restarts; stale or conflicting sequences fail before emission. The baseline
is persisted before best-effort Lens fanout. Modern Agent tokens require `bus_publish`, and
all Agent credentials are bound to the `{id}` in the request path.

An agent sidecar started through `POST /api/agents/{id}/start` keeps its stdout and stderr in
`.roko/runtime/agents/<id>/` (`stdout.log`, `stderr.log`: the newest MiB of each, and the MiB
before in `<log>.1`), where `roko agent start` keeps those of the sidecars it starts. They are
never left in a pipe nobody reads, where the sidecar would block once it was full.

### Agents — aggregator (discovery + fan-out)

| Method | Path | What |
|--------|------|------|
| `GET` | `/api/agents` (supports `?owner=`) | discovery union across all sidecars |
| `GET` | `/api/agents/topology` | graph of agents + their relationships |
| `GET` | `/api/agents/{id}/stats`, `/skills`, `/heartbeat`, `/trace` | sidecar read-through |
| `GET` | `/api/predictions/sessions`, `/sessions/{id}`, `/claims`, `/calibration/{agent_id}` | prediction union |
| `GET` | `/api/knowledge/entries`, `/search`, `/kinds` | knowledge graph |
| `GET` | `/api/tasks`, `/tasks/stats`, `/tasks/{id}` | task union |
| `GET` | `/api/ws` | aggregated per-agent event stream |

### Learning (aliases: `/api/learn/*` and `/api/learning/*`)

| Method | Path | What |
|--------|------|------|
| `GET` | `/api/learn/efficiency` | cost/token/latency rollup |
| `GET` | `/api/learn/cost-tiers` | tier distribution |
| `GET` | `/api/learn/adaptive-thresholds` | EMA gate thresholds |

### Dashboard state

Dashboards read the StateHub through `GET /api/statehub/snapshot` (the
materialized dashboard state in a frame with `name`, `version`, `cursor`,
`computed_at`, `recovered`, `freshness` and `state`); live events stream from
`GET /api/events`. At startup the hub is rebuilt from the workspace's durable
stores (gate verdicts, episodes, efficiency totals, the cascade router and gate
thresholds; run state arrives only as events): `recovered` is true, and
`freshness.state` is `recovered`, until the first live event, then `live`. The
status and learning routes build their answers from the same runtime projection
inputs (`src/runtime_projection.rs`). Missing data is
represented as `{"state":"missing", ...}` or `{"state":"empty", ...}` with a
reason and, when applicable, the endpoint that owns the data.

### Subscriptions / deployments / config / providers

| Area | Paths |
|------|-------|
| Subscriptions | `GET /api/subscriptions/relay/status` (subscriptions themselves are config: `[[subscriptions]]` and `.roko/subscriptions/`, loaded at start) |
| Deployments | `GET/POST /api/deployments`, `GET/DELETE /api/deployments/{id}`, `GET /api/deployments/{id}/logs`, `POST /api/deployments/{id}/task` (proxied to the worker with its task token, which serve mints at deploy and holds in memory only), `POST /api/deployments/{id}/callback` (the worker's callback token) |
| Config | `GET/PUT /api/config`, `POST /api/config/reload` |
| Providers | `GET /api/providers/`, `GET /api/providers/{id}/health`, `POST /api/providers/{id}/test`, `GET /api/models/`, `GET /api/models/routing/explain` |

### Arenas / meta-agents

| Area | Paths |
|------|-------|
| Durable local arenas | `GET/POST /api/arenas`, `GET/PATCH /api/arenas/{id}`, `GET /api/arenas/{id}/leaderboard`, `GET/POST /api/arenas/{id}/attempts`, `GET /api/arenas/{id}/attempts/{attempt_id}`, `POST /api/arenas/{id}/attempts/{attempt_id}/{submit|settle}` |
| Durable meta-agents | `GET/POST /api/meta/agents`, `GET /api/meta/agents/{id}`, `POST /api/meta/agents/{id}/{validate|morph|deactivate}`, `POST /api/meta/agents/{id}/morph/rollback` |

With relay configuration, enabled exact-room subscriptions run through the supervised
`roko-agent-server` client. `Subscribe(last_seq)` atomically restores the room set and durable
cursor; a standalone live-socket `Resume` is rejected. Serve persists dispatch intent first,
then atomically commits ordered dispatch-or-suppression receipts and room/subscription/global
cursors to `.roko/state/subscription-relay-journal.json` before returning handler success and
permitting ACK. The journal is integrity-checked and bounded to 4 MiB, 4,096 entries, and
4,096 cursor keys. Failed/interrupted dispatch, unsafe stream changes, and generic snapshots
enter explicit reconciliation instead of replaying side effects blindly. The authenticated
status route exposes those diagnostics, including unsupported wildcard triggers.

Arena mutations are owner/participant/admin authorized as applicable and persisted atomically
in `.roko/chain/arena-state.json`; external scoring evidence, attempt settlement, prize and
reputation effects, leaderboard state, and the durable projection outbox commit together.
Meta-agent proposals are owner-bound and durable. Activation requires single-use R03 evidence
for the exact artifact and the fixed five-head safety order; descendant grants cannot widen,
role morphs narrow with exact rollback, and deactivation is descendant-safe.

No client calls the meta-agent routes. They stay as the meta-agent half of the parked arena
feature: the R03 evidence activation needs comes only from a `--features chain` build's arena
routes, and activation fails closed without them (Will's decision, find-b54aa9).

### Streaming + webhooks

| Method | Path | What |
|--------|------|------|
| `GET` | `/ws` | top-level WebSocket (system events) |
| `GET` | `/api/ws` | aggregator WebSocket (per-agent union) |
| `GET` | `/api/events` | SSE stream of platform events |
| `POST` | `/webhooks/github`, `/webhooks/slack`, `/webhooks/generic` | webhook ingestion |
| any | `/{*path}` (a path a webhook trigger binding in `.roko/triggers/` names) | trigger webhook ingress |

Serve has no research, recipe, connector, secrets, cache, template, vision-loop, integration or
inference-gateway routes, and no routes that edit subscriptions or trigger bindings: they had no
client and were removed (find-83dd18). The CLI covers each (`roko research`, `roko recipe`,
`roko config secrets`, `roko cache`, `roko vision-loop`, `roko config subscriptions`,
`roko trigger`).

### Authorization

With `serve.auth` on (the default), the `/api` router, the relay and `/mcp` sit behind three
layers, outermost first: `require_api_key` (who is calling), `require_scope` (the key's or
session's scope) and `require_route_permission` (the caller's RBAC role); the terminal always
does, and the event sockets take only `require_api_key`. What a request to each route needs is
one row of `ROUTE_GUARDS` (`src/routes/route_guard.rs`), read by both authorization layers.
`src/routes/route_guard.snapshot` lists every inventoried route with how it is mounted
(guarded, api-key or public) and, when guarded, its scope and permission; the public routes are
the probes, the signed webhooks, share links and session minting, each group only when
`serve.public_routes` lists it.

Auth on or off, the `/api` router, `/mcp`, the event sockets, the relay, the terminal and the
session exchange also sit behind the browser guard (`src/routes/browser.rs`): it refuses (403) a
request whose `Host` is not `localhost`, an IP address, the bind address or a name
`[server] allowed_hosts` lists (DNS rebinding), and a write or WebSocket upgrade whose `Origin`
is a page elsewhere (cross-site request forgery). Clients outside a browser send no `Origin`
and use `serve.json`'s `127.0.0.1` address, so they pass; showcase mode checks its one public
origin instead. Every answer carries `X-Frame-Options: DENY`, `nosniff`, `no-referrer` and a
content security policy: a portal HTML document allows its own inline scripts by hash, the demo
app's allows its own scripts and the two font CDNs its page links, and the rest load nothing
(`docs/v3/26-HTTP-API.md` §5). `GET /health` answers any name, but says which serve answers only
to a request whose `Host` passes the guard's rule.

A JWT (Privy) caller's role comes from the workspace's team membership file,
`.roko/team/members.json`; a caller it does not list is a Viewer. The `/api/team*` routes
(`src/routes/team.rs`: members, invitations and `/api/team/join`) are that file's only writer,
so they stay although no client calls them (Will's decision, find-b54aa9).

## Smoke-test recipe

```bash
# start the server
roko serve &

# health
curl http://localhost:6677/api/health

# discover agents
curl http://localhost:6677/api/agents

# fetch dashboard payload
curl http://localhost:6677/api/dashboard | jq .

# subscribe to SSE
curl -N http://localhost:6677/api/events

# POST a prompt through the universal loop
curl -X POST http://localhost:6677/api/run \
  -H "Content-Type: application/json" \
  -d '{"prompt": "hello", "agent": "nunchi-intelligence"}'
```

## Architecture notes

```
┌───────────────┐
│ Dashboard /   │   single base URL
│ External CLI  │   (:6677 or any bind)
└──────┬────────┘
       │
┌──────▼────────────────────────────────────┐
│   roko-serve (Axum router)                │
│   - /api/* REST                           │
│   - /ws, /api/ws, /api/events streams     │
│   - /webhooks/* ingestion                 │
│   - durable relay/arena/meta state         │
└──────┬────────────────────────────────────┘
       │
       ├──► roko-core (signals, config, episodes)
       ├──► roko-learn (efficiency, c-factor, experiments)
       ├──► roko-gate (gate history, thresholds)
       ├──► roko-cli runner (plan DAG, tasks)
       ├──► roko-runtime (event bus, supervision)
       ├──► roko-chain (durable local arena registry)
       ├──► agent-relay (bounded canonical event transport)
       │
       └──► aggregator ──► roko-agent-server (per agent)
                           /message, /stream, /predictions, ...
```

Handlers run on tokio's worker threads, which serve every request, stream and MCP call, so they must not wait on
the disk. A handler that reads or writes files does it in `routes::blocking::blocking_io` (`src/routes/blocking.rs`),
on tokio's blocking pool; the runs, MCP (`confirm_pending`, `recall`, `run_status`), status, knowledge and plan diff
routes do, and roko-cli's runtime runs its plan, checkpoint and effect reads on the blocking pool too. The StateHub
writes `.roko/events.jsonl` on a thread of its own, so a publish never waits for the file or its lock either.

`/ws` and `/api/events` hand a new client the retained backlog and then live events from one point of their bus, so
an event published while the backlog is being sent arrives once, after it.

## Tests

```bash
cargo test -p roko-serve
cargo clippy -p roko-serve --no-deps -- -D warnings
```

The deployment routes have dedicated integration tests that exercise happy and error paths.

## What it is not

- **Not an agent**, it only proxies to them. Messaging happens in
  `roko-agent-server`.
- **Not a scheduler**, it only triggers. Execution runs in `roko-cli`
  via the `roko-cli` runner.
- **Not the complete connectivity product**: additional transports, startup discovery,
  MCP auto-registration, A2A/x402, finality/reorg processing, and dashboard auto-connect remain.
- **Not the complete arena/autonomy product**: evals, flywheel learning, on-chain/token/transfer
  systems, Loop 4, ADAS, HGM, and autonomous generated-agent execution remain outside the
  scoped local R03/R04 services.

## Related

- `crates/roko-agent-server/README.md` — per-agent sidecar contract
- Top-level `README.md` — full Deployment section with recipes for
  daemon, worker, and cloud targets
