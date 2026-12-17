+++
id = "gap-e2e181"
kind = "gap"
title = "docs/v3's tool-profiles.md and tool-categories.md describe a tool profile system roko does not have: TOOL_PROFILE, profile flags and a [tools] example that does not parse"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "debaa3cac"
source = "refactor round 2 (R2-N4 docs2) while fixing gap-752508"
discovered_from = "gap-752508"
anchors = ["docs/v3/depth/19-tools/tool-profiles.md", "docs/v3/depth/19-tools/tool-categories.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-752508"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'TOOL_PROFILE|ROKO_TOOL_(DISABLE|ENABLE)|tools[.]safety|^profile = \"active\"' docs/v3/depth/19-tools && python3 tools/docs_integrity/check_markdown_links.py"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T19:16:50Z"
commit = "debaa3cac"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:48Z"
forced = false
evidence = "debaa3cac: docs/v3/depth/19-tools/tool-profiles.md and tool-categories.md rewritten from the code (roko-std's roles.rs role profiles and denied_tools_for_role, EffectiveToolPolicy's rules, [agent.roles.<role>] tools, ToolsConfig's real keys with no reader, ToolCategory's eight variants and ToolPermission's flags per shipped tool), and 19-TOOLS-PLUGINS.md section 14.3 to match; both sidebar entries kept. The verify passes (no TOOL_PROFILE, ROKO_TOOL_*, tools.safety or profile = active left; check_markdown_links.py with anchors), and Docs Lint's other steps pass. Follow-ups filed: gap-0ea248 (wire or delete [tools] and the unread profile code), gap-0588e0 (the sibling pages' categories and flags)."
+++

## Problem

Two docs/v3 tools pages describe a tool profile system roko does not have:

- `docs/v3/depth/19-tools/tool-profiles.md`: profiles selected by `TOOL_PROFILE` (`trader,vault`), a precedence of
  CLI flags (`--profile`, `--disable`), environment variables (`TOOL_PROFILE`, `ROKO_TOOL_DISABLE`,
  `ROKO_TOOL_ENABLE`) and a `[tools]` section with `profile`, `enable`, `disable` and `[tools.safety]`
  (`max_writes_per_minute`, `require_simulation`), filtering by `resolve_profile_categories`, per-profile daimon and
  dream settings, capability gates (`wallet`, `uniswap_api`, `memory`) and an error taxonomy.
- `docs/v3/depth/19-tools/tool-categories.md` section 5: the same `TOOL_PROFILE` composition and `[tools]` example.

`ToolsConfig` (`crates/roko-core/src/config/tools.rs`, `deny_unknown_fields`) takes only `allow`, `deny` and
`[tools.profiles.<name>]` (`extra_tools`, `excluded_tools`), so the example fails to load; no code reads
`TOOL_PROFILE`, `ROKO_TOOL_DISABLE` or `ROKO_TOOL_ENABLE`; and nothing applies `[tools]` to a tool call
(`ToolsConfig::effective_tools_for_domain` has no caller). What a role may run is the tool policy
(`EffectiveToolPolicy`), narrowed by `[agent.roles.<role>] tools`.

Found while fixing gap-752508 (19-TOOLS-PLUGINS.md section 14 now describes the real keys); these two pages were
outside that item.

## Why it matters

A reader copies a config that fails to load, or sets environment variables that do nothing, and believes a profile
makes an agent "structurally unable" to write.

## Where

The two pages; the facts are in `crates/roko-core/src/config/tools.rs`, `crates/roko-agent/src/safety/tool_policy.rs`
and docs/v3/19-TOOLS-PLUGINS.md section 14.

## Plan

Rewrite tool-profiles.md from the code (roko-std's role profiles, the tool policy, the real `[tools]` keys and the
fact that nothing reads them), or reduce it to the design with a "Design only" banner; fix tool-categories.md
section 5 the same way. Decide whether `[tools]` should be wired into the tool policy or deleted (a separate code
item if so).

## Done when

The verify passes and Docs Lint passes.
