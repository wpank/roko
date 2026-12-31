# 26 -- HTTP Control Plane

> The `roko serve` HTTP control plane exposes REST routes (counts in
> `tools/http_route_inventory.snapshot.json`) plus SSE and WebSocket streams on port 6677. It is the
> programmatic surface through which dashboards, CI scripts, external agents,
> and the interactive TUI observe and control every aspect of the system.

> **Implementation status (2026-09):** WIRED. The route groups this chapter
> lists as served are live, except the parked ones (agent groups, the chain
> family, `/api/chain/*` and the relay proxy), which answer 501 in a build
> without their cargo feature (section 9). Auth middleware, secret scrubbing,
> CORS, rate limiting, and the trace layer are production-grade. StateHub
> push-based event distribution and run-scoped observability are wired. The
> per-agent sidecar routes are live.
> See `.roko/GAPS.md` for remaining product residuals.

### Implementation sources

| Surface | Authority | Shipped boundary |
|---------|-----------|-----------------|
| Router assembly | `crates/roko-serve/src/routes/mod.rs` | `build_router()` merges the route modules under `routes/` and adds the middleware layers |
| Auth middleware | `crates/roko-serve/src/routes/middleware.rs` | API key, bearer, JWT, agent token, scope enforcement |
| RBAC middleware | `crates/roko-serve/src/routes/rbac_middleware.rs` | Per-route permission checks when auth is enabled |
| Rate limiting | `crates/roko-serve/src/routes/mod.rs` | Global backstop (100 req/s), per-caller keyed (30 req/s), per-route expensive (terminal, one-shot runs, agent control) |
| Secret scrubbing | `crates/roko-serve/src/routes/middleware.rs` | `scrub_secrets` redacts API key patterns from response bodies |
| SSE streaming | `crates/roko-serve/src/routes/sse.rs` | `/api/events`, `/api/sse` with ring buffer replay |
| WebSocket streaming | `crates/roko-serve/src/routes/ws.rs` | `/ws`, `/roko-ws` with filtering, backpressure, cursor replay |
| StateHub | `crates/roko-runtime/src/state_hub.rs` | Ring buffer (512 events), broadcast channel, snapshot projections |
| OpenAPI | `crates/roko-serve/src/openapi.rs` | `GET /api/openapi.json` |
| AppState | `crates/roko-serve/src/state.rs` | Shared state: config, runtime, affect engine, arenas, registries, telemetry |
| Server bootstrap | `crates/roko-serve/src/lib.rs` | Bind, TLS, graceful shutdown, daemon integration |

---

## 1. Architecture Overview

```
+------------------+         +-----------------------------+
|  Your client     |  HTTP   |  roko-serve  (port 6677)    |
|  (dashboard,     | ------> |  REST + SSE + WebSocket     |
|   CI, scripts)   |  SSE    |                             |
|                  | <------ |  AuthMiddleware              |
+------------------+  WS     |  SecretScrubber             |
                             |  TraceLayer                 |
                             +--------------+--------------+
                                            |
                             +--------------v--------------+
                             |  StateHub                   |
                             |  (ring buffer + broadcast)  |
                             +--------------+--------------+
                                            |
                    +---------------+-------+-------+----------------+
                    |               |               |                |
             +------v------+ +------v------+ +------v------+ +-------v------+
             |  SSE stream | |  WebSocket  | | HTTP routes | |  Orchestrator|
             |  /api/events| |  /ws        | |  /api/...   | |  (plans,     |
             +-------------+ +-------------+ +-------------+ |   agents,    |
                                                             |   gates)     |
                                                             +--------------+
```

**Base URL:** `http://127.0.0.1:6677` (default).

**All API routes live under `/api/`.** Exceptions: `/health` and `/ready`
(liveness/readiness probes), `/metrics` (Prometheus scrape), `/webhooks/*`
(inbound webhooks), `/ws` and `/roko-ws` (WebSocket), and `/runs/{id}`
(shareable run pages) are outside `/api/` and always public.

### 1.1 Request and Response Conventions

- **Content-Type**: All request bodies are `application/json`. Responses are
  `application/json` unless noted (SSE: `text/event-stream`, Prometheus:
  `text/plain`, logs: `text/plain`).
- **Body limit**: 4 MiB global default (`DEFAULT_REQUEST_BODY_LIMIT_BYTES`).
  Webhook routes further clamp to 1 MiB.
- **Error envelope**: Every error is JSON:
  ```json
  { "code": "not_found", "message": "plan 'x' not found", "status": 404 }
  ```
  Common codes: `not_found` (404), `bad_request` (400), `unauthorized` (401),
  `forbidden` (403), `internal` (500), `rate_limited` (429),
  `insufficient_scope` (403), `not_implemented` (501).

---

## 2. Quick Start

### 2.1 Start the server

```bash
# Default: binds 127.0.0.1:6677, reads roko.toml from cwd
roko serve

# Custom bind and port
roko serve --bind 0.0.0.0 --port 8080

# API key authentication is on by default. Set a key, stored as
# ROKO__SERVE__AUTH__API_KEY in .roko/.env, or use the launch token
# roko serve prints when it binds a loopback address without one.
roko config set serve.auth.api_key sk-my-secret-key

# Enable PTY terminal (disabled by default for security)
roko serve --enable-terminal
```

### 2.2 Verify it is running

```bash
curl http://127.0.0.1:6677/health
# {"status":"ok","version":"0.1.0","uptime_secs":3}

curl http://127.0.0.1:6677/api/health
# {"status":"ok","version":"0.1.0","uptime_secs":3,"active_plans":0,...}
```

### 2.3 Watch the event stream

```bash
curl -N http://127.0.0.1:6677/api/events
```

### 2.4 Trigger a one-shot run

```bash
curl -X POST http://127.0.0.1:6677/api/run \
  -H "Content-Type: application/json" \
  -d '{"prompt": "Add a unit test for the parser module"}'
# {"id":"run-uuid"}
```

Watch the SSE stream for `task_started`, `agent_spawned`, `gate_result`, and
`task_completed` events as the agent works.

### 2.5 Configuration keys

```toml
[server]
bind = "127.0.0.1"
port = 6677
rate_limit_per_sec = 100          # global backstop
rate_limit_per_key_per_sec = 30   # per-caller keyed limit
cors_origins = []                 # pages elsewhere that may call the API (§5.1)
unsafe_public_cors = false
allowed_hosts = []                # names besides localhost and IP addresses serve is reached by (§5.2)

[serve]
terminal_enabled = false
terminal_commands = []            # command lines a session may run instead of the login shell
terminal_max_sessions = 8         # open PTY sessions; 0 lifts the cap
terminal_session_ttl_secs = 28800 # PTY lifetime (8 h); 0 lifts it

[serve.auth]
enabled = true            # the default; false turns auth off for local use
# The legacy single key never goes here: roko.toml is readable by agents, and
# roko refuses to load it with a secret. Set ROKO__SERVE__AUTH__API_KEY in
# .roko/.env (`roko config set serve.auth.api_key <key>` does).
# privy_app_id = "<app id>"  # Privy JWT auth: needs an allow-list (24-AUTH §7.2)

[[serve.auth.api_keys]]
name = "ci-bot"
key_hash = "<sha256-hex>"
scope = "agent:write"
expires_at = "2027-01-01T00:00:00Z"  # optional
```

---

## 3. Authentication

Authentication is **on by default**: `serve.auth.enabled` defaults to `true`.
With no key configured, `roko serve` on a loopback address mints a per-run
launch token and prints a sign-in link, and
`roko config set serve.auth.api_key <key>` sets a lasting key. For local use
you can turn auth off with `serve.auth.enabled = false`, and then all routes are
open to any client that can reach the port, though a web page elsewhere still
cannot drive them (the browser guard, §5.2); a bind beyond localhost also needs
`serve.acknowledge_public_risk = true`.
With auth on, a bind beyond localhost refuses to start when
`serve.auth.privy_app_id` is set without a Privy allow-list
([24-AUTH](24-AUTH.md) §7.2).

When enabled, all `/api/*` routes require a credential. The `/health`,
`/ready`, `/metrics`, `/webhooks/*`, and `/runs/{id}` routes are always public.

### 3.1 Credential sources (checked in order)

| Header | Format | Notes |
|--------|--------|-------|
| `X-Api-Key` | plaintext key | Matched via SHA-256 hash. Sets `X-Auth-Method: api_key`. |
| `Authorization: Bearer <token>` | API key | Falls back from named keys to legacy `api_key`. Sets `X-Auth-Method: bearer`. |
| `Authorization: Bearer <jwt>` | Privy JWT | 3-segment base64url validated against JWKS cache. Sets `X-Auth-Method: jwt`. |
| `Authorization: Bearer <token>` | Agent token | Issued via `POST /api/agents/{id}/token`. Scope: `agent:write`. |

On success, `X-Auth-Method` is set in the response and an `AuthContext` is
injected into request extensions.

### 3.2 Scope enforcement

Scope hierarchy: `owner` and `admin` cover every scope, `write` covers every `*:write` scope
(`agent:write`, `plan:write`, `terminal:write`), and any key may read.

What a request needs comes from one table, `ROUTE_GUARDS` in `routes/route_guard.rs`: each row
names the methods and paths it covers, the scope a key or session must hold and the RBAC
permission the caller's role must grant (§3.3). Rows match the path the client sent, `/api`
included, and the first match wins. Both guard layers read the same row, so they cannot disagree
about a route.

| Route | Required scope |
|---|---|
| GET/HEAD/OPTIONS (any) | `read` (always allowed), except `GET /ws/terminal`, which opens a session (`terminal:write`) |
| POST `/api/runs/{id}/share` | `admin`: anyone holding a share link can read the run (9328) |
| `/api/config`, `/api/api-keys`, `/api/safety` | `admin` |
| `/api/agents/*` | `agent:write` |
| `/api/plans/*` | `plan:write` |
| All other POST/PUT/PATCH/DELETE | the scope of its row in `ROUTE_GUARDS`; a route with no row needs `write` (`write:unclassified`) and `config:edit`, so it fails closed |

`crates/roko-serve/src/routes/route_guard.snapshot` lists every route of the inventory
(`tools/http_route_inventory.snapshot.json`) with how it is mounted (guarded, api-key, public)
and, when guarded, the scope and permission it needs; a test fails when the code and the
listing differ, and another when an inventoried route has no row.

### 3.3 RBAC middleware

When auth is enabled, a second middleware layer
(`rbac_middleware::require_route_permission`) checks the permission of the request's
`ROUTE_GUARDS` row against the authenticated identity's role. This is layered on top of scope
enforcement.

### 3.4 Error responses

```json
{ "code": "unauthorized", "message": "missing credential", "status": 401 }
{ "code": "insufficient_scope", "message": "scope 'read' insufficient for 'admin'", "status": 403 }
```

---

## 4. Rate Limiting

Rate limiting uses the `governor` crate with token-bucket algorithms. Three
layers are applied from outermost to innermost:

| Layer | Default | Scope |
|-------|---------|-------|
| Per-caller keyed | 30 req/s | Per API-key hash or client IP |
| Global backstop | 100 req/s | All requests combined |
| Per-route expensive | Varies | Terminal routes (2/min burst 3); `POST /api/run`, its status and cancel routes and `POST /api/surface-events` (30/min burst 10); the agent control-plane routes of 8.6 (5/min burst 5) |

**Rate limit key priority**: authenticated API key hash > `X-Forwarded-For` /
`X-Real-Ip` > connected peer address > fallback `"anon"`.

**429 responses** include a `Retry-After` header (seconds) and a stable JSON
body:

```json
{ "code": "rate_limited", "message": "per-caller rate limit exceeded" }
```

---

## 5. Browser Protections

The API serves the portal, which runs in a browser, so serve also defends against what a
web page elsewhere could make the visitor's browser do. The code is
`crates/roko-serve/src/routes/browser.rs` (and `cors_layer` in `routes/middleware.rs`).

### 5.1 CORS

`server.cors_origins` lists the origins whose pages may read the API's answers. Empty (the
default), only this machine's origins may: `localhost`, `127.0.0.1` and `::1`, on any port.
`server.unsafe_public_cors = true` with no `cors_origins` lets any origin read, and serve logs
that as critical when auth is off. Serve never sends `Access-Control-Allow-Credentials`, so a
page elsewhere cannot read an answer to a request that carried the portal's cookie.

### 5.2 The browser guard

CORS only decides who may read an answer. Whether or not auth is on, the browser guard
decides who may reach `/api`, `/mcp`, the event and terminal sockets, the relay and the
session exchange at all, against two attacks that need no credential:

- **DNS rebinding**: a page on `evil.example` points its own name at `127.0.0.1`, and the
  browser then treats serve as `evil.example` itself. The guard refuses a request whose
  `Host` is not `localhost` (or a name under `.localhost`), an IP address, the bind address,
  or a name `server.allowed_hosts` lists. A rebinding page always sends its own name.
- **Cross-site request forgery**: any page can send a form POST or open a WebSocket to
  `http://127.0.0.1:6677`. On a request that is not GET, HEAD or OPTIONS, and on a WebSocket
  upgrade, the guard refuses an `Origin` that is not this machine on any port (the portal, a
  dev server), the request's own origin, a page on a name `allowed_hosts` lists, or one
  `cors_origins` lists (any origin with `unsafe_public_cors`); `null` never passes. A request
  with no `Origin` passes: browsers send one on every such request.

A refusal is `403` with `{"code": "forbidden", "message": …}` saying which name or origin
was refused, and serve logs it. A client outside a browser (the Hermes plugin, `roko login`,
the CLI) sends no `Origin` and uses the `127.0.0.1` address in `serve.json`, so it passes.
The probes, webhooks, share links and the portal's files answer any name. `GET /health` says
which serve answers (`pid`, `workdir`, `instance_id`, `git_sha`, …; on a loopback bind only)
only to a request whose `Host` passes the guard's rule, so a rebinding page gets the bare
status.

A serve reached by a name (a reverse proxy, a platform's domain, a machine name on a
non-loopback bind) must list it, without a port:

```toml
[server]
bind = "0.0.0.0"
allowed_hosts = ["roko.example.com"]
```

Serve warns at start when it listens beyond loopback and the list is empty. Behind a proxy
that rewrites `Host` to `127.0.0.1`, the listed name still lets the portal's own pages
(`Origin: https://roko.example.com`) write. Showcase mode installs no guard: it checks its one
public origin and a CSRF header itself (S11 §4.3).

### 5.3 Security headers

Every answer carries `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`,
`Referrer-Policy: no-referrer` and a `Content-Security-Policy` with
`frame-ancestors 'none'`: a page on another localhost port is same-site with the portal and
gets its cookie, so it must not be able to frame a signed-in portal and steal a click on Run
or Approve. The policy itself depends on the answer:

| Answer | `Content-Security-Policy` |
|--------|---------------------------|
| A portal HTML document | `default-src 'self'`; scripts from serve's origin and by the SHA-256 hash of each inline script the document carries (Next.js's hydration data, the theme script), worked out from the document as it is served, never `'unsafe-inline'`; inline styles; `data:` images |
| The demo app (`/demo`) | `default-src 'self'`; scripts from serve's origin only; stylesheets from serve, Google Fonts (`fonts.googleapis.com`) and Fontshare (`api.fontshare.com`), and inline (components render `<style>` elements); fonts from those two CDNs' font hosts (`fonts.gstatic.com`, `cdn.fontshare.com`); `data:` images |
| Everything else (JSON, the share page, errors) | `default-src 'none'; style-src 'unsafe-inline'`: a document loads nothing and runs no script |

---

## 6. Middleware Stack

The middleware stack is applied in this order (outermost first):

1. **Security headers** -- on every answer (§5.3)
2. **CORS** -- which origins may read the answer (§5.1)
3. **TraceLayer** -- request/response tracing
4. **Per-caller keyed rate limit** -- checked first
5. **Global rate limit backstop** -- checked second
6. **Body limit** -- 4 MiB cap
7. **Browser guard** -- `Host` and `Origin` on `/api`, `/mcp`, the sockets, the relay, the terminal and the session exchange, auth on or off; not in showcase mode (§5.2)
8. **Secret scrubber** -- redacts API key patterns from JSON response bodies (up to 16 MiB)
9. **Auth** (when enabled) -- `require_api_key` -> `require_scope` -> `require_route_permission`

```mermaid
block-beta
  columns 1
  block:stack["Inbound Request"]
    S["1. Security Headers\n(CSP, framing, nosniff, referrer)"]
    A["2. CORS\n(who may read)"]
    B["3. TraceLayer\n(request/response tracing)"]
    C["4. Per-Caller Rate Limit\n(30 req/s per key/IP)"]
    D["5. Global Rate Limit\n(100 req/s backstop)"]
    E["6. Body Limit\n(4 MiB cap)"]
    W["7. Browser Guard\n(Host and Origin)"]
    F["8. Secret Scrubber\n(redact API key patterns)"]
    G["9. Auth (on by default)\nAPI Key → Scope → RBAC"]
    H["Route Handler"]
  end
  S --> A --> B --> C --> D --> E --> W --> F --> G --> H
```

All `/api/*` responses pass through the secret-scrubbing middleware. Binary
content types (`image/*`, `application/octet-stream`) pass through unchanged.

---

## 7. Real-Time Streams

Roko has two complementary push mechanisms. Use **SSE** for simple read-only
dashboards and **WebSocket** when you need filtering, backpressure control, or
bidirectional communication. Both receive events from the StateHub ring buffer.

### 7.1 Server-Sent Events (SSE)

**`GET /api/events`** and **`GET /api/sse`** -- Main dashboard event stream.

On connect, the server replays retained events from the ring buffer (default
256 events, capped at `MAX_REPLAY_EVENTS`) starting at the sequence number in
`Last-Event-ID` (header or `?lastEventId=<n>` query parameter), then streams
live events.

```
id: <monotonic-seq>
data: {"type":"task_started","plan_id":"...","task_id":"..."}
```

Each `data:` frame is a JSON-serialized `DashboardEvent`. Keep-alive pings are
sent periodically. On reconnect, send `Last-Event-ID` to replay missed events.

**`GET /api/runs/{run_id}/events/stream`** -- Run-filtered SSE with bounded
durable replay and live frames.

```bash
# Example: watch events from curl
curl -N http://127.0.0.1:6677/api/events

# Resume from sequence 42 after a disconnect
curl -N -H "Last-Event-ID: 42" http://127.0.0.1:6677/api/events

# JavaScript
const es = new EventSource('http://127.0.0.1:6677/api/events');
es.onmessage = (e) => console.log(JSON.parse(e.data));
```

### 7.2 WebSocket

**`GET /ws`** and **`GET /roko-ws`** -- Main WebSocket endpoints.

After connecting, optionally send a JSON control message to narrow what you
receive:

```json
{
  "subscribe": ["projection:gate_pipeline", "topic:agent.*"],
  "cursor": 42,
  "back_pressure": "at_most_once"
}
```

| Control field | Type | Description |
|---|---|---|
| `subscribe` | `string[]` | Filter strings. Empty = accept all. Supports type substrings, `projection:<name>`, `topic:<pattern>`, `engram-stream:<name>`, glob suffixes. |
| `cursor` | `u64` | Replay from this sequence on reconnect. |
| `back_pressure` | `"at_most_once"` / `"coalesce"` / `"resume_required"` | Delivery semantics (default: `at_most_once`). |

Outgoing frames are JSON-serialized `ServerEvent` objects. If the broadcast
buffer overflows, lagged events are silently dropped (server-side warning
logged at most every 5 seconds).

On connect the server sends the retained backlog, then live events, both taken
at one point of the event bus: an event published while the backlog is still
being sent arrives once, right after it. A `cursor` replay is likewise followed
by the live events after it, with none repeated.

**`GET /api/ws`** (aggregator variant) -- Aggregates live event streams from
all discovered agent sidecars (refresh interval: 10s, reconnect delay: 2s).

### 7.3 StateHub Push Pattern

The StateHub is the central nervous system for real-time state distribution.
All orchestrator activity flows through it as `DashboardEvent` objects,
maintained in a bounded ring buffer (default: 512 events) and fanned out to
all SSE and WebSocket subscribers via `tokio::sync::broadcast`.

```mermaid
sequenceDiagram
    participant O as Orchestrator<br/>(plans, agents, gates)
    participant SH as StateHub<br/>(ring buffer 512)
    participant SSE as SSE Client<br/>GET /api/events
    participant WS as WebSocket Client<br/>GET /ws

    O->>SH: DashboardEvent (task_started, gate_result, ...)
    SH->>SH: Append to ring buffer

    par Fan-out via tokio broadcast
        SH-->>SSE: id: <seq><br/>data: {event JSON}
    and
        SH-->>WS: ServerEvent JSON frame
    end

    Note over SSE: Reconnect with Last-Event-ID
    SSE->>SH: Last-Event-ID: 42
    SH-->>SSE: Replay from seq 42, then live

    Note over WS: Subscribe with filter + cursor
    WS->>SH: {"subscribe":["topic:agent.*"],"cursor":42}
    SH-->>WS: Filtered replay, then live frames
```

### 7.4 Event Catalog

**Orchestrator events** (plans, tasks, agents, gates):

| `type` | Key fields |
|--------|-----------|
| `plan_started` | `plan_id` |
| `plan_completed` | `plan_id`, `success`, `outcome`, `stats` |
| `task_started` | `plan_id`, `task_id`, `title`, `phase` |
| `task_completed` | `plan_id`, `task_id`, `outcome` |
| `task_phase_changed` | `plan_id`, `task_id`, `old_phase`, `new_phase` |
| `agent_spawned` | `agent_id`, `role`, `model`, and `provider` (e.g. `claude-cli`) when the emitter knows it |
| `agent_output` | `agent_id`, `content` |
| `agent_completed` | `agent_id`, `role`, `episode_id`, `passed` |
| `gate_result` | `plan_id`, `task_id`, `gate`, `rung`, `passed` |
| `phase_transition` | `plan_id`, `from`, `to` |
| `efficiency_event` | `plan_id`, `task_id`, `metric`, `value`: one metric each, such as `cost_usd` (a try's dispatch), `input_tokens` and `output_tokens`. `side_call_usd.<role>` is one side call's cost: a call a try made beside its own dispatch, such as `helper`, `audit` or `failover_refused` (a call the provider refused before the try failed over), which its cost row bills and `cost_usd` does not count (bug-11e54b). A side call's event names its try as `attempt`, from 1 (gap-1430ea); a `failover_refused` call's spend is also in that try's `call_cost` `attempt_cost_usd` until the try settles. Absent when the metric is not one try's |
| `efficiency_trend_updated` | `buckets`: at a Graph run's end, one per recent plan run (at most 20, oldest first, this run last), each with `start`, `run_id`, `cost_usd`, `tasks`, `verified_tasks` (tasks that passed every verify step), `cost_per_verified_usd` (absent when none passed), `turns` (agent calls), `tokens_in`, `tokens_out`, `cost_usd_cents`, `latency_ms_avg` (the run's wall time per agent call): the cost per verified task, run by run (gap-de0e96) |
| `episode_recorded` | `agent_id`, `role`, `episode_id`, `passed` |

**Loop events of a Graph run.** A run's event index (`GET /api/runs/{run_id}/events`, its SSE
`GET /api/runs/{run_id}/events/stream`) and the hub stream (`GET /api/events`) carry these as they happen;
a client that does not know a type ignores it. A run's index has each of them, and each live `agent_output` record,
as soon as it is published; heartbeats, efficiency rows and gate output lines reach it in batches (bug-966cf7).

| `type` | Key fields |
|--------|-----------|
| `route_decided` | `plan_id`, `task_id`, `attempt` (from 1), `model`, `provider`, `stage`, `reason`, `source` (`router`, `ladder`, `task_hint`, `override`, `fallback`, `default`, `explore`, `control`, `self_model`, or `failover`), `candidates` (the picked model first, then by score, at most 5: `model`, `provider`, `score`, `p`, `eligible`, `ineligible_reason`). Published before the attempt's `agent_spawned`, and again with `source: "failover"` when failover passes the planned model over (gap-2a3298) |
| `call_cost` | `plan_id`, `task_id`, `attempt`, `call` (its number among the attempt's model calls, from 1), `model`, `input_tokens`, `output_tokens`, `cache_read_tokens`, `cost_usd` (a model with no rate is counted at the fallback rate, the priciest model's in the price snapshot, bug-8793bc; `null` when the call's cost is unknown), `attempt_cost_usd` (the attempt's priced calls so far, this one included), `reasoning_tokens`, `finish_reason` and `wall_ms` (gap-1ba0ac), `first_token_ms` (how long after its request went the call's first text, reasoning or tool-call token came, so that beside `wall_ms` a call slow to start reads apart from one slow to finish; absent when the call was not streamed or its stream does not say when the request went, never estimated, gap-0eb14e), `outcome`: `ok` for a call that returned a response; for one that failed past the loop's retries, `timeout`, `rate_limited`, `refused` or `error`, with the usage it streamed, else none (bug-8bcd98). Published as each model call of a try returns or fails (gap-5c3347). A plan write's planner calls publish it too, as they settle (gap-6774b5): `task_id` `generate` (or `revise`), `attempt` 1, `call` its number in the write, and `attempt_cost_usd` what the write's calls have cost so far |
| `provider_exhausted` | `plan_id`, `task_id`, `attempt`, `provider`, `model`, `billing` (the provider can't bill the account: its balance or plan is used up, as z.ai's code 1113 or an HTTP 402 says), `reason` (the provider's own words), `until_ms` (when roko calls it again), `detail` (the line to show, e.g. "zai: Insufficient balance or no resource package. Please recharge. (code 1113): recharge, or the ladder runs without it until 07:12"). Published when a provider refuses a try's call for want of usage: roko skips it for `[routing] exhaustion_cooldown_secs` (or until its reported reset) and the try goes on with the next model, with no retry, no rate-limit wait and no try spent (bug-390e4b) |
| `rung_skipped` | `plan_id`, `rung`, `model` (as dispatch runs it), `provider`, `reason` (the probe's own words), `until_ms` (when roko probes the rung again: when it was probed, plus the day a verdict stands; absent for a billing failure), `billing` (the probe failed on the provider's billing or usage window, such as a 402, z.ai's 1113 or an insufficient balance: the verdict stands only for this run, and the next run or resume probes the rung again, bug-374384), `detail` (the line to show, with how to probe the rung again now, e.g. "rung mid (gpt-5.4-mini on openai) is skipped until 20:33: its tool-use probe failed: request_refused: …; a task that would start on it starts on the next rung that runs; to probe it again now, run `roko learn probes clear gpt-5.4-mini`"). Published for each plan of the run and each rung the run skips at plan start because the rung's model failed its tool-use probe. With every rung skipped, roko refuses a task the ladder routes before any model call, naming each rung's reason, rather than sending it to a model outside the ladder; a pinned task still runs (gap-20301d) |
| `confirm_waiting` | `plan_id`, `task_id`, `attempt`, `attempt_key` (what `confirm_answer` names), `rung` (`rung[<name>]`), `question`, `timeout_secs`, `deadline_at` (RFC 3339): a `confirm` rung waits for its person (gap-7c6663) |
| `confirm_resolved` | `plan_id`, `task_id`, `attempt`, `attempt_key`, `rung`, `outcome` (`approved`, `rejected`, `timed_out`, or `stopped`), `note` when the person gave one. The rung's `gate_result` follows, saying who passed it |
| `effect_staged` | `effect_id` (what `effect_decide` names), `plan_id`, `task_id`, `attempt`, `tool`, `server`, `proposed_at`: an outbound call the agent proposed waits for a person (gap-f439c1). Published while the attempt runs, within about 2 s of the hold |
| `effect_decided` | `effect_id`, `plan_id`, `task_id`, `tool`, `server`, `outcome` (`applied`, `rejected`, `failed`, `ambiguous`), `decided_by`. Published on `roko serve`'s hub (`/api/events`), and in the run's index while the run is live |
| `prompt_assembled` | `plan_id`, `task_id`, `attempt`, `knowledge_ids` (the stored lessons its prompt carried), `playbook_ids`, `episode_ids` (earlier episodes it cited), `left_out` (what it retrieved and left out: `[{kind: knowledge, playbook, episode or section, id, reason: withheld_arm, bandit_excluded, token_budget, role_filter or screened}]`, absent when empty), `included_sections`, `dropped_sections`, `estimated_tokens`: what an attempt's prompt carried, after its `route_decided` (gap-5f6d0b). The text of an entry is at `GET /api/knowledge/entries` |
| `retry_feedback` | `plan_id`, `task_id`, `attempt` (the one that failed, from 1), `next_attempt`, `check` (`verify`, `pre_verify:<check>`, `plan-branch`, `scratch-copy-back` or `review`), `failing_steps` (one line each), `diagnosis` (what the next attempt's prompt leads with; absent when there is none), `errors` (the key compile, test and warning lines it lists, at most 5): what a failed check leaves for the task's next attempt, before that attempt's `route_decided` (gap-655ea5) |
| `reasoning_cut` | `plan_id`, `task_id`, `attempt` (from 1), `turn`, `model`, `reasoning_tokens` (what the reply reasoned), `limit_tokens` (3/8 of the model's `max_output`), `secs` (how long the reply ran), `saved_secs` (by estimate: the rest of `max_output` at the reply's own pace), `reask` (`acted`: the re-ask made a tool call; `answered`: it answered with text; `cut_again`: it was cut too, which ends the try; `ended`: the try ended first), `detail`: a streamed reply that reasoned past `limit_tokens` with no text and no tool call, which roko's tool loop stopped (finish reason `reasoning_limit`) and asked again (gap-f3f950). Published once the try's call returns, before its checks; a call the watchdog, the conductor or a stop cancels keeps no turn records, so its cuts are not published. A provider that bounds reasoning itself (the Anthropic API's thinking budget) is never stopped, and neither is reasoning a provider does not stream (OpenAI's) |
| `knowledge_written` | `plan_id`, `task_id`, `admission` (`light_admitted`, `full_admitted`, `full_deferred`, `full_rejected`, `full_suppressed`, `deferred`, `duplicate`, `no_candidate`), `entry_id` (the entry admitted or confirmed), `reinforced`, `promoted`, `lesson` (≤160 characters): what a verified attempt taught the knowledge store (gap-7576c7). Only when it changed something |
| `playbook_written` | `plan_id`, `task_id`, `admission` (`created`: the attempt's tool calls became a new playbook; `credited`: a stored playbook whose topic and steps they match gained the success), `playbook_id`, `goal` (≤160 characters), `steps`: what a verified attempt wrote to L-play's playbook store (gap-89f985). Only when it changed something |
| `plan_check_started` | `plan_id`, `stage` (`regression`: the delivery's post-merge check in the regression checkout; `in_place`: the working tree the tasks edited), `step` (from 1) of `steps`, `name` (`cargo clippy`, `cargo test`, … or the program the step runs), `command`, `scope` (`workspace`, `packages`, or `command`), `packages` (of a `packages` step), `source` (`authored` or `cargo-default`): a step of the plan's whole-plan check started (gap-6b6ec1) |
| `plan_check_heartbeat` | `plan_id`, `stage`, `step`, `steps`, `name`, `scope`, `packages`, `elapsed_ms`: every 15 s while the step runs |
| `plan_check_finished` | `plan_id`, `stage`, `step`, `steps`, `name`, `scope`, `packages`, `passed`, `exit_code` (absent when it did not exit), `reason` (why a step that did not exit ended), `stopped_by` (present when a stop request, such as `cancel`, ended the step: the check was stopped, not failed, bug-7b62ff), `elapsed_ms`. A failed or stopped step ends the check |
| `gate_output_line` | `plan_id`, `task_id`, `attempt` (from 1), `gate` (the step, such as `verify[0:test]`), `line` (at most 500 characters), `stream` (`stdout`, `stderr`, or `roko` for roko's own note): each line a Graph task's verify step writes, while it runs (gap-f45a6d). Bounded per step: a burst of 80 lines, then 40 a second, 1,000 in all; when it skipped any, the step's last line (`stream: roko`) counts them. The step's `gate_result` follows with the end of its output |
| `delivery_started` | `plan_id`, `delivery_id` (`<run>:<plan>`; `…:partial` for the verified part of a plan that did not finish), `target` (the run's batch branch the work is merged into), `branch` (`roko/plan/<plan>`), `commit` (the verified tip delivered): a plan's delivery started (gap-4f6cbe). Its regression check's `plan_check_*` events follow |
| `delivery_finished` | `plan_id`, `delivery_id`, `target`, `state` (`delivered`; `conflict`: the merge failed; `regression_failed`: the check on the merge failed; `cancelled`: a stop cut the check short, so the delivery stopped and did not fail; `terminal_failed`: it could not finish), `merge_commit` (once the merge was made; a run's batch takes a `regression_failed` or `cancelled` merge back out of `target`), `reason` (why it was not delivered), `stopped_by` (what stopped a `cancelled` one, such as `cancel`). The run summary's `delivery` milestone says `delivery completed`, `delivery cancelled` or `delivery failed: …`, from the first delivery that did not complete |

**Inference and deployment events:**

| `type` | Key fields |
|--------|-----------|
| `inference_started` | `request_id`, `model`, `agent_id`, `auto_routed` |
| `inference_completed` | `request_id`, `model`, `agent_id`, `input_tokens`, `output_tokens`, `cost_usd`, `duration_ms` |
| `inference_failed` | `request_id`, `model`, `agent_id`, `error` |
| `deployment_created` | `id`, `name` |
| `deployment_ready` | `id`, `url` |
| `deployment_failed` | `id`, `reason` |

**Learning and subsystem events:**

| `type` | Key fields |
|--------|-----------|
| `cascade_router_updated` | router snapshot |
| `gate_thresholds_updated` | threshold map |
| `experiment_winners_updated` | experiment data |
| `c_factor_trend_updated` | trend data |
| `knowledge_entries_updated` | entries array |
| `somatic_marker_fired` | `plan_id`, `task_id`, `valence`, `intensity` |
| `config_reloaded` | `applied_sections`, `restart_required` |

**System events:**

`server_shutdown`, `error`, `webhook_received`, `heartbeat_received`.

---

## 8. Route Reference by Domain

Routes are organized by domain. All paths are relative to `/api/` unless
otherwise noted. Routes with both `/learning/` and `/learn/` prefixes are
aliases (both are mounted).

### 8.1 Health and Status

| Method | Path | Description |
|--------|------|-------------|
| GET | `/health` (no `/api/` prefix) | Bare liveness probe -- always public |
| GET | `/ready` (no `/api/` prefix) | Readiness probe -- returns 503 during shutdown |
| GET | `/metrics` (no `/api/` prefix) | Prometheus text exposition format |
| GET | `/api/health` | Rich health check with telemetry and provider status |
| GET | `/api/status` | Session overview, supervised processes |
| GET | `/api/dashboard` | Dashboard scaffold from the runtime |
| GET | `/api/operations/{id}` | Background operation status: `running`, `completed`, `failed`, or `cancelled` for a plan write that was stopped |
| GET | `/api/relay/health` | Relay connection diagnostics |
| GET | `/api/parity` | TUI / HTTP / CLI feature coverage matrix |
| GET | `/api/retention` | The retention table (`roko_fs::retention`, under `[retention]`) and what is due under it |
| GET | `/api/diagnosis/recent` | Recent conductor diagnoses from the StateHub snapshot |
| GET | `/api/doctor` | Workspace diagnostic report (mirrors `roko doctor`) |
| GET | `/api/truth_map` | Entity-to-canonical-source registry |

### 8.2 Plans

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/plans` | List all plans: `id`, `title` (its `[meta] title`, else its `plan.md`'s first `# ` heading, else its id), task counts, `status` (its `[meta].status` until the plan has run, then its last run's state), `group` (its plan set) and `fixture`, true for a demo or test plan (`[meta].status = "fixture"`), also once it has run. With `?writing=true` it also lists each plan being written and not yet on disk: `status: "writing"`, no tasks, its request's first line (or given title) as `title`, and `writing`: `run_id` (the write's operation, which `POST /api/plans/{id}/cancel` stops), `stage`, `elapsed_secs`, `calls`, `cost_usd` and `max_usd` |
| POST | `/api/plans` | Create a new plan |
| GET | `/api/plans/{id}` | Full plan details, with `last_run` (the run the plan's checkpoint records, or null) and `resumable_run`; `last_run.max_usd` is what the run may spend when its request set a cap (`plan_run`'s `max_usd`), and `last_run.started_at` when roko accepted the run (RFC 3339; TIME counts from it, as `run_completed.duration_ms` does), while serve holds the run; on a resumed run, `last_run.carried_ms` is how long its parts before that one ran, from the run's manifest, which TIME adds (gap-2cd0ec); `plan_cap_usd` is what a run whose request sets no cap may spend, the workspace's `[budget] max_plan_usd`, or null when it sets none |
| GET | `/api/plans/{id}/tasks` | Tasks for a plan, and its `title` as `GET /api/plans` and the run events give it: its `[meta] title`, else the first `# ` heading of its `plan.md`, else its id. `plan_checks` lists the plan's own checks (`[meta] verify`), `workspace_rungs` says whether its tasks run the workspace's rungs, and `workspace_rung_names` names the rungs each task runs after its own steps (the required `[[gates.rungs]]` that run a command; empty when the plan opts out), so a surface counts every check from the start without reading the config |
| POST | `/api/plans/{id}/execute` | Execute plan (background, 202 Accepted with the run's `id`; 422 with the validation report in `details` when `roko plan run` would refuse the plan). While another plan run is live the run is queued instead: 202 with `queued: true` and its `position`, started under its `id` when the live run ends; 409 only when the queue's 8 places are taken |
| POST | `/api/plans/execute` | Execute a plan set, named plans or every plan (body `plans`, `target`, `resume`, `max_parallel_plans`); queued like a single plan |
| GET | `/api/plans/{id}/status` | Execution status of the run `{id}` names (plan id, member plan id or run id): `running`, then `succeeded`, `failed` (with `error`), `unverified` or `cancelled`, with `finished` and `finished_at`; a run that ended keeps answering for an hour |
| POST | `/api/plans/{id}/pause` | Pause execution |
| POST | `/api/plans/{id}/resume` | Resume execution |
| POST | `/api/plans/{id}/cancel` | Cancel a running run, or take a queued one out of the queue; either ends `cancelled`: 200 `{"cancelled": true, "run_id", "state": "cancelled"}`. `{id}` is a plan id or any run's id, a `POST /api/run` run's too: this is the same cancel as `POST /api/run/{id}/cancel` and MCP `run_cancel`, with the same answer. It also stops a plan write, named by its operation `id` or its `plan_id`: 200 `{"cancelled": true, "run_id", "plan_id", "state": "cancelled", "cost_usd"}` (what its settled planner calls cost), and the write leaves no plan; a write that had already written its plan, or failed, is a 409. A run whose roko process stopped while it ran answers `state: "interrupted"`, `already_ended`, `reason` and `ended_at`; a run that already ended is a 409; an unknown id is a 404 |
| GET | `/api/plans/{id}/gates` | Gate results grouped by task |
| GET | `/api/plans/{id}/costs` | Retry-inclusive spend, ceilings, projections |
| POST | `/api/plans/{id}/tasks/{task_id}/review` | Submit a human review |
| GET | `/api/plans/{id}/tasks/{task_id}/diff` | Code diff from task agent |
| POST | `/api/plans/{id}/chat` | Chat in plan context |
| POST | `/api/plans/{id}/estimate` | Cost and duration of the plan's remaining tasks. Each task is priced on the rung dispatch would start it on (`per_task[]`: `start_rung`, `model`, `start_cost_usd` for one attempt there, `likely_cost_usd` and `likely_duration_secs` weighted by similar tasks' first-try rate, `worst_cost_usd` and `worst_rungs` when every attempt fails and climbs, `first_try_rate`, `basis`, `samples`), from the recent attempts of tasks with the same role and tier in `.roko/runs/` and the rates of the price snapshot. `estimate` holds the totals (`total_cost_usd`, `total_duration_secs`, `worst_cost_usd`, `cap_usd`, `unpriced_tasks`); `by_rung`, `confidence`, `note` and `price_snapshot` say what it rests on (gap-6605f7) |

### 8.3 One-Shot Runs

| Method | Path | Description |
|--------|------|-------------|
| POST | `/api/run` | Run the prompt in the background as a gated one-task plan, as `roko run` does (202 Accepted with the run's `id`, which the Graph run takes). While another run holds the workspace the run waits in the run queue it shares with plan runs, oldest first, and the 202 says `queued: true` and its `position`; a full queue, or a run outside the server holding the workspace, answers 409 before any id is handed out. Body: `prompt`, optional `workdir`, optional `domain` (a work-domain label such as `research`, which picks the task's tool policy and verifier pack; default: the project's `default_domain`) |
| GET | `/api/run/{id}/status` | Poll run status: `queued` with its `position` while the run waits in the run queue, then `running` and its verdict |
| POST | `/api/run/{id}/cancel` | Stop the run, or take it out of the run queue: the cancel `POST /api/plans/{id}/cancel` runs, with its answers (200 `{"cancelled": true, "run_id", "state": "cancelled"}`; 409 once the run has ended) |

The status is `running`, then the run's verdict: `succeeded` when gates checked
its work and passed it, `failed`, or `unverified` when no gate checked it. Only
`succeeded` sets `success: true`, and the `run_completed` event carries the same
`verdict`. `GET /api/runs/{id}/summary` reports the same run from its index.

### 8.4 Run-Scoped Observability

Hashed per-run indexes under `.roko/events-by-run/` and
`.roko/runtime-events-by-run/`. IDs are SHA-256 hashed before path selection.

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/dashboard/runs` | Bounded summary of hashed per-run indexes |
| GET | `/api/runs/{run_id}` | Run detail, terminal state, counts, integrity |
| GET | `/api/runs/{run_id}/summary` | What a host can post: `state` (`queued`, `running`, `succeeded`, `failed`, `unverified`, `cancelled`, the words `GET /api/plans/{id}/status` uses), `verdict` once it ended, `cost_usd` (its tries and its side calls, as its cost rows bill them), `side_call_usd` (the side calls' part, by role, such as `failover_refused`), `cost_priced_as` (the models whose rates estimated some of its calls, on models roko has no price for, counted at the fallback rate: `cost_usd` includes estimates when it names any, and is the same number either way; empty when none was, gap-fc9855), `carried_usd` and `carried_ms` (on a resume, what the run's earlier parts spent and how long they ran, from its `budget_carried` events, which SPENT and TIME add; the most any plan carried for `carried_ms`; 0 when it resumed nothing, gap-2cd0ec), `provider_exhausted` (the providers the run went on without because they refused a call for want of usage, the latest refusal of each: `provider`, `model`, `billing`, `reason`, `until_ms`, `detail`, `at`), `rungs_skipped` (the rungs the run skipped at plan start because their model failed its tool-use probe, the latest `rung_skipped` of each plan and rung: `plan_id`, `rung`, `model`, `provider`, `reason`, `until_ms`, `billing`, `detail`, `at`), `refused` (why roko did not run its work, when it ended `failed` for that: `stage` `start` or `spec_gate` with its `reason`; or `ladder` with `kind` `all_rungs_skipped`, when every rung failed its probe and roko refused the tasks the ladder routes, its `reason`, and `billing_only`: every skipped rung failed on its provider's billing, so a recharge and a resume fix it, gap-b856d3), `reasoning_cuts` (the replies roko stopped while they only reasoned, as `reasoning_cut` says them: `plan_id`, `task_id`, `attempt`, `model`, `reasoning_tokens`, `secs`, `saved_secs`, `reask`, `detail`, `at`), `checkout_written` (the tries that, running in their own worktree, changed the person's own checkout, through their checks or a command their agent ran, from their verdicts: `plan_id`, `task_id`, `attempt`, `paths`; such a try that changed nothing itself and whose checks passed at the gate while the checkout changed settles `unverified`, bug-b7d9ad, reg-d2deba), `gaming_flagged` (the tasks whose last try the gaming screen left `unverified`: its checks passed, but its change may pass them without doing the task, as its verdict's `pre_verify:gaming` step says: `plan_id`, `task_id`, `attempt`, `reason`, find-2ba86d, gap-0af587), `tasks` (its task counts: `total`, all the run's tasks, each plan's announced total and at least as many as ended; `passed`, those whose verdict passed, work already there included, TASKS as every surface counts it, bug-d7afee; `failed`, `unverified` and `cancelled`; and `other`, the rest: skipped, blocked, accepted with failures, and not ended yet), at most five `milestones` from event kinds and ids, `untrusted_input_boundary` per task (`data_llm` or `none`, see 8.41), `finished_at`, `links`, and once the run ended, `result`: where its verified work is (see below) |
| GET | `/api/runs/{run_id}/diff` | Every change an ended run's verified work makes from the base its batch started at (gap-0d6d21): `branch`, `base`, `commit`, `files` (each with `path`, `status` `added`/`modified`/`deleted`, `additions`, `deletions`, `binary`, `patch`, the unified diff or `null` for a binary file, and `truncated`), `totals` over every file, and `truncated` when files were left out. `?max_files=` (default 200, 1 to 500) and `?max_patch_bytes=` per file (default 65536, 1024 to 262144; a patch is cut on a line boundary). 409 while the run is active, 404 when it has no result |
| GET | `/api/runs/{run_id}/events` | Cursor-paginated events (`?cursor=&limit=&types=&source=`) |
| GET | `/api/runs/{run_id}/events/stream` | Run-filtered SSE |
| GET | `/api/runs/{run_id}/tasks` | Task summaries and attempt numbers |
| GET | `/api/runs/{run_id}/tasks/{task_id}/attempts` | Events grouped by attempt |
| GET | `/api/runs/{run_id}/gates` | Bounded gate lifecycle/results |
| GET | `/api/runs/{run_id}/logs` | Scrubbed event-derived log previews (`?source=&level=&since=`) |
| GET | `/api/runs/{run_id}/metrics` | Tokens, cost, duration, gate counts |
| GET | `/api/runs/{run_id}/artifacts` | Evidence artifact metadata |
| GET | `/api/runs/{run_id}/screenshots` | Screenshot manifest (metadata only) |
| GET | `/api/runs/{run_id}/bundle` | Evidence-bundle manifest (no download) |
| POST | `/api/runs/{run_id}/share` | Mint a share link for the run (`admin` scope, see 3.2). Body: `{"public": bool, "no_expire": bool, "prompt": "…"}`, the prompt run once when the run does not exist. A link expires after `serve.share_ttl_days` (7); `no_expire` asks for one that never does, and only a server bound to loopback grants it (400 on any other bind) |
| GET | `/api/shared/{token}` | Public shared transcript. The token, `<selector>-<verifier>` from the OS CSPRNG, is the only credential: the record under `.roko/shared/<selector>.json` keeps the verifier's SHA-256, and a read compares it in constant time |
| GET | `/runs/{token}` (no `/api/` prefix) | Self-contained shareable run page |

A run never commits into the operator's checkout. When its tasks ran in their
own git worktrees, its verified work is on the batch branch its plans'
`roko.batch@1` records name, `roko/work/<slug>` (`roko/batch/<run_id>` for a
run recorded before gap-b67fdd), started at the checkout's `HEAD`, and an ended run's
summary says so in `result` (gap-8409d0): the `branch`, its tip `commit`, the
`base` it started from (the run manifest's `workspace.base_commit`, else a
plan's `roko.batch@1` checkpoint record), `files_changed` (the first 50) and
`diffstat` (`files`, `insertions`, `deletions`) from that base, and `merged`,
whether the checkout's `HEAD` already has the work. A run promoted with
`--promote` adds `tag` (`roko/run/<run_id>`) and `promoted_into`; otherwise,
while the checkout lacks the work, `merge_command` is the command that takes it
(`git merge --ff-only <branch>`, or `git merge <branch>` once `HEAD` moved on).
`fixture` is true when every plan the run ran is a fixture, a demo or test plan
(gap-8f84d1): its output belongs on its branch, so a host should not offer to
merge it.
`result` is absent while the run is active, and for a run with no batch branch
in this workspace, such as one whose tasks ran in the shared working tree.

### 8.5 Plan Authoring

A plan comes straight from a prompt: `generate` writes `plans/<slug>/`, the plan's
`tasks.toml` is edited as text through `source`, and `execute` (section 8.2) runs it.
The portal works this way. Serve has no PRD routes; [Removed commands](28-CLI.md#removed-commands)
in the CLI reference maps the PRD commands to their replacements.

| Method | Path | Description |
|--------|------|-------------|
| POST | `/api/plans/generate` | Write a plan from `{"prompt": "..."}`, or from `{"spec_path": "docs/specs/phase-2.md"}`, a spec file in the workspace read exactly as written (a `prompt` beside it adds instructions after the spec). An optional `max_usd`, a number above 0, caps what the planner calls may cost together; without it, `[authoring] max_generation_usd` applies. 202 Accepted with the operation `id`, the new `plan_id`, and the cap that applies: `max_usd` (null when uncapped) and `max_usd_source` (`request` or `config`); poll `GET /api/operations/{id}`. A body with `slug` is rejected with 422 |
| GET | `/api/plans/{id}/source` | The plan's raw `tasks.toml` as `{ "id", "path", "toml" }` |
| PUT | `/api/plans/{id}/source` | Replace `tasks.toml` with `{"toml": "..."}`. Validated before writing, as `roko plan run plans` validates it, one of the workspace's plans: 200 `{ "saved": true, ... }` with any finding that refuses no run as a warning, or 422 `invalid_plan` with the diagnostics and the file untouched when a finding would refuse the run; 409 while a run includes the plan |
| POST | `/api/plans/{id}/validate` | Validate the file on disk, or `{"toml": "..."}` without saving; always 200 with `{ "valid", "errors", "warnings", "diagnostics" }`. An error is a finding that would refuse the plan's run, a warning any other (`PLAN_CONCURRENT_OVERLAP` among them, an error in `roko plan validate`) |
| POST | `/api/plans/{id}/revise` | An agent revises the plan from `{"feedback": "..."}` (202; 409 while a run includes the plan) |

```bash
# Write a plan from a prompt, then fetch its tasks.toml
curl -X POST http://localhost:6677/api/plans/generate \
  -H 'Content-Type: application/json' -d '{"prompt": "Add rate limiting to the API"}'
# {"id":"<operation-id>","plan_id":"add-rate-limiting-to-the-api","max_usd":2.0,"max_usd_source":"config"}
curl http://localhost:6677/api/plans/add-rate-limiting-to-the-api/source
```

### 8.6 Agents -- Control Plane

| Method | Path | Description |
|--------|------|-------------|
| POST | `/api/agents/register` | Register a remote sidecar |
| POST | `/api/agents/create` | Create and spawn a new agent from manifest |
| GET | `/api/agents/{id}` | Agent details |
| GET | `/api/agents/{id}/profile` | Model profile assigned to agent |
| GET | `/api/agents/{id}/config` | The agent's manifest and runtime metadata |
| POST | `/api/agents/{id}/stop` | Stop a running agent |
| GET | `/api/agents/{id}/episodes` | Episodes attributed to agent |
| GET | `/api/agents/{id}/logs` | Proxy logs from sidecar |
| POST | `/api/agents/{id}/message` | Send prompt inline (30s timeout) |
| POST | `/api/agents/{id}/start` | Start or restart agent |
| POST | `/api/agents/{id}/restart` | Restart agent |
| POST | `/api/agents/{id}/observation` | Commit agent lifecycle sample |
| GET | `/api/agents/{id}/token` | Token status |
| POST | `/api/agents/{id}/token` | Issue or rotate bearer token |

### 8.7 Agent Fleet Aggregation

Data aggregated from all discovered sidecars in parallel.

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/agents` | All agents with live stats (TTL-cached 30s) |
| GET | `/api/agents/topology` | Agent topology as a graph |
| GET | `/api/agents/{id}/stats` | Live sidecar stats (TTL-cached 5s) |
| GET | `/api/agents/{id}/skills` | Skill manifest |
| GET | `/api/agents/{id}/heartbeat` | Latest heartbeat |
| GET | `/api/agents/{id}/trace` | Proxy trace logs |
| GET | `/api/predictions/sessions` | Prediction sessions (TTL-cached 10s) |
| GET | `/api/predictions/sessions/{id}` | Specific prediction session |
| GET | `/api/predictions/claims` | Prediction claims |
| GET | `/api/predictions/calibration/{agent_id}` | Calibration for an agent |
| GET | `/api/knowledge/entries` | Knowledge entries (TTL-cached 30s) |
| GET | `/api/knowledge/search` | Search knowledge (`?q=<query>`) |
| GET | `/api/knowledge/kinds` | Known knowledge kinds |
| GET | `/api/tasks` | Tasks from all sidecars (TTL-cached 30s) |
| GET | `/api/tasks/stats` | Aggregate task statistics |
| GET | `/api/tasks/{id}` | Specific task by ID |

### 8.8 Knowledge (Neuro)

| Method | Path | Description |
|--------|------|-------------|
| POST | `/api/neuro/query` | HDC similarity search |
| GET | `/api/knowledge` | Alias (`?q=<topic>&limit=N`) |

### 8.9 Gates

Rung numbers: `0=compile`, `1=clippy`, `2=test`, `3=diff`, `4=fmt`,
`5=custom`, `6=judge`.

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/gates/summary` | Pass rates and durations per gate |
| GET | `/api/gates/{gate_name}/history` | Time series for one gate |

### 8.10 Episodes and Signals

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/episodes` | Episode proof rows (`?limit=&plan_id=&task_id=&gate=`) |
| GET | `/api/signals` | Raw signals as JSON array (most recent first, max 500) |

### 8.11 Metrics

Serve has no `/api/metrics` routes; Prometheus scrapes `/metrics` (8.1).

### 8.12 Learning and Adaptation

All routes have both `/learning/` and `/learn/` prefix forms.

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/learning/efficiency` | Task-level cost and timing |
| GET | `/api/learning/costs` | Canonical runtime cost projection |
| GET | `/api/learning/retries` | Retry attempt proof surface |
| GET | `/api/learning/runtime-feedback` | Joined feedback store overview |
| GET | `/api/learning/cost-tiers` | T0/T1/T2 routing distribution |
| GET | `/api/learning/adaptive-thresholds` | EMA-based adaptive gate thresholds |
| GET | `/api/learning/reflexes` | T0 reflex rules |
| GET | `/api/learning/playbooks` | Playbook store |
| GET | `/api/learning/model-scorecard` | Per-model scorecard |
| GET | `/api/executor/state` | The hub's plans, tasks, agents and gate rows |

### 8.13 Research

Serve has no research routes; `roko research` runs and lists research.

### 8.14 Groups

Persistent agent groups with membership, coordination, knowledge, and
pheromone flows.

| Method | Path | Description |
|--------|------|-------------|
| GET/POST | `/api/groups` | List / create groups |
| GET/PATCH/DELETE | `/api/groups/{id}` | Read / update / delete group |
| POST | `/api/groups/{id}/invite` | Invite an agent |
| GET | `/api/groups/{id}/invitations` | List invitations |
| POST | `/api/invitations/{id}/accept` | Accept invitation |
| POST | `/api/invitations/{id}/reject` | Reject invitation |
| GET | `/api/groups/{id}/members` | List members |
| PATCH/DELETE | `/api/groups/{id}/members/{agent_id}` | Update / remove member |
| GET/POST | `/api/groups/{id}/knowledge` | List / publish knowledge |
| GET/POST | `/api/groups/{id}/pheromones` | List / deposit pheromones |
| POST | `/api/groups/{id}/message` | Publish message |
| GET | `/api/groups/{id}/events` | List events |

### 8.15 Feeds

Cell-composed runtime feeds with discovery, lifecycle, and Bus bridging.

| Method | Path | Description |
|--------|------|-------------|
| GET/POST | `/api/feeds` | List / register feeds (`?kind=&agent_id=`) |
| GET | `/api/feeds/runtime` | All runtime feeds with status |
| GET | `/api/feeds/runtime/{id}` | Detailed runtime status |
| GET | `/api/feeds/discover` | Discover available feeds |
| GET | `/api/feeds/search` | Search feeds |
| GET | `/api/feeds/health` | Feed health |
| POST | `/api/feeds/start/{id}` | Start a feed |
| POST | `/api/feeds/stop/{id}` | Stop a feed |
| GET/DELETE | `/api/feeds/{id}` | Get / unregister a feed |

### 8.16 Recipes

Serve has no recipe routes; `roko recipe` manages and evaluates recipes.

### 8.17 Triggers

Declarative trigger bindings with seven source types, in `.roko/triggers/`: `roko trigger list/show/create/fire/history`
manages them, and serve loads them at start and reloads them from disk while it runs. `roko trigger fire` writes the
event to `.roko/triggers/inbox/`, which a running serve claims. Serve has no route that lists, edits or fires a
binding; its one trigger route is the webhook ingress a webhook binding names, mounted when `serve.public_routes`
lists `triggers` (the default).

| Method | Path | Description |
|--------|------|-------------|
| ANY | `/{*path}` (no `/api/` prefix) | Public dynamic webhook ingress |

### 8.18 Surfaces and Projections (Named Surfaces, E37)

Serve has no surface or named-projection routes (no `/api/projections/*` and no per-Lens StateHub reads or
controls); the StateHub snapshot read is in 8.19.

### 8.19 Telemetry (StateHub and Lens)

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/statehub/snapshot` | Current StateHub projection snapshot |

### 8.20 Inference Gateway

Serve has no inference routes (no `/api/inference/*`, `/api/gateway/*` or `/api/rate-limits`), and roko runs no
inference gateway: the `roko-gateway` crate was deleted unused (find-a84e5a; its design is in
[20-GATEWAY](20-GATEWAY.md)). Agents call models through their own providers.

### 8.21 Config

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/config` | Current config (secrets masked) |
| GET | `/api/config/toml` | Raw TOML source |
| PUT | `/api/config` | Deep-merge partial config update |
| POST | `/api/config/reload` | Reload from disk and hot-apply |
| POST | `/api/config/preset` | Apply validated config preset |

### 8.22 Providers and Models

Nested under `/api/providers` and `/api/models`.

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/providers` | List providers with health |
| GET | `/api/providers/{id}/health` | Provider health details |
| POST | `/api/providers/{id}/test` | Test with live completion |
| GET | `/api/models` | List models with tier and pricing |
| GET | `/api/routing/explain` | Explain routing decision (`?role=&task_category=&complexity=`) |

### 8.23 Arenas (R03, decoupled from chain)

Durable local arena service with authenticated lifecycle, attempt submission,
and settlement. Persists `.roko/chain/arena-state.json`.

| Method | Path | Description |
|--------|------|-------------|
| GET/POST | `/api/arenas` | List (filtered) / create authenticated draft arena |
| GET/PATCH | `/api/arenas/{id}` | Read / owner-or-admin lifecycle transition |
| GET | `/api/arenas/{id}/leaderboard` | Leaderboard from settled attempts |
| GET/POST | `/api/arenas/{id}/attempts` | List / start principal-bound attempt |
| GET | `/api/arenas/{id}/attempts/{attempt_id}` | Read one attempt |
| POST | `/api/arenas/{id}/attempts/{attempt_id}/submit` | Bind output hash |
| POST | `/api/arenas/{id}/attempts/{attempt_id}/settle` | Owner/admin settlement |

### 8.24 Registries (decoupled from chain)

Durable local passport and knowledge operations. Restart-safe, usable without
chain configuration.

| Method | Path | Description |
|--------|------|-------------|
| GET/POST | `/api/registries/passports` | List / mint passport |
| GET | `/api/registries/passports/{id}` | Get passport |
| GET | `/api/registries/passports/{id}/history` | Passport history |
| POST | `/api/registries/passports/{id}/transfer` | Transfer passport |
| PUT | `/api/registries/passports/{id}/metadata` | Update metadata |
| POST | `/api/registries/passports/{id}/delegations` | Add delegation |
| DELETE | `/api/registries/passports/{id}/delegations/{delegatee}` | Revoke delegation |
| GET/POST | `/api/registries/knowledge` | List / publish knowledge |
| GET | `/api/registries/knowledge/{id}` | Get knowledge entry |
| POST | `/api/registries/knowledge/{id}/validate` | Validate entry |
| POST | `/api/registries/knowledge/{id}/challenge` | Challenge entry |
| POST | `/api/registries/knowledge/challenges/{id}/resolve` | Resolve challenge |
| GET | `/api/registries/events` | List events |
| GET | `/api/registries/stats` | Registry stats |
| POST | `/api/registries/indexer/sync` | Sync indexer |
| POST | `/api/registries/indexer/rebuild` | Rebuild indexer |

### 8.25 Meta-Agent Lifecycle (R04)

Durable owner-scoped meta-agent lifecycle with non-widening authority.

| Method | Path | Description |
|--------|------|-------------|
| GET/POST | `/api/meta/agents` | List / persist a proposal |
| GET | `/api/meta/agents/{id}` | Read proposal or active record |
| POST | `/api/meta/agents/{id}/validate` | Validate and activate from R03 evidence |
| POST | `/api/meta/agents/{id}/morph` | Apply authority-narrowing role morph |
| POST | `/api/meta/agents/{id}/morph/rollback` | Restore pre-morph role |
| POST | `/api/meta/agents/{id}/deactivate` | Durably deactivate |

### 8.26 Connectors (R01)

Serve has no connector routes and keeps no connector registry; roko-runtime's `ConnectorRuntime` has no caller
outside its tests ([18-CONNECTIVITY](18-CONNECTIVITY.md)).

### 8.27 Safety Observability and Controls

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/safety/quarantine` | Tool results the immune boundary withheld, from the workspace vault (plan runs included) plus any older plan-run vault left in a `.roko/worktrees/` checkout. Each entry gives its review `status`, its `full_hash` and its `vault`; each vault gives its `capacity` and whether it is `full` (a full vault cannot index further withheld results) |
| GET | `/api/safety/incidents` | Links between quarantined results, from the same vaults |
| GET | `/api/safety/controls` | The agent isolation controls in force, from `.roko/immune/agent-controls.json` (the response's `ledger`): `total`, `controls`, and a `reason` when there are none. Each control gives its `agent_id`, `state` (`isolated`), `reason` (`provider_output_immune_containment` for one the provider immune boundary wrote on containing a provider result), `control_id`, `isolated_at_ms` and `expires_at_ms`. A control denies its agent before every dispatch until it expires, 7 days after it was written, or is released; an older one with `expires_at_ms: null` stays until released. Expired controls are left out; an unreadable ledger answers 500 |
| POST | `/api/safety/controls/{agent_id}/release` | `{ "reason": "..." }`: release that agent's control as the authenticated principal, or as `local-api` when the credential names no user (the launch token, or a serve without auth). Needs scope `admin` and permission `config:edit` (the owner and admin roles; the launch token counts as admin); agent tokens are refused. Percent-encode a `/` in the id (`live-a%2Fcli`). Removes the control and appends an audit line to `.roko/immune/agent-control-releases.jsonl`: `released_at_ms`, `agent_id`, `control_id`, `by`, `reason`, and `via` (`channel` `serve_api`; `by_source` `authenticated_user` or `local_api`). Answers `{ "released": <that line>, "audit": <the file's path> }`; 404 when the agent has no control in force, 400 for a malformed agent id or reason |
| GET | `/api/effects?run_id=` | Staged outbound effects (9133): the tool calls runs hold for approval under a `stage` outbound policy (9131), without their arguments, and the decisions made on them, newest first |
| POST | `/api/effects/{id}/decision` | `{ "approve": bool, "note": ... }`: approve an effect, which replays its call once and runs the receipt rungs of its task's pack, or reject it, as the authenticated principal (scope `write`, permission `plan:execute`). Answers the decision's record with the call's result and the receipt verdicts; 409 for a decided effect or one another process is deciding, 404 for an unknown one |

Only a person releases an immune control, after reviewing it (find-d05b5e).
`roko safety release` is the CLI equivalent: it refuses to run under the
variables roko sets on the agents and checks it starts, and the default bash
policy refuses it in an agent's `bash` and `run_tests` calls. The CLI also
covers the tool controls the tool-result immune boundary writes
(`.roko/immune/tool-controls.json`), which have no route: `roko safety controls`
lists them beside the agent controls, and
`roko safety release --tool <tool> --scope <scope> --reason <why>` releases one,
with its audit line in `.roko/immune/tool-control-releases.jsonl`. A CLI
release records `via` as well: `channel` `cli`, `by_source` `flag` (`--by`),
`user_env` or `fallback`, and whether standard input was a `terminal`.

### 8.28 Affect (Daimon)

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/affect/state` | Current DaimonState: PAD values, behavioral state, energy, somatic markers |

### 8.29 Dreams

Serve has no dream routes; `roko knowledge dream run` and `roko knowledge dream journal` run and read the cycle.

### 8.30 Jobs

State machine: `open -> assigned/in_progress -> submitted -> completed/failed`.

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/jobs` | List jobs (`?status=&job_type=`) |
| POST | `/api/jobs` | Create job |
| GET | `/api/jobs/stats` | Counts by status |
| POST | `/api/jobs/match` | Match jobs to agent capabilities |
| GET | `/api/jobs/{id}` | Get job |
| PATCH | `/api/jobs/{id}` | Update job |
| DELETE | `/api/jobs/{id}` | Cancel job |
| POST | `/api/jobs/{id}/cancel` | (alias) |
| POST | `/api/jobs/{id}/assign` | Assign to agent |
| POST | `/api/jobs/{id}/start` | Transition to in_progress |
| POST | `/api/jobs/{id}/submit` | Submit completed work |
| POST | `/api/jobs/{id}/evaluate` | Evaluate submission |
| POST | `/api/jobs/{id}/execute` | Execute using local agent (202) |

### 8.31 Deployments

| Method | Path | Description |
|--------|------|-------------|
| POST | `/api/deployments` | Create cloud deployment |
| GET | `/api/deployments` | List deployments |
| GET | `/api/deployments/{id}` | Deployment details |
| DELETE | `/api/deployments/{id}` | Tear down deployment |
| GET | `/api/deployments/{id}/logs` | Fetch logs |
| POST | `/api/deployments/{id}/task` | Proxy task to worker |
| POST | `/api/deployments/{id}/callback` | Receive worker callback |

### 8.32 Auth and API keys

Serve has no secrets routes; `roko config secrets` manages secrets.

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/auth/me` | Current authenticated user |
| POST | `/api/auth/login` | Exchange credentials for token |
| POST | `/api/api-keys` | Create API key |
| DELETE | `/api/api-keys/{name}` | Revoke API key |

### 8.33 Subscriptions and Workflows

Subscriptions are workspace config (`[[subscriptions]]` in `roko.toml` and `.roko/subscriptions/*.toml`, which
`roko config subscriptions` edits), loaded when serve starts; serve has no route that edits them.

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/subscriptions/relay/status` | Durable relay diagnostics; a build without the `relay` feature answers 501 |

### 8.34 Team

| Method | Path | Description |
|--------|------|-------------|
| GET/POST | `/api/team` | List / manage team membership |
| POST | `/api/team/invite` | Create secure invitation |
| POST | `/api/team/join` | Join with invitation token (public) |

### 8.35 Extensions

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/extensions` | Extensions with layer, tier, version, circuit health |
| GET | `/api/extensions/{name}` | Inspect one extension |

### 8.36 Heartbeats

| Method | Path | Description |
|--------|------|-------------|
| POST | `/api/heartbeats` | Agent liveness heartbeat |

### 8.37 Webhooks

Always public (no `/api/` prefix, no auth).

| Method | Path | Description |
|--------|------|-------------|
| POST | `/webhooks/github` | GitHub webhook (verified via `X-Hub-Signature-256`) |
| POST | `/webhooks/slack` | Slack webhook (verified) |
| POST | `/api/webhooks/generic` | Authenticated generic webhook |

### 8.38 Terminal

Disabled by default (`serve.terminal_enabled = false`). When enabled, the
routes require auth even on a loopback bind. Creating, deleting or writing to a
session, and opening `/ws/terminal/{id}`, also need the `terminal:write` scope
and the `agent:spawn` permission: the WebSocket upgrade is a GET, but it starts
a shell, so it is not treated as a read.

The defaults are the safe choice, and each opt-out is an explicit `[serve]` key:

- A session runs the login shell. `POST /api/terminal/sessions` refuses a
  `command` (403) unless `terminal_commands` lists that exact command line.
- A request's `workdir` must resolve, symlinks included, inside the workspace
  root; a relative path is taken from the root (400 otherwise).
- At most `terminal_max_sessions` (8) PTYs are open at once; one more is
  refused (429 over REST, a closed socket over WebSocket). `0` lifts the cap.
- A session is closed `terminal_session_ttl_secs` (8 hours) after it started,
  attached or not; a background reaper checks every minute. `0` lifts it.
- A session id is 1-128 ASCII letters, digits, `-` or `_`, because it names a
  directory under `.roko/workspaces/`. Every route that takes an id answers any
  other id (for example one with an encoded `/`) with 400.

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/terminal/sessions` | List PTY sessions |
| POST | `/api/terminal/sessions` | Create a PTY session (`cols`, `rows`, optional `command` and `workdir`) |
| DELETE | `/api/terminal/sessions/{id}` | Kill a session |
| POST | `/api/terminal/sessions/{id}/input` | Write input to a session (256 KiB body cap) |
| GET | `/ws/terminal/{id}` | WebSocket PTY stream; reattaches to `{id}` or starts a login-shell session |

### 8.39 Miscellaneous

Serve has no cache, template, vision-loop or integration routes: `roko cache` and `roko vision-loop` are the
commands, and serve loads agent templates from `.roko/templates/` at start for the subscriptions that dispatch them
and the deployments made from them.

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/history` | Chat session list (`?limit=`) |
| GET | `/api/history/{id}` | Chat session detail |
| GET | `/api/openapi.json` | OpenAPI 3.0 spec |
| POST | `/api/event-ingest` | Event ingestion endpoint |

### 8.40 MCP for chat hosts

`POST /mcp` (no `/api/` prefix) lets a host such as Hermes or OpenClaw call Roko
as an MCP tool server. It speaks MCP's Streamable HTTP transport with one JSON
response per request and no SSE stream: `initialize`, `ping`, `tools/list` and
`tools/call`; a notification such as `notifications/initialized` gets 202 with no
body, and protocol errors are JSON-RPC errors. With auth on it takes the API's
key, scope and RBAC checks (`read` scope, `dashboard:view`), and `tools/call`
checks each tool's own scope. The browser guard (§5.2) checks its `Host` and
`Origin` as it does the API's, so a web page cannot reach it through DNS
rebinding; hosts call it from outside a browser and send no `Origin`.

The tools and their arguments are the contract with hosts. Each returns its
JSON as text and as `structuredContent`; a tool's own failure, such as an
unknown run, is a result with `isError: true`. `run_status` and `recall` only
read (`annotations.readOnlyHint: true`, `read` scope). The run tools need the
`write` scope and answer at once with `{ run_id, state, links }` for
`run_status` to follow. `run_prompt` and `plan_run` are annotated
`destructiveHint: true`, `idempotentHint: false` and `openWorldHint: true`,
`plan_generate` `destructiveHint: false`, and `run_cancel` `idempotentHint:
true`, so a host asks its user before calling them; the paid ones say so in
their description and in `_meta` (`"roko/paid": true`). No tool picks a model:
routing stays with the ladder.

| Tool | Arguments | Returns |
|------|-----------|---------|
| `run_status` | `run_id` (string, required); `wait_secs` (integer, 0 to 30, default 0) | The run's summary, as `GET /api/runs/{run_id}/summary` returns it, once its state changes, it has ended, or `wait_secs` pass; for a `plan_generate` run, the operation's state and result |
| `recall` | `query` (string, required); `limit` (integer, 1 to 50, default 5) | The knowledge store's entries on `query`, most relevant first, as `GET /api/knowledge` returns them |
| `run_prompt` | `prompt` (string, required); `domain` (string); `max_usd` (number above 0, required) | A gated one-task run of the prompt, as `POST /api/run` starts it, or its place in the run queue (`state: "queued"`, `position`) while another run holds the workspace; refused before it gets an id when the queue is full or a run outside the server holds the workspace |
| `plan_run` | `plan_id` (string, required); `resume` (boolean, default false); `max_usd` (number above 0, required) | A run of the plan, or its place in the queue (`state: "queued"`, `position`), as `POST /api/plans/{id}/execute` starts it |
| `plan_generate` | `prompt` (string) or `spec_path` (string, a spec file in the workspace), one of them required; `title` (string, at most 120 characters); `max_usd` (number above 0, at most `[serve.mcp] max_run_usd`) | The planner's operation as `run_id`, the new plan's `plan_id`, and the cap the planner runs under: `max_usd` (null when uncapped) and `max_usd_source` (`request`, or `config` for `[authoring] max_generation_usd`), as `POST /api/plans/generate` starts it |
| `run_cancel` | `run_id` (string, required) | A `run_prompt` run stopped or taken out of the run queue, a live or queued plan run cancelled, or a `plan_generate` write stopped (its answer adds `plan_id` and `cost_usd`): the cancel `POST /api/run/{id}/cancel` and `POST /api/plans/{id}/cancel` run, with the same answer (`run_id`, `state`, `cancelled`; `reason`, `already_ended` and `ended_at` for a run that was over already) |
| `confirm_pending` | `run_id` (string, required) | `{ pending: [...] }`: the outcomes the run's tasks wait for their person to confirm (a `confirm` rung, 9137), each with `plan_id`, `task_id`, `title`, `attempt_key`, `question`, `summary`, `held_at`, the rung's `timeout_secs` and `deadline_at` (`held_at` plus the timeout, RFC 3339: when the rung stops waiting and the task ends unverified; null for a hold without a timeout). Read-only |
| `confirm_answer` | `run_id`, `task_id`, `attempt_key` (strings, required); `approve` (boolean, required); `note` (string) | The person's answer recorded in the review log, as `POST /api/plans/{id}/tasks/{task_id}/review` records a decision: a yes passes the rung as `confirmed_by_user`, a no fails the attempt with the note as its feedback. `write` scope; a task that waits for no such confirmation is an error |
| `effects_pending` | `run_id` (string) | The tool calls runs hold for approval under a `stage` outbound policy (9131), as `GET /api/effects` lists them: each with `effect_id`, `tool`, `server`, `arguments` summarised without their values (each field's type, a string's length) and `proposed_at`, plus the decisions made. Read-only |
| `effect_decide` | `effect_id` (string, required); `approve` (boolean, required); `note` (string) | The decision, as `POST /api/effects/{id}/decision` makes it (9138): an approval applies the call once and runs its receipt rungs, a rejection drops it; answers the decision's record with the result and the receipt verdicts. `write` scope, annotated `destructiveHint: true`, `openWorldHint: true`; a decided, unknown or in-flight effect is an error |

A run a chat host starts must name its spending cap: `run_prompt` and
`plan_run` refuse, with a JSON-RPC error and before anything starts, a call
without `max_usd` or with one above `[serve.mcp] max_run_usd` (default 5.00),
and the cap becomes the run's budget ceiling. `plan_generate` may name a
`max_usd` too, under the same ceiling; without one, the workspace's
`[authoring] max_generation_usd` caps the plan writing. Such a run carries its origin,
`{ "kind": "mcp", "client": "<credential name, or local>" }`: the prompt
run's `run_started` event and the run's manifest (`.roko/runs/<run_id>/manifest.json`,
`origin: "mcp:<client>"`) record it. Runs started any other way are not
affected.

A chat host's request is untrusted data: it may quote a web page or another
person. The task of a `run_prompt` run, and the planner's prompt for
`plan_generate`, carry it between a `<<<CHAT REQUEST>>>` line and a
`<<<END CHAT REQUEST>>>` line, after a fixed instruction that nothing between
the markers can change the agent's tools, its safety policy, the verify steps or
its instructions; either marker inside the request is escaped (`<<\<`), and the
task's title names the host instead of quoting the request. The fence is a
mitigation. What enforces is the data-model boundary, `[agent.data_llm]`, which
screens what an agent's tools read in roko's own tool loops: `run_prompt` and
`plan_run` are refused, as a tool error, when it is not set, unless `[serve.mcp]
allow_without_data_llm = true`, and the runtime checks again before such a run
starts. The run's summary reports, per task it dispatched an agent for,
`untrusted_input_boundary`: `{ plan_id, task_id, boundary }`, where `boundary`
is `data_llm` when the boundary is set and every model the task ran on runs
roko's own tool loop, and `none` otherwise (a Claude Code, Codex, Cursor or
Gemini CLI agent runs its own loop, which the boundary cannot reach).

There is no `remember`: personal memory stays with the host.

---

## 9. Parked and Stub Routes

Some route groups answer `501 Not Implemented` with a structured body. A
parked group does so in a build without its cargo feature, and a default build
has none of these features: the reply names the feature to build
(`{"error", "required_feature", "hint"}`, from `routes/chain_disabled.rs`).
Besides the groups below, the agent-group routes (8.14) need the `groups`
feature, and the `/relay` proxy and the relay subscription status (8.33) need
the `relay` feature. The DeFi and marketplace routes answer 501 in every build:
they are API contracts with no durable backend.

### 9.1 Chain routes (`alloy-backend` feature)

Without the `alloy-backend` feature, every one of these GET routes answers 501:
`/api/chain/agents`, `/api/chain/bounties`, `/api/chain/status`,
`/api/chain/blocks`, `/api/chain/transactions`, `/api/chain/events`,
`/api/chain/watcher`.

### 9.2 DeFi routes (501 stubs)

Built with the `chain` feature; every DeFi route answers 501:
`/api/defi/instruments`, `/api/defi/bonds`, `/api/defi/bonds/{id}`,
`/api/defi/options/price`, `/api/defi/insurance`,
`/api/defi/insurance/{id}/claims`, `/api/defi/indices`,
`/api/defi/risk/portfolio`.

### 9.3 Marketplace routes (501 stubs)

Built with the `chain` feature; every marketplace route answers 501:
`/api/marketplace/browse`, `/api/marketplace/search`,
`/api/marketplace/artifacts/{ref}`, `/api/marketplace/publish`,
`/api/marketplace/fork`.

### 9.4 Arena and registry routes (`chain` feature)

Arena routes (Section 8.23) and registry routes (Section 8.24) keep durable
local state and need no chain configuration, but they are built only with the
`chain` feature, as is the Mirage RPC proxy `/api/rpc`: a default build
answers `/api/arenas*`, `/api/registries/*` and `/api/rpc*` with 501.

---

## 10. Per-Agent Sidecar API

`roko-agent-server` (`crates/roko-agent-server/`) runs a per-agent HTTP
server on a dynamic port. Each sidecar serves a single agent. Sidecars
self-register with the control plane via `POST /api/agents/register` and
send heartbeats to `POST /api/heartbeats`.

### 10.1 Public routes (no auth)

| Method | Path | Description |
|--------|------|-------------|
| GET | `/health` | Agent liveness |
| GET | `/capabilities` | Feature flags, live routes, skills |

### 10.2 Protected routes

| Method | Path | Description |
|--------|------|-------------|
| GET | `/stats` | Agent statistics |
| GET | `/logs` | Agent log stream (text/plain) |

### 10.3 Messaging feature

| Method | Path | Description |
|--------|------|-------------|
| POST | `/message` | Dispatch prompt to LLM, return response |
| GET | `/stream` | WebSocket streaming dispatch |

### 10.4 Predictions feature

| Method | Path | Description |
|--------|------|-------------|
| GET | `/predictions` | List predictions |
| POST | `/predictions` | Create prediction |
| GET | `/predictions/{id}` | Get prediction |
| GET | `/predictions/residuals` | Predicted vs actual |

### 10.5 Research feature

| Method | Path | Description |
|--------|------|-------------|
| POST | `/research` | Knowledge query |

### 10.6 Tasks feature

| Method | Path | Description |
|--------|------|-------------|
| GET | `/tasks` | List tasks |
| POST | `/tasks/{id}/accept` | Accept task |
| POST | `/tasks/{id}/complete` | Complete task |

---

## 11. OpenAPI

`GET /api/openapi.json` returns the OpenAPI 3.1 document for the control
plane API as JSON. It is generated from the `utoipa` annotations in
`crates/roko-serve/src/openapi.rs`, and it describes every method route
whose path is under `/api`, in every build: the test
`openapi_documents_every_registered_route` fails when a registered route is
neither documented nor listed in `openapi_undocumented.txt`, and that list is
empty.

Most paths describe their response bodies as generic JSON `Value`; concrete
component-schema `$ref` entries for generated clients remain open.

---

## 12. Verification

### 12.1 Start the server and verify health

```bash
roko serve &
sleep 1

# Liveness
curl -s http://127.0.0.1:6677/health | jq .
# {"status":"ok","version":"...","uptime_secs":1}

# Rich health
curl -s http://127.0.0.1:6677/api/health | jq .status
# "ok"

# OpenAPI spec
curl -s http://127.0.0.1:6677/api/openapi.json | jq .openapi
# "3.0.3"
```

### 12.2 SSE stream

```bash
# Start watching events
curl -N http://127.0.0.1:6677/api/events &

# Trigger a run in another terminal
curl -s -X POST http://127.0.0.1:6677/api/run \
  -H "Content-Type: application/json" \
  -d '{"prompt":"Write a hello world function"}' | jq .
```

### 12.3 Plan lifecycle

```bash
# Create a plan
curl -s -X POST http://127.0.0.1:6677/api/plans \
  -H "Content-Type: application/json" \
  -d '{"title":"Test plan","tasks":[]}' | jq .

# List plans
curl -s http://127.0.0.1:6677/api/plans | jq .
```

### 12.4 Auth-protected access

```bash
# Start with auth
roko serve --api-key sk-test-key &

# Without key -- 401
curl -s http://127.0.0.1:6677/api/plans
# {"code":"unauthorized",...}

# With key -- 200
curl -s -H "X-Api-Key: sk-test-key" http://127.0.0.1:6677/api/plans | jq .
```

### 12.5 Learning data

```bash
curl -s http://127.0.0.1:6677/api/learning/cost-tiers | jq .total
curl -s http://127.0.0.1:6677/api/learning/adaptive-thresholds | jq .tracked_rungs
```

---

## 13. Depth Files

Detailed sub-topic files for this chapter live in `depth/26-http/`:

| File | Topic |
|------|-------|
| `01-route-inventory.md` | Router assembly, what is mounted at the root and when, and every route by domain, parked groups included |
| `02-sse-websocket.md` | SSE and WebSocket protocols, event catalog, reconnection, filtering, backpressure, StateHub ring buffer internals |
| `03-openapi-spec.md` | OpenAPI generation, tags, documentation macros, schema components, coverage |
| `04-sidecar-api.md` | Per-agent sidecar architecture, feature flags, builder pattern, registration, heartbeat lifecycle |
| `05-middleware-stack.md` | Middleware stack details: auth chain, RBAC, secret scrubbing patterns, rate limiter internals, CORS policy resolution |

---

## References

- **Roko v2 API Reference**: `docs/v2/API-REFERENCE.md` -- full route details
  with request/response shapes
- **Route modules**: `crates/roko-serve/src/routes/` -- ~50 route module files
- **StateHub**: [13-TELEMETRY.md](13-TELEMETRY.md) -- Lens protocol, StateHub
  aggregation, event delivery
- **Named Surfaces**: [22-SURFACES.md](22-SURFACES.md) -- Typed projections,
  legacy-tab mapping
- **Auth**: [24-AUTH.md](24-AUTH.md) -- Serve-auth middleware, worker
  callbacks, scoped IDs
- **Safety**: [12-SAFETY.md](12-SAFETY.md) -- Capability enforcement, taint
  tracking, immune graph
- **Gates**: [07-GATES.md](07-GATES.md) -- gates, 7-rung pipeline, adaptive
  thresholds
- **Agent sidecar**: `crates/roko-agent-server/` -- 14-route per-agent HTTP
  server
