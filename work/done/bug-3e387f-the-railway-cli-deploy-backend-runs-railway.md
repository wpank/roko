+++
id = "bug-3e387f"
kind = "bug"
title = "The railway-cli deploy backend runs railway service create and railway up --image, which the Railway CLI does not have, so it cannot deploy a worker"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-serve/deploy"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "89cd14415"
source = "found while fixing bug-0fe2cf (refactor round 3, 2026-12-28)"
discovered_from = "item:bug-0fe2cf"
anchors = ["crates/roko-serve/src/deploy/mod.rs::create_backend"]
links = { depends_on = [], blocks = [], related = ["bug-0fe2cf"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-serve/src/deploy/railway_cli.rs && ! grep -rqE 'RailwayCliBackend|mod railway_cli|railway_cli::' crates/ --include='*.rs' && grep -qw 'fn the_railway_cli_backend_is_not_offered' crates/roko-serve/src/deploy/mod.rs && cargo test -p roko-serve --lib the_railway_cli_backend_is_not_offered"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:09:26Z"
commit = "c4d6b431b"
forced = false
evidence = "c4d6b431b: removed rather than fixed, as the item Update says. The railway-api backend makes every deploy the CLI backend offered (the same DeployBackend operations through Railway GraphQL API, which roko deploy railway uses too), and the CLI backend never deployed: railway service create, railway up --image and railway status --service are not commands of Railway CLI 4.44 (checked with railway --help only; nothing deployed). deploy/railway_cli.rs is deleted with its test and its create_backend arm; create_backend refuses railway-cli with: unknown deploy backend: railway-cli (the backends are railway-api and manual), so POST /api/deployments answers 400 and a config naming it falls back to manual with a warning; the [deploy] config docs, the route field doc, docs/v3/32-DEPLOYMENT.md and the docs/v2 sample no longer offer it. Red first: the_railway_cli_backend_is_not_offered failed because railway-cli was accepted; it passes now. rcargo test -p roko-serve 1167 passed, 0 failed; clippy -D warnings and nightly fmt clean."
+++

## Problem

serve's `railway-cli` deploy backend runs Railway CLI commands that the Railway CLI does not have, so its
`deploy` fails at its first step:

- `railway service create --name <name> --json`: `railway service` has `list`, `delete`, `link`, `status`,
  `logs`, `redeploy`, `restart`, `scale` (and, upstream, `source`), no `create`. A service is created with
  `railway add --service <name> [--image <image>] [--json]`.
- `railway up --image <image> --service <id> --detach`: `railway up` deploys a directory and has no `--image`;
  an image service is made with `railway add --image`.

Checked against Railway CLI 4.44.0 (`railway service --help`, `railway up --help`, `railway add --help`) and
railwayapp/cli's `src/commands/service.rs` and `up.rs` at master (v5.91.2). The `status`, `logs` and
`teardown` commands were not checked in depth.

## Why it matters

`[deploy] backend = "railway-cli"` (or `"backend": "railway-cli"` on `POST /api/deployments`) cannot deploy a
worker; the 500 it answers says only that `railway service create` failed.

## Where

- `crates/roko-serve/src/deploy/railway_cli.rs::RailwayCliBackend::deploy`.

## Current state

Found while fixing bug-0fe2cf (the backend's variables now go on stdin). No test runs the real CLI; the
backend's test uses a stand-in that answers whatever it is asked.

## Plan

1. Create the service with `railway add --service <name> --image <image> --json` and read its id from the
   JSON; set the variables as bug-0fe2cf does (names in arguments, values on stdin; `add --variables` would put
   them back in the arguments); trigger the deploy with `railway redeploy` or the variable change, per the CLI's
   current behaviour.
2. Check `status --json`'s and `logs`' flags and output against the CLI the same way.
3. A test with a stand-in that refuses unknown commands, so the backend's command lines are checked.

## Done when

`railway_cli_deploy_uses_commands_the_railway_cli_has` passes, and the `[[verify]]` with it.

## Notes

The Railway API backend (`railway-api`) is unaffected: it uses GraphQL.

## Update 2026-12-28: removed, not fixed

The Railway API backend (`railway-api`, `crates/roko-serve/src/deploy/railway_api.rs`) makes every deploy the CLI
backend offered: it implements the same four `DeployBackend` operations (create a service from `[deploy]
worker_image` in the configured project, set its variables, deploy it; status; teardown; logs) through Railway's
GraphQL API, which `roko deploy railway` uses too. The CLI backend never deployed a worker: besides `service create`
and `up --image`, its `status` ran `railway status --service <id> --json`, and Railway CLI 4.44's `railway status`
takes no `--service` (`railway service status` does). All it offered beyond the API backend was authenticating with
the CLI's own login and its linked project instead of a token and project and environment ids, which a Railway
account token and the `[deploy]` ids (or `POST /api/deployments`' per-request token) give the API backend.

So it is deleted (work/r3-small-followups): `railway_cli.rs` with its test, its `create_backend` arm, and its mentions
in the `[deploy]` config docs, the deployments route and docs/v3/32-DEPLOYMENT.md (and the superseded docs/v2 sample).
`create_backend("railway-cli")` is now refused with "unknown deploy backend: railway-cli (the backends are railway-api
and manual)": `POST /api/deployments` answers 400 with it, and a `[deploy] backend = "railway-cli"` config makes serve
warn and fall back to `manual`, as for any unknown name. Checked against `railway --help` of Railway CLI 4.44.0 only
(`service`, `add`, `up`, `status`, `logs`, `redeploy`, `variable set`); nothing was deployed. The `[[verify]]` is now
the deletion's check: `the_railway_cli_backend_is_not_offered`.
