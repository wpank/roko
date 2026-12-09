+++
id = "bug-81b194"
kind = "bug"
title = "A prompt run started with POST /api/run could not be stopped over REST, and REST and MCP run_cancel cancelled through different code with different answers"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-serve/runs"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "b3b08024e"
source = "refactor round 2026-12-09, audit finding SERVE-13 (tmp/refactor-2026-12-09/audit/serve.md)"
discovered_from = "agent:audit-serve (refactor round 2026-12-09)"
anchors = ["crates/roko-serve/src/routes/cancel.rs::cancel_run", "crates/roko-serve/src/routes/run.rs::routes", "crates/roko-serve/src/routes/mcp.rs", "crates/roko-serve/src/routes/plans/run_control.rs::cancel_plan_run"]
links = { depends_on = [], blocks = [], related = ["bug-7256b9"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_prompt_run_stops_over_rest' crates/roko-serve/src/routes/run.rs && grep -qw 'fn cancel_run' crates/roko-serve/src/routes/cancel.rs && cargo test -p roko-serve --lib -- a_prompt_run_stops_over_rest run_cancel"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:56:18Z"
commit = "b3b08024e"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "b3b08024e on work/refactor-serve. routes::cancel::cancel_run is the one cancel: plan write, gated prompt run (live, then queued), plan run (live, then queued), then a run whose process stopped. POST /api/run/{id}/cancel (new), POST /api/plans/{id}/cancel and MCP run_cancel all call it and answer the same body ({cancelled, run_id, state}, plus reason/already_ended/ended_at for an ended run and plan_id/cost_usd for a write); the MCP copy of the dispatch and the old plans handler are deleted. Red first: a_prompt_run_stops_over_rest failed with every other roko-serve lib test passing. After: roko-serve passes in full (lib 1113 and every integration test), MCP run_cancel tests unchanged, clippy (CI form) clean."
+++

## Problem

A prompt run started with `POST /api/run` could be stopped only over MCP. `run.rs` registered `POST /run`,
`GET /run/{id}/status` and no cancel, and `POST /api/plans/{id}/cancel` (`cancel_plan_run`) looked only for plan
writes and plan runs, so for a prompt run's id it answered 404 "no active execution for this plan". The MCP
`run_cancel` tool had its own dispatch (`mcp.rs::cancel_run`: plan write, then `run::cancel_background_run`, then
`run::cancel_queued_prompt_run`, then `plans::cancel_plan_run`) and its own reply (`{ run_id, state, reason? }`),
while the REST route answered `{ cancelled: true }` for the same plan run. `cancel_plan_run`'s doc claimed the
route and the tool shared it, which was half true.

## Why it matters

Two entry points with different cancel semantics: a REST client (the portal, the CLI's serve client, scripts)
that starts a prompt run had no way to stop it, and the same id got different answers depending on the door.
`run_cancel` is a Hermes-contract tool.

## Where

- `crates/roko-serve/src/routes/cancel.rs::cancel_run` (new): the one cancel.
- `crates/roko-serve/src/routes/run.rs::routes` (`POST /api/run/{id}/cancel`), `routes/plans.rs` (the plans route).
- `crates/roko-serve/src/routes/mcp.rs` (`run_cancel`), `routes/plans/run_control.rs::cancel_plan_run`.

## Current state

Fixed on branch work/refactor-serve (refactor round 2026-12-09, audit finding SERVE-13).

## Plan

- `routes::cancel::cancel_run(state, id)` looks for `id` as a plan write, a gated prompt run (live, then queued),
  a plan run (live, then queued), then a run whose process stopped, and stops what it finds.
- `POST /api/run/{id}/cancel`, `POST /api/plans/{id}/cancel` and MCP `run_cancel` all call it and answer the same
  body: `{ cancelled: true, run_id, state }`, plus `reason`, `already_ended`, `ended_at` for a run that was over,
  and a plan write's `plan_id` and `cost_usd`. The MCP reply keeps every key it had (`run_id`, `state`, `reason`).
- 404 when nothing has the id; 409 for a run that already ended or an agent's reply.

## Done when

`a_prompt_run_stops_over_rest` (both REST routes stop a live prompt run, the run ends cancelled, a second cancel
is a 409) passes, and the MCP `run_cancel` tests pass unchanged.

## Notes

The 500 ms grace-then-abort in `cancel_plan_run` is bug-7256b9 and stays as it is.
