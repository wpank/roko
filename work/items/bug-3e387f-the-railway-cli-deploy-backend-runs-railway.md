+++
id = "bug-3e387f"
kind = "bug"
title = "The railway-cli deploy backend runs railway service create and railway up --image, which the Railway CLI does not have, so it cannot deploy a worker"
status = "open"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-serve/deploy"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "found while fixing bug-0fe2cf (refactor round 3, 2026-12-28)"
discovered_from = "item:bug-0fe2cf"
anchors = ["crates/roko-serve/src/deploy/railway_cli.rs::RailwayCliBackend::deploy"]
links = { depends_on = [], blocks = [], related = ["bug-0fe2cf"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn railway_cli_deploy_uses_commands_the_railway_cli_has' crates/roko-serve/src/deploy/railway_cli.rs && cargo test -p roko-serve --lib railway_cli_deploy_uses_commands_the_railway_cli_has"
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
