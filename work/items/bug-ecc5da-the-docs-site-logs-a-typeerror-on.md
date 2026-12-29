+++
id = "bug-ecc5da"
kind = "bug"
title = "The docs site logs a TypeError on the crate map, and on the architecture page once its fallback is opened: VitePress's link prefetch reads pathname from the SVG links that Mermaid click lines draw"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "refactor round 3 worker r3-docs-followups, checking bug-6a1f05 in headless Chromium, 2026-12-28"
discovered_from = "bug-6a1f05"
anchors = ["docs/v3/explorer/crate-map.md", "docs/v3/explorer/architecture.md", "tools/docs_integrity/crate_graph.py::render_section"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["bug-98516c", "bug-acba66"], supersedes = [], duplicate_of = "" }
+++

## Problem

In headless Chromium on the built docs site (`npm ci && npm run docs:build` in `docs/v3`, then
`vitepress preview`), `/explorer/crate-map` throws an uncaught `TypeError: Cannot read properties of undefined
(reading 'replace')` from VitePress's framework chunk, inside an `IntersectionObserver` callback, as soon as its
diagram is on screen. `/explorer/architecture` throws the same once its "Static Mermaid fallback" details is
opened. Seen on 2026-12-28 at aadcfbc24 (work/r3-docs-followups); of the 41 pages checked it is the only console
error left.

## Why it matters

Goal tooling: a console error on every visit to the crate map hides real ones (bug-98516c's 404 was the same kind
of noise, and bug-acba66's check had to filter it), and the diagrams' links are never prefetched.

## Where

- VitePress 1.6's `usePrefetch` (`docs/v3/node_modules/vitepress/dist/client/app/composables/preFetch.js`): it
  collects the `#app a` elements and reads an SVG link's href through `SVGAnimatedString`, but its observer
  callback then reads `link.pathname`, which an SVG `<a>` does not have, and `pathToFile(undefined)` calls
  `.replace` on it.
- The SVG links are what Mermaid draws for `click <node> "<site path>"` lines: explorer/crate-map.md's diagram has
  30, and explorer/architecture.md's generated fallback 29 (`tools/docs_integrity/crate_graph.py`,
  `render_section`). No other page's diagram has a `click` line.

## Current state

Not caused by round 3's docs work: the crate map's click lines predate it. Found while checking bug-6a1f05's fix.

## Plan

Options, in order of preference:

1. Upgrade vitepress if a later release reads an SVG link's href in the observer as well (check upstream first).
2. Drop the `click` lines from both diagrams (crate-map.md, and `render_section` in crate_graph.py with its test):
   both pages' tables already link each crate's docs page.
3. Last resort: a theme-level patch of VitePress's behaviour (for example a `pathname` getter on `SVGAElement`
   in `theme/index.ts`).

Whichever it is, load both pages in a browser (open the architecture page's fallback) and read the console.

## Done when

Loading `/explorer/crate-map`, and opening `/explorer/architecture`'s fallback, log no TypeError in a browser, and
the diagrams' links still navigate (or are gone, with option 2).

## Notes

A `_blank` click target does not avoid it: on an SVG link `target` is an `SVGAnimatedString` too, so VitePress's
`link.target !== '_blank'` test lets the link through.
