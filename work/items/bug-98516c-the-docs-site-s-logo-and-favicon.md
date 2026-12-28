+++
id = "bug-98516c"
kind = "bug"
title = "The docs site's logo and favicon are 404s: config.ts names /logo.svg and /favicon.svg, and docs/v3/public/ holds neither"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "refactor round 3 worker r3-docs-site, checking bug-acba66 in headless Chromium, 2026-12-28"
discovered_from = "bug-acba66"
anchors = ["docs/v3/.vitepress/config.ts", "docs/v3/public/"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["bug-acba66"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! { grep -qF \"logo: '/logo.svg'\" docs/v3/.vitepress/config.ts && ! test -f docs/v3/public/logo.svg; } && ! { grep -qF \"href: '/favicon.svg'\" docs/v3/.vitepress/config.ts && ! test -f docs/v3/public/favicon.svg; }"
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
