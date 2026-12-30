+++
id = "bug-6274fc"
kind = "bug"
title = "A deployment made with a per-request backend (a backend override or the caller's own Railway token) is torn down, and its logs read, with serve's default backend"
status = "open"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-serve/deploy"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "found while fixing bug-d42109 (work/r4-waits-serve, 2026-12-30)"
discovered_from = "item:bug-d42109"
anchors = ["crates/roko-serve/src/routes/deployments.rs::teardown_deployment", "crates/roko-serve/src/routes/deployments.rs::get_logs", "crates/roko-serve/src/routes/deployments.rs::create_deployment"]
links = { depends_on = [], blocks = [], related = ["bug-d42109"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_deployment_is_torn_down_with_the_backend_that_made_it' crates/roko-serve/src/routes/deployments.rs && cargo test -p roko-serve --lib a_deployment_is_torn_down_with_the_backend_that_made_it"
+++

## Problem

`POST /api/deployments` deploys with a backend of its own when the request names one (`backend`) or carries the
caller's Railway token (`x-railway-token` header or `railway_token`), and its status poll keeps using that backend.
But `DELETE /api/deployments/{id}` (`teardown_deployment`) and `GET /api/deployments/{id}/logs` (`get_logs`) always
use serve's default backend (`state.deploy_backend`). A worker deployed with a caller's own Railway token is torn
down, and its logs read, with serve's configured token and project, or with the manual backend when serve has no
Railway config: the teardown fails or acts on the wrong account, and the worker keeps running.

## Why it matters

A per-user Railway token is how a caller deploys into their own Railway account; that worker cannot then be torn
down through serve. Found while fixing bug-d42109.

## Where

`crates/roko-serve/src/routes/deployments.rs`: `create_deployment` (the per-request backend), `teardown_deployment`
and `get_logs` (`state.deploy_backend`).

## Current state

Read in the code on 2026-12-30 (work/r4-waits-serve); not run against Railway. The `Deployment` record keeps no
note of which backend made it, and serve keeps a caller's token in no store (it should not keep it on disk).

## Plan

Options: (1) keep the per-request backend in memory with the deployment (as the task token is kept, never on
disk), and use it for teardown and logs, saying after a restart that the caller must send their token again;
(2) accept the caller's token on `DELETE` and `logs` as `create` does, and build the backend from it. (2) needs no
state; (1) also covers the status poll after a restart. A test with the Railway stand-in
(`deploy::railway_api::stand_in`) and two tokens checks which one teardown uses.

## Done when

The `[[verify]]` test passes: a deployment made with a caller's own backend is torn down with that backend.
