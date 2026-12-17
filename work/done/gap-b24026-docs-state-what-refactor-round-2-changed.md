+++
id = "gap-b24026"
kind = "gap"
title = "Docs state what refactor round 2 changed: removed watchers, deleted serve routes, MCP passthrough, roko chat, experiment winners and other behaviour the code no longer has"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["docs"]
created = 2026-12-17
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "97ac9031e"
source = "refactor round 2 (R2-N6 docs3), lead's consistency pass, 2026-12-17"
anchors = ["README.md", "docs/ARCHITECTURE.md", "docs/v3/30-CONDUCTOR.md", "docs/v3/depth/26-http/01-route-inventory.md", "docs/v3/19-TOOLS-PLUGINS.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-0588e0", "gap-ebe7c2"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE --include='*.md' --exclude-dir=00-architecture 'infer_limiter|routes/recipes\\.rs|serve/src/integrations\\.rs|cmd_dream|[^0-9](12|13|6) watchers|\\[--surfaces\\]|While .roko chat. exists|Experiment winners -> static routing|passes the file to the Claude CLI as it is' README.md CONTRIBUTING.md docs/ARCHITECTURE.md docs/README.md crates/*/README.md docs/v3 && python3 tools/docs_integrity/check_markdown_links.py"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T12:33:39Z"
commit = "97ac9031e"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
size = "M"
forced = false
evidence = "ca5961631..97ac9031e (work/r2-docs3): README.md's pitch is count-free; CONTRIBUTING.md, docs/ARCHITECTURE.md and seven crate READMEs, and docs/v3's conductor, HTTP/serve, MCP/ACP/safety, learning/compose/CLI/config, overview and chapter pages describe round 2's code (four conductor watchers and advice, build_router and ROUTE_GUARDS, the Claude CLI's MCP file and tiers, PromotionRule, Graph-only prompt experiments, bare roko as the chat, the removed flags); the sidebar drops the deleted enrichment page. The item's verify fails on main (42 lines) and passes; check_markdown_links.py, check_member_readmes.py, check_citation_errata.py --prose and the Docs Lint stale-phrase and executor.json steps pass"
+++

## Problem

Refactor round 2 (merged 2026-12-15 to 2026-12-17, `git log 0e1f86c01..main --merges`) changed code that the docs
describe, and the docs kept the old account. Among what they said that is no longer so:

- **Conductor.** docs/v3/30-CONDUCTOR.md, every depth/30-conductor page, depth/16-coordination's conductor page,
  00-INDEX.md, 35-ARCHITECTURE.md, the explorer pages and depth/35-architecture described six, nine or twelve
  watchers, their input signals and constants; roko-conductor keeps the four a Graph run can feed (find-06bbc6,
  find-a2f66a), and what they find in a task's verify runs is advice.
- **Serve's routes.** depth/26-http's route inventory, OpenAPI tag table and middleware page, 26-HTTP-API.md,
  14-FEEDS-RECIPES.md, 15-TRIGGERS.md, 18-CONNECTIVITY.md, 24-AUTH.md and the 20-gateway depth pages described the
  research, template, recipe, trigger, secret, cache, connector, gateway and vision-loop routes deleted in
  find-83dd18/gap-092d24, an `infer_limiter`, and `/api/inference` as granted by the `Inference` capability.
- **MCP and ACP.** 19-TOOLS-PLUGINS.md, 05-AGENT.md and the MCP depth pages said roko passes the MCP file to the
  Claude CLI as it is and that MCP tools are untrusted by default; the Claude CLI gets the servers in Claude Code's
  shape (bug-33c4f8) and each server is held to its tier, sandboxed when it sets none (gap-20e58c). ACP pages gave
  ACP its own `bash`, compile/test/clippy gates and experiment arms.
- **Learning and compose.** Pages said experiment winners reach a static routing table, that usage promotes
  knowledge up to Persistent, that ACP takes part in prompt experiments, and that compose has an enrichment
  pipeline and history compaction (find-74e0d3, q-2f6253, find-c4e0f8, find-2b05a1).
- **CLI and config.** Pages named `roko chat`, `status --surfaces`, global `--role`/`--effort`, `[serve].port`,
  `roko "…"` as `roko run`, and `commands/util.rs` as the completions module; docs/ARCHITECTURE.md a hidden
  `removed_command` variant and a "route scope manifest"; crate READMEs `cmd_dream`, serve's `integrations.rs`,
  serve's connector routes, ACP's cargo gates and a router the model-call service observes.
- README.md's pitch counted workspace members, lines and tests, which go stale.

## Why it matters

docs/v3 is the canonical reference and the READMEs are the entry points: a reader who trusts them looks for
commands, routes, watchers and behaviour that are gone.

## Where

README.md, CONTRIBUTING.md, docs/ARCHITECTURE.md, docs/README.md, crates/*/README.md and docs/v3 (chapter pages,
depth/02-cell, 04-execution, 05-agent, 06-composition, 07-gates, 08-learning, 10-dreams, 12-safety, 14-feeds,
16-coordination, 18-connectivity, 19-tools, 20-gateway, 21-config, 24-auth, 26-http, 27-acp, 28-cli, 29-heartbeat,
30-conductor, 31-self-hosting, 35-architecture, explorer).

## Plan

Make each statement true to the code at local main, verified against the sources; describe what parallel round-2
workers are still changing (config commands, roles, serve's run table, chat, daemon, TUI, paths, MCP tiers,
`[tools]`) by purpose and entry points. Leave dated snapshot pages (depth/00-architecture, "Updated 2026-09-15")
as records. List the CLAUDE.md lines that are now wrong for the lead, who owns that file.

## Done when

The `[[verify]]` passes: none of the stale markers it greps for remains in the doc set, and the Markdown link
check passes.
