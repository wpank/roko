+++
id = "find-b57bee"
kind = "finding"
title = "The demo app's global stylesheets still carry the deleted lab's rules and comments naming its deleted pages"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["demo-app"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "PORT-16 follow-up (refactor round 2026-12-10, worker RE5)"
discovered_from = "agent:re-lab (refactor round 2026-12-10)"
anchors = ["demo/demo-app/src/styles/animations.css", "demo/demo-app/src/styles/global.css", "demo/demo-app/src/styles/ambient.css"]
links = { depends_on = [], blocks = [], related = ["find-38dbd8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'Bench\\.css|Explorer\\.css|MatrixBuilder\\.css|Builder\\.css|Terminal\\.css|CostDashboard' demo/demo-app/src/styles && ! grep -q 'Bench page' demo/demo-app/src/styles/ambient.css && cd demo/demo-app && npm ci --no-audit --no-fund && npm run build"
+++

## Problem

find-38dbd8 deleted the demo app's `/lab` by import closure: every file the showcase does not reach went. The
global stylesheets `src/main.tsx` imports (`src/styles/*.css`: rosedust, typography, animations, motion,
interactions, loading, ambient, scrollbar, focus, gradient-borders, and `global.css`/`tokens.css` through them, about
2,300 lines) stayed whole, so they still carry the lab's rules and comments: `animations.css` says its keyframes are
"Used by" Bench.css, Explorer.css, MatrixBuilder.css, Builder.css, Terminal.css and CostDashboard.tsx, all deleted;
`ambient.css` has Bench and Explorer page tones; `global.css` (973 lines) has rules for pages that no longer exist.
The built CSS is about 62 kB (11.6 kB gzip).

## Why it matters

Dead styles and comments that name deleted files mislead the next reader of the showcase's styles, and every
visitor downloads them.

## Where

`demo/demo-app/src/styles/` (the files above), `demo/demo-app/src/components/TopNav.css` (its header still says
"Terminal / Demoscene ASCII Aesthetic").

## Current state

Unchanged since find-38dbd8 (2026-12-10).

## Plan

1. List the selectors and keyframes in each global stylesheet, and keep those a showcase file (`src/pages/showcase`,
   `src/showcase`, the shell components under `src/components`) or a class built at runtime (`nav-link`,
   `active`, `reveal`/`in`, `skeleton*`, `route-loading*`) uses; delete the rest.
2. Rewrite the "Used by" comments to name the files that use each rule, or drop them.
3. Check the showcase looks the same: the `showcase-fixture` Playwright project, plus before and after screenshots of
   the five showcase routes at 1280 and 390 px.

## Done when

No stylesheet comment names a deleted file, the built CSS shrinks, and `npm run build` and the `showcase-fixture`
project pass.

## Notes

Follow-up of PORT-16 (refactor round 2026-12-10). Pruning CSS by grep misses classes built at runtime; check the
screenshots, not only the tests.
