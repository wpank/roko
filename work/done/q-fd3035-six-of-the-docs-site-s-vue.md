+++
id = "q-fd3035"
kind = "question"
title = "Six of the docs site's Vue components are mounted by no page (CrateGraph3D, PipelineFlow3D, SpectreHero, InteractiveDiagram, CitationRef, CrateLink): put each on a page or delete it?"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "14c8480dd"
source = "refactor round 3 worker r3-docs-site, doing bug-acba66, 2026-12-28"
discovered_from = "bug-acba66"
anchors = ["docs/v3/.vitepress/theme/index.ts", "docs/v3/.vitepress/components/CrateGraph3D.vue", "docs/v3/.vitepress/components/PipelineFlow3D.vue", "docs/v3/.vitepress/components/SpectreHero.vue", "docs/v3/.vitepress/components/InteractiveDiagram.vue", "docs/v3/.vitepress/components/CitationRef.vue", "docs/v3/.vitepress/components/CrateLink.vue"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["bug-acba66", "gap-b57fd6", "bug-911361"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e docs/v3/.vitepress/components/CrateGraph3D.vue && test ! -e docs/v3/.vitepress/components/PipelineFlow3D.vue && test ! -e docs/v3/.vitepress/components/SpectreHero.vue && test ! -e docs/v3/.vitepress/components/InteractiveDiagram.vue && test ! -e docs/v3/.vitepress/components/CitationRef.vue && test ! -e docs/v3/.vitepress/components/CrateLink.vue && ! git grep -qE 'CrateGraph3D|PipelineFlow3D|SpectreHero|InteractiveDiagram|CitationRef|CrateLink|citation-ref|crate-link|interactive-diagram' -- docs/README.md docs/v3 tools/docs_integrity"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T20:55:46Z"
commit = "14c8480dd"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "14c8480dd: per the lead decision (delete each component no page uses and no doc plans to use; mount one where a page text refers to it) all six are deleted, since no page text refers to any and git log -S finds no Markdown page that ever used their tags: CrateGraph3D (the Architecture Explorer draws the same crates.json; crate_graph.py docstring, crates.toml header, ArchitectureExplorer.vue comment, docs/README.md and test_crate_graph updated), PipelineFlow3D (DataFlowAnimator shows the stages), SpectreHero (the home page uses the VitePress hero; no crate or portal source has a Spectre), InteractiveDiagram, CitationRef and CrateLink (with their custom.css sections 23-25 and media-query rules). Their imports and registrations in theme/index.ts are gone. The item body records the decision per component. Checked: npm ci and npm run docs:build pass and the bundles name none of the six; headless Chromium shows the explorer with 29 crates, the animator, 120 citations, the SignalLifecycle3D canvas and all 133 Mermaid diagrams; crate_graph.py --check and the docs_integrity suites pass; the new static verify passes."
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

## Resolution (2026-12-28)

The lead's decision: delete each component that no page uses and no doc plans to use, with its imports and
registrations; mount one where a page's text refers to it. No page's text refers to any of the six, and
`git log -S` finds no Markdown page that ever used one of their tags (all six came in with 9c6ec420c). So all six
are deleted, with their imports and registrations in `docs/v3/.vitepress/theme/index.ts`:

- **CrateGraph3D**: deleted. No page mentions a 3D crate graph, and the Architecture Explorer on
  explorer/architecture.md draws the same crates.json. Its mentions went with it: crate_graph.py's docstring,
  crates.toml's header, ArchitectureExplorer.vue's comment and docs/README.md's Docs Lint section; test_crate_graph's
  `test_the_drawings_read_the_generated_data` is `test_the_drawing_reads_the_generated_data`, on
  ArchitectureExplorer.vue alone.
- **PipelineFlow3D**: deleted. No page mentions a 3D pipeline; explorer/data-flow.md shows the same eight stages
  with DataFlowAnimator.
- **SpectreHero**: deleted. The home page (docs/v3/index.md) uses VitePress's own hero and says nothing of a
  Spectre, and the creature it drew exists in no crate: 25-TUI.md describes a Spectre for the TUI and the portal,
  but no file under crates/ or apps/portal/src mentions one.
- **InteractiveDiagram**: deleted, with its styles (custom.css's section 23 and its responsive and print rules).
  No page wraps a diagram in it.
- **CitationRef**: deleted, with its styles (section 24). Chapters cite in plain text, and an inline component would
  also have needed an inline markdown-it rule beside componentBlocks.
- **CrateLink**: deleted, with its styles (section 25). It linked to github.com/nunchi/roko (bug-911361).

custom.css's later sections are renumbered. The components left are each mounted: ArchitectureExplorer,
DataFlowAnimator and CitationDatabase by their explorer pages, SignalLifecycle3D by 01-SIGNAL.md, ParticleBackground
by the theme's layout. In headless Chromium on the built site the explorer draws 29 crates, the animator its stages,
the citation database 120 entries and SignalLifecycle3D its canvas.
