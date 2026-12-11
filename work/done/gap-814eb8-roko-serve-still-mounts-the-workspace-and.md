+++
id = "gap-814eb8"
kind = "gap"
title = "roko-serve still mounts the workspace and bench route groups, and eight smaller learn and telemetry reads, whose only caller was the demo app's deleted lab"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "L"
subsystem = ["roko-serve/routes"]
created = 2026-12-10
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "9608e617b"
source = "tmp/refactor-2026-12-09/audit/portal.md PORT-16 (follow-up, refactor round 2026-12-10)"
discovered_from = "agent:re-lab (refactor round 2026-12-10)"
anchors = ["crates/roko-serve/src/routes/workspaces.rs", "crates/roko-serve/src/routes/bench.rs", "crates/roko-serve/src/bench.rs", "crates/roko-serve/src/runtime.rs::CliRuntime"]
links = { depends_on = [], blocks = [], related = ["find-7d9c32", "find-38dbd8", "find-83dd18"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-serve/src/routes/workspaces.rs && test ! -e crates/roko-serve/src/routes/bench.rs && test ! -e crates/roko-serve/src/routes/swe_bench.rs && test ! -e crates/roko-serve/src/bench.rs && ! grep -rq 'run_once_with_config' crates/roko-serve/src crates/roko-cli/src && python3 tools/http_route_inventory.py --check-snapshot"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T01:47:11Z"
commit = "9608e617b"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "9608e617b: routes/workspaces.rs, routes/bench.rs, routes/swe_bench.rs and src/bench.rs are deleted with the workspace registry and GC, the bench run maps and events, CliRuntime::run_once_with_config and run_swe_bench and roko-cli's implementation, and [server].workspace_gc_interval_secs (now a removed config key that still loads). Inventory 444 -> 415 registrations, --check-snapshot passes; rcargo test -p roko-serve --tests passed. The eight smaller reads the title names are split into gap-3c0235."
+++

## Problem

With the demo app's `/lab` deleted (find-38dbd8) and the small lab-only route groups gone (find-7d9c32),
roko-serve still mounts route groups whose only client was the lab:

- `/api/workspaces*` (5 registrations, `routes/workspaces.rs`): ephemeral workspace CRUD for the lab's demo
  scenarios and bench runs.
- `/api/bench/*` (20, `routes/bench.rs`) and `/api/bench/swe/*` (4, `routes/swe_bench.rs`): the lab's Bench pages;
  `roko bench` runs locally without them.
- Smaller learn and telemetry reads the lab called that nothing else calls (checked 2026-12-10 over apps/portal/src,
  demo/demo-app/src, crates/ outside roko-serve, plans/, tools/, deploy/, scripts/ and the Hermes plugin):
  `GET /api/learn(ing)/cascade`, `/api/learn(ing)/cascade-router` (only a stale plan text,
  plans/qa-workflow-validation, names it), `/api/learn(ing)/experiments`, `/api/learn(ing)/provider-outcomes`,
  `/api/learn/router`, `/api/feeds/catalog`, `/api/knowledge/edges`, `/api/statehub/events`.

Kept on purpose: `/api/agents/topology` (the TUI reads it), `/api/shared/{token}` (share receipts; the showcase
preflight checks it), `/api/config`, `/api/health`, `/api/knowledge/entries`, `/api/learn/adaptive-thresholds` and
`/api/learn/efficiency` (the Hermes plugin reads them), and the terminal routes (`/ws/terminal`, a serve feature of
its own, gated by `serve.terminal_enabled`).

## Why it matters

About 4,500 lines of handlers and runners, plus their RBAC rows, OpenAPI stubs and tests, kept for no client
(find-83dd18).

## Where

- Workspaces: `crates/roko-serve/src/routes/workspaces.rs`; `src/state.rs` (`ephemeral_workspaces`,
  `WorkspaceInfo`, `WorkspaceStatus`, `load_workspace_registry`, `persist_workspace_registry`, `insert_workspace`,
  `remove_workspace`); `src/lib.rs::start_workspace_gc`; the config key `[server].workspace_gc_interval_secs`
  (roko-core: delete it with the removed-key handling RD1 used, so old configs still load);
  `tests/workspaces_persistence.rs`; the `/api/workspaces` manifest rows.
- Bench: `routes/bench.rs`, `routes/swe_bench.rs`, `src/bench.rs`; `AppState::active_bench_runs` and
  `active_matrix_runs` with their handles; `src/showcase/idle.rs::work_in_flight`; `CliRuntime::run_once_with_config`
  in `src/runtime.rs`, whose only implementation is roko-cli's `serve_runtime.rs` (with `dispatch_bench_prompt`,
  `simulate_bench_result`, `crate::run::extract_bench_playbook`, the lazily built knowledge and playbook stores and
  a test); the `/api/bench` manifest rows; `tests/route_coverage_matrix.rs`'s bench tests.
- The smaller reads: `routes/learning/mod.rs`, `routes/learning/router_state.rs`, `routes/learning/experiments.rs`,
  `routes/feeds.rs`, `routes/neuro.rs` (or wherever `knowledge/edges` lives), `routes/status/health.rs`.

## Current state

Will approved deleting the lab and the routes only it used on 2026-12-10 (PORT-16). The workspace and bench groups
were left out of the first pass (worker RE5, refactor round 2026-12-10) because they reach into roko-core's config
and roko-cli's serve runtime, which other workers were changing; the smaller reads were not in the audit's
candidate list.

## Plan

1. Re-grep each path for callers first (dynamic URL building can hide one).
2. Workspaces: delete the routes, the registry and its GC, the config key (removed-key path) and the test file.
3. Bench: delete the routes and `src/bench.rs`, the run registries, `run_once_with_config` and roko-cli's
   implementation and helpers in one change.
4. The smaller reads: delete each, keeping a test's coverage where the route was its only way in.
5. For each: manifest rows, OpenAPI stubs, matrix rows, integration tests, `python3 tools/http_route_inventory.py
   --refresh`, docs/v3/26-HTTP-API.md, crates/roko-serve/README.md.

## Done when

The groups are gone, the route inventory check passes, and roko-serve and roko-cli pass their tests and clippy.

## Notes

Follow-up of PORT-16 (refactor round 2026-12-09/10); find-83dd18 holds the other caller-less groups, which need
Will's per-group decisions.
