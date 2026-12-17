+++
id = "gap-ebe7c2"
kind = "gap"
title = "docs/v3's plugin and tool-testing pages describe roko-plugin's deleted dependency.rs and tool_registry.rs, an enum PluginCapability and tests that do not exist"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-17
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "17ecb8c85"
source = "refactor round 2 (R2-N6 docs3) while fixing gap-0588e0, 2026-12-17"
discovered_from = "gap-0588e0"
anchors = ["docs/v3/19-TOOLS-PLUGINS.md", "docs/v3/depth/19-tools/plugin-sdk.md", "docs/v3/depth/19-tools/tool-testing.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-0588e0"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'dependency\\.rs|tool_registry\\.rs|resolve_plugin_dependencies|detect_duplicate_plugins|RegisteredTool|eval_test|red_team_test|for_role\\(\"' docs/v3/19-TOOLS-PLUGINS.md docs/v3/depth/19-tools && python3 tools/docs_integrity/check_markdown_links.py"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T16:10:45Z"
commit = "17ecb8c85"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-17T15:43:07Z"
forced = false
evidence = "17ecb8c85: docs/v3/19-TOOLS-PLUGINS.md sections 4.2-9, 10.5, 12 and 16, depth/19-tools/plugin-sdk.md, plugin-loading-and-admission.md, tool-testing.md and wasm-hooks-23.md, and the roko-plugin rows of 15-TRIGGERS.md describe roko-plugin as it is (manifest.rs, registry.rs, lib.rs; PluginCapability as roko-core struct; resolve_plugins), the roko-cli loader and declarative tool handler, the signed package contract and the tests that exist. The item verify fails on main (7 and 4 matching lines) and passes; check_markdown_links.py, check_member_readmes.py, check_citation_errata.py --prose and the Docs Lint stale-phrase step pass, and every depth sidebar entry resolves"
+++

## Problem

docs/v3's plugin and tool-testing pages describe code that does not exist:

- **Deleted roko-plugin modules.** `crates/roko-plugin/src/dependency.rs`, `tool_registry.rs` and
  `trigger_protocol.rs` were deleted on 2026-12-09 (f1386baaf). docs/v3/19-TOOLS-PLUGINS.md still
  documents them: section 4.3 (`RegisteredTool`, `resolve_tool()`, versioned `name@version` keys),
  sections 6.1-6.2 (`resolve_plugin_dependencies`, `ResolvedPlugin`, `detect_duplicate_plugins`),
  and section 16.1's source rows for both files. depth/19-tools/plugin-sdk.md lists both modules
  (lines 21-22, 108, 194-195). roko-plugin is now `lib.rs`, `manifest.rs` (`resolve_plugins`,
  `discover_plugins`, `parse_manifest`) and `registry.rs`.
- **PluginCapability.** 19-TOOLS-PLUGINS.md section 5.4 and plugin-sdk.md (line 90) show
  `pub enum PluginCapability { ToolProvider, EventSource, FeedbackCollector, PromptTemplate,
  ProfileBundle }`. The type is a struct of capability flags in roko-core
  (`crates/roko-core/src/plugin.rs`: `filesystem_read`, `filesystem_write`, `network_egress`,
  `secrets`, ...; `PluginCapability::declarative_tools()`).
- **Tests that do not exist.** 19-TOOLS-PLUGINS.md section 16.2 names `dependency_resolve_diamond`,
  `dependency_resolve_direct_cycle` and `resolve_tool_semver_numeric_ordering`; the dependency test
  that exists is `resolve_plugins_rejects_missing_dependencies_and_cycles` (manifest.rs).
  depth/19-tools/tool-testing.md presents a four-layer strategy whose code is not in the tree:
  `#[eval_test]`, `#[red_team_test]`, `eval_tool_selection`, `run_with_safety_chain`,
  `ReadFileParams`, `ToolResult { data, is_error }` (the type is an `Ok`/`Err` enum),
  `registry.for_role("implementer")` (`for_role` takes an `AgentRole`, and no runtime path calls
  it), `resolve_plugin_dependencies` and `validate_wasm_hooks` (it is `validate_wasm_abi`), and a
  CI table (eval tests on PRs, red-team on main) that no workflow runs.

## Why it matters

Goal tooling: these are the pages a plugin author or a tool author reads first. They send a reader
to files and functions that are gone and to tests that cannot be run.

## Where

- docs/v3/19-TOOLS-PLUGINS.md sections 4.3, 5.4, 6.1-6.2, 16.1 and 16.2.
- docs/v3/depth/19-tools/plugin-sdk.md and tool-testing.md.
- The facts: `crates/roko-plugin/src/` (lib.rs, manifest.rs, registry.rs), `crates/roko-core/src/plugin.rs`,
  roko-std's tests in `crates/roko-std/src/tool/registry.rs` and `sandbox_config.rs`, `.github/workflows/`.

## Current state

gap-0588e0 corrected the same pages' tool categories, permission flags and role filtering
(sections 1-4.1 of 19-TOOLS-PLUGINS.md, tool-architecture.md, builtin-tools.md); the plugin sections
and tool-testing.md were left for this item.

## Plan

Rewrite the plugin sections and plugin-sdk.md's module list from roko-plugin as it is
(`resolve_plugins` and its semver checks, `PluginCapability` as roko-core's struct), and rewrite
tool-testing.md as the tests that exist (roko-std's registry and catalog tests, the sandbox tier test,
roko-plugin's manifest tests, roko-agent's safety cases) or cut it to a short page that names them.

## Done when

The `[[verify]]` passes: no page in docs/v3's tools set names the deleted modules, functions or test
attributes, and the Markdown link check passes.
