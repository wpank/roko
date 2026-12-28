+++
id = "q-fd3035"
kind = "question"
title = "Six of the docs site's Vue components are mounted by no page (CrateGraph3D, PipelineFlow3D, SpectreHero, InteractiveDiagram, CitationRef, CrateLink): put each on a page or delete it?"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "refactor round 3 worker r3-docs-site, doing bug-acba66, 2026-12-28"
discovered_from = "bug-acba66"
anchors = ["docs/v3/.vitepress/theme/index.ts", "docs/v3/.vitepress/components/CrateGraph3D.vue", "docs/v3/.vitepress/components/PipelineFlow3D.vue", "docs/v3/.vitepress/components/SpectreHero.vue", "docs/v3/.vitepress/components/InteractiveDiagram.vue", "docs/v3/.vitepress/components/CitationRef.vue", "docs/v3/.vitepress/components/CrateLink.vue"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["bug-acba66", "gap-b57fd6"], supersedes = [], duplicate_of = "" }
+++

## Problem

Six of the docs site's eleven Vue components are mounted by no page: CrateGraph3D, PipelineFlow3D, SpectreHero,
InteractiveDiagram, CitationRef and CrateLink. The theme registers all six (`docs/v3/.vitepress/theme/index.ts`),
and git history shows no Markdown page that ever used `<CrateGraph3D`, `<PipelineFlow3D` or `<SpectreHero`. The
other five are mounted: ArchitectureExplorer, DataFlowAnimator and CitationDatabase on their explorer pages,
SignalLifecycle3D on 01-SIGNAL.md, ParticleBackground by the theme's layout.

The question: should each be put on a page, or deleted?

## Why it matters

Goal tooling: unmounted components are code that is kept up (gap-b57fd6 rewrote CrateGraph3D to read crates.json,
and `test_the_drawings_read_the_generated_data` checks it) but that no reader sees.

## Where

`docs/v3/.vitepress/theme/index.ts` (registration) and the six files in `docs/v3/.vitepress/components/`.

## Current state

Since bug-acba66 any page can mount them: a component tag on a line of its own passes the `componentBlocks` rule
in `docs/v3/.vitepress/config.ts`. CrateGraph3D mounts and works on a scratch page (29 labelled spheres, a detail
panel per crate). The other five were not tried.

## Plan

For each: if a page should show it (CrateGraph3D on explorer/crate-map.md or the explorer index, SpectreHero on
the home page, CitationRef and CrateLink inline in chapters), mount it and check it in a browser; otherwise delete
the file and its registration, and for CrateGraph3D the test above and docs/README.md's mention.

## Done when

Every component in `docs/v3/.vitepress/components/` is mounted by a page or the layout, or is gone.

## Notes

Found while doing bug-acba66. CitationRef and CrateLink are inline components; `componentBlocks` lets a component
through only on a line of its own, so using them inside a paragraph would need an inline rule as well.
