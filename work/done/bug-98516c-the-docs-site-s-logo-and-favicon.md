+++
id = "bug-98516c"
kind = "bug"
title = "The docs site's logo and favicon are 404s: config.ts names /logo.svg and /favicon.svg, and docs/v3/public/ holds neither"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "449bc7e6b"
source = "refactor round 3 worker r3-docs-site, checking bug-acba66 in headless Chromium, 2026-12-28"
discovered_from = "bug-acba66"
anchors = ["docs/v3/.vitepress/config.ts", "docs/v3/public/"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["bug-acba66"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! { grep -qF \"logo: '/logo.svg'\" docs/v3/.vitepress/config.ts && ! test -f docs/v3/public/logo.svg; } && ! { grep -qF \"href: '/favicon.svg'\" docs/v3/.vitepress/config.ts && ! test -f docs/v3/public/favicon.svg; }"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T20:56:11Z"
commit = "449bc7e6b"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "449bc7e6b: docs/v3/public/favicon.svg and logo.svg exist, both the roko design system mark (the diamond of the terminal mark, in the live signal colour from apps/portal/src/styles/roko-tokens.css): the favicon switches day blue #2252e8 and night blue #6b95ff with prefers-color-scheme, the logo is night blue on the always-dark site. The nav title CSS rose dot (.VPNavBarTitle .title::before) is gone, so the nav shows one mark. Checked: npm ci and npm run docs:build copy both to the site root; in headless Chromium on the built site 41 pages make no failed request (before: a /logo.svg 404 on every page), /favicon.svg and /logo.svg answer 200 image/svg+xml, the nav logo loads at 24 px; the verify passes."
+++

## Problem

Every page of the docs site asks for `/logo.svg` (the nav bar's logo, `themeConfig.logo`) and `/favicon.svg` (the
`<link rel="icon">` in `head`), and both are 404s: `docs/v3/public/` holds only `citations.json`, and no commit
ever added either file. In headless Chromium each page logs `Failed to load resource: ... 404 (Not Found)
http://.../logo.svg`, and the nav bar shows a broken image's space before the site title.

## Why it matters

Goal tooling: a console error on every page hides real ones (bug-acba66's check had to filter it out), and the
site has no icon.

## Where

`docs/v3/.vitepress/config.ts`: `head` (`['link', { rel: 'icon', type: 'image/svg+xml', href: '/favicon.svg' }]`)
and `themeConfig.logo: '/logo.svg'`. VitePress serves `docs/v3/public/` at the site root.

## Current state

Neither file exists anywhere in docs/v3; `git log --all -- docs/v3/public/logo.svg docs/v3/public/favicon.svg`
is empty.

## Plan

Add the two SVGs to `docs/v3/public/` (the roko design system, `tmp/hermes-roko-v8/design/`, may have a mark to
use), or drop the two references from the config. Then build the site and load a page: no 404 in the console.

## Done when

The `[[verify]]` passes: the config names no file that `docs/v3/public/` lacks.

## Notes

Found while checking bug-acba66 in headless Chromium.
