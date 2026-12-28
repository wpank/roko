+++
id = "bug-d42109"
kind = "bug"
title = "The Railway API deploy backend tears a worker down with serviceDelete of its deployment id, so DELETE /api/deployments/{id} deletes no service and the worker keeps running"
status = "open"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-serve/deploy"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "found while fixing bug-3e387f (work/r3-small-followups, 2026-12-28)"
discovered_from = "item:bug-3e387f"
anchors = ["crates/roko-serve/src/deploy/railway_api.rs::teardown", "crates/roko-serve/src/deploy/railway_api.rs::trigger_deployment"]
links = { depends_on = [], blocks = [], related = ["bug-3e387f"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn railway_api_teardown_deletes_the_deployments_service' crates/roko-serve/src/deploy/railway_api.rs && cargo test -p roko-serve --lib railway_api_teardown_deletes_the_deployments_service"
+++

## Problem

The Railway API deploy backend cannot tear down a worker it deployed. `RailwayApiBackend::deploy` returns a
`Deployment` whose `id` is the deployment id `serviceInstanceDeployV2` answers (`trigger_deployment`), and `status`
and `logs` use it as one (`deployment(id:)`, `deploymentLogs(deploymentId:)`). But `teardown` passes that id to
`serviceDelete(id:)`, which takes a service id ("Try to delete the service (deployment_id may be a service ID)"), so
`DELETE /api/deployments/{id}` asks Railway to delete a service that does not exist and the worker keeps running.

## Why it matters

A worker that cannot be torn down keeps running, and costing, after serve says it is gone. The railway-api backend is
serve's only cloud deploy backend since bug-3e387f removed the railway-cli one.

## Where

- `crates/roko-serve/src/deploy/railway_api.rs::RailwayApiBackend::teardown` and `::deploy` (`trigger_deployment`).
- `crates/roko-serve/src/routes/deployments.rs::teardown_deployment`, which calls it with the stored id.

## Current state

Read in the code while removing the railway-cli backend (bug-3e387f, work/r3-small-followups, 2026-12-28); not run
against Railway. The service id is known at deploy time (`serviceCreate`'s answer) but is not kept on the
`Deployment`.

## Plan

1. Keep the service id beside the deployment id (a `Deployment` field, persisted in `.roko/deployments.json`, read
   with a default so older files still load), or look the service up from the deployment (`deployment(id:) {
   serviceId }`) before deleting it.
2. Delete the service with its own id; a test with a stand-in GraphQL server checks the id `serviceDelete` gets.

## Done when

The `[[verify]]` test passes: tearing down a deployment deletes the service that deployment belongs to.
