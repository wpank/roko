+++
id = "find-83dd18"
kind = "finding"
title = "After the projection and workflow routes went, sixteen serve route groups still have no caller outside serve's own tests; each needs a keep, park or delete decision"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "L"
subsystem = ["roko-serve/routes"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "c0e3e9b88"
source = "refactor round 2026-12-09, audit finding SERVE-01 (tmp/refactor-2026-12-09/audit/serve.md)"
discovered_from = "agent:audit-serve (refactor round 2026-12-09)"
anchors = ["crates/roko-serve/src/routes/mod.rs::build_router"]
links = { depends_on = [], blocks = [], related = ["find-a47479", "gap-fd6772"], supersedes = [], duplicate_of = "" }

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:43:09Z"
commit = "c99e07aa4"
executor = "claude-agent"
via = "work-batch"
size = "L"
claimed_at = "2026-12-16T15:15:39Z"
forced = false
evidence = "c99e07aa4 deleted the groups with no caller (checked against apps/portal/src, demo/demo-app, crates/roko-cli/src incl. serve_client.rs, the other crates, scripts/, plans/, deploy/, docker/, tools/ and the Hermes plugin): research, recipes, connectors (with the connector registry), secrets, cache, templates CRUD and deploy, vision-loop, integrations, the inference gateway (inference, gateway, rate-limits, and serve gateway state; roko-gateway has no dependent now), routes/platforms.rs (never compiled), and the subscription and trigger editing routes (kept: /api/subscriptions/relay/status, the parked relay route, and the public trigger webhook ingress). Inventory 403 -> 345 and --check-snapshot passes; route_guard.snapshot, OpenAPI stubs, coverage matrix, docs/v3/26-HTTP-API.md and the READMEs updated; all roko-serve tests pass (lib 952). /api/meta/agents and /api/team are kept and filed as find-b54aa9 (meta needs a chain-feature build, team is the JWT role registry writer)."
+++

## Problem

After SERVE-11 (find-a47479) removed the projection, lens-runtime and workflow routes, `tools/http_route_inventory.py`
lists 463 registrations (402 canonical, 61 aliases). Many groups still have no caller outside roko-serve's own
tests. Checked on 2026-12-09 (`grep` of `api/<group>` in apps/portal/src, demo/demo-app/src,
crates/roko-cli/src and ../hermes-plugin-roko/hermes_plugin_roko; unprefixed paths too): no caller at all for
`/api/meta/*`, `/api/connectors*`, `/api/platforms*`, `/api/integrations*`, `/api/recipes*`, `/api/templates*`,
`/api/team*`, `/api/vision-loop*`, `/api/gateway*`, `/api/inference*`, `/api/research*`, `/api/secrets*`,
`/api/cache*`, `/api/triggers*`, `/api/subscriptions*`, `/api/swe*`. Only demo/demo-app's `/lab` pages call
`/api/bench*`, `/api/dream*`, `/api/metrics*` and `/api/gates/history`.

## Why it matters

Every route is auth/RBAC surface (two hand-kept tables, gap-fd6772), OpenAPI surface and code kept compiling
against the run model.

## Where

`crates/roko-serve/src/routes/mod.rs::build_router` and the group modules (`routes/meta.rs`, `connectors.rs`,
`integrations.rs`, `recipes.rs`, `templates.rs`, `team.rs`, `vision_loop.rs`, `gateway.rs`, `research.rs`,
`secrets.rs`, `cache.rs`, `triggers.rs`, `subscriptions.rs`, `swe_bench.rs`, `bench.rs`).

## Current state

SERVE-11 done (find-a47479). The rest needs a decision per group.

## Plan

Decide keep / park (a cargo feature off by default, decision-9201 style) / delete per group with Will:

- Delete outright (no client, no external role): `meta/agents`, `connectors`, `platforms`, `integrations`,
  `recipes`, `templates/*/deploy`, `cache`.
- External by design, keep: `triggers` public fire routes and `webhooks` (external services call them),
  `/metrics` (Prometheus scrape, `public("metrics")`).
- Product decisions first: `gateway`/`inference` (SERVE-07: park roko-gateway or keep one API),
  `subscriptions` + webhooks dispatch (SERVE-12: is webhook-driven template dispatch a product path?), `team`
  (invitations, RBAC), `secrets`, `research`, `vision-loop`, `bench`/`swe` (duplicate CLI commands; `/lab`
  calls bench), `dream`/`metrics` (`/lab` only; PORT-16 decides the lab).

For each deletion: remove the module and its registration, its ROUTE_SCOPE_MANIFEST and
ROUTE_PERMISSION_MANIFEST rows and test-list entries, its OpenAPI stubs (`openapi.rs`, `openapi_undocumented.txt`),
its tests in crates/roko-serve/tests (`api_integration.rs`, `route_coverage_matrix.rs`), then `python3
tools/http_route_inventory.py --refresh`, and docs/v3/26-HTTP-API.md. Re-grep for callers first: dynamic URL
building can hide one.

## Done when

The groups decided "delete" are gone, the route inventory check passes, roko-serve passes in full.

## Notes

Audit finding SERVE-01 (refactor round 2026-12-09); SERVE-02 (the `/learning/*` vs `/learn/*` alias twins) is
separate.

- 2026-12-10 (worker RE5, PORT-16): with the demo app's lab deleted (find-38dbd8), its lab-only groups went in
  find-7d9c32: `/api/dream*`, `/api/metrics*` (the root Prometheus `/metrics` stays) and `/api/gates/history`, with
  `/api/managed-agents`, both gate-threshold routes and `/api/c-factor/trend`. `/api/bench*` (and `/api/bench/swe*`)
  and `/api/workspaces*` are gap-814eb8. The other groups above still need Will's per-group decisions.
