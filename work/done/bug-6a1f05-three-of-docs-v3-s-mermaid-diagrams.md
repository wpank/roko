+++
id = "bug-6a1f05"
kind = "bug"
title = "Three of docs/v3's Mermaid diagrams do not parse and show as empty boxes: two state-diagram labels hold ::, and a flowchart names a node graph"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "f71f3aa26"
source = "refactor round 3 worker r3-docs-site, checking bug-acba66 in headless Chromium, 2026-12-28"
discovered_from = "bug-acba66"
anchors = ["docs/v3/01-SIGNAL.md:333", "docs/v3/03-GRAPH.md:765", "docs/v3/35-ARCHITECTURE.md:616"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["bug-acba66"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qF 'Transient : Signal::builder().build()' docs/v3/01-SIGNAL.md && ! grep -qF ': GraphError::BudgetExceeded' docs/v3/03-GRAPH.md && ! grep -qE '^ +graph\\[\"roko-graph\"\\]' docs/v3/35-ARCHITECTURE.md"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T20:54:18Z"
commit = "f71f3aa26"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "f71f3aa26: the three fences that did not parse are fixed: the two state-diagram transition labels write each colon of \"::\" as the entity #58; (01-SIGNAL.md Signal Lifecycle, 03-GRAPH.md budget states; Mermaid draws \":\", a %% comment says why), and 35-ARCHITECTURE.md names the roko-graph node graph_e. New check tools/docs_integrity/check_mermaid.py collects the Mermaid fences of the link check inputs (docs/v3 included) as markdown-it reads them and parses each with the Mermaid docs/v3 lock file installs, via mermaid_parse.mjs run on node with DOMPurify given pass-through stand-ins; test_check_mermaid.py (10 tests); Docs Lint runs setup-node 22, npm ci --prefix docs/v3 --ignore-scripts, the tests and the check. Red first: on main the check exits 1 naming 01-SIGNAL.md:331, 03-GRAPH.md:745 and 35-ARCHITECTURE.md:566; now it prints Every diagram parses: 135 Mermaid diagrams in 40 files, parsed with mermaid 11.17.2. Headless Chromium on the built site (npm ci, npm run docs:build, vitepress preview): 133 of 133 diagrams on 38 pages draw an SVG, the labels read Signal::builder().build() and GraphError::BudgetExceeded, no page logs a parse error."
+++

## Problem

Three of docs/v3's 133 Mermaid diagrams do not parse, so the site shows each as an empty box and the
browser console logs `Error: Parse error on line N`:

- `01-SIGNAL.md:333`, the "Signal Lifecycle" state diagram: `[*] --> Transient : Signal::builder().build()`.
  A state diagram's transition label may not hold `::`.
- `03-GRAPH.md:765`, a state diagram: `Exceeded --> [*] : GraphError::BudgetExceeded\nskip remaining nodes`,
  the same cause.
- `35-ARCHITECTURE.md:616`, a flowchart: `graph["roko-graph"]`. `graph` is a Mermaid keyword, so it cannot be a
  node id (explorer/crate-map.md calls the node `graph_e`).

Seen on 2026-12-28 at 6cc95ee07 plus work/r3-docs-site: 01-SIGNAL's error shows in headless Chromium on the built
site (it was there before bug-acba66's change too), and all three fail `mermaid.parse` (mermaid 11.17.2, the
version docs/v3's lock file installs).

## Why it matters

Goal tooling: the docs site's chapters lose a diagram each, with no message on the page.

## Where

The three fences above. VitePress's mermaid plugin (`vitepress-plugin-mermaid`, configured in
`docs/v3/.vitepress/config.ts`) renders each fence in the browser.

## Current state

The other 130 fences parse. Nothing checks the fences: CI does not build the site, and a build does not parse
Mermaid (the browser does).

## Plan

1. Quote or reword the two labels (`Signal builder build()`, or a label in double quotes if the parser takes it),
   and rename the `graph` node (`graph_e`, as crate-map.md does) with its edges and `click` line.
2. Parse every fence again: collect the ```` ```mermaid ```` fences of docs/v3 into a JSON list, serve it with
   `docs/v3/node_modules/mermaid/dist` over HTTP, and in headless Chromium import `mermaid.esm.min.mjs` and call
   `mermaid.parse` on each. That is how the three were found (scripts were in a session scratchpad).
3. Optionally, make that a check (a small script under `tools/docs_integrity/` run with nvm's node), so the next
   bad fence is caught.

## Done when

The `[[verify]]` passes (it greps for the three faults, so it also passes if a diagram is deleted; the parse in
step 2 is the real check), and every fence parses.

## Notes

Found while checking bug-acba66 in headless Chromium. Keep the diagrams' meaning; only the syntax is wrong.
