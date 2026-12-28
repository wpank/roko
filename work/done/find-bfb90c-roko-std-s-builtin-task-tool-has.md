+++
id = "find-bfb90c"
kind = "finding"
title = "roko-std's builtin task tool has never worked: nothing registers its sub-agent dispatcher, yet every role's in-process tool loop is offered it"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["roko-std/tool"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "a70df3268"
source = "audit orphans ORPH-60 (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-60"
anchors = ["crates/roko-std/src/tool/builtin/mod.rs::STD_TOOL_NAMES", "crates/roko-std/src/tool/handlers.rs::handler_for", "crates/roko-core/src/tool/aliases.rs::ALIASES", "crates/roko-std/tests/golden_tools.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'task_agent|SubAgentDispatcher|set_sub_agent_dispatcher' crates && grep -qF 'STD_TOOL_NAMES: [&str; 15]' crates/roko-std/src/tool/builtin/mod.rs && grep -rqw 'fn golden_all_shipped_tools_present' crates/roko-std/tests/ && cargo test -p roko-std --test golden_tools golden_all_shipped_tools_present"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:02:09Z"
commit = "a70df3268"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "22ba2a459 deleted roko-std task tool (task_agent.rs with SubAgentDispatcher and set_sub_agent_dispatcher, which nothing ever called: git log -S finds only ed0e4a393), its handler arm and shipped name, ToolDef and STD_TOOL_NAMES entry (16 std tools become 15; TOOL_COUNT 34, 51 with chain), its golden test and registry test line, and roko-core task to Agent alias (Claude Code Agent passes through untranslated; a Claude CLI agent keeps it, roko gives it no --tools allowlist unless a contract or task names one). No role profile, contract or plan generator emits task. Docs: 19-TOOLS-PLUGINS, builtin-tools and nine more pages. -323 lines. The test run then showed every role row of roko-agent effective_tool_policy_table holding task (the audit point: every role was offered it); c0b28463f, 57fb46b7c and a70df3268 fix that table and three count tests. Verify passes: no task_agent or SubAgentDispatcher under crates, STD_TOOL_NAMES has 15, golden_all_shipped_tools_present passes (golden_tools 16). Re-run after the fixes: roko-agent lib 2085, roko-core lib 1917, roko-std 190+40+16+14+3 passed; test -p roko-std --features chain chain_tools_have_handlers_when_feature_enabled passes; check -p roko-cli --features chain 0 warnings."
+++

## Problem

roko-std's builtin `task` tool (`crates/roko-std/src/tool/builtin/task_agent.rs`, "launch a sub-agent") has never
worked (orphans audit ORPH-60). Its handler reads a `SubAgentDispatcher` that `set_sub_agent_dispatcher` was to
install at startup; nothing has ever called it (`git log -S set_sub_agent_dispatcher` finds only ed0e4a393, which
added it), and no type implements the trait. So every call returns "task: no sub-agent dispatcher has been
registered".

The role profiles are deny lists that never name `task`, so every role's in-process tool loop (the HTTP providers)
is offered it, and a model that calls it wastes a turn on an error that blames the host. The plan generator emits no
`allowed_tools`, so it never asks for it.

roko-core's alias table also maps the canonical `task` to Claude Code's own `Agent` tool, which is Claude Code's
sub-agent tool, not this one: no contract or plan names `task`, and a Claude CLI agent keeps its native `Agent`
whatever roko's catalog holds.

## Why it matters

A tool offered to every role that can only fail; and a meta-tool that looks like a sub-agent feature roko does not
have (a plan fans work out as tasks).

## Where

`crates/roko-std/src/tool/builtin/{task_agent.rs,mod.rs}`, `crates/roko-std/src/tool/{handlers.rs,registry.rs,mod.rs}`,
`crates/roko-std/tests/golden_tools.rs`, `crates/roko-core/src/tool/aliases.rs`, `crates/roko-agent/tests/provider_parity.rs`,
the docs/v3 tool pages.

## Plan

Delete the tool: the file, its handler arm and shipped name, its `ToolDef` in `ROKO_BUILTIN_TOOLS` and its
`STD_TOOL_NAMES` entry (16 std tools become 15; `TOOL_COUNT` 35 becomes 34, 51 with `chain`), its golden test and the
registry test line. Drop the `task` to `Agent` alias too, so Claude Code's `Agent` passes through untranslated like
any tool roko does not own. Fix the counts in the docs.

## Done when

The `[[verify]]` passes: nothing names `task_agent` or `SubAgentDispatcher`, and the std catalog has fifteen tools.

## Notes

Leave Claude Code's native tools alone: roko gives a Claude CLI agent no `--tools` allowlist unless a contract or task
names one, so its `Agent` tool stays available.
