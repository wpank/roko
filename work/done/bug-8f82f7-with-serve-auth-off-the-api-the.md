+++
id = "bug-8f82f7"
kind = "bug"
title = "With serve auth off, the API the portal calls checks no Origin or Host, so any web page can drive it (cross-site requests, DNS rebinding)"
status = "done"
triage = "verified"
severity = "p2"
goal = "release"
size = "M"
subsystem = ["roko-serve/routes"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "b76ef7984"
source = "audit portal PORTAL-09 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-09"
anchors = ["crates/roko-serve/src/routes/browser.rs::BrowserGuard", "crates/roko-serve/src/routes/browser.rs::guard", "crates/roko-serve/src/routes/mod.rs::build_router", "crates/roko-core/src/config/serve.rs::ServerConfig"]
links = { depends_on = [], blocks = [], related = ["bug-d2f44b"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_rebinding_page_reaches_nothing' crates/roko-serve/src/routes/browser.rs && cargo test -p roko-serve --lib routes::browser::tests"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T19:11:42Z"
commit = "b76ef7984"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "b76ef7984: routes/browser.rs BrowserGuard is the one Host and Origin rule (Host: localhost, an IP address, the bind address or a name in the new [server] allowed_hosts; a write or WebSocket upgrade with an Origin: this machine on any port via middleware::is_local_origin, its own origin, a listed name or cors_origins; null never; no Origin passes), and build_router puts browser::guard outermost on /api, /mcp (its handler check moved into it), the sockets, the relay, the terminal and /api/auth/session, auth on or off, not in showcase mode. roko-core adds allowed_hosts with a build_schema_tree sentinel (every_accepted_config_field_is_in_the_schema_tree failed until it was there). Red first: with the layer unwired, 6 routes::browser route tests and routes::mcp::tests::mcp_tools_list_returns_annotated_tools failed. Green: routes::browser 12 tests (auth on and off, rebinding Host, cross-site writes, sockets, listed names, clients with no Origin at a loopback Host, a name listed in roko.toml reaching the guard); rcargo test -p roko-serve 1189 passed, -p roko-core 2037 passed; clippy and nightly fmt clean. Documented in docs/v3/26-HTTP-API.md 5.2 and 6, the config table, the middleware depth doc, the crate README and docker/roko.toml."
+++

## Problem

With `[serve.auth] enabled = false`, nothing checked `Origin` or `Host` on `/api/*` (`build_router`: `let api = if
api_auth.enabled { guarded(api, &state) } else { api }`); the only same-origin check sat inside the cookie
credential path. CORS decides only whether a page may read an answer. So (a) any web page could fire a CORS
"simple" request (a form POST, a body-less POST) at `http://127.0.0.1:6677/api/...` and run it, for example
`POST /api/plans/{id}/cancel`, or open `/ws`; and (b) a DNS-rebinding page (`evil.example` re-pointed at 127.0.0.1)
is same-origin to itself and could read and drive the whole API, starting runs that spend money and approving held
work. `/mcp` had its own `Origin` check in its handler; nothing else shared it.

## Why it matters

A browser tab was enough to drive a local serve with auth off. Audit finding PORTAL-09 (p2, non-default config).

## Where

- `crates/roko-serve/src/routes/browser.rs::BrowserGuard` (the rule) and `browser::guard` (the layer).
- `crates/roko-serve/src/routes/mod.rs::build_router`: `browser_guarded` puts the layer outermost on the `/api`
  router, `/mcp`, the event sockets, the relay, the terminal and `/api/auth/session`, auth on or off; not in showcase
  mode, which checks its one public origin and a CSRF header itself.
- `crates/roko-serve/src/routes/mcp.rs`: its handler-level `origin_allowed` is gone; the guard checks `/mcp`.
- `crates/roko-core/src/config/serve.rs::ServerConfig::allowed_hosts`: the new `[server] allowed_hosts` key.
- `crates/roko-core/src/config/loader.rs::build_schema_tree`: a sentinel for it, since loading keeps only the
  keys the schema tree knows and the field is not serialized when empty.

## Current state

Fixed on `work/r4-portal-guard`. The rule: every request's `Host` must be `localhost` (or under `.localhost`), an IP
address, the bind address, or a name `allowed_hosts` lists; a request that is not GET, HEAD or OPTIONS, and a
WebSocket upgrade, with an `Origin` must come from this machine on any port (`middleware::is_local_origin`, the CORS
default), its own origin, a page on a listed name, or an origin `cors_origins` lists (any with
`unsafe_public_cors`); `null` never passes; no `Origin` passes (a client outside a browser). A refusal is 403 with
a message naming the refused name or origin, and serve logs it. Serve warns once at start when it listens beyond
loopback with an empty `allowed_hosts`. Documented in `docs/v3/26-HTTP-API.md` §5.2 and §6, the config table in
`docs/v3/depth/21-config/01-schema-sections.md`, `docs/v3/depth/26-http/05-middleware-stack.md`, the crate README
and `docker/roko.toml`.

## Plan

Done as above.

## Done when

`routes::browser` tests pass: with auth off, `POST /api/plans/x/cancel` from `Origin: https://evil.test` is 403
while the same with no Origin, the portal's own origin or `localhost:3000` is not; `Host: evil.test:6677` gets 403 on
`/api/status`, `/mcp`, `/ws` and `/api/auth/session` while `127.0.0.1`, `localhost` and `[::1]` get 200 and `/mcp`
with no Origin answers; a WebSocket upgrade from elsewhere is 403; with auth on the guard refuses before the key is
read and a keyed client outside a browser goes on; listed names and `cors_origins` pass; showcase mode installs no
guard. `routes::mcp::tests::mcp_tools_list_returns_annotated_tools` still sees 403 for `Origin: http://evil.example`. A name
listed in roko.toml survives a load and reaches the guard (`a_name_listed_in_roko_toml_reaches_the_guard`;
roko-core's `every_accepted_config_field_is_in_the_schema_tree` failed until the sentinel was added).
They failed with the layer unwired.

## Notes

Deployments reached by a name (a reverse proxy, Railway or Fly's domain, a LAN name on a `0.0.0.0` bind) now need
`[server] allowed_hosts`, auth on or off; an IP address and localhost always work. `GET /health` on a loopback bind
still answers any `Host` (platform probes send their own), including its identity fields: a separate item.
