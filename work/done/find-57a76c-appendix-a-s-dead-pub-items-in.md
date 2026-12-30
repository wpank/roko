+++
id = "find-57a76c"
kind = "finding"
title = "Appendix A's dead pub items in roko-cli, roko-agent, roko-serve, roko-acp, roko-agent-server and roko-mcp-github: no Rust line references them (orphans audit ORPH-20/21)"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli", "roko-agent", "roko-serve", "roko-acp", "roko-agent-server", "roko-mcp-github"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "c58b9dbd4"
source = "audit orphans ORPH-20/21 Appendix A (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-21"
anchors = ["crates/roko-agent/src/lifecycle.rs", "crates/roko-agent/src/tool_loop/mod.rs", "crates/roko-cli/src/runner/types.rs", "crates/roko-serve/src/lib.rs", "crates/roko-acp/src/session.rs", "crates/roko-mcp-github/src/lib.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-agent-server/src/features/relay_subscriber.rs && test ! -e crates/roko-agent/src/introspection.rs && test ! -e crates/roko-agent/src/provider/openrouter_meta.rs && ! grep -rqw remove_label crates/roko-mcp-github/src && ! grep -rqw slash_command_allowed_tools crates/roko-acp/src && ! grep -rqE 'pub async fn (run_server|start_server_background)[(]' crates/roko-serve/src && ! grep -rqw -e verify_backup -e process_mesh_signals crates/roko-agent/src && ! grep -rqw -e for_failure -e amber_color_grade crates/roko-cli/src && cargo check -p roko-cli -p roko-agent -p roko-serve -p roko-acp -p roko-agent-server -p roko-mcp-github --all-targets"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T16:42:43Z"
commit = "4f571c193"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "Re-checked the Appendix A rows of roko-cli, roko-agent, roko-serve, roko-acp, roko-agent-server and roko-mcp-github at b983bde81 with the audit scan (146 still dead) and rg -n per name; deleted 113, one commit per crate: 5d83bddf3 mcp-github (1), 16e478da2 agent-server (3, with the unreachable relay_subscriber module), df465f716 acp (6), 67077cb51 serve (10, with JwksCache::new/with_timeout and ServerBuilder::run), eef83c42e agent (36, with introspection.rs, openrouter_meta.rs, the tool loop monitor and MCP-error drain and the dispatcher safety-denial callback that no build ever set), 4f571c193 cli (57, plus the next layer); the scan reruns to a fixpoint. -2,719 lines net of code across the six crates, docs/v3 updated. 33 rows kept, listed with reasons in the body Notes (held gap-ebd656/gap-799698, open gap-362b00/gap-aabeff/spec-afe4aa plans, parked code, a template false positive, three only-writers filed as bug-2f8bf5 and find-f00e2a, other round-4 workers files, test harness helpers). Verify static part passes; rcargo check --workspace --all-targets 0 warnings; clippy --workspace -D warnings, nightly fmt, layer check, the CI parked-feature builds and the chain workspace all pass; route inventory unchanged; tests: mcp-github 43, agent-server 119, acp 259, serve 1170, agent 2258, cli 4414 passed, 0 failed."
+++

## Problem

The orphans audit (`tmp/refactor-2026-12-09/r3/audit/orphans.md`, ORPH-20 and ORPH-21, Appendix A) lists public
items with no reference on any Rust line. Re-checked at b983bde81 with the audit's method (a name is dead when every
non-comment, non-`pub use`, non-`mod` Rust line that holds it is its own `pub` definition), the rows in roko-cli,
roko-agent, roko-serve, roko-acp, roko-agent-server and roko-mcp-github come to 141 items plus five that sit only
in multi-line `pub use` lists. Round 3 had already deleted six of the audit's rows (`stats_by_caller`,
`stats_by_provider`, `AgentEventStream`, `with_cost_budget`, `run_dream_cycle_now`, `forward_to`).

rustc's dead-code lint never fires on a reachable `pub` item, so each of these stays green in CI with no caller.
Deleting one can leave the next layer dead (a type only the deleted function used, a field only a deleted builder
set), which the audit's name scan, rerun per crate, and the compiler find.

## Why it matters

Goal `tooling`: dead public API reads as wired behaviour (a builder that attaches a monitor nothing attaches, a
callback documented as recording safety denials that nothing registers) and sends the next reader to code that
never runs.

## Where

The Appendix A rows for `crates/roko-cli/`, `crates/roko-agent/`, `crates/roko-serve/`, `crates/roko-acp/`,
`crates/roko-agent-server/` and `crates/roko-mcp-github/`, and the docs/v3 pages that name them.

## Plan

One commit per crate: delete each row that is still dead at current main, then rerun the scan and the compiler
until neither finds a new layer. Keep the rows a held item plans to use, the ones an external contract or a parked
feature needs, false positives, and the files other round-4 workers are editing.

## Done when

The `[[verify]]` passes: representative rows in each crate are gone and the six crates check with all targets.

## Notes

Rows kept (33 of 146), and why:

- A held item names them: `RunnerEvent::conductor_intervention` (gap-ebd656), `with_ceiling_overlay` (gap-799698
  plans to wire it).
- An open item plans to use them: `roko_agent::file_cache`'s `prompt_cache_key` and `global_file_cache`
  (gap-362b00, option A; it asks before removing the cache), `AGENT_OUTPUT_PAGE_SIZE` (gap-aabeff), the Hermes and
  OpenClaw adapters' `with_service` (the gateway services spec-afe4aa's Hermes integration would attach).
- Each is the only writer of state a reader uses, so deleting it would hard-wire the empty case:
  `StreamingState::update_usage` (bug-2f8bf5), `App::set_process_supervisor`, `ModelRouter::with_latency_demotion`
  (find-f00e2a).
- Parked code (decision 9201): `aggregated_pheromones` (groups), `cognitive_clock_sinks` (cognitive-clock).
- Not an item: scaffold.rs `DOMAIN_NAME` is text in the scaffold's template.
- Files other round-4 workers were changing: roko-agent `model_call_service.rs` (3), `claude_cli_agent.rs` (2),
  `provider/anthropic_api/tool_loop.rs` (1); roko-agent-server `lib.rs` (`heartbeat_interval`); roko-cli
  `daemon.rs` (4), `graph_execution/delivery.rs` (1), `orchestrator/worktree/mod.rs` (1), and
  `spawn_shared_agent_bridge(_controlled)` (spec-3cb55d analyses the latter).
- Test-harness helpers in `crates/roko-cli/tests/` (5): out of scope.

Left for other crates' owners: the deletions leave roko-core's `DEFAULT_RESPONSE_CACHE_TTL_MS`,
`DEFAULT_RUNNER_RETRY_BACKOFF_SHIFT_CAP` and `DEFAULT_RUNNER_RETRY_BACKOFF_MULTIPLIER_FALLBACK` with no user, and
roko-learn's `AgentEvent::SafetyDenial` with no producer (its producer was the dispatcher's never-registered
safety-denial callback).
