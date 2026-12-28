+++
id = "bug-0c368f"
kind = "bug"
title = "The showcase manifest reports the config's live_enabled although the live posts are refused whatever it says, so after a reload it promises live controls that answer 403"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-serve/showcase"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "a8eb4d562"
source = "follow-up of bug-a49f41 (SR2-09), refactor round 3, 2026-12-28"
discovered_from = "item:bug-a49f41"
anchors = ["crates/roko-serve/src/routes/showcase/views.rs::manifest", "crates/roko-serve/src/showcase/scope.rs::session_may_access"]
links = { depends_on = [], blocks = [], related = ["bug-a49f41"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn showcase_manifest_reports_the_live_slices_in_force' crates/roko-serve/src/routes/showcase/views.rs && cargo test -p roko-serve --lib showcase_manifest_reports_the_live_slices_in_force"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T17:35:23Z"
commit = "a8eb4d562"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "One rule says whether the live slices are in force, showcase::scope::live_in_force (the config live_enabled key and LIVE_POSTS_OPEN, false until task 9357); session_may_access and GET /api/showcase/manifest (routes/showcase/views.rs::manifest) both use it, so the manifest says live_enabled false while every live post is refused, also after a config reload turns the key on. Red first: showcase_manifest_reports_the_live_slices_in_force read live_enabled true after store_roko_config with the key on. Green: it reads false; live_posts_stay_closed_whatever_live_enabled_says and showcase_session_cannot_post_live_actions_even_with_live_enabled still pass; rcargo test -p roko-serve --lib 959 passed; clippy -D warnings clean."
+++

## Problem

`GET /api/showcase/manifest` reports `live_enabled` as the current config's `[showcase] live_enabled`
(`crates/roko-serve/src/routes/showcase/views.rs::manifest`). Since bug-a49f41 a session may post no live action
whatever that key says (`showcase::scope`, `LIVE_POSTS_OPEN = false`, until task 9357's live run route holds the
caps). Startup refuses `live_enabled = true`, but a config reload (`PUT /api/config`, `POST /api/config/reload`,
the file watcher) can turn it on, and the manifest then says `true` while every live post answers
`403 forbidden_for_session`. The showcase app reads the manifest's `live_enabled` to offer the live controls
(`demo/demo-app/src/pages/showcase/ViewFrame.tsx`, `AuditLottery.tsx`), so it would offer controls that are
refused. Expected: the manifest reports what is in force.

## Why it matters

The manifest is the showcase's one statement of what a visitor can do; it should never promise a refused action.
Noted in bug-a49f41's Notes and reported as a follow-up of SR2-01's round.

## Where

- `crates/roko-serve/src/routes/showcase/views.rs::manifest`: the field.
- `crates/roko-serve/src/showcase/scope.rs::session_may_access`, `LIVE_POSTS_OPEN`: the rule in force.

## Current state

Read from the code at 6cc95ee07; only a reload reaches the wrong answer.

## Plan

1. One rule for whether the live slices are in force, in `showcase::scope`: `live_enabled` and
   `LIVE_POSTS_OPEN`; `session_may_access` and the manifest both use it.
2. A route test: after a reload turns `live_enabled` on, the manifest still says `false`.

## Done when

`showcase_manifest_reports_the_live_slices_in_force` passes, red first, and the `[[verify]]` with it.

## Notes

When 9357 opens the live posts (flips `LIVE_POSTS_OPEN`), the manifest follows the config again with no change
here.
