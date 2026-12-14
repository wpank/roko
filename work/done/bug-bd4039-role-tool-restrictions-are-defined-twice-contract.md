+++
id = "bug-bd4039"
kind = "bug"
title = "Role tool restrictions are defined twice (contract YAML vs roko-std roles.rs) and disagree for reviewer, researcher, strategist, architect and scribe"
status = "done"
triage = "verified"
last_verified = 2026-12-09
last_verified_rev = "534e76fd8"
severity = "p2"
size = "S"
subsystem = ["roko-agent/safety"]
created = 2026-12-09
updated = 2026-12-09
source = "tmp/refactor-2026-12-09/audit/agent-safety.md#SAFE-11"
anchors = ["crates/roko-std/src/roles.rs::denied_tools_for_role", "crates/roko-agent/src/safety/contracts/reviewer.yaml", "crates/roko-agent/src/safety/contract.rs::AgentContract"]
links = { depends_on = [], blocks = [], related = ["q-d5b61d"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn role_contracts_forbid_what_role_profiles_deny' crates/roko-agent/src/safety/contract.rs && cargo test -p roko-agent --lib role_contracts_forbid_what_role_profiles_deny"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T19:51:38Z"
commit = "534e76fd8"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "534e76fd8: reviewer/researcher profiles deny every file mutator; reviewer contract forbids notebook_edit; strategist, architect and scribe contracts forbid run_tests. roko-agent role_contracts_forbid_what_role_profiles_deny (red first on architect) passes, implementer the one listed exception pending q-d5b61d; roko-agent lib 2384, roko-std roles 17, roko-cli task_parser 64 pass"
+++

## Problem

A role's tool restrictions were defined twice and disagreed. roko-agent's bundled contracts
(`safety/contracts/<role>.yaml`, enforced by `SafetyLayer` for in-process tool loops) and roko-std's role profiles
(`roles.rs`, applied by the task parser's role defaults, graph dispatch and the Claude CLI tool menu):

- reviewer: the contract forbade 4 file mutators, the profile denied `write_file` and `edit_file` only; auditor and
  quick-reviewer (mapped to the reviewer profile) forbade `notebook_edit` too;
- researcher: the profile denied `write_file`, `edit_file`, `bash`, the contract all 5 mutators and `bash`;
- strategist and architect: the profile denied `run_tests` too, the contract did not;
- scribe: the profile denied `bash` and `run_tests`, the contract only `bash`;
- implementer: the contract forbids `web_fetch`/`web_search`, the profile denies nothing.

## Why it matters

A role's restrictions depended on the provider family, and each side was tested only against itself. Audit finding
SAFE-11 (tmp/refactor-2026-12-09/audit/agent-safety.md).

## Where

`crates/roko-agent/src/safety/contracts/{reviewer,architect,strategist,scribe}.yaml`, `crates/roko-std/src/roles.rs`
(`MUTATING_TOOLS`, `RESEARCHER_DENIED_TOOLS`, the profiles), `crates/roko-agent/src/safety/contract.rs` (parity test).

## Current state

Fixed on branch work/refactor-safety, each role taking the stricter of its two lists: reviewers are denied every file
mutator, researchers every mutator and `bash`, strategists, architects and scribes `run_tests` as well. The parity
test `role_contracts_forbid_what_role_profiles_deny` checks every bundled contract against
`denied_tools_for_role`; the implementer is its one listed exception, awaiting q-d5b61d.

## Plan

Done. The larger step, one computed policy and capability-based denials that also cover MCP and plugin tools, is
gap filed with SAFE-10.

## Done when

The parity test passes.

## Notes

Exact names still miss MCP and plugin tools with the same power (an MCP `fs.write_file`): SAFE-10's item.
