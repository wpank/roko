+++
id = "find-b54aa9"
kind = "finding"
title = "serve's /api/meta/agents and /api/team routes still have no client: deleting meta needs the parked arenas' acceptance evidence removed with a chain build, team is the JWT role registry's only writer, and roko-gateway has no dependent left"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-serve/routes"]
created = 2026-12-16
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "f51587a61"
source = "refactor round 2 (R2-7 serve), follow-up of find-83dd18"
discovered_from = "find-83dd18"
anchors = ["crates/roko-serve/src/routes/meta.rs", "crates/roko-serve/src/routes/team.rs", "crates/roko-gateway/src/lib.rs"]
links = { depends_on = [], blocks = [], related = ["find-83dd18", "gap-965626"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'find-b54aa9' crates/roko-serve/src/routes/mod.rs && grep -q 'find-b54aa9' crates/roko-serve/src/routes/meta.rs && grep -q 'find-b54aa9' crates/roko-serve/src/routes/team.rs && grep -q 'find-b54aa9' crates/roko-serve/README.md && python3 tools/http_route_inventory.py --check-snapshot"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T12:15:53Z"
commit = "f51587a61"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-17T10:40:49Z"
forced = false
evidence = "Will decided 2026-12-17: keep both. f51587a61 records why each stays where the group is merged (crates/roko-serve/src/routes/mod.rs), in meta::routes and team::routes docs and in crates/roko-serve/README.md: team is the only writer of the membership file require_route_permission reads for a JWT caller role; meta is the parked arena feature meta-agent half. Route inventory --check-snapshot passes (345 registrations). The roko-gateway part is filed as find-a84e5a."
+++

## Problem

find-83dd18 removed thirteen serve route groups that no client calls (refactor round 2, 2026-12-16). Three
things it found are still open:

- `/api/meta/agents*` (7 routes, `crates/roko-serve/src/routes/meta.rs`, 2,183 lines, and `AppState::meta_agents`)
  has no client either, but the parked `chain` build's arena routes produce the evidence its activation route
  consumes: `routes/arenas.rs` imports `meta::ArenaAcceptanceEvidence`, and `verify_acceptance` /
  `verify_acceptance_in_registry` exist only for meta-agent activation. Deleting meta.rs leaves those two dead in a
  `--features chain` build, so it needs a chain-feature build and test run alongside.
- `/api/team*` (7 routes, `routes/team.rs`) has no client, but it is the only writer of the team membership file
  that `rbac_middleware::require_route_permission` reads (`team::role_for_member`) to give a JWT (Privy) caller a
  role. Deleting it leaves every JWT caller at Viewer: an auth decision, not a dead route.
- roko-gateway (`crates/roko-gateway/`) has no dependent now that serve's `/api/inference/*`, `/api/gateway/*` and
  `/api/rate-limits` are gone; SERVE-07's choice (park it behind a feature or delete it) is open. serve's
  `ServerEvent::InferenceStarted/Completed/Failed` variants are no longer published, and
  `AgentCapability::Inference` (agent tokens persist it) now authorizes no route.

Will's nunchi-dashboard (`../nunchi-dashboard`, last commit 2026-04-25) calls `/api/team/*`, `/api/secrets*`,
`/api/templates*`, `/api/research*`, `/api/connectors*`, `/api/recipes` and `/api/gateway/{stats,models}`; the
round treated it as not a contract, as gap-965626 does for its PRD routes.

## Why it matters

Every route is auth/RBAC surface and code kept compiling against serve's state; find-83dd18's reasons apply.

## Where

`crates/roko-serve/src/routes/meta.rs`, `routes/arenas.rs` (chain), `routes/team.rs`,
`routes/rbac_middleware.rs`, `crates/roko-gateway/`, `crates/roko-serve/src/events.rs`.

## Plan

1. Meta: delete `routes/meta.rs`, `AppState::meta_agents`, its OpenAPI stubs and guard row, and in
   `routes/arenas.rs` the acceptance evidence type and its two verify functions with their tests; check with
   `cargo clippy -p roko-serve --features chain --no-deps -- -D warnings` and `cargo test -p roko-serve --features chain`.
2. Team: decide with Will whether JWT callers keep workspace roles; if not, delete `routes/team.rs` and make
   `require_route_permission` give a JWT caller its scope's role.
3. roko-gateway: park or delete per SERVE-07; drop the unpublished `ServerEvent::Inference*` variants with it.

## Decision needed

Deleting `/api/meta/agents` is more than a dead route: it removes the only host of the R04 meta-agent activation
flow, which the canonical docs describe as live (`docs/v3/12-SAFETY.md` "R04 scoped recursive-safety status" and
§4.4, `docs/v3/39-ROADMAP.md` §7.9, `docs/v3/31-SELF-HOSTING.md`, `docs/v3/35-ARCHITECTURE.md`'s roko-serve row),
and leaves roko-agent's `CorrigibilityPipelineGraph`, `RecursiveSafetyMonitor` and the meta-agent lifecycle types
without a caller. R2-7 tried the deletion (meta.rs, `AppState::meta_agents`, the arenas acceptance path and its test,
the OpenAPI stubs, guard row and docs) and backed it out unbuilt: whether R04 stays a product feature is Will's call,
and the docs above change with it.

## Done when

`rg -n 'meta::routes|team::routes' crates/roko-serve/src` is empty or the item records why one stays, and the
route inventory check passes.

## Decision

2026-12-17, Will: "Keep both." `/api/meta/agents*` and `/api/team*` stay. Each route group says why where it is
merged (`crates/roko-serve/src/routes/mod.rs`) and in its `routes()` doc: team is the only writer of the membership
file `rbac_middleware::require_route_permission` reads (`team::role_for_member`) to give a JWT caller its workspace
role; meta is the meta-agent half of the parked arena feature, whose `chain` build produces the R03 evidence its
activation consumes. `crates/roko-serve/README.md` records both. The roko-gateway part (park or delete it, with the
unpublished `ServerEvent::Inference*` variants and `AgentCapability::Inference`) is not part of this decision and
moves to its own item (see the closing evidence).

