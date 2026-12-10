+++
id = "gap-f33b7c"
kind = "gap"
title = "Docs Lint's stale-phrase check skips docs/v3 (the canonical tree) and the new entry-point docs and lacks REPO-16's phrases; run over docs/v3 it finds deployment pages that give roko-serve's probes as /healthz and /readyz, which it doesn't serve"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "638da378a"
source = "audit:tmp/refactor-2026-12-09/audit/repo.md#REPO-16"
discovered_from = "audit:refactor-2026-12-09 repo (REPO-16, last step)"
anchors = [".github/workflows/docs-lint.yml", "docs/v3/32-DEPLOYMENT.md", "docs/v3/depth/32-deployment/production-hardening.md", "crates/roko-serve/src/routes/mod.rs::top_level_ready"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["bug-fff436", "gap-81829b"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qF 'retained as .--engine legacy|roko-mcp-(slack|scripts)|39 workspace members' .github/workflows/docs-lint.yml && grep -qE '^ +docs/v3$' .github/workflows/docs-lint.yml && ! grep -R -nE --include='*.md' -- '/healthz|/readyz|18 crates|retained as .--engine legacy|roko-mcp-(slack|scripts)|39 workspace members' docs/v3 | grep -q ."

[closed]
at = 2026-12-10
at_ts = "2026-12-10T19:57:35Z"
commit = "638da378a"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
size = "S"
forced = false
evidence = "638da378a on work/refactor-docs: Docs Lint's stale-phrase step greps the link check's default inputs (Markdown only; a new test keeps the scopes equal) with REPO-16's three phrases added, and lets dated version-history rows through. The step, run locally as Actions runs it, failed on 24 docs/v3 lines and passes after the fixes: the deployment pages give roko-serve's probes as /health and /ready (routes/mod.rs), and crate-dependency-graph.md's fan-in/fan-out tables drop their rotted counts. 28 docs_integrity tests pass; the verify passes."
+++

## Problem

Docs Lint's "Check audited docs" step greps a list of stale phrases (`roko neuro|--listen|18 crates|...|/healthz|/readyz`)
over `README.md`, `CLAUDE.md`, `docs/v2` and `docker/README.md` only. `docs/v3`, the canonical docs tree since
2026-12-10, and the entry points written on 2026-12-09 (`CONTRIBUTING.md`, `docs/README.md`, `docs/ARCHITECTURE.md`)
are never checked, and the list lacks the phrases REPO-16 found in `docs/v3` (`retained as --engine legacy`,
`roko-mcp-slack`/`roko-mcp-scripts`, `39 workspace members`; bug-fff436 fixed those lines, nothing stops them
coming back).

Run over the canonical tree, the existing list finds stale text at once: `docs/v3/32-DEPLOYMENT.md` and seven
`depth/32-deployment/` pages give roko-serve's probes as `/healthz` and `/readyz` (and the Fly.io, Railway and
Compose examples probe `/readyz`). roko-serve serves `/health` (liveness) and `/ready` (readiness, 503 while it shuts
down) (`crates/roko-serve/src/routes/mod.rs`, `top_level_health`, `top_level_ready`), and the shipped `fly.toml`,
`deploy/*/railway.json` and the Dockerfile probe `/health`. `depth/35-architecture/crate-dependency-graph.md` has a
fan-in/fan-out table of dependency counts, three of whose five fan-out counts no longer match the manifests.

## Why it matters

Goal `tooling`: the stale-phrase list exists so that known-wrong statements can't come back, but it doesn't look at
the tree readers are now sent to. An operator who copies the Fly.io or Compose example gets a health check that
fails. REPO-16 (2026-12-09 repo audit), last step.

## Where

- `.github/workflows/docs-lint.yml`, step "Check audited docs" (the `docs` array and the `stale` regex).
- The `docs/v3` pages above.
- `tools/docs_integrity/test_check_markdown_links.py` (`test_ci_workflows_run_both_integrity_gates` reads the
  workflow).

## Current state

bug-fff436 (closed 2026-12-09) fixed REPO-16's listed lines in `docs/v3` and `docs/v2` and left the lint extension
for a follow-up. Three dated version-history rows in `docs/v2` ("3.2 | 2026-09-05 | ... Runner-v2 retained as
`--engine legacy`") are accurate history and stay as written.

## Plan

1. Add `CONTRIBUTING.md`, `docs/README.md`, `docs/ARCHITECTURE.md` and `docs/v3` to the step's scope (Markdown
   files only, so `docs/v3`'s site sources and lock file stay out) and REPO-16's phrases to the regex; let a dated
   version-history table row through, since it records what was true that day.
2. Fix what it finds: the probe paths in the deployment pages, and the dependency counts (drop them, as the docs'
   no-counts rule says).
3. Extend the workflow test so the scope and the phrases can't silently drop out.

## Done when

The `[[verify]]` passes: the workflow's regex has REPO-16's phrases and its scope lists `docs/v3`, and no `docs/v3`
page matches the stale phrases.

## Notes

Statements about the commands, traits and files removed on 2026-12-09/10 are a separate item (the stale-phrase
regex can't tell history from a current claim for those words).
