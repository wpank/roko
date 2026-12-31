+++
id = "bug-ecc5da"
kind = "bug"
title = "The docs site logs a TypeError on the crate map, and on the architecture page once its fallback is opened: VitePress's link prefetch reads pathname from the SVG links that Mermaid click lines draw"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "83417bca6"
source = "refactor round 3 worker r3-docs-followups, checking bug-6a1f05 in headless Chromium, 2026-12-28"
discovered_from = "bug-6a1f05"
anchors = ["docs/v3/explorer/crate-map.md", "docs/v3/explorer/architecture.md", "tools/docs_integrity/crate_graph.py::render_section", "docs/v3/.vitepress/theme/index.ts"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["bug-98516c", "bug-acba66"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qF \"Object.defineProperty(SVGAElement.prototype, 'pathname'\" docs/v3/.vitepress/theme/index.ts"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T14:43:13Z"
commit = "83417bca6"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-30T13:41:02Z"
forced = false
evidence = "Commit 83417bca6: docs/v3/.vitepress/theme/index.ts gives SVGAElement the pathname an HTML link has (read from its href, guarded for the server build), so VitePress 1.6 usePrefetch observer reads the SVG links Mermaid click lines draw instead of calling pathToFile(undefined); VitePress 2 reads the href itself (getRoutableLinkUrl), and the comment says to drop the patch then. Upgrading was no option (1.6.4 is the latest stable, only 2.0.0-alpha.21 has the fix). Red: in headless Chromium on the built site the crate map threw TypeError: Cannot read properties of undefined (reading replace) once its diagram was on screen, and the architecture page did once its fallback was opened; 0 of their 30 and 29 SVG links had a pathname. Green: across 42 pages no console error or exception, all 59 links have a pathname, a click on the crate map node and on the fallback node still navigates in the app to /01-SIGNAL, and both pages now prefetch from the diagram links (43 and 38 chunks, 28 each before). Verify added (a static check for the patch, red on main, green here)."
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

2026-12-30 (work/r4-docs): the item had no `[[verify]]`; the one added checks that the theme gives SVG links a
`pathname` (option 3, the fix taken). CI runs no browser, so the browser check of the console is in the closure's
evidence.
