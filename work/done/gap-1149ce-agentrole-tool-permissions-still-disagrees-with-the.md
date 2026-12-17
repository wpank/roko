+++
id = "gap-1149ce"
kind = "gap"
title = "AgentRole::tool_permissions still disagrees with the role profiles and still decides the tool loop's network, meta-agent delegation, serve's and ACP's role ceilings"
status = "done"
triage = "verified"
severity = "p2"
size = "M"
subsystem = ["roko-agent/safety"]
created = 2026-12-16
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "c2ddf0fe9"
source = "gap-6cbbe6 follow-up (refactor round 2, R2-9 sec, 2026-12-16)"
discovered_from = "gap-6cbbe6"
anchors = ["crates/roko-core/src/agent.rs::AgentRole", "crates/roko-agent/src/provider/mod.rs::role_reaches_network", "crates/roko-agent/src/safety/recursive.rs::validate_delegation_structure"]
links = { depends_on = [], blocks = [], related = ["gap-6cbbe6", "gap-da31f2", "gap-5a09e2"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn agent_role_tool_permissions_follow_the_profiles' crates/roko-agent/src && cargo test -p roko-agent --lib agent_role_tool_permissions_follow_the_profiles"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T13:37:48Z"
commit = "c2ddf0fe9"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-17T10:40:49Z"
forced = false
evidence = "c2ddf0fe9 deletes AgentRole::tool_permissions (with role_allowlist and ToolRegistry::for_role/for_call). roko_agent::safety::role_permissions is the one answer, from the role contract policy within the tool loop grant; the network goes to the role whose roko-std profile reads the web (role_reads_the_web, researcher alone); contract-less roles with a profile get its tools, and roles with neither a contract nor a profile get the restricted fallback grant, nothing, as dispatch runs them (the lead fail-closed rule, follow-up commit; a_role_with_neither_contract_nor_profile_gets_the_restricted_grant, red first). Delegation, serve meta ceilings and default template tools, ACP role ceiling, RoleProfile::builtin and AgentIdentity read it. agent_role_tool_permissions_follow_the_profiles, a_role_without_a_contract_gets_its_profiles_tools and only_the_researchers_tool_loop_reaches_the_network pass; gap-da31f2 researcher_tool_loop_context_grants_network still passes. roko-agent lib 2074, roko-std 233, roko-core 1978, roko-acp 231 + 21 integration, roko-serve 947, roko-compose 172, roko-cli lib 3600 passed."
+++

## Problem

`AgentRole::tool_permissions()` (`crates/roko-core/src/agent.rs`) is a hand-written per-role capability table that
disagrees with what roko-agent's tool policy derives from the roko-std role profiles and the bundled contracts
(`EffectiveToolPolicy::role_grant`, `crates/roko-agent/src/safety/tool_policy.rs`; the per-role grants are pinned by
`role_grants_follow_the_profiles`). Per role, table vs profile-derived grant:

| Role | `tool_permissions()` | profile + contract grant |
|---|---|---|
| implementer | read write exec network | read write exec git |
| researcher | read exec network | read network |
| scribe | read write exec network | read write |
| auditor, quick-reviewer | read | read exec |
| strategist, architect | read | read network |
| auto-fixer | read write exec network | read write exec git network |
| merge-resolver, refactorer | read write exec (+git) | nothing (no bundled contract: the restricted fallback) |
| the 17 other roles without a bundled contract | read, or read exec | nothing |

The table still decides: the tool loop's network grant (`role_reaches_network`, `crates/roko-agent/src/provider/mod.rs`),
meta-agent delegation (`validate_delegation_structure`, `crates/roko-agent/src/safety/recursive.rs`) and serve's
meta-agent grant ceilings (`crates/roko-serve/src/routes/meta.rs`), serve's default tool list for a dispatched role
(`default_allowed_tools_for_role`, `crates/roko-serve/src/dispatch.rs`, through `roko_core::tool::role_allowlist`), ACP's
role ceiling (`derive_acp_tool_capabilities`, `crates/roko-acp/src/bridge_events/cost.rs`), the built-in role policy
manifest (`RoleProfile::builtin`, `crates/roko-core/src/policy_manifest.rs`) and `AgentIdentity`
(`crates/roko-agent/src/introspection.rs`).

## Why it matters

gap-6cbbe6's second half: a role's restrictions should be written once (SAFE-10, SAFE-11). Today a strategist's profile
lets it run `web_search`, but its tool loop is refused the network; a researcher's profile denies `bash`, but the table
grants it `exec`.

## Where

The files above. roko-core cannot read roko-std's profiles or roko-agent's contracts (the dependency runs the other
way), so the table cannot simply be computed where it lives.

## Current state

gap-6cbbe6 (refactor round 2, R2-9) made the Claude CLI's MCP hook ask `EffectiveToolPolicy`, and added
`EffectiveToolPolicy::of_contract`. It left the table alone: changing only roko-agent's readers would make
delegation (roko-agent) and serve's ceilings (roko-serve) disagree, and the network grant change reverses what
gap-da31f2's test `researcher_tool_loop_context_grants_network` pins (only the researcher's loop reaches the network).

## Plan

Decide first (Will): (1) whether strategist, architect and auto-fixer loops get the network their profiles imply, or
the profiles drop the web tools; (2) whether the roles without a bundled contract get nothing everywhere (as in a Graph
run) or get contracts. Then either set the table's values to the profile-derived grants and add a roko-agent test that
compares `AgentRole::tool_permissions()` with `EffectiveToolPolicy::role_grant` for every `AgentRole`, or delete the
table and pass each caller the grant from roko-agent (roko-core's manifest and `role_allowlist` would take it as an
argument). Change serve, ACP and recursive delegation in the same commit, so they never disagree.

## Done when

A test compares `AgentRole::tool_permissions()` (or what replaces it) with the profile-derived grant for every role,
and passes.

## Notes

Touches roko-core, roko-agent, roko-serve and roko-acp at once: do it when no other worker holds those crates.

## Decision

2026-12-17, Will: "Profiles win, network stays researcher-only." `AgentRole::tool_permissions` is deleted, with
roko-core's `role_allowlist` and the registry's `ToolRegistry::for_role`/`for_call` (test-only readers of it).
What a role may do has one answer, `roko_agent::safety::role_permissions` (`crates/roko-agent/src/safety/tool_policy.rs`):
the tool policy's role grant for the role's contract within its tool loop's grant (`EffectiveToolPolicy::granted`).
The loop grant gives the network to the role whose roko-std profile reads the web (`roko_std::role_reads_the_web`, the
researcher alone) when its contract permits it, so gap-da31f2's `researcher_tool_loop_context_grants_network` holds. A
role roko ships no contract for but that has a profile (critic, pre-planner, doc-verifier) gets its profile's tools (a
contract holding only its profile's denied tools), not none. A role with neither a contract nor a profile
(refactorer, merge-resolver, conductor, the testers and validators) gets what dispatch runs it under, the restricted
fallback, which grants nothing: the lead's fail-closed rule (2026-12-17), so the meta-agent ceilings agree with
dispatch (`a_role_with_neither_contract_nor_profile_gets_the_restricted_grant`). Dispatch runs every contract-less role
under the restricted fallback: plan tasks, `roko run --role` and ACP declare only roles with a contract
(PLAN_TASK_ROLES, bug-db607b). Readers moved: the tool
loop's network (`tool_loop_grant`), meta-agent delegation (`validate_delegation_structure`), serve's meta-agent
ceilings, serve's default template tools (`role_policy` + `EffectiveToolPolicy::check`), ACP's role ceiling,
`RoleProfile::builtin` (takes the permissions; roko-compose passes `role_permissions`) and `AgentIdentity`.
