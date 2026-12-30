+++
id = "find-57a76c"
kind = "finding"
title = "Appendix A's dead pub items in roko-cli, roko-agent, roko-serve, roko-acp, roko-agent-server and roko-mcp-github: no Rust line references them (orphans audit ORPH-20/21)"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli", "roko-agent", "roko-serve", "roko-acp", "roko-agent-server", "roko-mcp-github"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "audit orphans ORPH-20/21 Appendix A (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-21"
anchors = ["crates/roko-agent/src/lifecycle.rs", "crates/roko-agent/src/tool_loop/mod.rs", "crates/roko-cli/src/runner/types.rs", "crates/roko-serve/src/lib.rs", "crates/roko-acp/src/session.rs", "crates/roko-mcp-github/src/lib.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-agent-server/src/features/relay_subscriber.rs && test ! -e crates/roko-agent/src/introspection.rs && test ! -e crates/roko-agent/src/provider/openrouter_meta.rs && ! grep -rqw remove_label crates/roko-mcp-github/src && ! grep -rqw slash_command_allowed_tools crates/roko-acp/src && ! grep -rqE 'pub async fn (run_server|start_server_background)[(]' crates/roko-serve/src && ! grep -rqw -e verify_backup -e process_mesh_signals crates/roko-agent/src && ! grep -rqw -e for_failure -e amber_color_grade crates/roko-cli/src && cargo check -p roko-cli -p roko-agent -p roko-serve -p roko-acp -p roko-agent-server -p roko-mcp-github --all-targets"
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
