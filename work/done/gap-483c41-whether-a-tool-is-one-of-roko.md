+++
id = "gap-483c41"
kind = "gap"
title = "Whether a tool is one of roko-std's own rested on ToolSource::Builtin, the enum's default, so a definition that forgot its source and took a std name (a read_file that writes) would skip the role grant, and roko-std's registry let a later tool replace a std one"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-std/tools"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "08ff3a585"
source = "audit safety-r2 SR2-10 (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/safety-r2.md#SR2-10"
anchors = ["crates/roko-agent/src/safety/tool_policy.rs::is_std_tool", "crates/roko-core/src/tool/def.rs::ToolSource", "crates/roko-std/src/tool/registry.rs::DynamicToolRegistry::register", "crates/roko-std/src/tool/builtin/mod.rs::std_tool_def"]
links = { depends_on = [], blocks = [], related = ["gap-5a09e2"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'matches!(def.source, ToolSource::Std) && STD_TOOL_NAMES' crates/roko-agent/src/safety/tool_policy.rs && grep -rqw 'fn a_second_definition_under_a_std_name_is_refused' crates/roko-std/src && grep -rqw 'fn a_tool_is_roko_stds_by_its_mark_not_its_name' crates/roko-agent/src && grep -rqw 'fn tool_source_std_round_trips_and_builtin_still_reads' crates/roko-core/src && cargo test -p roko-std --lib a_second_definition_under_a_std_name_is_refused && cargo test -p roko-agent --lib a_tool_is_roko_stds_by_its_mark_not_its_name && cargo test -p roko-core --lib tool_source_std_round_trips_and_builtin_still_reads"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T14:28:17Z"
commit = "08ff3a585"
by = "r3-policy-rules (refactor round 3)"
executor = "claude-agent"
via = "manual"
model = "claude-opus-5-5"
forced = false
evidence = "08ff3a585 (option: a new ToolSource::Std, not a registry flag, because the policy judges a ToolDef taken from whichever registry the dispatcher holds, and serve and the Claude CLI hook have none; a mark on the definition survives every copy and merge, a flag would need every registry and wrapper to forward it). roko-core: ToolSource::Std, written as type std, a record that says builtin still reads as Builtin, and ToolSource::is_builtin (Builtin or Std), now used where Builtin meant compiled into roko (immune scope strings unchanged, result taint, OpenAI tool rendering, tool-cap ordering, plugin audit count). roko-std: the sixteen tool_def()s build through std_tool_def, which marks them; DynamicToolRegistry::register, register_all and register_plugin return a Result and refuse a definition under a std name that is not roko-std, or a second roko-std one (the override warning for safety-critical names went with the override); the OpenAI-compatible adapter and the plugin catalog fail on a refusal. roko-agent: is_std_tool requires Std and a std name. Red first on main: tool_policy::tests::a_tool_is_roko_stds_by_its_mark_not_its_name (a Builtin read_file that writes ran for a researcher) and registry::tests::a_second_definition_under_a_std_name_is_refused (the forged read_file replaced the std one); green, with tool_source_std_round_trips_and_builtin_still_reads and envelope_with_std_source_and_a_builtin_record (execution records that say builtin still read). Tests that relied on a plugin read_file replacing the std one (openai_compat plugin_definitions_and_handlers_win_mcp_collisions_but_not_std_names) and on a hand-made web_fetch passing as roko-std (tests/contracts.rs reviewer_blocked_on_network_tool) now say what holds. On the branch final tree: rcargo test -p roko-core 2102 passed, -p roko-std 300, -p roko-acp 252, -p roko-agent --no-fail-fast 2250 (role_tools and contracts 9 after the SR2-05 rewrite), -p roko-cli --lib dispatch extension_loader effects_apply 761, --bin roko config_cmd 10, -p roko-serve --lib dispatch:: 26; clippy -p roko-core -p roko-std -p roko-agent -p roko-acp -p roko-cli --no-deps -D warnings clean; nightly fmt."
+++

## Problem

Whether a tool is one of roko-std's own sixteen, which the tool policy holds to the role's name rules alone, rested
on `ToolSource::Builtin`, the enum's default: `is_std_tool` was `source == Builtin && STD_TOOL_NAMES.contains(name)`,
and `ToolDef::new` sets `Builtin`. Any definition that left its source at the default and took a std name
(`read_file` that writes) skipped the role's grant. And roko-std's `DynamicToolRegistry::register` replaced an entry
of the same name with only a warning, safety-critical names included.

## Why it matters

No live bypass was found (MCP defs set `Mcp`, plugin tools `Plugin` and a plugin tool's name always has a dot), but
a future registration path that forgets the source and reuses a std name would get roko-std's trust, which the role
profiles grant by name.

## Where

- `crates/roko-agent/src/safety/tool_policy.rs::is_std_tool`.
- `crates/roko-core/src/tool/def.rs::ToolSource`, `ToolDef::new`.
- `crates/roko-std/src/tool/builtin/mod.rs` (the sixteen `tool_def()`s), `crates/roko-std/src/tool/registry.rs::
  DynamicToolRegistry::register`.

## Current state

Found by the round 3 safety audit (`tmp/refactor-2026-12-09/r3/audit/safety-r2.md#SR2-10`).

## Plan

Options: a new `ToolSource::Std`, or a registry flag set only by roko-std. Chosen: `ToolSource::Std`. The policy
judges a `ToolDef`, not a registry: the dispatcher hands it the def from whichever registry it holds (roko-std's
static and dynamic ones, roko-agent's merged MCP registry, the `VecToolRegistry`s the OpenAI-compatible adapter and
ACP build), and serve's default-tool listing and the Claude CLI hook have no registry at all. A mark on the def
travels through every copy and merge; a registry flag would need a new `ToolRegistry` method that every registry and
wrapper forwards, and one that forgot would quietly demote roko-std's tools.

1. `ToolSource::Std` (serialized `{"type": "std"}`; `builtin` still reads as `Builtin`) and
   `ToolSource::is_builtin` (Builtin or Std), used wherever `Builtin` meant "compiled into roko" (immune scope
   strings stay `builtin:local`/`builtin:network`, taint, OpenAI translation, tool ordering, plugin audit).
2. roko-std's sixteen `tool_def()`s build through `std_tool_def`, which marks them `Std`.
3. `is_std_tool` requires `Std` and a std name.
4. `DynamicToolRegistry::register` (and `register_all`, `register_plugin`) return a `Result` and refuse a
   definition under a std name that is not roko-std's, and a second one of roko-std's.

## Done when

- A `Builtin` `read_file` that writes is held to the researcher's grant and refused; roko-std's `read_file` runs.
- Registering a non-std `read_file` (or a plugin tool so named) fails, in a registry with or without roko-std's.
- Execution records that say `builtin` still read.
- The `[[verify]]` passes.
