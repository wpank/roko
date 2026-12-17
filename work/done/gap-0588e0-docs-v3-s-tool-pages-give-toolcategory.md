+++
id = "gap-0588e0"
kind = "gap"
title = "docs/v3's tool pages give ToolCategory variants and ToolPermission flags roko does not have (Web, Planning, Agent; execute) and say a tool's category drives profile filtering at boot"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-16
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "3f5185bc6"
source = "refactor round 2 (R2-N5 portal2) while fixing gap-e2e181, 2026-12-16"
discovered_from = "gap-e2e181"
anchors = ["docs/v3/19-TOOLS-PLUGINS.md", "docs/v3/depth/19-tools/tool-architecture.md", "docs/v3/depth/19-tools/builtin-tools.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-e2e181", "gap-1149ce"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqiE 'profile[- ]filter|[|] `?(Web|Planning|Agent)`? [|]|pub execute: bool' docs/v3/19-TOOLS-PLUGINS.md docs/v3/depth/19-tools && python3 tools/docs_integrity/check_markdown_links.py"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T11:23:41Z"
commit = "3f5185bc6"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-17T10:41:19Z"
forced = false
evidence = "3f5185bc6: docs/v3/19-TOOLS-PLUGINS.md (sections 1-4.1, 16.2), depth/19-tools/tool-architecture.md and builtin-tools.md give the eight ToolCategory variants, the five ToolPermission flags and seven constructors, each local tool's category and flags from its tool_def(), ToolSource's five variants, and describe for_role as an uncalled ToolRegistry default with EffectiveToolPolicy as the role check; the item's verify passes (no Web/Planning/Agent cell, no profile filtering, no execute field; check_markdown_links.py passes)"
+++

## Problem

Three docs/v3 tools pages still describe tool categories, permission flags and per-role loading that the code does not
have (depth/19-tools/tool-categories.md and tool-profiles.md were rewritten from the code for gap-e2e181):

- **Categories.** `ToolCategory` (`crates/roko-core/src/tool/def.rs`) is `Read`, `Write`, `Exec`, `Git`, `Network`,
  `Meta`, `Notebook`, `Mcp`. The category tables in 19-TOOLS-PLUGINS.md section 2.3 and tool-architecture.md section
  1.3, and the Category column of the built-in tool tables (19-TOOLS-PLUGINS.md section 3.1, builtin-tools.md section 2),
  use `Web`, `Planning` and `Agent` instead, and give `notebook_edit` `Write`. The real ones: `web_fetch` and
  `web_search` are `Network`, `todo_write`, `exit_plan_mode` and `task` are `Meta`, `notebook_edit` is `Notebook`.
- **Permission flags.** `ToolPermission` has `read`, `write`, `exec`, `git`, `network`. tool-architecture.md section 1.2
  and 19-TOOLS-PLUGINS.md section 2.2 show an `execute` field and no `git`, a `network()` constructor
  (it is `networked()`), and `executes()` with `write` set (it sets `read` and `exec` only). The built-in tables'
  Permission column says `execute` for `task` (it needs `writes()`) and `write` for `todo_write` and `exit_plan_mode`
  (they need no flag).
- **Loading.** 19-TOOLS-PLUGINS.md sections 1 and 1.2 ("Profile-filtered loading", "profile-based filtering"), 2.1 and
  tool-architecture.md sections 1.1 and 6 say a tool's category "drives profile filtering" and that profiles register
  only relevant tools at boot; nothing filters by category, and no profile loads tools. They also present
  `StaticToolRegistry.for_role()` as the role restriction (19-TOOLS-PLUGINS.md section 4.1's role table): `for_role` is a
  `ToolRegistry` trait default (roko-core) that filters by `AgentRole::tool_permissions`, and no runtime path calls it;
  what restricts a role is `EffectiveToolPolicy` with roko-std's role profiles (tool-profiles.md).

## Why it matters

Goal tooling: these are the canonical pages for writing a tool or a plugin. A reader who trusts them gives a tool a
category expecting it to decide something, or believes a role's agent never sees a tool that is in fact offered to it
and refused only when called.

## Where

- docs/v3/19-TOOLS-PLUGINS.md sections 1, 1.2, 2.1-2.3, 3.1 and 4.1.
- docs/v3/depth/19-tools/tool-architecture.md sections 1.1-1.3 and 6.
- docs/v3/depth/19-tools/builtin-tools.md section 2.
- The facts: `crates/roko-core/src/tool/def.rs` (`ToolCategory`, `ToolPermission`), each tool's `tool_def()` in
  `crates/roko-std/src/tool/builtin/`, `crates/roko-core/src/tool/registry.rs` (`for_role`),
  `crates/roko-std/src/roles.rs` and `crates/roko-agent/src/safety/tool_policy.rs`.

## Current state

depth/19-tools/tool-categories.md (sections 2-4) now has the categories, flags and each shipped tool's category and
permission from the code, and tool-profiles.md how a role's tools are decided; the pages above can point to them.
`validate_tool_catalog` (roko-std's registry.rs) does exist, with the issue kinds the pages give.

## Plan

Correct the tables from the code (or replace them with a link to tool-categories.md section 4), drop the
profile-loading claims, and describe `for_role` as what it is, or leave it out.

## Done when

The `[[verify]]` passes: no page in docs/v3's tools set names a category roko lacks in a table or speaks of
profile-filtered loading, and the Markdown link check passes.
