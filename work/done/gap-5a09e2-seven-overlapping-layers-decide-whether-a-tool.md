+++
id = "gap-5a09e2"
kind = "gap"
title = "Seven overlapping layers decide whether a tool may run; known roles get an exact-name denylist that misses MCP and plugin tools with the same power"
status = "done"
triage = "verified"
last_verified = 2026-12-15
last_verified_rev = "f5ef05b24"
severity = "p2"
size = "L"
subsystem = ["roko-agent/safety"]
created = 2026-12-09
updated = 2026-12-15
source = "tmp/refactor-2026-12-09/audit/agent-safety.md#SAFE-10"
anchors = ["crates/roko-agent/src/safety/mod.rs::SafetyLayer", "crates/roko-agent/src/dispatcher/mod.rs::ToolDispatcher", "crates/roko-std/src/roles.rs::RoleToolProfile"]
links = { depends_on = [], blocks = [], related = ["bug-bd4039", "gap-da31f2", "q-d5b61d"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn effective_tool_policy_table' crates/roko-agent/src && grep -rqw 'struct EffectiveToolPolicy' crates/roko-agent/src && cargo test -p roko-agent --lib effective_tool_policy_table"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T14:52:13Z"
commit = "f5ef05b24"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "L"
claimed_at = "2026-12-15T12:25:14Z"
forced = false
evidence = "EffectiveToolPolicy (crates/roko-agent/src/safety/tool_policy.rs) is computed per call and asked once, in ToolDispatcher::dispatch: names from the contract, task lists and role globs, then capabilities; a tool outside roko-std's sixteen needs the grant the role's profile implies unless a list names it. Role restrictions are written once (YAMLs name no tools; load_for_role adds roko-std's profile). Deleted ToolPermissionPolicy, the permission list, hardened_default, the dispatcher's filter/capability steps and the contract's own name checks. effective_tool_policy_table pinned today's decisions (4cc183133) and now shows the MCP/plugin cells that close; rcargo test -p roko-agent (lib 2,060 passed), -p roko-acp, roko-cli safety tests and touched lib tests pass; clippy clean. Left: gap-6cbbe6."
+++

## Problem

Whether a tool may run is decided by seven overlapping layers, so no one can audit a role's effective permissions in
one place:

1. `SafetyLayer::tool_permission_policy` + `tool_permission_list` (fail-closed `[]` by default, but `with_role` and
   `with_contract` set it to `*` for any role, so it bites only before a role is set);
2. the TOML `role_tools` glob whitelist (`[agent.roles.<role>] tools`);
3. the contract's `allowed_tools` + `ForbiddenTools` (every bundled contract has `allowed_tools: None`, so for a known
   role it is an exact-name denylist and any other registered name passes);
4. the task's `ctx.allowed_tools` / `ctx.denied_tools` (from roko-std's `denied_tools_for_role` and tasks.toml);
5. `def.permission.satisfied_by(ctx.capabilities)` (in-process loops always pass `network: false`, gap-da31f2);
6. the warrant (deleted 2026-12-09, find-2acc74);
7. the sandbox level's permission bits.

Exact names miss MCP and plugin tools with the same power: a researcher may not call `write_file`, but an MCP
`fs.write_file` or a plugin write tool is on no list. `contract_for_role` keeps an `unwrap_or_else(... "unexpected
error")` after a `RestrictedFallback` that cannot return `Err`.

## Why it matters

"Fail closed" holds for unknown roles (restricted contract) and unregistered tools (dispatcher lookup); for known
roles the effective rule is "everything registered except these names", spread over places nobody checks together.
Audit finding SAFE-10 (tmp/refactor-2026-12-09/audit/agent-safety.md); SAFE-11's name lists were aligned in
bug-bd4039.

## Where

`crates/roko-agent/src/safety/mod.rs` (`with_defaults`, `with_role`, `with_contract`, `check_pre_execution`,
`contract_for_role`), `crates/roko-agent/src/dispatcher/mod.rs` (steps 3-4), `crates/roko-agent/src/safety/contract.rs`,
`crates/roko-std/src/roles.rs`, `crates/roko-cli/src/task_parser.rs::apply_role_tool_defaults`.

## Current state

Open. The two name lists agree (bug-bd4039) and a parity test guards them; the layers themselves are unchanged.

## Plan

Design (RB2's notes, 2026-12-09):

1. Pin today's decisions first: a table test over (bundled role x builtin tool def x MCP/plugin def shapes) through
   `ToolDispatcher::dispatch`, recording allow/deny; it must not change except where Will tightens it.
2. One source of role restrictions: roko-std's `RoleToolProfile` gains `denied_capabilities: ToolPermission` (reviewer
   and researcher: `write`; researcher and strategist: `exec`; scribe: `exec`), and the contract YAMLs drop
   `ForbiddenTools` for tools (keep invariants, budgets, `RequireToolBeforeEdit`); `contract_for_role` merges the
   profile in at load.
3. One computed policy per dispatch: `EffectiveToolPolicy { allowed: Option<GlobSet>, denied: GlobSet,
   denied_capabilities: ToolPermission, granted_capabilities: ToolPermission }`, built once from the profile, the TOML
   role tools, the task filters and the role's `AgentRole::tool_permissions()`, and checked in one place in the
   dispatcher against the tool's `ToolDef.permission`, so MCP and plugin tools with the same power are covered.
4. Delete `tool_permission_policy`/`tool_permission_list` from `SafetyLayer` (keep `ToolPermissionPolicy` only if
   the CLI `--tool-policy` path in crates/roko-cli/src/commands/safety.rs still needs it) and the dead
   `unwrap_or_else` in `contract_for_role`.

Will decides: whether known roles get capability-based denials, and the implementer web-tools question (q-d5b61d).

## Done when

The verify passes: the table test exists and one function computes the effective policy.

## Notes

High-traffic path: every in-process provider's tool loop goes through it. RB1 owns the dispatcher in the 2026-12-09
round; coordinate.

2026-12-15 (R2-1): done for roko's own tool loops. `EffectiveToolPolicy` (`safety/tool_policy.rs`) is computed per
call and asked once, in the dispatcher (the def-less provider pre-checks get its name rules); a tool outside
roko-std's sixteen needs the role's grant, which follows from the profile's name rules (a capability is granted when
the role may run every roko-std tool that needs it), unless a list names the tool. Role restrictions are written
once: the YAMLs name no tools and `load_for_role` adds the profile's. Deleted: layer 1 (`ToolPermissionPolicy`, the
permission list), the dispatcher's own steps 3 and 4 and the contract's name checks (now the policy), the dead
`unwrap_or_else`. Capability-based denial applies to tools outside the profiles only, as the round's brief asked
(fail closed for MCP and plugin tools); roko-std's own tools keep their name-based decisions, so whether to deny
those by capability too (a researcher's `run_tests`, a strategist's `task`) stays Will's question
(`effective_tool_policy_table` shows both).
Left, in gap-6cbbe6: the Claude CLI's MCP tools (its hook knows neither the role nor the annotations) and
`AgentRole::tool_permissions`, a second per-role capability table. Layer 7 (the sandbox level's bits) stays: it
restricts the environment, not the role. roko-cli's `task_parser.rs` and `graph_task_dispatch/routing_context.rs`
keep the dead `unwrap_or_else` after a `RestrictedFallback` load; `AgentContract::load_or_restricted` replaces it.
