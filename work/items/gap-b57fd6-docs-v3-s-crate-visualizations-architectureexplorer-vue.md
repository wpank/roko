+++
id = "gap-b57fd6"
kind = "gap"
title = "docs/v3's crate visualizations (ArchitectureExplorer.vue, CrateGraph3D.vue) hold stale per-crate line and test counts and dependency lists"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-17
updated = 2026-12-17
last_verified = 2026-12-17
source = "refactor round 2 (R2-21 docs4) while fixing gap-2bdfb0, 2026-12-17"
discovered_from = "gap-2bdfb0"
anchors = ["docs/v3/.vitepress/components/ArchitectureExplorer.vue", "docs/v3/.vitepress/components/CrateGraph3D.vue"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-2bdfb0"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE '(loc|tests): [0-9]|deps: \\[' docs/v3/.vitepress/components/ArchitectureExplorer.vue docs/v3/.vitepress/components/CrateGraph3D.vue && python3 tools/docs_integrity/crate_graph.py --check && python3 -m unittest tools.docs_integrity.test_crate_graph"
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
