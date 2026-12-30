+++
id = "find-f00e2a"
kind = "finding"
title = "Five mechanisms are built and read but never attached: their only setters have no caller (TUI process metrics, routing latency demotion, Hermes/OpenClaw gateway services, MCP error accumulation, skills in prompts)"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli", "roko-agent", "roko-compose"]
created = 2026-12-30
updated = 2026-12-31
last_verified = 2026-12-31
last_verified_rev = "a5e5f5569"
source = "found while doing find-57a76c (refactor round 4, 2026-12-30)"
discovered_from = "item:find-57a76c"
anchors = ["crates/roko-cli/src/tui/app/mod.rs::App::set_process_supervisor", "crates/roko-cli/src/dispatch/model_routing.rs::ModelRouter::with_latency_demotion", "crates/roko-agent/src/hermes/http_adapter.rs", "crates/roko-agent/src/openclaw/infer_agent.rs", "crates/roko-agent/src/mcp/handler.rs", "crates/roko-compose/src/role_prompts.rs"]
links = { depends_on = [], blocks = [], related = ["find-57a76c", "find-2630b0", "spec-afe4aa", "find-e585aa"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqwE 'set_process_supervisor|with_latency_demotion|HermesGatewayService|OpenClawGatewayService|McpErrorAccumulator|relevant_skills|relevant_techniques' crates --include='*.rs' && cargo check -p roko-cli -p roko-agent -p roko-compose -p roko-learn -p roko-acp --all-targets"

[closed]
at = 2026-12-31
at_ts = "2026-12-30T23:32:25Z"
commit = "a5e5f5569"
forced = false
evidence = "5 commits on work/r4-dead-code-2, one per mechanism, Rust -3351/+126 and docs and snapshots -1221/+98, each following the lead decision of 2026-12-30 recorded on the item: 5e1de3b9c MCP error accumulation deleted (McpErrorAccumulator, McpErrorRecord, both setters, the recording branch; the two error tests now check the call tool error). e326e3d73 Hermes and OpenClaw gateway services deleted: spec-afe4aa is open but its plan does not build on them (phase 5 adds a new LocalInferenceManager, its file list names neither service, phase 11A only notes the Hermes one exists); gone with the HarnessService contract and harness/service.rs, HarnessAdapter::service, HarnessProbe::service_status, the two service HarnessError variants and HermesConfig gateway settings nothing set or read. 032615dbd latency demotion deleted: nothing a plan run holds records latencies (latency-stats.json has no writer; serve fills an in-memory registry only from operator probes in its own process); gone with the CascadeRouter latency parameters and branch every caller passed None to. 04148ed04 TUI process metrics deleted: roko plan run --tui holds no ProcessSupervisor (only roko-serve builds one); gone with the collector branch and the Procs sub-tab, which could only show its empty state. a5e5f5569 skills in prompts deleted with the whole relevant_techniques section (its playbook half was never handed anything either), PromptBuild::playbook_hits, roko-learn skill_library and the dashboard SkillLibrary row; kept the task skills hint that reads a hand-written .roko/learn/skills.json (gap-404fdb); 26 prompt snapshots regenerated, the diff only the removed section and fixture sentence. Docs: 08-LEARNING loop 5, 06-COMPOSITION and depth pages, roko-learn and roko-compose READMEs. Checks on the branch tip: verify static part passes and its cargo check passes; rcargo check --workspace --all-targets 0 warnings; tests roko-agent 2216, roko-learn 1122, roko-acp 260, roko-compose 154, roko-cli 4416 passed, 0 failed; clippy --workspace --no-deps -D warnings and -p roko-cli -p roko-serve clean; nightly fmt --check clean; the 12 parked-feature checks CI runs pass with 0 warnings; work.py check 0 problems. Filed find-e585aa (GraphExecutionControlAdapter is test-only)."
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

## Notes

Lead decision 2026-12-30, one per mechanism, and what work/r4-dead-code-2 (round 4 wave 3) did with each:

1. **TUI per-agent process metrics.** Decision: wire `App::set_process_supervisor` only if `roko plan run --tui`
   already holds the run's `ProcessSupervisor` in the dashboard's process, so passing it is a call, not new
   plumbing; otherwise delete the setter, the field and the collector's branch. It does not: only roko-serve's
   state builds a `ProcessSupervisor`, and a plan run's TUI thread gets the run's StateHub alone
   (`graph_execution/plan_runner/plan_set_driver.rs`); `roko dashboard` and the serve client's TUI hold none.
   Deleted: the setter, the field, the sampler's process branch and its carriers (`SysSnapshot::process_metrics`,
   `ProcessMetricSample`, `merge_process_metrics`), `TuiState::process_metrics` with `ProcessMetrics`, and the
   dashboard's Procs sub-tab, their only reader, which could only say "No processes running" (its `P` key, help
   line, `procs_scroll`, scroll target). Conductor and Inbox are sub-tabs 7 and 8.
2. **Latency demotion.** Decision: wire `ModelRouter::with_latency_demotion` only if production already records
   provider latencies in a registry some code fills and that can be handed to the router; otherwise delete the
   setter, the fields and the router's latency branch. Nothing a plan run holds is filled:
   `.roko/learn/latency-stats.json` has no writer, and roko-serve's in-memory `LatencyRegistry` is filled only
   by operator provider probes in serve's process, which builds no `ModelRouter`. Deleted: the setter and both
   fields, and `CascadeRouter`'s latency parameters and branch in `route_with_health_scored`,
   `route_with_health_scored_among` and `health_scored_among`, which every caller passed as `None`.
3. **Hermes and OpenClaw gateway services.** Decision: keep them only if spec-afe4aa is open and its plan uses
   them as building blocks, then note that they wait for it; otherwise delete. spec-afe4aa is open, but its plan
   (`tmp/backlog/172-deep-hermes-nous-integration.md`) does not build on them: phase 5's local inference
   lifecycle is a new `LocalInferenceManager`, its file list names neither service, and the only mention is
   phase 11A's (P3, future) note that `HermesGatewayService` exists; OpenClaw's service is not in it. Deleted:
   both services, both `with_service` setters and `service` fields, `HermesHttpAgent::is_managed`, the
   `service()` overrides, and what only they used: the `HarnessService` trait and `harness/service.rs`,
   `HarnessAdapter::service`, `HarnessProbe::service_status`, `HarnessError::ServiceStartTimeout` and
   `ServiceUnhealthy`, and `HermesConfig`'s gateway lifecycle settings (`crash_recovery`, `auto_start_gateway`,
   `gateway_port`, `gateway_url`), which nothing set or read. Phase 11 of spec-afe4aa, if it is picked up, would
   start a gateway from scratch or from git history (the services are at 9d6877e56).
4. **MCP error accumulation.** Decision: delete. Deleted `McpErrorAccumulator`, `McpErrorRecord`
   (`mcp/error_accumulator.rs`), both setters and the handler's recording branch; the two error tests check the
   call's tool error instead.
5. **Skills in prompts.** Decision: delete `RoleSystemPromptSpec::relevant_skills` and the `relevant_techniques`
   section, and follow the chain unless production still reads or writes it. Deleted: the skills and the whole
   section, whose playbook half nothing handed anything either (`relevant_playbooks`, `with_playbooks`,
   `PromptBuild::playbook_hits`); roko-learn's `skill_library` (`Skill`, `SkillUpdate`, `evolve_skills`); the
   dashboard Learning view's `SkillLibrary` row. Kept: a plan task's `skills` hint, which production still reads:
   it puts the summaries of the skills a person wrote to `.roko/learn/skills.json` in the task prompt's
   `## Skills` section (gap-404fdb; roko-cli `dispatch/prompt_builder.rs`, as JSON). docs/v3/08-LEARNING.md
   (loop 5) and the crate READMEs say so.

Found on the way: roko-cli's `GraphExecutionControlAdapter`, whose Cancel branch would shut agents down through a
`ProcessSupervisor`, is itself constructed only by its tests (find-e585aa).
