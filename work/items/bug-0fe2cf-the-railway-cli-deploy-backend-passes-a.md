+++
id = "bug-0fe2cf"
kind = "bug"
title = "The railway-cli deploy backend passes a worker's secrets (its task and callback tokens, serve's ANTHROPIC_API_KEY) as railway command-line arguments, which ps, its debug log and its error show"
status = "open"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-serve/deploy"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "follow-up of SR2-01 (bug-343df3), refactor round 3, 2026-12-28"
discovered_from = "item:bug-343df3"
anchors = ["crates/roko-serve/src/deploy/railway_cli.rs::RailwayCliBackend::deploy", "crates/roko-serve/src/deploy/railway_cli.rs::RailwayCliBackend::railway_cmd"]
links = { depends_on = [], blocks = [], related = ["bug-343df3"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn deploy_variables_reach_railway_on_stdin_not_in_its_arguments' crates/roko-serve/src/deploy/railway_cli.rs && cargo test -p roko-serve --lib deploy_variables_reach_railway_on_stdin_not_in_its_arguments"
+++

## Problem

serve's `railway-cli` deploy backend (`[deploy] backend = "railway-cli"`, or `"backend": "railway-cli"` on
`POST /api/deployments`) sets each of a worker's variables with
`railway variables set KEY=VALUE --service <id>`, so every value is a command-line argument of the `railway`
process. The variables are the worker's secrets: its task token (`ROKO_WORKER_TOKEN`, SR2-01), its callback token,
and serve's own `ANTHROPIC_API_KEY`, which `create_deployment` forwards. Any user of the machine reads a
process's arguments (`ps`), and the backend repeats them: `railway_cmd` logs `args` at debug, and its error,
which `create_deployment` returns in the 500 body (`deploy failed: …`), says `railway <args> failed`.

## Why it matters

A secret in an argument is readable by every local user and lands in logs and an API response. Found while fixing
SR2-01 (bug-343df3), which added the task token to the variables.

## Where

- `crates/roko-serve/src/deploy/railway_cli.rs::RailwayCliBackend::deploy` (the variable loop) and
  `railway_cmd` (the debug log and the error).

## Current state

The Railway CLI reads a variable's value from stdin with `railway variable set <KEY> --stdin`: one key per
call, the value read to EOF with a trailing newline trimmed, and an empty one refused (railwayapp/cli
`src/commands/variable.rs`, `read_value_from_stdin`). It shipped in the same change that added the
`variable set` subcommand the backend already uses (railwayapp/cli #761), and Railway CLI 4.44.0 has it. The
CLI takes no variable value from its environment.

## Plan

1. Set each variable with `railway variable set <KEY> --stdin --service <id>` and write the value to the
   child's stdin, concurrently with reading its output (a CLI that exits without reading closes the pipe; its
   exit status says why).
2. Arguments then hold names only, so the debug log and the error name no value.
3. Test with a stand-in `railway` that records its arguments and what it read.

## Done when

`deploy_variables_reach_railway_on_stdin_not_in_its_arguments` passes, red first, and the `[[verify]]` with it.

## Notes

The backend's other commands (`service create`, `up --image`) are not Railway CLI commands; that is a separate
item.
