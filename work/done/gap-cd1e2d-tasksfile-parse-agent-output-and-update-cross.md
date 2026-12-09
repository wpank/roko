+++
id = "gap-cd1e2d"
kind = "gap"
title = "TasksFile::parse_agent_output and update_cross_refs have no caller outside their tests"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/task_parser"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "cf580527f"
source = "tmp/refactor-2026-12-09/audit/cli-plan.md#PLAN-14"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/cli-plan.md"
anchors = ["crates/roko-cli/src/task_parser.rs::parse_agent_output", "crates/roko-cli/src/task_parser.rs::update_cross_refs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqwE 'fn parse_agent_output|fn update_cross_refs' crates/roko-cli/src && grep -rqw 'fn repaired_agent_output_strips_fences' crates/roko-cli/src && cargo test -p roko-cli --lib repaired_agent_output_strips_fences"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:50:37Z"
commit = "f0972e1ba"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "Deleted TasksFile::parse_agent_output and update_cross_refs; the two agent-output tests read through repair_toml (repaired_agent_output_strips_fences, strip_embedded_code_end_to_end_repair). Checked: fmt --check clean; clippy -p roko-cli -p roko-execution --no-deps -D warnings clean; cargo test -p roko-execution 161 passed; cargo test -p roko-cli --no-fail-fast 0 failed (lib 3957 passed, all 72 integration test binaries and the doctests pass)."
+++

## Problem

`TasksFile::parse_agent_output` and `TasksFile::update_cross_refs` (crates/roko-cli/src/task_parser.rs) have no
caller outside their own tests. Plan generation and revision read agent output through `repair_toml` and
`TasksFile::parse_str`, not through `parse_agent_output`.

## Why it matters

Dead public API in the tasks.toml schema module, where readers look for the contract.

## Where

`crates/roko-cli/src/task_parser.rs::parse_agent_output`, `crates/roko-cli/src/task_parser.rs::update_cross_refs`.

## Plan

Delete both; read the two agent-output tests through `repair_toml`, the live path, and delete `update_cross_refs`'s
test.

## Done when

The `[[verify]]` passes.

## Notes

Found by the 2026-12-09 refactor audit (tmp/refactor-2026-12-09/audit/cli-plan.md, PLAN-14). The rest of PLAN-14 is
filed separately: part of it is not dead (see the worktree item).
