+++
id = "bug-2caf42"
kind = "bug"
title = "The manual deploy backend, serve's default, looks a bundle up by the deployment id but names it after the worker, so every manual deployment reads torn down and its teardown removes nothing"
status = "open"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-serve/deploy"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "found by r4-serve-small while fixing bug-6274fc and bug-5919a2 (refactor round 4 wave 3, 2026-12-30)"
discovered_from = "item:bug-6274fc"
anchors = ["crates/roko-serve/src/deploy/manual.rs::ManualBackend", "crates/roko-serve/src/deploy/mod.rs::create_backend"]
links = { depends_on = [], blocks = [], related = ["bug-6274fc", "bug-5919a2"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_manual_deployment_stays_ready_until_its_teardown_removes_its_bundle' crates/roko-serve/src/deploy/manual.rs && cargo test -p roko-serve --lib a_manual_deployment_stays_ready_until_its_teardown_removes_its_bundle"
+++

## Problem

`ManualBackend`, serve's default deploy backend (`[deploy] backend = "manual"`), writes a worker's bundle
(Dockerfile, README and a `.env` with the worker's environment: its callback and task tokens, and
`ANTHROPIC_API_KEY` when serve has one) to `.roko/deploy-bundles/<worker name>/` and answers the deployment id
`manual-<uuid>`. Its `status` and `teardown` look the bundle up by that id instead (`strip_prefix("manual-")` gives
the uuid, `bundles_dir.join(uuid)`), a folder that never exists. So:

- the status poll `create_deployment` starts asks `status` a few seconds after the deploy, gets `TornDown` (a
  terminal status) and records the fresh deployment as torn down in `GET /api/deployments`;
- tearing it down removes nothing: the bundle, tokens included, stays on disk;
- `ManualBackend::default` puts the bundles under `.roko/deploy-bundles` relative to serve's process working
  directory, not the workspace serve runs for (`--workdir`), so a serve started from another directory writes them
  there.

Read in the code on 2026-12-30 (r4-serve-small, while fixing bug-6274fc and bug-5919a2); not run.

## Why it matters

The manual backend is what `POST /api/deployments` uses unless `[deploy]` names Railway: every worker made with it
reads torn down at once, and its bundle, with live tokens in its `.env`, is never cleaned up and may land outside
the project.

## Where

`crates/roko-serve/src/deploy/manual.rs`: `ManualBackend::default` (`bundles_dir`), `deploy` (names the bundle after
`spec.name`), `status` and `teardown` (look it up by the id); `crates/roko-serve/src/deploy/mod.rs::create_backend`,
which makes it knowing no workspace, and `crates/roko-serve/src/lib.rs::create_deploy_backend`.

## Current state

Open. bug-6274fc's fix makes teardown use the backend that made a deployment, and bug-5919a2's answers a DELETE of a
torn-down deployment without asking its backend; neither changes what the manual backend does.

## Plan

Find the bundle from the deployment: name its folder by the id's uuid (or record the folder in the deployment), so
`status` (which gets only the id) and `teardown` find it. Give `ManualBackend` the workspace's
`.roko/deploy-bundles` (`create_backend` takes the workdir, or serve builds it from `RokoLayout`). Test under a temp
workspace: deploy, `status` is `Ready`, `teardown` removes the bundle, then `status` is `TornDown`.

## Done when

`a_manual_deployment_stays_ready_until_its_teardown_removes_its_bundle` passes: a manual deployment reads ready
until it is torn down, its teardown removes its bundle, and the bundle lives in the workspace.

## Notes

The bundle's `.env` carries secrets by design (the worker needs them); the fix is where it goes and that teardown
removes it, not what it holds.
