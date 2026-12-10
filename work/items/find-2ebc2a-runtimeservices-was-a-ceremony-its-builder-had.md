+++
id = "find-2ebc2a"
kind = "finding"
title = "RuntimeServices was a ceremony: its builder had no production caller, the non-plan entry point only validated and logged, roko graph run built it with for_test and dropped it, and serve's build_with_runtime_services had no caller (about 3,000 lines)"
status = "open"
triage = "verified"
severity = "p2"
goal = "truth"
size = "M"
subsystem = ["roko-execution"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "audit engine ENG-08 (refactor round 2026-12-09), option (a) approved by Will 2026-12-10"
discovered_from = "agent:refactor-2026-12-09 RE3 (services)"
anchors = ["crates/roko-execution/src/lib.rs", "crates/roko-serve/src/service_factory.rs", "crates/roko-cli/src/commands/graph.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["gap-8dae52"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'RuntimeServicesBuilder|build_non_plan_services|build_with_runtime_services|NonPlanServiceRequest|validate_service_request|overrides_for_(chat|acp|workflow)' crates --include='*.rs' && cargo check -p roko-execution -p roko-acp -p roko-serve"
+++

## Problem

`RuntimeServices` was documented as "the service facade for CLI, serve and ACP" (CLAUDE.md's component table,
roko-execution's crate doc, the workspace `Cargo.toml` comment), but nothing consumed it:

- `RuntimeServicesBuilder::{new, from_config}` had no production caller; `roko graph run` built one with
  `RuntimeServicesBuilder::for_test(AuthoredGraph)` and dropped the result (`let _services = …`).
- `build_non_plan_services` was `validate_service_request` plus a debug log. Chat (`chat.rs`), `ChatAgentSession::new`
  (`chat_session.rs`) and ACP's `SessionManager::new` called it to log an instance id; ACP logged
  "continuing with degraded state" on an error that degraded nothing. `ChatSessionServiceAdapter` had no caller.
- `ServiceFactory::build_with_runtime_services` (roko-serve) had no caller.
- The profile matrix (`profiles.rs`), `ExecutionOverrides`/`overrides_for_*`, and the dispatch, prompt, guards,
  extensions, observation and lifecycle bundles existed only for the builder.

## Why it matters

About 3,000 lines every reader took for the wiring hub, while each surface wires its own services: the plan runner
in `graph_execution/plan_runner.rs`, serve in roko-serve's `service_factory.rs`, ACP in roko-acp's `session.rs`.
Engine audit ENG-08; Will chose option (a), delete it, on 2026-12-10. gap-8dae52 framed the opposite direction
(finish the migration) and is superseded by this deletion.

## Where

- `crates/roko-execution/src/` (builder, runtime_services, profiles, overrides, guards, extensions, observation,
  lifecycle, dispatch/, prompt/, snapshots/), `crates/roko-execution/src/lib.rs`
- `crates/roko-serve/src/service_factory.rs::ServiceFactory::build_with_runtime_services`
- Call sites: `crates/roko-cli/src/commands/graph.rs`, `chat.rs`, `chat_session.rs`, `run.rs` (tests),
  `crates/roko-acp/src/session.rs::SessionManager::new`

## Current state

Done on work/refactor-services: the builder, the non-plan facade, the profile matrix, the override helpers, the
bundles and the ceremonial call sites are deleted, with roko-execution's now-unused dependencies. roko-execution
keeps the two modules something uses: `diagnostics` (doctor, plan preflight, `roko config doctor`, chat's
`/doctor`) and `authored_graph` (`roko graph run`). `RuntimeProfile` had no reader outside the deleted code, so it
went too. The docs/v3 depth page `runtime-services-builder.md` is deleted; RE6 rewrites the docs/v3 prose.

## Plan

Delete; nothing to migrate.

## Done when

The verify passes: none of the deleted names is left in `crates/`, and roko-execution, roko-acp and roko-serve
build.

## Notes

CLAUDE.md's "Runtime services" component row and the roko-execution key-crates row still describe the builder; the
lead edits CLAUDE.md.
