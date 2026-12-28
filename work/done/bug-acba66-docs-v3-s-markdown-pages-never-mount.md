+++
id = "bug-acba66"
kind = "bug"
title = "docs/v3's Markdown pages never mount their Vue components: the site config turns off raw HTML, so the explorer pages show their ClientOnly tags as text"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["docs"]
created = 2026-12-22
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "ef229894b"
source = "refactor round 3 worker r3-small, building the docs site for gap-b57fd6, 2026-12-22"
discovered_from = "gap-b57fd6"
anchors = ["docs/v3/.vitepress/config.ts", "docs/v3/explorer/architecture.md", "docs/v3/explorer/data-flow.md", "docs/v3/explorer/citations.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-b57fd6"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "(cd docs/v3 && npm ci && npm run docs:build) && ! grep -q '&lt;ClientOnly&gt;' docs/v3/.vitepress/dist/explorer/architecture.html && ! grep -q '&lt;ClientOnly&gt;' docs/v3/.vitepress/dist/explorer/data-flow.html && ! grep -q '&lt;CitationDatabase' docs/v3/.vitepress/dist/explorer/citations.html && ! grep -q '&lt;SignalLifecycle3D' docs/v3/.vitepress/dist/01-SIGNAL.html"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T16:43:09Z"
commit = "ef229894b"
forced = false
evidence = "ef229894b: docs/v3/.vitepress/config.ts keeps raw HTML off and adds componentBlocks, a markdown-it block rule that lets through only script and style blocks, lines that each hold one tag of a site component (a file in .vitepress/components/, or ClientOnly) and closed HTML comments. The escapeRustGenerics transform is deleted: redundant with raw HTML off, it put a literal &lt; into code on 14 pages. depth/06-composition/symbol-resolution.md nests its rust fences in a four-backtick fence; it was the one page that failed with raw HTML on (a survey of all 482 pages through VitePress and the Vue SFC compiler). npm ci && npm run docs:build passes and the verify greps pass. In headless Chromium the explorer draws 29 crates and 113 edges and opens the roko-cli panel, the data-flow animator steps, the citation database loads 120 entries, SignalLifecycle3D draws its canvas, and CrateGraph3D mounts on a scratch page (29 spheres)."
+++

## Problem

`docs/v3/.vitepress/config.ts` turns off markdown-it's raw HTML (`md.disable(['html_inline', 'html_block'])` in
`markdown.config`) so that the Rust generics in the prose (`Vec<Signal>`) never reach Vue's template compiler. That
also turns off the HTML the site's component pages are made of. In a build (`npm ci && npm run docs:build` in
`docs/v3`), `explorer/architecture.html` shows `<script setup> import ArchitectureExplorer …` and
`<ClientOnly> <ArchitectureExplorer /> </ClientOnly>` as escaped text in a paragraph, and the drawing never
mounts. The same happens to `explorer/data-flow.md` (`DataFlowAnimator`), `explorer/citations.md`
(`CitationDatabase`) and `01-SIGNAL.md` (`SignalLifecycle3D`). Seen on 2026-12-22 at 0fce7fe60 plus the
work/r3-small branch: the built pages, loaded in headless Chromium, have no `.arch-explorer` element.

Turning raw HTML back on for the whole site does not work as it stands: the build then fails on
`depth/06-composition/symbol-resolution.md (207:66): Element is missing end tag.`

## Why it matters

Goal tooling: the explorer pages exist to show these components; a reader sees tags as text instead. With a
scratch copy of the site that builds only the explorer pages with raw HTML on, both crate drawings and the other
components mount and work, so the components are fine and the page wiring is what is missing.

## Where

- `docs/v3/.vitepress/config.ts`: `markdown.config` (`md.disable`), and the `escapeRustGenerics` Vite plugin,
  which already escapes every `<` outside code that does not open a known HTML tag or one of the site's
  components (its `keepPattern`).
- The pages that embed components: `docs/v3/explorer/architecture.md`, `explorer/data-flow.md`,
  `explorer/citations.md`, `01-SIGNAL.md`.
- `docs/v3/.vitepress/theme/index.ts` registers the components; `CrateGraph3D` is registered but no page uses it.

## Plan

Options, cheapest first:

1. Turn raw HTML back on and rely on `escapeRustGenerics` (it keeps only known tags), fixing the pages it does
   not cover (start with the build error above, then build until it passes).
2. Keep raw HTML off and add a small markdown-it rule that passes through only `<script setup>` blocks and the
   tags of the registered components.
3. Mount the components from the theme instead of from Markdown (a custom container or a layout slot keyed on
   the route).

Then build the site and open the four pages in a browser.

## Done when

The built pages hold no escaped component tags: the `[[verify]]` builds the site and greps the four pages.

## Notes

Found while checking gap-b57fd6's change to the two crate drawings, which renders correctly once a page mounts it.
