+++
id = "find-025763"
kind = "finding"
title = "The portal kept a review query nothing called, and roko serve kept GET /api/plans/{id}/reviews, a route that ran git per task and that no client calls"
status = "open"
triage = "unverified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-serve/plans"]
created = 2026-12-30
updated = 2026-12-30
source = "audit portal PORTAL-10 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-10"
anchors = ["crates/roko-serve/src/routes/plans/merge.rs", "crates/roko-serve/src/routes/plans.rs::routes", "apps/portal/src/api/queries.ts"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqw -e useReviews -e WireReviews apps/portal/src && ! grep -rqw -e list_reviews -e diff_summary crates/roko-serve/src && ! grep -q 'plans/{id}/reviews' tools/http_route_inventory.snapshot.json docs/v3/26-HTTP-API.md && python3 tools/http_route_inventory.py --check-snapshot && cargo test -p roko-serve --lib -- openapi_documents_every_registered_route route_guard_snapshot_lists_every_route"
+++

## Problem

The portal kept `useReviews` (with `queryKeys.reviews`, its invalidation in `useSubmitReview`, and the `WireReview`
and `WireReviews` contract types), which nothing called since 2a8942199 moved review onto `useTaskDiff` and
`useSubmitReview`. Its only server, `GET /api/plans/{id}/reviews` (`list_reviews` in
`crates/roko-serve/src/routes/plans/merge.rs`), had no caller left: per task it read the Graph hold, ran
`git branch --list` and `git diff --stat main...<branch>` (`diff_summary`, used by nothing else).

## Why it matters

Goal tooling: a hook, a cache key invalidated for nobody and a route doing git scans, maintained for no reader.

## Where

- `apps/portal/src/api/queries.ts`, `apps/portal/src/api/contracts.ts`, `ReviewPane.accept.test.tsx` (stubbed the
  route).
- `crates/roko-serve/src/routes/plans/merge.rs` (`list_reviews`, `diff_summary`), `routes/plans.rs` (the route),
  `openapi.rs`, `routes/route_guard.snapshot`, `tools/http_route_inventory.snapshot.json`,
  `docs/v3/26-HTTP-API.md`, `docs/v3/depth/26-http/01-route-inventory.md`.

## Current state

Re-checked at c95f4bfc7. Callers checked before deleting the route: no Rust or portal caller; the Hermes plugin calls
no `/reviews` route on any of its branches (`git grep` over main, release/2026-11-06, origin/release/2026-11-18,
work/v9-wow, work/v7-wow); the brief's external contracts do not include it; the route listings in docs/v3 named it
only as an inventory row. Held tasks reach hosts through the run events, `GET /api/plans/{id}/tasks/{task_id}/diff`,
`POST .../review`, and MCP `effects_pending` / `confirm_pending`.

## Plan

Delete the hook, key, invalidation and types; delete `list_reviews`, `diff_summary`, the route, its OpenAPI entry,
its snapshot lines and its doc rows. docs/v2 is superseded and left alone.

## Done when

- The `[[verify]]` passes: no portal or serve reference, route inventory 343 registrations (292 canonical), the OpenAPI
  and route-guard snapshot tests pass, the portal typechecks and its tests pass.

## Notes

- Source: `tmp/refactor-2026-12-09/r4/audit/portal.md` PORTAL-10 (refactor round 4, 2026-12-30).
- The inventory snapshot was edited by hand (entry and totals) instead of `--refresh`, which would also rewrite many
  stale line numbers of other files on main.
