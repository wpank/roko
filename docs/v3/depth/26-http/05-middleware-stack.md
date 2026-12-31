# 26.05 -- Middleware Stack

> Depth file for [26-HTTP-API.md](../../26-HTTP-API.md).

---

## Layer Order

Axum middleware layers execute in reverse declaration order. The `build_router()`
function in `mod.rs` stacks them so the outermost layer runs first on inbound
requests, and `build_server_router()` in `lib.rs` puts the security headers
around all of it:

```
Inbound request
  |
  v
[1] Security Headers        -- browser::security_headers (every answer)
  |
  v
[2] CORS                    -- tower_http CorsLayer
  |
  v
[3] Tracing                 -- tower_http TraceLayer
  |
  v
[4] Per-Caller Rate Limit   -- keyed_rate_limit_middleware (30 req/s per key)
  |
  v
[5] Global Rate Limit       -- rate_limit_middleware (100 req/s total)
  |
  v
[6] Body Size Limit         -- DefaultBodyLimit (4 MiB)
  |
  v
[7] Browser Guard           -- browser::guard (Host and Origin; auth on or off)
  |
  v
[8] Secret Scrubbing        -- scrub_secrets (response filter)
  |
  v
[9] API Key Authentication  -- require_api_key (when auth enabled)
  |
  v
[10] Scope Enforcement       -- require_scope (when auth enabled)
  |
  v
[11] RBAC Permission Check   -- require_route_permission (when auth enabled)
  |
  v
[12] Per-Route Rate Limits   -- keyed_rate_limit_middleware (specific routes)
  |
  v
  Handler
```

## Rate Limiting

### Global Backstop

A single shared token bucket (`GlobalRateLimiter`) caps total throughput:

```rust
pub(crate) const DEFAULT_GLOBAL_RATE_PER_SEC: u32 = 100;
```

Exceeding the bucket returns 429 with a `Retry-After` header (in seconds,
minimum 1).

### Per-Caller Keyed Limit

A keyed rate limiter (`KeyedRateLimiter`) bounds each caller independently.
The key is resolved in priority order:

1. `X-Api-Key` header -- hashed with SHA-256 via `hash_api_key()`
2. `Authorization: Bearer` token -- hashed with SHA-256
3. `X-Forwarded-For` / `X-Real-Ip` header -- leftmost IP
4. `ConnectInfo<SocketAddr>` -- connected peer address
5. `"anon"` -- fallback constant

```rust
pub(crate) const DEFAULT_PER_KEY_RATE_PER_SEC: u32 = 30;
```

Raw API keys are never stored or logged; only their SHA-256 hashes are used
for rate-limit keying.

### Per-Route Rate Limits

Expensive route groups have additional keyed limits:

| Route Group | Rate | Burst | Limiter |
|---|---|---|---|
| Terminal (`terminal::routes()`: the session routes and `/ws/terminal/{id}`) | 2/min | 3 | `terminal_create_limiter` |
| One-shot runs (`run::routes()`: `POST /api/run`, `GET /api/run/{id}/status`, `POST /api/run/{id}/cancel`, `POST /api/surface-events`) | 30/min | 10 | `run_limiter` |
| Agent control (`agents::routes()`: `/api/agents/register`, `/api/agents/create`, and `/api/agents/{id}` with its `profile`, `config`, `start`, `stop`, `restart`, `episodes`, `logs`, `message`, `observation` and `token` routes) | 5/min | 5 | `agent_reg_limiter` |

These are applied via `axum::middleware::from_fn_with_state` on specific
route merges:

```rust
.merge(run::routes().layer(axum::middleware::from_fn_with_state(
    run_limiter,
    keyed_rate_limit_middleware,
)))
```

The run and agent limiters sit inside the `/api` guards, as layer [10] above. The
terminal's limiter wraps the terminal router's guards, so it runs before
authentication.

### Rate Limit Responses

All rate limit responses share the same format:

```json
{
  "code": "rate_limited",
  "message": "per-caller rate limit exceeded"
}
```

Status: 429 Too Many Requests, with `Retry-After: <seconds>` header.

## Authentication

### Credential Sources

The `require_api_key` middleware accepts six credential sources in order:

1. `X-Roko-Worker-Token` -- deployment worker callbacks only
2. `X-Api-Key` header -- direct API key
3. `Authorization: Bearer roko_agent_*` -- named agent tokens
4. `Authorization: Bearer roko_relay_*` -- relay delegation tokens
5. `Authorization: Bearer <key>` -- matched against API key registry
6. `Authorization: Bearer <jwt>` -- Privy JWT verification via JWKS

### API Key Matching

Named API keys are stored as SHA-256 hashes with support for key rotation:

```rust
enum ApiKeyMatchResult<'a> {
    Valid(&'a ApiKeyEntry),      // Active key matched
    Expired(&'a ApiKeyEntry),    // Key past expires_at
    GracePeriod(&'a ApiKeyEntry),// Previous hash within 5-min grace
    NotFound,                    // No match
}
```

Expired keys return 401 with `X-Key-Expired: true` so clients can distinguish
rotation-needed from wrong-key errors.

### Auth Methods

On success, an `AuthContext` is injected into request extensions:

```rust
pub struct AuthContext {
    pub method: AuthMethod,  // ApiKey | Jwt | Bearer | WorkerToken
    pub scope: String,       // "admin", "read", "write", "agent:write", etc.
    pub user_id: Option<String>,
}
```

The `X-Auth-Method` response header is set for client introspection.

## Scope Enforcement

The `require_scope` middleware checks the scope of the request's row in
`ROUTE_GUARDS` (`routes/route_guard.rs`), the one table both authorization layers
read. A row names the methods and path pattern it covers, the scope a key or
session needs and the RBAC permission the caller's role needs; the first row that
matches the path the client sent wins (the guards read axum's `OriginalUri`,
since the nested `/api` router's middleware sees the path with `/api` stripped).

| Scope | Route Pattern |
|---|---|
| `read` | Every GET/HEAD/OPTIONS except `GET /ws/terminal/*` |
| `write` | Most mutation endpoints |
| `admin` | Keys and tokens (`/api/api-keys`, `/api/agent-tokens`, `/api/relay-tokens`), `/api/config`, `/api/registries`, `/api/safety`, the loop audit's canary and fault routes, the showcase's loop and admin routes, minting a share link |
| `agent:write` | Agent registration and control, event ingest, the relay |
| `plan:write` | Plan creation and execution |
| `terminal:write` | PTY terminal sessions |

Scopes plugins declare for their webhook routes are registered at startup via
`register_extension_route_scopes()` and read only for a path no row matches. A
mutating route with no row falls to `UNCLASSIFIED`: `write:unclassified` (acting as
`write`) and `config:edit`, so it fails closed. The tests walk every route of
`tools/http_route_inventory.snapshot.json`: none may fall to `UNCLASSIFIED`, and
`route_guard.snapshot` lists what each one needs.

## RBAC Permission Enforcement

The typed RBAC layer (`require_route_permission` in `rbac_middleware.rs`) checks
the permission of the same `ROUTE_GUARDS` row against the caller's role. This runs
after credential and scope checks:

```rust
pub(crate) const ROUTE_GUARDS: &[RouteGuard] = &[
    reads("/api/auth/audit/**", Some(SecretsRead)),
    // ... the other read exceptions, then every other read: `read`, no permission
    reads("/**", None),
    writes("/api/api-keys/**", "admin", ApiKeyCreate),
    writes("/api/agents/*/stop", "agent:write", AgentStop),
    writes("/api/agents/**", "agent:write", AgentSpawn),
    writes("/api/plans/*/execute", "plan:write", PlanExecute),
    writes("/api/plans/**", "plan:write", PlanCreate),
    // ... more rows
];
```

JWT callers resolve their role from the persisted team membership registry, not
from claims. Agent and worker credentials bypass the RBAC hierarchy.

Denied requests return 403:

```json
{
  "error": "forbidden",
  "permission": "plan_create",
  "role": "viewer"
}
```

All denials are logged and appended to the auth audit log.

## CORS

The `cors_layer()` function builds a `tower_http::cors::CorsLayer`:

```rust
pub(crate) struct CorsPolicy {
    pub origins: Vec<String>,     // Explicit allowed origins
    pub unsafe_public: bool,      // Allow any origin (dev only)
    pub auth_enabled: bool,       // Include auth headers in CORS
}
```

When `unsafe_public_cors = true`, a one-time warning is logged:

> "unsafe_public_cors is enabled -- ANY origin may call the API"

Allowed methods: GET, POST, PUT, PATCH, DELETE, OPTIONS.
Allowed headers: Content-Type, Authorization, X-Api-Key, Accept.

## Browser Guard

`browser::guard` (`routes/browser.rs`) sits outermost on the `/api` router, `/mcp`,
the event sockets, the relay, the terminal and `/api/auth/session`, whether or not
auth is on; showcase mode does not install it. Its rule is one struct,
`BrowserGuard`, built at start from `[server]` as the CORS layer is:

- every request's `Host` must be `localhost` (or under `.localhost`), an IP address,
  the bind address, or a name `allowed_hosts` lists (DNS rebinding);
- a request that is not GET, HEAD or OPTIONS, and a WebSocket upgrade, with an
  `Origin` must come from this machine (`is_local_origin`, the CORS default), its own
  origin, a page on a listed name, or an origin `cors_origins` lists (any with
  `unsafe_public_cors`); `null` never passes.

It answers `403` with a message naming what it refused, and logs it. `/mcp` takes the
same rule as the API: MCP's Streamable HTTP transport asks a server to check `Origin`.

## Security Headers

`browser::security_headers`, the outermost layer of `build_server_router()`, puts
`X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff` and
`Referrer-Policy: no-referrer` on every answer, and `browser::DEFAULT_CSP` on an
answer that set no `Content-Security-Policy` of its own. The portal's HTML
documents set theirs in `embedded.rs` (`browser::portal_csp`: the hashes of the
inline scripts in the document as served), and the demo app's answers
`browser::DEMO_CSP`.

## Secret Scrubbing

The `scrub_secrets` middleware intercepts JSON responses and redacts API keys
and tokens using the shared `LogScrubber`. This prevents accidental credential
leakage in debug or diagnostic endpoints.

## Body Size Limits

```rust
pub(crate) const DEFAULT_REQUEST_BODY_LIMIT_BYTES: usize = 4 * 1024 * 1024;
```

The global 4 MiB cap applies to all routes. Webhook routes that accept opaque
`Bytes` payloads enforce a tighter 1 MiB limit locally.

## Source

- `crates/roko-serve/src/routes/mod.rs` -- Layer stacking (`guarded`) and rate limiter construction
- `crates/roko-serve/src/routes/middleware.rs` -- Auth, CORS, scope, scrubbing
- `crates/roko-serve/src/routes/browser.rs` -- The browser guard and the security headers
- `crates/roko-serve/src/routes/rbac_middleware.rs` -- Typed RBAC enforcement
- `crates/roko-serve/src/routes/route_guard.rs` -- The route guard table: each route's scope and permission
