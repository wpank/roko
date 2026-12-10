+++
id = "find-7d9c32"
kind = "finding"
title = "roko-serve's routes whose only caller was the demo app's lab are deleted: the /api/metrics reads, managed-agents, gate-thresholds, the c-factor trend, the flat gate history and the dream routes"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-serve/routes"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "009304de3"
source = "tmp/refactor-2026-12-09/audit/portal.md PORT-16 and find-83dd18 (SERVE-01); Will's decision of 2026-12-10"
discovered_from = "agent:audit-portal (refactor round 2026-12-09)"
anchors = ["crates/roko-serve/src/routes/status/mod.rs::routes", "crates/roko-serve/src/routes/learning/mod.rs::routes", "crates/roko-serve/src/routes/mod.rs::build_router"]
links = { depends_on = [], blocks = [], related = ["find-83dd18", "find-38dbd8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-serve/src/routes/dream.rs && test ! -e crates/roko-serve/src/routes/status/metrics.rs && ! grep -q '\"/managed-agents\"' crates/roko-serve/src/routes/agents.rs && ! grep -qE '\"/learn(ing)?/gate-thresholds\"|\"/c-factor/trend\"' crates/roko-serve/src/routes/learning/mod.rs && ! grep -q '\"/gates/history\"' crates/roko-serve/src/routes/status/mod.rs && ! grep -q is_demo_lab_path crates/roko-serve/src/embedded.rs && python3 tools/http_route_inventory.py --check-snapshot && cargo test -p roko-serve --test route_coverage_matrix && cargo test -p roko-serve --lib openapi_documents_every_registered_route"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T20:31:47Z"
commit = "009304de3"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "009304de3 deletes the lab-only routes: /api/metrics* (12; root /metrics stays), /api/managed-agents, both gate-threshold routes, /api/c-factor/trend, /api/gates/history, /api/dream/run and /api/dream/journal, the showcase-mode /demo/lab rule, their helpers, manifest rows, OpenAPI stubs, matrix rows and tests; route inventory 463 to 444. Callers searched over apps/portal/src, demo/demo-app/src, crates outside roko-serve, plans, tools, deploy, scripts and the Hermes plugin. rcargo test -p roko-serve passes (17 targets, 0 failed), clippy --no-deps -D warnings clean, the inventory check and its 24 scanner tests pass."
+++

## Problem

The demo app's `/lab` pages (deleted in find-38dbd8) were the only client of a set of roko-serve routes: the twelve
`/api/metrics*` reads, `GET /api/managed-agents`, `GET /api/learning/gate-thresholds` and its `/api/learn/` alias,
`GET /api/c-factor/trend`, `GET /api/gates/history` (with its `?format=waterfall` shape for the lab's GateWaterfall),
and `POST /api/dream/run` / `GET /api/dream/journal`. Serve also kept a showcase-mode rule that refused `/demo/lab`
deep links because the lab pages called operator APIs. Checked on 2026-12-10 with `git grep` over apps/portal/src,
demo/demo-app/src, crates/ (outside roko-serve), plans/, tools/, deploy/, scripts/ and the Hermes plugin
(`../hermes-plugin-roko`: hermes_plugin_roko, dashboard, desktop): no caller, apart from `scripts/run_evidence.py`'s
list of safe GETs, which records whatever status a path answers.

## Why it matters

Each route is auth/RBAC, OpenAPI and test surface kept compiling for no client (find-83dd18).

## Where

`crates/roko-serve/src/routes/status/` (`mod.rs`, `metrics.rs`, `gates.rs`, `helpers.rs`),
`routes/learning/` (`mod.rs`, `router_state.rs`), `routes/agents.rs`, `routes/dream.rs`, `routes/mod.rs`,
`routes/middleware.rs` and `routes/route_permissions.rs` (the `/api/dream` rows), `openapi.rs`, `parity.rs`,
`runtime_projection.rs`, `embedded.rs` and `lib.rs` (the `/demo/lab` rule), `routes/metrics.rs` (the root
Prometheus scrape, which stays), `tests/api_integration.rs`, `tests/route_coverage_matrix.rs`,
`tools/http_route_inventory.snapshot.json`, `docs/v3/26-HTTP-API.md`, `crates/roko-serve/README.md`.

## Current state

Will approved deleting the lab and the routes only it used on 2026-12-10 (PORT-16). The root `GET /metrics`
(Prometheus) and `GET /api/gates/{gate}/history` stay; `src/dreams.rs` (daemon mode's background dream loop) is not
a route and stays.

## Plan

1. Delete the routes, their handlers and the helpers only they used (`status/metrics.rs`, the gate-history waterfall
   and its raw-entry readers, the c-factor trend handler, `RuntimeProjectionSet::episodes`).
2. Keep the tests' coverage where a deleted route was the only way in: the agent payload test goes through
   `GET /api/agents/{id}`, the mounted gate-history test through `GET /api/gates/compile/history`.
3. Drop the `/api/dream` manifest rows, the OpenAPI stubs (and the `dreams` tag), the matrix rows and the
   integration tests; point the parity entries and the projection's missing-state hint at routes that exist.
4. Refresh the route inventory snapshot; update the HTTP API doc and the crate README.

## Done when

The routes are gone, `python3 tools/http_route_inventory.py --check-snapshot` passes, and roko-serve's tests and
clippy pass.

## Notes

Part of PORT-16 (refactor round 2026-12-09/10). The workspace and bench routes, also lab-only, are a separate item
because they reach into roko-core config and roko-cli's serve runtime.
