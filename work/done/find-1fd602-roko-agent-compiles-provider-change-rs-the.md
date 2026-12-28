+++
id = "find-1fd602"
kind = "finding"
title = "roko-agent compiles provider_change.rs, the hedged backend and process/mcp.rs, which nothing calls, and a test-only Hermes progress inspector"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-agent"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "e5694fe54"
source = "audit orphans ORPH-05 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-05"
anchors = ["crates/roko-agent/src/lib.rs", "crates/roko-agent/src/process/mod.rs", "crates/roko-agent/src/tool_loop/backends/mod.rs", "crates/roko-agent/src/hermes/mod.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["gap-cd657c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-agent/src/provider_change.rs && test ! -e crates/roko-agent/src/tool_loop/backends/hedged.rs && test ! -e crates/roko-agent/src/process/mcp.rs && ! grep -rqwE 'HedgedBackend|McpLaunch|ProviderChangeTracker' crates/ docs/v3/ && grep -B1 -q 'mod tool_progress_inspector' crates/roko-agent/src/hermes/mod.rs && grep -B1 'mod tool_progress_inspector' crates/roko-agent/src/hermes/mod.rs | grep -q 'cfg(test)' && cargo test -p roko-agent --lib hermes"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T16:49:20Z"
commit = "e5694fe54"
forced = false
evidence = "e5694fe54: deleted roko-agent src/provider_change.rs, src/tool_loop/backends/hedged.rs (HedgedBackend) and src/process/mcp.rs (McpLaunch, normalize_mcp_launch, find_mcp_launch) with their declarations; hermes/tool_progress_inspector.rs is a #[cfg(test)] module with no re-export (only http_adapter.rs fixture test uses it): 837 lines out of crates/, 6 in. Re-checked at 6cc95ee07 with rg -w over crates, apps, tests and docs: no other caller. docs/v3/05-AGENT.md names the real MCP launcher (mcp/bridge.rs discover_mcp_runtime, mcp/client.rs StdioTransport::spawn_with_env). ROKO_MCP_CONFIG env registry entry left to gap-cd657c. rcargo check --workspace --all-targets: 0 warnings; rcargo test -p roko-agent --lib: 2071 passed, 0 failed, 4 ignored."
+++

## Problem

roko-agent compiled three modules with no caller and one used only by a test (orphans audit ORPH-05, refactor round 3):

- `src/provider_change.rs` (`ProviderChangeTracker`, `ProviderChangeEvent`, `AttemptAttribution`,
  `ProviderChangeReason`): only lib.rs's `pub mod` names it.
- `src/tool_loop/backends/hedged.rs` (`HedgedBackend`): only `backends/mod.rs`'s `pub use` names it.
- `src/process/mcp.rs` (`McpLaunch`, `normalize_mcp_launch`, `find_mcp_launch`): only `process/mod.rs`'s
  `pub use` names it; docs/v3/05-AGENT.md described it as how MCP servers launch, which they do through
  `crates/roko-agent/src/mcp/` (`discover_mcp_runtime`, `StdioTransport::spawn_with_env`).
- `src/hermes/tool_progress_inspector.rs` (`ToolProgressInspector`, `HERMES_TOOL_PROGRESS_EVENT`): used only by
  `hermes/http_adapter.rs`'s fixture test; production drops Hermes' `hermes.tool.progress` events.

## Why it matters

Goal `tooling`: dead modules look alive, and the MCP-launch paragraph sent readers to code that never runs.

## Where

The four files, `crates/roko-agent/src/{lib.rs,hermes/mod.rs,process/mod.rs,tool_loop/backends/mod.rs}`,
`docs/v3/05-AGENT.md`.

## Plan

Delete the three dead files and their declarations; compile the inspector for tests only (`#[cfg(test)]` in
`hermes/mod.rs`, no re-export), since moving it into `http_adapter.rs`'s test module touches a provider adapter
another worker is editing; fix docs/v3/05-AGENT.md's MCP rows.

## Done when

The `[[verify]]` passes and roko-agent builds and tests clean.

## Notes

`ROKO_MCP_CONFIG`'s env registry entry (roko-core) had `find_mcp_launch` as its only reader; it is left to
gap-cd657c.
