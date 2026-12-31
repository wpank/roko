+++
id = "bug-5919a2"
kind = "bug"
title = "DELETE /api/deployments/{id} marks a deployment torn down in serve's memory only: it never writes deployments.json, so after a restart the deployment is back with its old status"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-serve/deploy"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "b35d032bb"
source = "found while fixing bug-d42109 (work/r4-waits-serve, 2026-12-30)"
discovered_from = "item:bug-d42109"
anchors = ["crates/roko-serve/src/routes/deployments.rs::teardown_deployment"]
links = { depends_on = [], blocks = [], related = ["bug-d42109"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_torn_down_deployment_stays_torn_down_after_a_reload' crates/roko-serve/src/routes/deployments.rs && cargo test -p roko-serve --lib a_torn_down_deployment_stays_torn_down_after_a_reload"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T22:13:50Z"
commit = "b896728c9"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "b896728c9: teardown_deployment (routes/deployments.rs) writes .roko/deployments.json after it sets the status to torn_down (persist_deployments, as create and the status poll do), so a serve that restarts reads the worker torn down, not live; and a DELETE of a deployment already torn down answers 200 torn_down without asking its backend again. Red first: a_torn_down_deployment_stays_torn_down_after_a_reload read the deployment back as Creating after a reload of deployments.json; it passes now, and two DELETEs ask the Railway stand-in for one ServiceDelete. rcargo test -p roko-serve (lib 998, integration 202, doc 1) passed; clippy -p roko-serve -D warnings and nightly fmt clean."
+++

## Problem

`DELETE /api/deployments/{id}` (`teardown_deployment`) tears the deployment down through its backend and sets its
status to `torn_down` in serve's memory, but never writes `.roko/deployments.json`: unlike `create_deployment` and
the status poll, it does not call `persist_deployments`. After a serve restart, `load_persisted_deployments` reads
the file and the deployment is back with the status it had before the teardown (`ready`, say): `GET
/api/deployments` lists a worker that is gone as live, and a second `DELETE` asks the backend to tear it down again.

## Why it matters

The deployments list is what a person reads to know which workers run and cost money; after a restart it says a
torn-down worker runs. Found while fixing bug-d42109.

## Where

`crates/roko-serve/src/routes/deployments.rs::teardown_deployment` (the status update after the backend's
teardown) and `persist_deployments` in the same file.

## Current state

Read in the code on 2026-12-30 (work/r4-waits-serve); not run against a restart.

## Plan

Call `persist_deployments(&state).await` after the status update, as the status poll does. Test through the route:
insert a deployment, `DELETE` it, clear the in-memory map, `load_persisted_deployments`, and check the status is
`torn_down`.

## Done when

The `[[verify]]` test passes: a torn-down deployment stays torn down across a reload of `deployments.json`.
