+++
id = "find-2acc74"
kind = "finding"
title = "About 3,800 lines of safety and plugin machinery that production never switches on: warrant, safety budget, temporal monitor, allowlist guard, spending limiter, authorize_*, roko-plugin tool_registry/trigger_protocol/dependency"
status = "done"
triage = "verified"
severity = "p3"
size = "M"
subsystem = ["roko-agent/safety"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "f1386baaf"
source = "tmp/refactor-2026-12-09/audit/agent-safety.md#SAFE-14"
anchors = ["crates/roko-agent/src/safety/mod.rs::SafetyLayer", "crates/roko-agent/src/safety/capabilities.rs", "crates/roko-plugin/src/lib.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'struct AgentWarrant|struct SafetyBudgetTracker|struct TemporalMonitor|struct AllowlistGuard|struct SpendingLimiter|enum AuthzDecision|fn authorize_call|fn constraints_as_anti_patterns|fn resolve_plugin_dependencies|struct TriggerRegistry' crates/ && test ! -e crates/roko-plugin/src/tool_registry.rs && cargo test -p roko-agent --lib safety::"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T19:34:45Z"
commit = "f1386baaf"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "f1386baaf: deleted safety allowlist/spending/temporal/risk modules, the warrant half of capabilities.rs, AuthzDecision and the authorize_* API, check_contract, constraints_as_anti_patterns, check_plugin_capability, From<PluginTier> for SandboxLevel, and roko-plugin tool_registry/trigger_protocol/dependency; each re-verified unused with rg first. roko-agent lib and integration (2576), roko-plugin (42), roko-acp lib (239) pass; clippy clean"
+++

## Problem

About 3,800 lines of safety and plugin machinery that production never switches on read like live controls:

- roko-agent safety: the OCaps warrant (`AgentWarrant`, `check_capability`, `delegate`, `SafetyLayer::with_warrant`,
  `required_capabilities`), the adaptive safety budget (`risk.rs`: `SafetyBudgetTracker`, `ProposedAction`, Beta and
  Kelly helpers; `with_safety_budget`, `with_shared_safety_budget`), the temporal monitor (`temporal.rs`,
  `with_temporal_monitor`), `allowlist.rs` (`AllowlistGuard`), `spending.rs` (`SpendingLimiter`), the
  `authorize_call`/`authorize_call_with_taint`/`authorize_exec_command` decision API with its `AuthzDecision` and
  confirmation channels, `check_contract`, `constraints_as_anti_patterns`, `check_plugin_capability`,
  `network_capability_from_url`, and `From<PluginTier> for SandboxLevel`. Nothing outside their own module (and
  tests) constructs or calls any of them; `production_safety_chain.rs` said warrant and temporal monitor were
  "enforced when present", but nothing made them present.
- roko-plugin: `tool_registry.rs` (a third `DynamicToolRegistry`), `trigger_protocol.rs` (`TriggerRegistry`, its own
  `TriggerKind`) and `dependency.rs` (`resolve_plugin_dependencies`), named by no file outside themselves; the live
  resolver is `registry.rs`'s `ResolvedRegistryGraph`, and triggers use roko-core's `TriggerKind`.

## Why it matters

Each optional `if let Some(...)` branch in `check_pre_execution` reads like a control that runs; reviewers and docs
writers describe protections that do not exist, and the code costs compile and test time. Audit findings SAFE-14 and
SAFE-15 (tmp/refactor-2026-12-09/audit/agent-safety.md).

## Where

`crates/roko-agent/src/safety/{mod.rs,capabilities.rs,authz.rs,sandbox.rs}`, the deleted
`crates/roko-agent/src/safety/{allowlist,spending,temporal,risk}.rs`, `crates/roko-agent/src/lib.rs`,
`crates/roko-agent/src/dispatcher/production_safety_chain.rs`, `crates/roko-plugin/src/lib.rs` and the deleted
`crates/roko-plugin/src/{tool_registry,trigger_protocol,dependency}.rs`.

## Current state

Deleted on branch work/refactor-safety. Kept: `AuthorizationEvidence`/`AuthorizationSource` (written into staged
effect records by crates/roko-cli/src/effects_apply.rs), `check_plugin_tier`, `ToolPermissionPolicy`,
`check_tool_permission`, `exec_capability_from_command` (keys the exec rate limit).

## Plan

Done.

## Done when

The verify passes: none of the deleted names is defined anywhere in crates/.

## Notes

`roko_agent::AgentWarrant`, `check_capability`, `delegate` and `CapabilityError` were re-exported from lib.rs; no
crate in the workspace or apps/ used them. `ViolationType::BudgetExhausted` stays (a serialized enum).
