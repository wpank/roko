+++
id = "gap-6199dd"
kind = "gap"
title = "Serve route modules off the hot paths (meta, showcase bundles, registries, agents, team, jobs, safety, deployments) and the CLI runtime's plan actions still do file I/O on tokio workers"
status = "done"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "M"
subsystem = ["roko-serve/routes"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "36d267f79"
source = "audit async-concurrency ASYNC-08, the part the hot-path fix left (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/async-concurrency.md#ASYNC-08"
anchors = ["crates/roko-serve/src/routes/meta.rs::persist_store", "crates/roko-serve/src/routes/showcase/bundles.rs::Catalog::load", "crates/roko-serve/src/routes/blocking.rs::blocking_io", "crates/roko-cli/src/serve_runtime.rs::on_blocking_pool"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'blocking_io(move || get_me_now' crates/roko-serve/src/routes/team.rs && grep -q 'fn load_vaults_off_worker' crates/roko-serve/src/routes/safety.rs && grep -q 'pub(super) async fn off_worker' crates/roko-serve/src/routes/showcase/views.rs && grep -q 'fn stamp_off_worker' crates/roko-serve/src/routes/auth.rs && grep -q 'persist_store(&path, &changed)' crates/roko-serve/src/routes/meta.rs && grep -q 'persist_local_state(&path, &changed)' crates/roko-serve/src/routes/registries.rs && grep -q 'fn load_transcript_off_worker' crates/roko-serve/src/routes/shared_runs.rs && grep -q 'on_blocking_pool(move || load_effective_roko_config' crates/roko-cli/src/serve_runtime.rs && cargo test -p roko-serve --lib -- routes::team routes::safety routes::showcase routes::meta routes::auth routes::shared_runs routes::agents routes::rbac"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:44:55Z"
commit = "36d267f79"
forced = false
evidence = "36d267f79: the serve route modules off the hot paths do their file I/O on the blocking pool (blocking_io), owned arguments in and the result out: MetaAgentRuntime and RegistryRuntime persist (fsync of file and directory) under their store lock on the pool; the showcase routes answer through views::off_worker (bundle loads and hashes, file and view reads, the admin reload); the team handlers run their locked read-modify-write whole on the pool and role_for_member, asked by the RBAC middleware for each JWT caller, is async; safety vaults and isolation controls, the agents root, share links, the API-key and token registries freshness stat and re-read (stamp_off_worker, read_off_worker) and the generated-plan title rewrite wrap theirs; in roko-cli the runtime estimate_plan, validate_plan_source, save_plan_source, create_plan, revise_plan lookup and decide_effect config load use on_blocking_pool. A scan of every async fn in crates/roko-serve/src/routes finds none that calls std::fs or an std::fs helper outside a blocking closure. Behaviour kept: rcargo test -p roko-serve (lib 963 passed, api_integration 73 and every other integration binary passed), rcargo test -p roko-cli --lib serve/dispatch filters 913 passed; clippy -D warnings clean for roko-serve, roko-serve --features chain (registries) and roko-cli."
+++

## Problem

The ASYNC-08 change moved the request-path file I/O of serve's hot routes onto tokio's blocking pool (the MCP tools a
Hermes host polls, the plan, effects, status and knowledge routes; `routes/blocking.rs::blocking_io`). Route modules
off those paths still call `std::fs` on the worker that serves the request:

- `routes/meta.rs`: `persist_store` writes through `durable_atomic_write`, which fsyncs the file and its directory.
- `routes/showcase/bundles.rs`: `Catalog::load` reads and hashes every bundle under a std `RwLock` on the first
  request after a root change.
- `routes/registries.rs`, `routes/agents.rs`, `routes/team.rs`, `routes/jobs.rs`, `routes/showcase/views.rs`,
  `routes/safety.rs`, `routes/deployments.rs`: reads and writes of their JSON stores.
- roko-cli's runtime (`serve_runtime.rs`): `validate_plan_source`, `save_plan_source`, `estimate_plan`,
  `revise_plan` and `decide_effect`'s config load are `async fn`s with synchronous file bodies.

Each is a person's action or a rare read, so the stall is short and rare, but it is the same hazard: a slow disk or
a large store holds a worker that every other request needs.

## Why it matters

Finishes audit ASYNC-08 (round-3 async audit): no serve handler waits on the disk on a worker.

## Where

The modules above; the helper is `crates/roko-serve/src/routes/blocking.rs::blocking_io`, and roko-cli's runtime has
`on_blocking_pool` in `crates/roko-cli/src/serve_runtime.rs`.

## Current state

Open. The hot paths are done (the ASYNC-08 item); these were left because none is polled.

## Plan

Wrap each module's file reads and writes in `blocking_io` (owned arguments in, the result out), and the runtime's
remaining plan actions in `on_blocking_pool`. `Catalog::load` should load outside its `RwLock` and swap the result
in.

## Done when

No `std::fs::` call in a serve route handler outside a `blocking_io` closure: `rg -n 'std::fs::'
crates/roko-serve/src/routes` lists only helpers that a `blocking_io` closure calls, and tests.

## Notes

Keep each route's reply unchanged.
