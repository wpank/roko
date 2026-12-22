+++
id = "gap-0ea248"
kind = "gap"
title = "[tools] in roko.toml narrows no tool call, and roko-std's compose_profile, ToolOverrides, the domain profiles' extra/excluded lists and the role profiles' allowlists have no runtime reader: wire them into the tool policy or delete them"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-core/config", "roko-std/roles", "roko-agent/safety"]
created = 2026-12-16
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "e118c3959"
source = "refactor round 2 (R2-N5 portal2) while fixing gap-e2e181, 2026-12-16"
discovered_from = "gap-e2e181"
anchors = ["crates/roko-core/src/config/tools.rs::ToolsConfig", "crates/roko-std/src/roles.rs::compose_profile", "crates/roko-agent/src/safety/tool_policy.rs::EffectiveToolPolicy"]
links = { depends_on = [], blocks = [], related = ["gap-e2e181", "gap-1149ce", "gap-5a09e2"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "(grep -rqE 'ToolsConfig|[.]tools[.](allow|deny|profiles)' crates/roko-agent/src/safety || ! grep -rq 'pub struct ToolsConfig' crates/roko-core/src/config) && (grep -rqw compose_profile crates/roko-agent/src crates/roko-cli/src || ! grep -rqw 'pub fn compose_profile' crates/roko-std/src)"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T12:46:31Z"
commit = "e118c3959"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-17T10:41:09Z"
forced = false
evidence = "Deleted (the lead's decision): ToolsConfig and crates/roko-core/src/config/tools.rs, RokoConfig::tools and hot reload's Tools section, with tools in REMOVED_CONFIG_KEYS so an old roko.toml loads with a warning; roko-std's compose_profile, ToolOverrides, EffectiveProfile, the domain profiles' extra/excluded lists and the role profiles' allowlists. The plan command and the dashboard now parse roko.toml through RokoConfig::from_toml, so a file still holding a removed section validates. removed_tools_section_still_loads failed first (no diagnostic) and passes; plan_validate_reads_a_roko_toml_with_removed_sections passes; the item verify passes; rcargo test --workspace: 15213 passed, the one failure fixed and re-run (plan_validate 28 passed); clippy --workspace clean."
+++

## Problem

`[tools]` in `roko.toml` changes nothing. `ToolsConfig` (`crates/roko-core/src/config/tools.rs`) parses `allow`,
`deny` and `[tools.profiles.<name>]` (`extra_tools`, `excluded_tools`), the config loader validates it and hot reload
swaps it in, but no tool call reads it: `ToolsConfig::effective_tools_for_domain` and `ToolsConfig::is_tool_allowed`
have no caller. An operator who sets `[tools] deny = ["bash"]` still sees every role that may run `bash` run it.

Beside it, roko-std's tool-profile code that would combine such config has no runtime reader either
(`crates/roko-std/src/roles.rs`): `compose_profile`, `ToolOverrides` and `EffectiveProfile` are called only by
roko-std's own tests; the domain profiles' `extra_tools` and `excluded_tools` feed only `compose_profile` (graph
dispatch reads a domain profile's `owned_tool_prefixes` alone, through `DomainToolProfile::offers`); and nothing
outside roko-std reads a role profile's `allowed_tools`, so only the denylists are applied (`denied_tools_for_role`).

## Why it matters

Goal tooling: a config section that parses but does nothing reads as a safety control. docs/v3 now says plainly that
nothing reads `[tools]` (gap-e2e181, depth/19-tools/tool-profiles.md section 5), but the surface stays misleading
until it is wired or gone. Related: gap-1149ce (the per-role tables that disagree), gap-5a09e2 (EffectiveToolPolicy).

## Where

- `crates/roko-core/src/config/tools.rs::ToolsConfig`: the section, its two unused methods.
- `crates/roko-std/src/roles.rs::compose_profile`, `ToolOverrides`, `EffectiveProfile`, the `extra_tools` and
  `excluded_tools` of `DomainToolProfile`, and `RoleToolProfile::allowed_tools`.
- `crates/roko-agent/src/safety/tool_policy.rs::EffectiveToolPolicy`: where `[tools]` would apply, if wired.

## Current state

What decides a role's tools today: its contract (`ForbiddenTools` from its profile's denials), the task's
`allowed_tools` and `denied_tools`, `[agent.roles.<role>] tools` globs, and the tool loop's capability grant, put
together per call by `EffectiveToolPolicy`. `[agent.roles.<role>] tools` already gives operators a per-role allowlist.

## Plan

Decide, then do one:

1. **Wire:** `EffectiveToolPolicy` takes `[tools] deny` as one more denylist (source "config") and `[tools] allow` as
   names that skip the role grant of rule 3, as a list in rule 2 does; `[tools.profiles.<domain>]` by the task's domain.
   Then delete `compose_profile` and whatever the wiring does not use.
2. **Delete:** remove `ToolsConfig` with a config migration that drops a `[tools]` section with a warning (the loader
   drops removed keys that way), and delete `compose_profile`, `ToolOverrides`, `EffectiveProfile`, the domain
   profiles' `extra_tools`/`excluded_tools` and the profile allowlists (or make the allowlists the policy's own).

Either way update docs/v3/19-TOOLS-PLUGINS.md section 14 and depth/19-tools/tool-profiles.md sections 2, 3 and 5.

## Done when

`[tools]` either narrows a tool call (a tool-policy test shows `deny` refusing a call) or is gone with a migration, and
no tool-profile code is left without a runtime reader. The `[[verify]]` checks the code: `ToolsConfig` has a reader in
roko-agent's safety module or no longer exists, and `compose_profile` has a runtime caller or no longer exists.

## Notes

Removing `[tools]` changes what an old `roko.toml` loads; follow the loader's migration rule for removed keys. Whether
to wire or delete is the lead's call (or Will's): neither reverses a recorded decision that this item knows of.
