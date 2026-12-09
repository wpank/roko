+++
id = "gap-fd6772"
kind = "gap"
title = "Serve classifies every route twice, by two hand-kept prefix tables (scope and RBAC permission), and pastes its three-layer guard stack four times, so a new route can fall to a default unnoticed"
status = "open"
triage = "unverified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-serve/auth"]
created = 2026-12-09
updated = 2026-12-09
source = "refactor round 2026-12-09, audit finding SERVE-03 (tmp/refactor-2026-12-09/audit/serve.md)"
discovered_from = "agent:audit-serve (refactor round 2026-12-09)"
anchors = ["crates/roko-serve/src/routes/middleware.rs::required_scope_for", "crates/roko-serve/src/routes/route_permissions.rs::required_permission_for", "crates/roko-serve/src/routes/mod.rs::build_router"]
links = { depends_on = [], blocks = [], related = ["gap-2c1b76"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'ROUTE_PERMISSION_MANIFEST\\|fn require_permission' crates/roko-serve/src && grep -rqw 'fn route_guard_for' crates/roko-serve/src && cargo test -p roko-serve --lib -- route_guard"
+++

## Problem

Every request to serve's API is classified twice by two hand-kept tables, and the guard stack that applies
them is pasted four times:

- `routes/mod.rs::build_router` repeats `.layer(require_route_permission).layer(require_scope)
  .layer(require_api_key)` under `if api_auth.enabled` for the api, terminal, relay and mcp routers.
- `middleware.rs::required_scope_for` walks `ROUTE_SCOPE_MANIFEST` (~215 lines of prefixes) to
  admin/write/read, else the sentinel `write:unclassified`; `route_permissions.rs::required_permission_for`
  walks `ROUTE_PERMISSION_MANIFEST` (~185 lines) to an RBAC `Permission`, with its own special cases
  (`/api/auth/audit`, `/api/secrets`, `/plans/*/run|execute`) and its own `/api` prefix normalisation (axum
  strips `/api` before the nested router's middleware, so both `/x` and `/api/x` must be accepted).
- `middleware.rs::require_permission` has no production caller (only its doc example and tests).

A new route needs a row in both tables (and both test lists) or it silently falls to a default; the two tables
can disagree about one path with nothing to catch it. gap-2c1b76 found eleven mutating routes on the fallback.

## Why it matters

Security surface: authorization decisions for every route.

## Where

`crates/roko-serve/src/routes/mod.rs::build_router`, `crates/roko-serve/src/routes/middleware.rs`
(`ROUTE_SCOPE_MANIFEST`, `required_scope_for`, `require_permission`),
`crates/roko-serve/src/routes/route_permissions.rs` (`ROUTE_PERMISSION_MANIFEST`, `required_permission_for`).

## Current state

Not started (refactor round 2026-12-09 ran out of time; audit finding SERVE-03). SERVE-11 (find-a47479)
removed the lens-runtime POST routes, three of gap-2c1b76's unclassified ones.

## Plan

1. Characterize first: a test that walks every path in `tools/http_route_inventory.snapshot.json` (and each
   with and without `/api`) through both lookups and snapshots `(method, path) -> (scope, permission)`; it must
   pass unchanged after the refactor.
2. One guard helper in routes/mod.rs: `fn guarded(router, state: &Arc<AppState>, auth: &ServeAuthConfig) ->
   Router` that adds the three layers in order when auth is on; the four routers call it.
3. One table: `RouteGuard { methods, prefix, scope, permission }` (segment-boundary prefix match, first match
   wins, more specific first) and one `route_guard_for(method, path) -> &RouteGuard` that normalises `/api` once
   and holds the special cases as rows. `require_scope` and `require_route_permission` both read it.
4. Generate the "every mutating route is classified" test from the inventory snapshot: no mutating route maps
   to `write:unclassified` or to a missing permission (that closes gap-2c1b76).
5. Delete `require_permission` (or move it under `#[cfg(test)]`), both old tables and their duplicate tests.

## Done when

The characterization snapshot is identical before and after; the generated test passes with no unclassified
mutating route; `rg -n 'ROUTE_PERMISSION_MANIFEST|fn require_permission' crates/roko-serve/src` is empty.

## Notes

Keep every scope/permission result identical (the snapshot test proves it). Showcase mode mounts only
`serve.public_routes` groups and has its own scope list (`showcase/scope.rs`); leave that apart.
