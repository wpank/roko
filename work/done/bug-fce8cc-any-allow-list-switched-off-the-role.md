+++
id = "bug-fce8cc"
kind = "bug"
title = "Any allow list switched off the role grant for every MCP or plugin tool it matched, globs and a task's model-written allowed_tools included, so a researcher task listing github.* (or github.merge_pr) could merge a pull request"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-agent/safety"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "50b9a1d09"
source = "audit safety-r2 SR2-05 (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/safety-r2.md#SR2-05"
anchors = ["crates/roko-agent/src/safety/tool_policy.rs::EffectiveToolPolicy::check", "crates/roko-agent/src/safety/contract.rs::AgentContract::with_tool_restrictions", "crates/roko-agent/src/claude_cli_agent/hook.rs::mcp_verdict"]
links = { depends_on = [], blocks = [], related = ["gap-5a09e2", "gap-6cbbe6", "gap-1149ce"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'fn lifts_role_grant' crates/roko-agent/src/safety/tool_policy.rs && grep -q 'allowed_tools_from_task' crates/roko-agent/src/claude_cli_agent/hook.rs && grep -rqw 'fn only_an_exact_contract_or_operator_name_lifts_the_role_grant' crates/roko-agent/src && grep -rqw 'fn a_task_list_or_a_glob_does_not_let_a_cli_researcher_write' crates/roko-agent/src && cargo test -p roko-agent --lib -- only_an_exact_contract_or_operator_name_lifts_the_role_grant a_task_list_or_a_glob_does_not_let_a_cli_researcher_write"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T14:28:52Z"
commit = "50b9a1d09"
by = "r3-policy-rules (refactor round 3)"
executor = "claude-agent"
via = "manual"
model = "claude-opus-5-5"
forced = false
evidence = "50b9a1d09, the lead decision of 2026-12-28: EffectiveToolPolicy::check lifts the role grant for a tool outside the roko-std profile only when an exact name in the role contract own allowed_tools or in the operator [agent.roles.<role>] tools names it (lifts_role_grant); a glob never does, and neither does the task list, in the tool context or folded into a graph run contract. ToolNames keeps its exact names apart from its globs; AgentContract::allowed_tools_from_task (serde default, left out when false) marks a list that is a task list alone, set by with_tool_restrictions when the contract had none, so every other reader of allowed_tools keeps the merged list and the Claude CLI hook, which gets the run contract on its command line, judges it the same way. Rule 3 of the tool_policy module doc, the hook module doc and docs/v3 (12-SAFETY, tool-profiles, permits-allowlists, safety-layer) say so. Red first on main: tool_policy::tests::only_an_exact_contract_or_operator_name_lifts_the_role_grant (a researcher with github.* in the tool context merged a pull request) and hook::tests::a_task_list_or_a_glob_does_not_let_a_cli_researcher_write (the task-narrowed contract let the hook allow github.create_issue); green now. an_external_tool_needs_what_the_role_grants, the hook test an_mcp_call_is_held_to_the_run_s_contract and tests/role_tools.rs glob_allow_matches_git_star asserted that a task list or a glob lifts the grant and now assert the exact-name rule; contracts roko builds with an exact list (the effects replay, the rung probe) keep working. On the branch final tree: rcargo test -p roko-agent --no-fail-fast 2250 passed and then role_tools and contracts 9 after the role_tools rewrite, -p roko-core 2102, -p roko-std 300, -p roko-acp 252, -p roko-cli --lib dispatch extension_loader effects_apply 761 (graph_task_dispatch included), --test runner_integration 5, --bin roko config_cmd 10, -p roko-serve --lib dispatch:: 26; clippy -p roko-core -p roko-std -p roko-agent -p roko-acp -p roko-cli --no-deps -D warnings clean; nightly fmt."
+++

## Problem

`EffectiveToolPolicy::check` (`crates/roko-agent/src/safety/tool_policy.rs`) held a tool outside roko-std's
sixteen (an MCP server's, a plugin's) to the role's grant only when no allow list existed at all:
`let named = !self.allowed.is_empty(); if !is_std_tool(def) && !named && !needed.satisfied_by(role_grant)`.
`check_name` already requires the tool to be on every list, so whenever any list existed the role grant was never
consulted for such a tool. The lists are globs (`*` matches anything) and come from the contract, the task's
`allowed_tools` (tasks.toml, written by the plan generator, a model) and the operator's
`[agent.roles.<role>] tools`.

Seen: a researcher task with `allowed_tools = ["read_file", "grep", "github.*"]` let `github.merge_pr` (a write
tool) run on a GitHub MCP server of tier `standard`; a task naming `github.merge_pr` exactly did too; an operator's
`tools = ["*"]` for the researcher lifted its write ceiling for every MCP and plugin tool. Graph runs fold the
task's list into the run's contract (`AgentContract::with_tool_restrictions`), so there the task's list even read as
the contract's own. The Claude CLI's MCP hook (`claude_cli_agent/hook.rs`) judges a call with the same policy over
the run's contract and had the same hole.

## Why it matters

The role profile's ceiling ("a researcher may not write through an MCP server", gap-6cbbe6, gap-5a09e2) was lifted by
plan content, which a model writes and a prompt injection can shape.

## Where

- `crates/roko-agent/src/safety/tool_policy.rs::EffectiveToolPolicy::check` (rule 3 of the module doc),
  `ToolNames`, `EffectiveToolPolicy::build`.
- `crates/roko-agent/src/safety/contract.rs::AgentContract::with_tool_restrictions`: folds a task's list into
  `allowed_tools`.
- `crates/roko-agent/src/claude_cli_agent/hook.rs::mcp_verdict` and its module doc.

## Current state

Found by the round 3 safety audit (`tmp/refactor-2026-12-09/r3/audit/safety-r2.md#SR2-05`). The lead's decision
(2026-12-28): the role grant is lifted only for a tool named by an exact name in the contract's `allowed_tools` or in
the operator's `[agent.roles.<role>] tools`; a glob never lifts it, and the task's list never does; every other MCP
or plugin tool is checked against the role grant as an unnamed tool is.

## Plan

1. `ToolNames` keeps the exact names (patterns without `*`) apart from its globs.
2. `AgentContract` gets `allowed_tools_from_task` (serde default, skipped when false): `with_tool_restrictions` sets
   it when the contract had no list of its own and the task has one, so the run's contract, and the hook's copy of
   it, still say the list is the task's. Every other reader of `allowed_tools` keeps the merged list.
3. `EffectiveToolPolicy::build` labels such a list `Source::Task`; `check` lifts the role grant only when a
   `Contract` or `RoleConfig` list names the tool exactly (`lifts_role_grant`).
4. The module doc's rule 3, the hook's module doc and docs/v3 (12-SAFETY, tool-profiles, permits-allowlists) say so.

## Done when

- A researcher with a task list `["read_file", "grep", "github.*"]` or `["read_file", "github.merge_pr"]` (in the
  tool context or folded into the run's contract), or an operator `tools = ["*"]`, or a contract glob, may not call
  a write MCP tool; the contract's own exact `github.merge_pr`, or the operator's exact name, lets it.
- The same holds through the Claude CLI hook.
- The `[[verify]]` passes.

## Notes

- Another worker adds `role_network` to `tool_policy.rs` in parallel (SR2-03): edits kept away from
  `tool_loop_grant`.
- Contracts roko builds itself with an exact list keep working: the effects replay (`effects_apply.rs`, the held
  tool's exact name) and the rung probe (`rung_probe.rs`).
