+++
id = "bug-22c5b5"
kind = "bug"
title = "Mermaid labels on the docs site lose their last line: VitePress's .vp-doc p line-height (28px) reaches the label paragraphs Mermaid sized at its own (24px)"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "refactor round 4 worker r4-docs, checking bug-437240 in headless Chromium, 2026-12-30"
discovered_from = "bug-437240"
anchors = ["docs/v3/.vitepress/theme/custom.css:869", "docs/v3/.vitepress/config.ts:853"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["bug-437240"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "python3 -c \"import re, sys; css = open('docs/v3/.vitepress/theme/custom.css', encoding='utf-8').read(); sys.exit(0 if re.search(r'mermaid[^{}]*\\{[^}]*line-height', css) else 1)\""
+++

## Problem

On the built docs site most Mermaid labels are taller than the box Mermaid drew for them, so a label's last line is
cut off: 01-SIGNAL's Signal Lifecycle loses "old enough + accessed enough", 13-TELEMETRY's labels lose their
bottom row, and 35-ARCHITECTURE.md §4's node descriptions lose their last line. Measured on 2026-12-30 in headless
Chromium (chrome-headless-shell over the DevTools protocol, `vitepress preview` of `npm run docs:build`, mermaid
11.17.2): 1842 labels on 36 pages whose HTML content (`scrollHeight`) is taller than their `foreignObject`, in
flowcharts (1250), state diagrams (247), mindmaps (180), block diagrams (127) and class diagrams (38).

## Why it matters

Goal tooling: diagrams with cut-off text on most pages of the docs site.

## Where

- VitePress's default theme sets `.vp-doc p { line-height: 28px; }` (and `margin: 16px 0`). Mermaid draws each
  HTML label as a `<p>` inside a `foreignObject`, and once the SVG sits in the page that rule reaches it.
- vitepress-plugin-mermaid has Mermaid render each diagram off the page, where it measures the label at its own
  line height (24px at 16px). On 13-TELEMETRY's §8.1 diagram, "Invoked on every / matching event" got a 48px box and
  draws 56px tall: 4px short per line.
- The site's Mermaid styles are in `docs/v3/.vitepress/theme/custom.css` (section 22, `.mermaid-diagram`), its
  Mermaid settings in `docs/v3/.vitepress/config.ts` (`mermaid:`).

## Current state

Not caused by recent docs work: a screenshot of the site built before work/r4-docs changed anything shows the same
clipping on 13-TELEMETRY. Found while checking bug-437240's line breaks.

## Plan

1. In custom.css, give Mermaid's label paragraphs the line height Mermaid measured with (for example
   `.vp-doc .mermaid-diagram foreignObject p { line-height: 1.5; margin: 0; }`), or have Mermaid measure with the
   page's styles.
2. Re-measure in a browser: no label's content taller than its box, on every page with a diagram.

## Done when

The `[[verify]]` passes and a browser shows no clipped label (content height within its `foreignObject`'s).
