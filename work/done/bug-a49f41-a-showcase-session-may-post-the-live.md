+++
id = "bug-a49f41"
kind = "bug"
title = "A showcase session may post the live actions once a config reload turns [showcase] live_enabled on: serve refuses the key only at startup, and the session check reads it on every request"
status = "done"
triage = "verified"
severity = "p3"
goal = "release"
size = "S"
subsystem = ["roko-serve/showcase"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "29e362e00"
source = "audit safety-r2 SR2-09 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/safety-r2.md#SR2-09"
anchors = ["crates/roko-serve/src/showcase/scope.rs::session_may_access", "crates/roko-serve/src/routes/middleware.rs::require_showcase_credential", "crates/roko-serve/src/lib.rs::validate_showcase_mode"]
links = { depends_on = [], blocks = [], related = ["gap-62db53"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'const LIVE_POSTS_OPEN: bool = false' crates/roko-serve/src/showcase/scope.rs && grep -qw 'fn showcase_session_cannot_post_live_actions_even_with_live_enabled' crates/roko-serve/src/routes/middleware.rs && grep -qw 'fn live_posts_stay_closed_whatever_live_enabled_says' crates/roko-serve/src/showcase/scope.rs && cargo test -p roko-serve --lib showcase && cargo test -p roko-serve --lib route_guard_snapshot_lists_every_route"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T14:10:30Z"
commit = "29e362e00"
forced = false
evidence = "session_may_access refuses the six LIVE_POSTS through const LIVE_POSTS_OPEN = false (crates/roko-serve/src/showcase/scope.rs), whatever the current config says; the startup refusal (validate_showcase_mode) stays. Red first, on the old check: showcase::scope::tests::live_posts_stay_closed_whatever_live_enabled_says failed (/showcase/runs, live_enabled = true) and routes::middleware::tests::showcase_session_cannot_post_live_actions_even_with_live_enabled got 204 for a session POST /showcase/runs after store_roko_config(live_enabled = true). Green: both pass (403 forbidden_for_session on all six, the admin key still 204), route_guard_snapshot_lists_every_route passes with the break route now -, rcargo test -p roko-core -p roko-serve --lib 1981 and 954 passed, api_integration 72 and route_coverage_matrix 5 passed, clippy -D warnings on roko-core, roko-serve and roko-cli and nightly fmt clean."
+++

## Problem

Serve refuses `[showcase] live_enabled = true` only at startup (`validate_showcase_mode`, gap-62db53), but the
showcase middleware (`require_showcase_credential`) reads `live_enabled` from the current config on every request
and passed it to `session_may_access`, which then let a passphrase session POST the six live actions
(`LIVE_POSTS`: `/showcase/runs`, `/showcase/runs/*/cancel`, `/showcase/m4/audits/draw`, `/showcase/m1/disturbances`,
`/showcase/m2/loops/*/break`, `/showcase/p1/spec-duel`). Serve's config changes at runtime: `PUT /api/config`,
`POST /api/config/reload` and the file watcher all end in `AppState::store_roko_config`, and the reload stores the
whole new config, restart-only sections included. A config that turned `live_enabled` on after startup opened the
live posts to every session, without the caps check startup makes.

## Why it matters

The showcase is public and its passphrase is shared. The live slices have no run route to hold
`[showcase.caps]` (task 9357, held; Will's caps decision on CORE-16), so a live post must never reach a handler
from a session. The audit marked it PLAUSIBLE (reload path not traced); traced here: confirmed.

## Where

- `crates/roko-serve/src/showcase/scope.rs::session_may_access`, `LIVE_POSTS`, `LIVE_POSTS_OPEN`.
- `crates/roko-serve/src/routes/middleware.rs::require_showcase_credential`: reads `live_enabled` per request.
- `crates/roko-serve/src/lib.rs::validate_showcase_mode`: the startup refusal, which stays.
- `crates/roko-serve/src/routes/route_guard.snapshot`: the session column of `POST /api/showcase/m2/loops/{id}/break`.

## Current state

Fixed on branch `work/r3-worker-auth` with the lead's decision: `session_may_access` refuses the `LIVE_POSTS`
unconditionally through `const LIVE_POSTS_OPEN: bool = false`, whose doc comment names gap-62db53 and task 9357,
whatever `live_enabled` says. The startup refusal stays (an early, clear error). `is_live_post` keeps its own test so
that the route 9357 builds can open the posts by flipping the constant. The route-guard snapshot's session column
for the one inventoried live post (`POST /api/showcase/m2/loops/{id}/break`, a fault-injection build's admin route)
changes from `live` to `-`.

## Plan

Done as above; red first.

## Done when

The `[[verify]]` passes: a session POST to each live action answers `403 forbidden_for_session` after the current
config was switched to `live_enabled = true` (the admin key still reaches them), the scope test refuses them for
both values of `live_enabled`, and the route-guard snapshot is current.

## Notes

- `GET /api/showcase/manifest` still reports the config's `live_enabled`; after such a reload it would say `true`
  while the posts are refused. Startup refuses that value, so only a reload reaches it; left as is.
- When 9357 lands, its route enforces the caps and flips `LIVE_POSTS_OPEN` (and lifts the startup refusal).
