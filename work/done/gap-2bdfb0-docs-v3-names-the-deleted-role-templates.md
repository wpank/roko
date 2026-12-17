+++
id = "gap-2bdfb0"
kind = "gap"
title = "docs/v3 names the deleted role templates, .roko/engrams.jsonl as the live Signal log, stale test counts and crate dependency edges the manifests do not have"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["docs"]
created = 2026-12-17
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "897f5b030"
source = "refactor round 2 (R2-21 docs4), the lead's list of what R2-N6 docs3 left, 2026-12-17"
discovered_from = "gap-ebe7c2"
anchors = ["docs/v3/06-COMPOSITION.md", "docs/v3/00-INDEX.md", "docs/v3/explorer/crate-map.md", "docs/v3/depth/05-agent/agent-roles.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-b24026", "gap-ebe7c2"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE --include='*.md' --exclude=crate-map-and-dependencies.md --exclude=implementation-readiness-audit.md --exclude=design-principles-frontier-summary.md --exclude=comprehensive-test-strategy.md --exclude=crate-dependency-graph.md '11 (role |compose )?templates|Eleven role templates|roko-compose/src/templates|10,300\\+ tests|180 tests|totaling 104 tests|trait objects, never|plugin --> gateway|lang_rs --> index' docs/v3 && ! grep -rhE --include='*.md' 'engrams\\.jsonl' docs/v3 | grep -qvE 'older|previous|legacy|does not exist' && python3 tools/docs_integrity/check_markdown_links.py"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T16:25:34Z"
commit = "897f5b030"
forced = false
evidence = "897f5b030: docs/v3 chapter, depth and explorer pages name role_identity.rs and RoleSystemPromptSpec instead of the deleted role templates, .roko/signals.jsonl (written by roko serve, not plan runs) instead of engrams.jsonl, drop the stale test counts without new ones, and draw the crate edges from the manifests (00-INDEX.md dependency flow under the roko-layer-check layers, the explorer crate map). The item verify fails on main (29 Markdown files) and passes; check_markdown_links.py, check_member_readmes.py, check_citation_errata.py --prose and the Docs Lint stale-phrase step pass, and every depth sidebar entry resolves"
+++

## Problem

docs/v3 kept four kinds of statement that refactor round 2's earlier docs workers listed but left:

- **Role templates.** `crates/roko-compose/src/templates/` (eleven per-role template modules) was deleted
  (find-d23ce7, `b91b8b966`): each role's identity text is in `crates/roko-compose/src/role_identity.rs`
  (`role_identity_for`), and `RoleSystemPromptSpec` (`role_prompts.rs`) builds every system prompt.
  06-COMPOSITION.md, 05-AGENT.md, 00-INDEX.md, 35-ARCHITECTURE.md, the explorer pages and depth pages in
  05-agent, 06-composition, 28-cli, 32-deployment, 35-architecture and 00-architecture still spoke of
  "11 role templates", pointed at the deleted directory (`templates/common.rs` for `PromptBudget`, now in
  `budget.rs`), and quoted identity texts that are not the code's.
- **The Signal log.** Pages named `.roko/engrams.jsonl` as the live Signal log. It is `.roko/signals.jsonl`
  (`FileSubstrate`, `RokoLayout::signals_path`); `engrams.jsonl` is read only when `signals.jsonl` is
  missing. Some of them also said a plan run stores its agent output Signal there: plan runs write no
  Signal log (they record attempts in `.roko/runs/<run>/attempts.jsonl`).
- **Test counts.** "10,300+ tests", roko-acp's "180 tests" and "215 tests", and the language providers'
  counts (39, 33, 25; "104" and "97 total") were stale (by `#[test]` count: roko-acp 252, the Rust
  heuristic provider 29, TypeScript 25, Go 19).
- **Crate dependency edges.** 00-INDEX.md's dependency flow drew edges the manifests do not have
  (`plugin --> gateway`, `gate --> graph`, `compose --> agent`, `runtime --> core`, trait-object edges into
  roko-cli) and said cross-cutting crates are injected via trait objects, never imported; the explorer's
  crate map had reversed or invented edges (`core --> fs`, `agent --> learn`, `lang_rs --> index`,
  `serve --> execution`) and a wrong dependency-count table. universal-loop-mapping.md and
  five-layer-taxonomy.md repeated the trait-object claim.

## Why it matters

Goal tooling: these are the overview pages a reader starts from. They send a reader to a deleted
directory, a log file a plan run never writes, and dependency edges that are not there.

## Where

The pages listed above; the facts in `crates/roko-compose/src/role_identity.rs`, `role_prompts.rs` and
`budget.rs`, `crates/roko-fs/src/file_substrate.rs` and `crates/roko-core/src/layout.rs`, each member's
`Cargo.toml` (`[dependencies]` and `[package.metadata.roko] layer`), and `crates/roko-layer-check/`.

## Current state

The 2026-09-15 snapshot pages (depth/00-architecture's crate-map-and-dependencies.md,
implementation-readiness-audit.md, design-principles-frontier-summary.md and
comprehensive-test-strategy.md, and depth/35-architecture/crate-dependency-graph.md) say they record that
date and are left as records. The site components `ArchitectureExplorer.vue` and `CrateGraph3D.vue` carry
per-crate `loc`, `tests` and `deps` data of their own, which this item does not cover.

## Plan

Replace the role-template statements with the role identities and `RoleSystemPromptSpec`; name
`.roko/signals.jsonl` and say who writes it; remove stale test counts without adding new ones; redraw the
dependency graphs from the manifests (normal dependencies, transitively reduced) and describe the layers
the Layer Check enforces.

## Done when

The `[[verify]]` passes: outside the dated records no Markdown page in docs/v3 names the role templates or
their directory, the stale counts, the trait-object claim or the invented edges, every `engrams.jsonl`
mention is marked as the older name, and the Markdown link check passes.
