+++
id = "find-bfb90c"
kind = "finding"
title = "roko-std's builtin task tool has never worked: nothing registers its sub-agent dispatcher, yet every role's in-process tool loop is offered it"
status = "open"
triage = "unverified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["roko-std/tool"]
created = 2026-12-28
updated = 2026-12-28
source = "audit orphans ORPH-60 (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-60"
anchors = ["crates/roko-std/src/tool/builtin/mod.rs::STD_TOOL_NAMES", "crates/roko-std/src/tool/handlers.rs::handler_for", "crates/roko-core/src/tool/aliases.rs::ALIASES", "crates/roko-std/tests/golden_tools.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'task_agent|SubAgentDispatcher|set_sub_agent_dispatcher' crates && grep -qF 'STD_TOOL_NAMES: [&str; 15]' crates/roko-std/src/tool/builtin/mod.rs && grep -rqw 'fn golden_all_shipped_tools_present' crates/roko-std/tests/ && cargo test -p roko-std --test golden_tools golden_all_shipped_tools_present"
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
