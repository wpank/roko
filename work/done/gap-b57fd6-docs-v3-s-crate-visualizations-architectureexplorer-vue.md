+++
id = "gap-b57fd6"
kind = "gap"
title = "docs/v3's crate visualizations (ArchitectureExplorer.vue, CrateGraph3D.vue) hold stale per-crate line and test counts and dependency lists"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-17
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "b5aa4bbec"
source = "refactor round 2 (R2-21 docs4) while fixing gap-2bdfb0, 2026-12-17"
discovered_from = "gap-2bdfb0"
anchors = ["docs/v3/.vitepress/components/ArchitectureExplorer.vue", "docs/v3/.vitepress/components/CrateGraph3D.vue"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-2bdfb0"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE '(loc|tests): [0-9]|deps: \\[' docs/v3/.vitepress/components/ArchitectureExplorer.vue docs/v3/.vitepress/components/CrateGraph3D.vue && python3 tools/docs_integrity/crate_graph.py --check && python3 -m unittest tools.docs_integrity.test_crate_graph"

[closed]
at = 2026-12-22
at_ts = "2026-12-22T19:05:29Z"
commit = "b5aa4bbec"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-22T18:20:33Z"
forced = false
evidence = "b5aa4bbec: ArchitectureExplorer.vue and CrateGraph3D.vue import docs/v3/.vitepress/data/crates.json and hold no crate table, count or dependency list of their own. tools/docs_integrity/crate_graph.py writes crates.json from each member Cargo.toml (layer, normal dependencies on members, optional ones with their features) and the hand-written docs/v3/.vitepress/data/crates.toml (tiers; per crate its tier, page, description); its --check runs in Docs Lint, which now also triggers on crates/*/Cargo.toml and apps/*/Cargo.toml, and fails on stale data, a layered crate with no entry, or an entry with a non-member, unknown field or tier, or missing page. The verify passes (no count or deps literal in either component, crate_graph.py --check, its 6 tests); the docs_integrity and tools suites, the link and member-README checks pass; npm run docs:build passes, and in headless Chromium both drawings render the 29 crates from the data (2D: 113 edges, 9 optional; 3D: 29 spheres) on a scratch build with raw HTML on (bug-acba66 filed: the site config keeps pages from mounting components)"
+++

## Problem

The docs site's two crate visualizations, `docs/v3/.vitepress/components/ArchitectureExplorer.vue` and
`CrateGraph3D.vue`, each hold a table of crates with `loc`, `tests` and `deps` fields. The numbers and the
dependency lists are from an earlier tree: roko-compose, for example, has `tests: 419` (its sources hold
204 `#[test]` attributes) and lists `roko-graph` and `roko-std` among its dependencies (its `Cargo.toml`
has neither as a normal dependency; `roko-std` is a dev-dependency).

## Why it matters

Goal tooling: the explorer pages draw these as the crate graph, so a reader sees edges the manifests do
not have, next to Markdown pages that gap-2bdfb0 redrew from the manifests.

## Where

`docs/v3/.vitepress/components/ArchitectureExplorer.vue` and `CrateGraph3D.vue` (the crate tables); the
facts in each member's `Cargo.toml`.

## Plan

Derive each crate's `deps` from its manifest's normal dependencies, and drop `loc` and `tests` or compute
them at build time instead of writing numbers that go stale; check the components still render.

## Done when

Every `deps` list in both components matches its crate's `Cargo.toml`, and neither component carries a
hand-written line or test count.
The `[[verify]]` greps both components for a hand-written count or dependency list, runs
`tools/docs_integrity/crate_graph.py --check` (the data they import matches the manifests) and the tool's tests.
