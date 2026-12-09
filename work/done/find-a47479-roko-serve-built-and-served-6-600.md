+++
id = "find-a47479"
kind = "finding"
title = "roko-serve built and served ~6,600 lines of read models no client reads: the surface projections and their catalog, the projection and lens-runtime routes, and the workflow read model"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "L"
subsystem = ["roko-serve/routes"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "6e7682b65"
source = "refactor round 2026-12-09, audit finding SERVE-11 (tmp/refactor-2026-12-09/audit/serve.md)"
discovered_from = "agent:audit-serve (refactor round 2026-12-09)"
anchors = ["crates/roko-serve/src/runtime_projection.rs::RuntimeProjectionSet", "crates/roko-serve/src/routes/mod.rs::build_router"]
links = { depends_on = [], blocks = [], related = ["gap-2c1b76"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-serve/src/routes/projections.rs && test ! -e crates/roko-serve/src/routes/workflows.rs && ! grep -rq 'WorkbenchProjection\\|projection_contract' crates/ --include='*.rs' && grep -qw 'fn summarize_cost_evidence_preserves_missing_data_as_null' crates/roko-serve/src/runtime_projection.rs && python3 tools/http_route_inventory.py --check-snapshot && cargo test -p roko-serve --lib -- runtime_projection:: routes::status:: routes::learning::"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T19:24:12Z"
commit = "6e7682b65"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "6e7682b65 on work/refactor-serve. routes/projections.rs and routes/workflows.rs and the /api/workflow/events handler are deleted; projection_contract.rs is runtime_projection.rs, private to the crate, keeping RuntimeProjectionSet (load, state_frame, project for the seven names the status and learning routes ask for, evidence, gate_summary, gate_history, episode_items), RuntimeFeedbackProjection, ProjectionQuery and DataQuality; every helper only the removed code reached is gone (dead-code lint). OpenAPI stubs, integration tests and matrix rows of the removed routes are gone; the inventory snapshot has 463 registrations; docs/v3 and the serve README are updated. Clippy (CI form) clean on roko-serve and roko-cli; roko-serve passes in full (lib 1094, every integration test, doctests); net 164 insertions, 5,154 deletions."
+++

## Problem

roko-serve built and served read models no client reads:

- `projection_contract.rs` (3,921 production lines): the five typed surface projections (Workbench, Inbox,
  Canvas, Minimap, Autonomy), a generic `ProjectionEnvelope`, a 30-entry projection catalog with invalidation
  policies, delta frames and per-surface event routing, and ~25 named projections behind one `project()`;
- `routes/projections.rs` (1,419 lines): `/api/projections/*` (17 routes with streams), `/api/statehub/{id}`
  and its history, and `/api/statehub/lens-runtimes/*` (three of them mutating, on the unclassified scope
  fallback, gap-2c1b76);
- `routes/workflows.rs` (1,301 lines): a "workflow read model" for the retired WorkflowEngine (#276):
  `/api/workflows*`, `/api/workflow/ws`, plus `/api/workflow/events` in `routes/mod.rs`.

No caller exists in `apps/portal/src`, `demo/demo-app/src` (its `lib/workflow-api.ts` is reachable only from an
archived scenario runner nothing imports), `crates/roko-cli/src` (serve_client included) or the Hermes plugin.

## Why it matters

The largest block of code in serve that nothing reads, kept compiling against the run model, and route surface
for auth, RBAC and OpenAPI.

## Where

`crates/roko-serve/src/runtime_projection.rs` (what is left of `projection_contract.rs`),
`crates/roko-serve/src/routes/mod.rs::build_router`, `crates/roko-serve/src/openapi.rs`.

## Current state

Done on branch work/refactor-serve (refactor round 2026-12-09, audit finding SERVE-11).

## Plan

- Delete `routes/projections.rs`, `routes/workflows.rs` and the `/api/workflow/events` handler.
- Rename `projection_contract.rs` to `runtime_projection.rs` (private to the crate) and keep what the status
  and learning routes read: `RuntimeProjectionSet` (`load`, `state_frame`, `project` for the seven names they
  ask for, `evidence`, `gate_summary`, `gate_history`, `episode_items`), `RuntimeFeedbackProjection`,
  `ProjectionQuery`, `DataQuality`. Delete the surface projections, the envelope, the catalog, delta frames,
  event routing and every helper only they reached (found by the dead-code lint once the module is private).
- Same wire shapes for the kept routes: `state_frame` keeps `version: 1` and `canonical_name` for "dashboard".
  The learning-policy state's pointer to `/api/projections/runtime_feedback` points at
  `/api/learning/runtime-feedback`.
- Drop the OpenAPI stubs and tags, the integration tests and matrix rows of the removed routes; refresh the
  route inventory snapshot; update docs/v3 (26-HTTP-API, 13-TELEMETRY, 22-SURFACES, depth docs) and the serve
  README.

## Done when

`routes/projections.rs` and `routes/workflows.rs` are gone, no code names `WorkbenchProjection` or
`projection_contract`, the route inventory check passes, and roko-serve passes in full.

## Notes

Not reversing a decision: no decision covers the E37 surfaces; docs/v3/22-SURFACES.md keeps the design and says
the serve projections are not served. The StateHub keeps its Lens runtimes and typed projections (roko-runtime);
only their HTTP reads and controls are gone. demo/demo-app's dead `lib/workflow-api.ts` can go with the `/lab`
decision (PORT-16).
