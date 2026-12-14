+++
id = "gap-3c0235"
kind = "gap"
title = "roko-serve still registers eight learn, feed, knowledge and statehub reads whose only client was the deleted demo lab"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-serve/routes"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "0ac765f3f"
source = "split from gap-814eb8 (refactor round 2026-12-09, worker RG2)"
discovered_from = "gap-814eb8"
anchors = ["crates/roko-serve/src/routes/learning/mod.rs", "crates/roko-serve/src/routes/learning/router_state.rs::cascade", "crates/roko-serve/src/routes/learning/experiments.rs", "crates/roko-serve/src/routes/feeds.rs::get_feed_catalog", "crates/roko-serve/src/routes/aggregator.rs::list_knowledge_edges", "crates/roko-serve/src/routes/status/health.rs::statehub_events"]
links = { depends_on = [], blocks = [], related = ["gap-814eb8", "find-83dd18"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-serve/src/routes/learning/experiments.rs && ! grep -rq '\"/learn/cascade\"\\|\"/learning/cascade-router\"\\|\"/learn/router\"\\|\"/learn/provider-outcomes\"\\|\"/feeds/catalog\"\\|\"/knowledge/edges\"\\|\"/statehub/events\"' crates/roko-serve/src && python3 tools/http_route_inventory.py --check-snapshot"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T17:21:56Z"
commit = "0ac765f3f"
executor = "claude-agent"
forced = false
evidence = "the twelve lab-only read routes (learn/learning cascade, cascade-router, router, experiments, provider-outcomes, feeds/catalog, knowledge/edges, statehub/events) are gone with their handlers, tests, OpenAPI stubs, route-guard lines and inventory entries; verify passes (http_route_inventory --check-snapshot: 403 registrations); roko-serve lib and integration tests and clippy clean"
+++

## Problem

roko-serve still registers eight read routes whose only client was the demo app's deleted lab (PORT-16):
`GET /api/learn(ing)/cascade` (`router_state::cascade`), `/api/learn(ing)/cascade-router` and `/api/learn/router`
(`learn_router_snapshot`), `/api/learn(ing)/experiments` (`experiments::experiments`),
`/api/learn(ing)/provider-outcomes` (`provider_outcomes`), `/api/feeds/catalog` (`feeds::get_feed_catalog`),
`/api/knowledge/edges` (`aggregator::list_knowledge_edges`) and `/api/statehub/events` (`health::statehub_events`).

## Why it matters

About 900 lines of handlers, helpers, tests, OpenAPI stubs and route-guard snapshot lines kept for no client
(find-83dd18). gap-814eb8 removed the workspace and bench groups; these were split out of it on 2026-12-11.

## Where

- `crates/roko-serve/src/routes/learning/mod.rs`: the route lines, `provider_outcomes`, `learn_router_snapshot` and
  the helpers only it uses (`source_projection_payload`, `cascade_router_availability`, `cascade_router_data_quality`,
  `cascade_router_slugs`), and the tests `cascade_response_summarizes_weights_and_recommendations`,
  `cascade_alias_is_served_under_api_grouping`, `experiments_returns_empty_store_when_missing`,
  `experiments_returns_500_for_invalid_json`, and the cascade-router half of
  `learn_alias_routes_expose_cascade_router_and_cost_tiers` (keep its cost-tiers half).
- `crates/roko-serve/src/routes/learning/router_state.rs`: `cascade` and the helpers and types only it uses (keep
  `cost_tiers`, `read_cascade_snapshot`, `build_cost_tier_response`); `learning/experiments.rs` (whole file).
- `crates/roko-serve/src/routes/feeds.rs`, `routes/aggregator.rs`, `routes/status/{mod,health}.rs`: the other three.
- `crates/roko-serve/src/openapi.rs` stubs, `tests/route_coverage_matrix.rs` rows (`/api/learning/experiments`,
  `/api/learning/cascade-router`), `src/routes/route_guard.snapshot`, `tools/http_route_inventory.snapshot.json`,
  `docs/v3/26-HTTP-API.md`, `crates/roko-serve/README.md` (the Learning and Dashboard state sections).

## Current state

Callers re-checked on 2026-12-11 (apps/portal/src, demo/demo-app/src, crates/roko-cli/src/serve_client.rs, scripts/,
plans/, the Hermes plugin): none. Kept on purpose, as in gap-814eb8: `/api/learn/adaptive-thresholds`,
`/api/learn/efficiency` (the Hermes plugin reads them), `/api/learn/cost-tiers`, `/api/statehub/snapshot`.

## Plan

1. Delete the route lines, then whatever the compiler reports as dead (the `learning_policy_state` and
   `provider_state` projections in `runtime_projection.rs` may become unread: check their other readers).
2. Refresh the inventory (`python3 tools/http_route_inventory.py --refresh`) and the route-guard snapshot (run
   `route_guard_snapshot_lists_every_route` and copy the listing it writes).
3. Update the docs and the README.

## Done when

The verify passes and `rcargo test -p roko-serve` and clippy are clean.
