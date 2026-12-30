+++
id = "find-f00e2a"
kind = "finding"
title = "Five mechanisms are built and read but never attached: their only setters have no caller (TUI process metrics, routing latency demotion, Hermes/OpenClaw gateway services, MCP error accumulation, skills in prompts)"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli", "roko-agent", "roko-compose"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "found while doing find-57a76c (refactor round 4, 2026-12-30)"
discovered_from = "item:find-57a76c"
anchors = ["crates/roko-cli/src/tui/app/mod.rs::App::set_process_supervisor", "crates/roko-cli/src/dispatch/model_routing.rs::ModelRouter::with_latency_demotion", "crates/roko-agent/src/hermes/http_adapter.rs", "crates/roko-agent/src/openclaw/infer_agent.rs", "crates/roko-agent/src/mcp/handler.rs", "crates/roko-compose/src/role_prompts.rs"]
links = { depends_on = [], blocks = [], related = ["find-57a76c", "find-2630b0", "spec-afe4aa"], supersedes = [], duplicate_of = "" }
+++

## Problem

The orphans audit's Appendix A (ORPH-21) lists several setters as dead pub items. Each is the only writer of state
that a reader in production code checks, so the reader always sees its empty case: the mechanism is built, read
and never attached. find-57a76c kept these setters rather than hard-wire the empty case; each needs a decision to
wire it or delete the mechanism:

- **TUI per-agent process metrics.** `App::set_process_supervisor` (`crates/roko-cli/src/tui/app/mod.rs`) is the only
  writer of `App::process_supervisor`; `collect_sys_metrics_bg` / `collect_process_metrics` return early on `None`,
  so the dashboard never shows a process's CPU or memory.
- **Latency demotion in health-aware routing.** `ModelRouter::with_latency_demotion`
  (`crates/roko-cli/src/dispatch/model_routing.rs`) is the only writer of `latency_registry` and
  `latency_threshold_ms`, which `ModelRouter` passes to `CascadeRouter::route_with_health_scored_among`; both are
  always `None`, so no slow provider is demoted.
- **Hermes and OpenClaw gateway services.** `HermesHttpAgent::with_service` and `OpenClawInferAgent::with_service`
  (`crates/roko-agent/src/hermes/http_adapter.rs`, `crates/roko-agent/src/openclaw/infer_agent.rs`) are the only
  writers of the adapters' `service` field, so `HarnessAdapter::service()` is always `None` and
  `hermes/gateway_service.rs` and `openclaw/gateway_service.rs` (about 950 lines) never run. spec-afe4aa plans the
  Hermes integration that would attach one.
- **MCP error accumulation.** `McpToolHandler::with_error_accumulator` and the resolver's twin
  (`crates/roko-agent/src/mcp/handler.rs`) have callers only in their own tests, so `McpErrorAccumulator` and
  `McpErrorRecord` (`mcp/error_accumulator.rs`) record nothing in a run. find-57a76c deleted the tool loop's half
  (its never-set accumulator field and `ToolLoopOutput::mcp_errors`).
- **Skills in prompts.** roko-compose renders `RoleSystemPromptSpec::relevant_skills` into the
  `relevant_techniques` section, and nothing in roko-cli, roko-acp or roko-serve fills it; find-2630b0 deleted the
  `SkillLibrary` store that was meant to supply them (docs/v3/08-LEARNING.md, loop 5).

## Why it matters

Goal `tooling`, CLAUDE.md rule 2 ("built but never connected"): each looks wired to a reader of the code, and each
reader runs its empty case on every call.

## Where

The files named above.

## Plan

One decision per mechanism (wire it where its reader runs, or delete the setter, the field and the reader's branch),
taken by the lead or Will; then one change each.

## Done when

Each mechanism above is either attached on a production path or gone with its setter, field and reader branch.
