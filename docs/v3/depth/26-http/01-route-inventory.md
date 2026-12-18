# 26.01 -- Route Inventory

> Depth file for [26-HTTP-API.md](../../26-HTTP-API.md).

---

## Router Assembly

The central `build_router()` in `crates/roko-serve/src/routes/mod.rs` assembles the
complete HTTP surface. The route groups below are merged into one router nested under
`/api`; probes, signed webhooks, share links, the trigger ingress, session minting, the
terminal, the event sockets, the relay proxy and `/mcp` are mounted at the server root.

### Mounted at the Root

The unauthenticated groups are mounted only when `serve.public_routes` lists them; the
default lists every group (`health`, `ready`, `metrics`, `webhooks`, `triggers`, `shared`,
`terminal`).

| Method | Path | Handler | Purpose |
|---|---|---|---|
| GET | `/health` | `top_level_health` | Liveness probe for load balancers (group `health`) |
| GET | `/ready` | `top_level_ready` | Readiness probe, 503 during shutdown (group `ready`) |
| GET | `/metrics` | `metrics_handler` | Prometheus scrape endpoint (group `metrics`) |
| POST | `/webhooks/github`, `/webhooks/slack` | `github_webhook`, `slack_webhook` | Signature-verified webhooks (group `webhooks`) |
| ANY | `/{*path}` | `webhook_or_spa` | Webhook ingress of trigger bindings; an unmatched GET or HEAD gets the web UI (group `triggers`) |
| GET | `/api/shared/{token}`, `/runs/{id}` | `get_shared_run`, `get_run_html` | A shared run as JSON or as a page; the share token is the credential (group `shared`) |

The other root-mounted routes:

| Routes | Mounted |
|---|---|
| `GET`, `POST`, `DELETE /api/auth/session` | Always, outside the API guards: minting a session is how a browser gets a credential |
| `/api/terminal/sessions`, `/api/terminal/sessions/{id}`, `/api/terminal/sessions/{id}/input`, `GET /ws/terminal/{id}` | With `serve.terminal_enabled`, outside showcase mode, always behind the guards and the terminal's rate limit; otherwise, outside showcase mode and when `serve.public_routes` lists `terminal`, routes that answer 403 with a hint that the terminal is disabled |
| `GET /ws`, `/roko-ws`, `/ws/agents` | Outside showcase mode; behind `require_api_key` when auth is on |
| `/relay`, `/relay/{*path}`, `GET /relay/agents/ws`, `GET /relay/events/ws` | Outside showcase mode; guarded when auth is on. Built with the `relay` feature; a default build answers `/relay` and `/relay/{*path}` with 501 |
| `POST /mcp` | Outside showcase mode; guarded when auth is on, secret scrubbing always |

### Route Domain Modules

Each route group is defined in its own submodule under `routes/` and merged into
the api router via `Router::merge()` or `Router::nest()`:

```rust
let api = Router::new()
    .merge(crate::openapi::routes())   // /openapi.json
    .merge(status::routes())           // /health, /status, /dashboard, /gates, /episodes, /signals, /operations, ...
    .merge(jobs::routes())             // /jobs lifecycle, match, execute
    .merge(heartbeats::routes())       // /heartbeats, /network/stats
    .merge(plans::routes())            // /plans CRUD, execution, authoring
    .merge(run::routes().layer(axum::middleware::from_fn_with_state(
        run_limiter,                   // 30 per minute per caller, burst 10
        keyed_rate_limit_middleware,
    )))                                // /run, /surface-events
    .merge(runs::routes())             // /runs/{run_id}/* observability, /dashboard/runs
    .merge(subscriptions::routes())    // /subscriptions/relay/status
    .merge(aggregator::routes())       // /agents fleet view, /predictions, /knowledge/*, /tasks, /ws
    .merge(chain_family_routes())      // arenas, marketplace, defi, registries, /rpc (`chain` feature)
    .merge(meta::routes())             // /meta/agents
    .merge(agents::routes().layer(axum::middleware::from_fn_with_state(
        agent_reg_limiter,             // 5 per minute per caller, burst 5
        keyed_rate_limit_middleware,
    )))                                // /agents/register, /agents/create, /agents/{id}/*
    .merge(learning::routes())         // /learn/*, /learning/*, /executor/state, showcase m1/m2 reads
    .merge(config::routes())           // /config
    .merge(deployments::routes())      // /deployments
    .merge(diagnosis::routes())        // /diagnosis/recent
    .merge(neuro::routes())            // /neuro/query, /knowledge, /retrieval
    .merge(event_ingest::routes())     // /events/ingest
    .merge(extensions::routes())       // /extensions
    .merge(chain::routes())            // /chain/* (`alloy-backend` feature)
    .merge(feeds::routes())            // /feeds
    .merge(group_routes())             // /groups, /invitations (`groups` feature)
    .merge(auth::routes())             // /api-keys, /agent-tokens, /relay-tokens, /auth/audit
    .merge(team::routes())             // /team
    .merge(team::join_routes())        // /team/join
    .merge(history::routes())          // /history
    .merge(doctor::routes())           // /doctor
    .merge(safety::routes())           // /safety
    .merge(effects::routes())          // /effects
    .merge(affect::routes())           // /affect/state
    .merge(shared_runs::auth_routes()) // /runs/{id}/share
    .merge(showcase::routes())         // /showcase
    .merge(webhooks::authenticated_routes()) // /webhooks/generic
    .nest("/providers", providers::router())
    .nest("/models", providers::models_router())
    .nest("/routing", providers::routing_router())
    .merge(sse::routes());             // /events, /sse
```

With auth on, `guarded()` puts `require_api_key`, `require_scope` and
`require_route_permission` in front of the whole `/api` router ([26.05](05-middleware-stack.md)).
An `/api` path no route matches gets a JSON 404 from `api_not_found`, and `scrub_secrets`
covers every `/api` response. Without the trigger ingress, any other unmatched path reaches
the router's fallback, `serve_fallback`; with it, an unmatched GET or HEAD reaches the same
fallback through the ingress and any other method gets 404. The fallback answers an unknown
`/ws` or `/roko-ws` path with a JSON 404 and any other path with the embedded web UI (in
showcase mode without the portal, the demo app's paths only).

`chain_family_routes()`, `chain::routes()` and `group_routes()` come from
`routes/chain_disabled.rs` when their cargo feature is off, as it is in a default build:
the chain-family and group paths answer every method, and the `/chain/*` paths every GET,
with 501 and the feature to build (`{"error", "required_feature", "hint"}`).

Serve has no research, recipe, secrets, cache, vision-loop, dream or bench routes, and no
route that edits subscriptions or trigger bindings or fires a trigger: `roko research`,
`roko recipe`, `roko config secrets`, `roko cache`, `roko vision-loop`,
`roko knowledge dream`, `roko bench`, `roko config subscriptions` and `roko trigger` cover
them. It has no template, integration, inference, gateway, connector, `/api/metrics`,
surface-projection or workspace routes either.

### Routes by Domain

All paths below are under `/api` unless they start with another root.

#### Status and Health

- `GET /api/health` -- Liveness check with live telemetry
- `GET /api/status` -- Session status overview
- `GET /api/dashboard` -- Dashboard scaffold as JSON
- `GET /api/statehub/snapshot` -- The StateHub's dashboard snapshot
- `GET /api/operations/{id}` -- Background operation status
- `GET /api/gates/summary` -- Aggregate gate verdicts
- `GET /api/gates/{gate_name}/history` -- Pass/fail time series for one gate
- `GET /api/episodes` -- Episode proof rows
- `GET /api/signals` -- Signals from the signal log as a JSON array (`?limit=`)
- `PATCH /api/signals/{id}/promote` -- Apply one durable tier transition
- `DELETE /api/signals/{id}` -- Prune one non-persistent Signal
- `GET /api/relay/health` -- Relay connection diagnostics
- `GET /api/truth_map` -- Entity truth-source registry
- `GET /api/retention` -- Retention policies and current violations
- `GET /api/parity` -- Cross-surface parity matrix
- `GET /api/status/disk` -- Disk usage of the mount point and key project directories
- `GET /api/diagnosis/recent` -- Recent conductor diagnoses from the StateHub snapshot
- `GET /api/doctor` -- Workspace diagnostics report
- `GET /api/affect/state` -- Current daimon state
- `GET /api/openapi.json` -- The OpenAPI document ([26.03](03-openapi-spec.md))

#### Plans

- `GET /api/plans` -- List plans
- `POST /api/plans` -- Create a plan
- `GET /api/plans/{id}` -- Plan detail
- `GET /api/plans/{id}/tasks` -- The plan's tasks and checks
- `POST /api/plans/{id}/execute` -- Run the plan in the background (202)
- `POST /api/plans/execute` -- Run a plan set, named plans or every plan
- `GET /api/plans/{id}/status` -- Status of the run `{id}` names
- `POST /api/plans/{id}/pause`, `POST /api/plans/{id}/resume` -- Pause or resume
- `POST /api/plans/{id}/cancel` -- Cancel a run, a queued run or a plan write (the cancel `POST /api/run/{id}/cancel` runs)
- `GET /api/plans/{id}/gates` -- Gate results by task
- `GET /api/plans/{id}/costs` -- Spend, ceilings and projections
- `GET /api/plans/{id}/reviews` -- Human reviews
- `POST /api/plans/{id}/tasks/{task_id}/review` -- Submit a human review
- `GET /api/plans/{id}/tasks/{task_id}/diff` -- A task's code diff
- `POST /api/plans/{id}/chat` -- Chat in the plan's context
- `POST /api/plans/{id}/estimate` -- Cost and duration of the remaining tasks
- `POST /api/plans/generate` -- Write a plan from `{"prompt"}` or `{"spec_path"}` (202 with the operation id; `slug` is rejected with 422)
- `GET /api/plans/{id}/source`, `PUT /api/plans/{id}/source` -- Read or replace the plan's `tasks.toml` (validated before writing)
- `POST /api/plans/{id}/validate` -- Validate the plan, or a `tasks.toml` sent in the body, without saving
- `POST /api/plans/{id}/revise` -- Agent revision from written feedback

#### One-Shot Runs (rate-limited: 30 per minute per caller, burst 10)

- `POST /api/run` -- Run a prompt in the background as a gated one-task plan (202)
- `GET /api/run/{id}/status` -- Run status
- `POST /api/run/{id}/cancel` -- Stop the run, or take it out of the run queue
- `POST /api/surface-events` -- A surface's flow-control command (`SurfaceEvent`)

#### Run Observability and Sharing

- `GET /api/dashboard/runs` -- Bounded summary of the per-run indexes
- `GET /api/runs/{run_id}` -- Run detail from its index
- `GET /api/runs/{run_id}/summary` -- What a host can post: state, verdict, cost, task counts, milestones, result
- `GET /api/runs/{run_id}/diff` -- The changes an ended run's verified work makes
- `GET /api/runs/{run_id}/events` -- Cursor-paginated events, or SSE with `Accept: text/event-stream`
- `GET /api/runs/{run_id}/events/stream` -- The same SSE stream, for clients that cannot set `Accept`
- `GET /api/runs/{run_id}/tasks` -- Task summaries
- `GET /api/runs/{run_id}/tasks/{task_id}/attempts` -- Events grouped by attempt
- `GET /api/runs/{run_id}/gates` -- Gate lifecycle and results
- `GET /api/runs/{run_id}/logs` -- Scrubbed event-derived log previews
- `GET /api/runs/{run_id}/metrics` -- Tokens, cost, duration, gate counts
- `GET /api/runs/{run_id}/artifacts` -- Evidence artifact metadata
- `GET /api/runs/{run_id}/screenshots` -- Screenshot manifest
- `GET /api/runs/{run_id}/bundle` -- Evidence-bundle manifest
- `POST /api/runs/{id}/share` -- Mint a share link (`admin` scope)
- `GET /api/shared/{token}`, `GET /runs/{id}` -- The public share reads (see Mounted at the Root)

#### Agents (rate-limited: 5 per minute per caller, burst 5)

- `POST /api/agents/register` -- Upsert a discovery entry for an agent server
- `POST /api/agents/create` -- Write an agent manifest and register it
- `GET /api/agents/{id}` -- A discovered or supervised agent
- `GET /api/agents/{id}/profile` -- The same enriched detail
- `GET /api/agents/{id}/config` -- The agent's manifest and runtime metadata
- `POST /api/agents/{id}/start` -- Spawn the agent's sidecar
- `POST /api/agents/{id}/stop` -- Stop a supervised agent
- `POST /api/agents/{id}/restart` -- Stop and spawn again
- `GET /api/agents/{id}/episodes` -- The agent's episodes
- `GET /api/agents/{id}/logs` -- Proxy the sidecar's logs
- `POST /api/agents/{id}/message` -- Send a message to the agent
- `POST /api/agents/{id}/observation` -- Commit a lifecycle observation
- `GET /api/agents/{id}/token`, `POST /api/agents/{id}/token` -- Token status; issue or rotate a bearer token

#### Agent Fleet Aggregation

`aggregator::routes()`, with no per-route rate limit. The agent, prediction and task reads
gather what the discovered agent servers answer; the knowledge reads use the workspace's
knowledge store.

- `GET /api/agents` -- All agents with live stats
- `GET /api/agents/topology` -- Agent topology
- `GET /api/agents/{id}/stats`, `/skills`, `/heartbeat`, `/trace` -- One agent server's stats, skills, latest heartbeat and trace
- `GET /api/predictions/sessions`, `/predictions/sessions/{id}`, `/predictions/claims`, `/predictions/calibration/{agent_id}` -- Prediction sessions, claims and calibration
- `GET /api/knowledge/entries`, `/knowledge/search`, `/knowledge/kinds` -- Knowledge store entries, a ranked search, and the knowledge kinds
- `GET /api/tasks`, `/tasks/stats`, `/tasks/{id}` -- The agent servers' tasks
- `GET /api/ws` -- WebSocket carrying serve's own events and the agent servers' event streams

#### Knowledge

- `POST /api/neuro/query` -- Query the knowledge store
- `GET /api/knowledge` -- The same query (`?q=&limit=`)
- `GET /api/retrieval/stats` -- Retrieval outcome stats
- `GET /api/retrieval/query` -- Search the knowledge store (`?q=&limit=`)

#### Learning

Both `/api/learn/` and `/api/learning/` serve `model-scorecard`, `efficiency`, `costs`,
`retries`, `runtime-feedback`, `cost-tiers`, `adaptive-thresholds`, `reflexes`, `playbooks`,
`section-outcomes` and `role-costs`. Only `/api/learn/` serves:

- `GET /api/learn/rungs` -- How each rung of the model ladder did over the workspace's runs
- `GET /api/learn/loops`, `/learn/loops/{id}`, `/learn/loops/{id}/decisions` -- The loop audit's loops, one loop, its decision rows
- `POST /api/learn/loops/{id}/canary` -- Trace the loop's canary, dry (`admin`)
- `GET /api/learn/homeostasis`, `POST /api/learn/homeostasis/mode`, `POST /api/learn/homeostasis/ack` -- Homeostasis state, mode, and releasing a HOLD
- `POST /api/learn/loops/{id}/fault` -- Set a fault flag on a loop (`fault-injection` builds only)

Also: `GET /api/executor/state` (the hub's plans, tasks, agents and gate rows).

#### Providers and Models

- `GET /api/providers` -- Providers with health and model counts
- `GET /api/providers/{id}/health` -- One provider's health
- `POST /api/providers/{id}/test` -- A minimal live request through the provider
- `GET /api/models` -- Configured models with capabilities and prices
- `GET /api/routing/explain` -- Explain the current routing decision

#### Config, Deployments and Workspace Inputs

- `GET /api/config`, `PUT /api/config` -- The live config; merge a partial update and write `roko.toml`
- `GET /api/config/toml` -- The live config as TOML, secrets masked
- `POST /api/config/reload` -- Reload `roko.toml` without a restart
- `POST /api/config/preset` -- Apply a validated config preset
- `GET /api/deployments`, `POST /api/deployments` -- List or create deployments
- `GET /api/deployments/{id}`, `DELETE /api/deployments/{id}` -- Detail or teardown
- `GET /api/deployments/{id}/logs` -- Deployment logs
- `POST /api/deployments/{id}/task` -- Proxy a task to the deployed worker
- `POST /api/deployments/{id}/callback` -- A worker's callback (`X-Roko-Worker-Token`)
- `GET /api/heartbeats`, `POST /api/heartbeats` -- Recent heartbeats; record one
- `GET /api/network/stats` -- Network stats
- `POST /api/events/ingest`, `POST /api/events/ingest/batch` -- Runtime events from out-of-process roko commands
- `GET /api/extensions`, `GET /api/extensions/{name}` -- Loaded extensions
- `GET /api/history`, `GET /api/history/{id}` -- Chat session summaries
- `GET /api/subscriptions/relay/status` -- The relay subscription consumer's status (501 without the `relay` feature)

#### Auth, Keys and Team

- `GET /api/api-keys`, `POST /api/api-keys` -- List keys (metadata only); create one (plaintext returned once)
- `DELETE /api/api-keys/{name}`, `POST /api/api-keys/{name}/rotate` -- Revoke or rotate a key
- `GET /api/agent-tokens`, `POST /api/agent-tokens`, `DELETE /api/agent-tokens/{token_id}` -- Agent tokens
- `POST /api/relay-tokens`, `DELETE /api/relay-tokens/{token_id}` -- Relay delegations
- `GET /api/auth/audit` -- Query the auth audit log
- `GET /api/team/me`, `GET /api/team/members`, `GET /api/team/invites` -- The caller, the members, the invitations
- `POST /api/team/invite` -- Create an invitation
- `PUT /api/team/members/{did}`, `DELETE /api/team/members/{did}` -- Update or remove a member
- `POST /api/team/join` -- Accept an invitation

#### Safety and Effects

- `GET /api/safety/quarantine`, `GET /api/safety/incidents` -- Withheld tool results and their links
- `GET /api/safety/controls` -- Agent isolation controls in force
- `POST /api/safety/controls/{agent_id}/release` -- Release one agent's control (`admin`)
- `GET /api/effects` -- Staged outbound effects and their decisions
- `POST /api/effects/{id}/decision` -- Approve or reject a staged effect

#### Feeds

- `GET /api/feeds`, `POST /api/feeds` -- List (`?kind=&agent_id=`) or register feeds
- `GET /api/feeds/{id}`, `DELETE /api/feeds/{id}` -- Get or unregister a feed
- `GET /api/feeds/runtime`, `GET /api/feeds/runtime/{id}` -- Runtime feeds and one feed's status
- `GET /api/feeds/discover`, `GET /api/feeds/search`, `GET /api/feeds/health` -- Runnable feeds, search, aggregate health
- `POST /api/feeds/start/{id}`, `POST /api/feeds/stop/{id}` -- Start or stop a runtime feed

#### Jobs

- `GET /api/jobs`, `POST /api/jobs` -- List or create jobs
- `GET /api/jobs/stats` -- Counts by status
- `POST /api/jobs/match` -- Match jobs to agent capabilities
- `GET /api/jobs/{id}`, `PATCH /api/jobs/{id}` -- Get or update a job
- `DELETE /api/jobs/{id}`, `POST /api/jobs/{id}/cancel` -- Cancel a job
- `POST /api/jobs/{id}/assign`, `/start`, `/submit`, `/evaluate` -- Lifecycle transitions
- `POST /api/jobs/{id}/execute` -- Execute with a local agent (202)

#### Meta-Agents

- `GET /api/meta/agents`, `POST /api/meta/agents` -- List, or persist a proposal
- `GET /api/meta/agents/{id}` -- A proposal or active record
- `POST /api/meta/agents/{id}/validate` -- Validate and activate
- `POST /api/meta/agents/{id}/morph`, `POST /api/meta/agents/{id}/morph/rollback` -- Morph the role, or restore it
- `POST /api/meta/agents/{id}/deactivate` -- Deactivate

#### Showcase

- `GET /api/showcase/manifest`, `/showcase/bundles`, `/showcase/bundles/{id}`, `/showcase/bundles/{id}/files/{*path}` -- The replayable bundles and their files
- `GET /api/showcase/overview`, `/showcase/p1/head-to-head`, `/showcase/m4/audits`, `/showcase/economics` -- The showcase's views
- `GET /api/showcase/m1/essential-variables`, `/showcase/m1/episodes` -- Homeostasis views
- `GET /api/showcase/m2/loops`, `/showcase/m2/loops/{id}/ledger` -- The loop audit's loops and a loop's ledger
- `POST /api/showcase/m2/loops/{id}/break` -- The showcase's name for the fault route (`fault-injection` builds only)
- `POST /api/showcase/admin/bundles/reload`, `POST /api/showcase/admin/login-unlock` -- Reload the bundles; clear login blocks (`admin`)

#### Streams and Webhooks

- `GET /api/events`, `GET /api/sse` -- SSE stream of dashboard events ([26.02](02-sse-websocket.md))
- `POST /api/webhooks/generic` -- Arbitrary JSON as a Signal, behind API authentication
- `GET /ws`, `/roko-ws`, `/ws/agents`, `POST /webhooks/github`, `POST /webhooks/slack`, `ANY /{*path}`, `POST /mcp` -- Root-mounted (see Mounted at the Root)

#### Groups (`groups` feature)

- `GET /api/groups`, `POST /api/groups` -- List or create groups
- `GET /api/groups/{id}`, `PATCH /api/groups/{id}`, `DELETE /api/groups/{id}` -- Read, update or delete a group
- `POST /api/groups/{id}/invite`, `GET /api/groups/{id}/invitations` -- Invite an agent; list invitations
- `POST /api/invitations/{invitation_id}/accept`, `POST /api/invitations/{invitation_id}/reject` -- Answer an invitation
- `GET /api/groups/{id}/members` -- List members
- `PATCH /api/groups/{id}/members/{agent_id}`, `DELETE /api/groups/{id}/members/{agent_id}` -- Update or remove a member
- `GET /api/groups/{id}/knowledge`, `POST /api/groups/{id}/knowledge` -- List or publish group knowledge
- `GET /api/groups/{id}/pheromones`, `POST /api/groups/{id}/pheromones` -- List or deposit pheromones
- `POST /api/groups/{id}/message` -- Publish a group message
- `GET /api/groups/{id}/events` -- Group events

#### Chain Family (`chain` feature)

- Arenas: `GET`/`POST /api/arenas`; `GET`/`PATCH /api/arenas/{id}` (read, lifecycle transition); `GET /api/arenas/{id}/leaderboard`; `GET`/`POST /api/arenas/{id}/attempts`; `GET /api/arenas/{id}/attempts/{attempt_id}`; `POST .../{attempt_id}/submit` and `.../settle`
- Registries: `GET`/`POST /api/registries/passports`; `GET /api/registries/passports/{id}` and `/history`; `POST .../{id}/transfer`; `PUT .../{id}/metadata`; `POST .../{id}/delegations`; `DELETE .../{id}/delegations/{delegatee}`; `GET`/`POST /api/registries/knowledge`; `GET /api/registries/knowledge/{id}`; `POST .../{id}/validate` and `.../challenge`; `POST /api/registries/knowledge/challenges/{id}/resolve`; `GET /api/registries/events` and `/stats`; `POST /api/registries/indexer/sync` and `/rebuild`
- Marketplace: `GET /api/marketplace/browse`, `/search`, `/artifacts/{ref}`; `POST /api/marketplace/publish`, `/fork` -- all answer 501 (no durable artifact storage)
- DeFi: `GET /api/defi/instruments`, `/defi/bonds/{id}`, `/defi/indices`, `/defi/risk/portfolio`; `POST /api/defi/bonds`, `/defi/options/price`, `/defi/insurance`, `/defi/insurance/{id}/claims` -- all answer 501
- Mirage RPC proxy: `POST /api/rpc`; `GET /api/rpc` (WebSocket); `GET /api/rpc/events` (WebSocket); `GET /api/rpc/health`; `ANY /api/rpc/api/{*path}`

#### Chain RPC (`alloy-backend` feature)

- `GET /api/chain/agents`, `/chain/bounties`, `/chain/status`, `/chain/blocks`, `/chain/transactions`, `/chain/events`, `/chain/watcher`

## Counting Methodology

This page does not copy the route counts, because every new route changes them.
`python3 tools/http_route_inventory.py` scans the literal Axum `.route(...)`
registrations under `crates/roko-serve/src` and reports two numbers: every method
registration, aliases included (`total_registrations`), and the canonical
registrations left after removing aliases of the same (method, handler) pair within
one router (`canonical_registrations`). The committed snapshot,
`tools/http_route_inventory.snapshot.json`, holds the current numbers. CI runs
`python3 tools/http_route_inventory.py --check-snapshot`, which fails when a route is
added or removed without `--refresh`. The scan does not follow `.nest()` prefixes,
`route_service`, feature gates or runtime-composed paths.

## Source

- `crates/roko-serve/src/routes/mod.rs` -- Router assembly
- `crates/roko-serve/src/routes/*.rs` -- Individual domain handlers
- `crates/roko-serve/src/routes/chain_disabled.rs` -- The 501 answers of the parked groups
- `tools/http_route_inventory.py` -- Automated route counter
- `tools/http_route_inventory.snapshot.json` -- Current route counts and registrations
