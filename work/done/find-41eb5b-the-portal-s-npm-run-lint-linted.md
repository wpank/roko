+++
id = "find-41eb5b"
kind = "finding"
title = "The portal's npm run lint linted nothing (no ESLint config: next lint only asked how to set one up) and CI never ran it, and its dev proxy kept a WebSocket rewrite the portal never uses"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "15b693de9"
source = "audit portal PORTAL-11 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-11"
anchors = ["apps/portal/package.json", "apps/portal/eslint.config.mjs", "apps/portal/next.config.ts", ".github/workflows/ci.yml"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -f apps/portal/eslint.config.mjs && grep -q '\"lint\": \"eslint . --max-warnings 0\"' apps/portal/package.json && grep -q 'npm run lint' .github/workflows/ci.yml && ! grep -q '/ws/' apps/portal/next.config.ts && cd apps/portal && npm run lint"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:22:58Z"
commit = "15b693de9"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "apps/portal/eslint.config.mjs (next/core-web-vitals and next/typescript through FlatCompat, underscore-prefixed args allowed), lint script eslint . --max-warnings 0, a CI step after the type check, and the CONTRIBUTING CI row; the 27 warnings of the first real run cleared (unused imports and helpers in ten test files, one unread counter now asserted, a stale disable directive in useKeyboard.ts); the /ws rewrite and the route-handler comment gone from next.config.ts. scripts/orphans.mjs kept: CI runs it, contrary to the audit. At 15b693de9: npm run lint exit 0 with no warnings, typecheck clean, 87 test files 808 tests, orphans none, npm run build:export (which now lints too) and the export marker pass; the item verify passes in full."
+++

## Problem

`apps/portal` had `"lint": "next lint"` and the devDependencies `eslint`, `eslint-config-next` and
`@eslint/eslintrc`, but no ESLint config anywhere in the repository, so `npm run lint` linted nothing: `next lint`
only asked how to set ESLint up (and is deprecated in Next 15.5). CI's portal job never ran it (typecheck, tests,
orphans, export), yet the source carried `// eslint-disable-next-line react-hooks/exhaustive-deps` lines for it,
one of them stale. `next.config.ts` proxied `/ws/:path*` to serve though the portal opens no WebSocket, with a
comment about an `/api/git-info` route handler that does not exist.

## Why it matters

Goal tooling: a check that looks present but does not run. ESLint's react-hooks rules (rules-of-hooks,
exhaustive-deps) catch hook bugs neither TypeScript nor the tests do, so linting is the right fix rather than
deleting the script: the type check does not cover them.

## Where

- `apps/portal/package.json` (the script), `apps/portal/eslint.config.mjs` (new), `apps/portal/next.config.ts`.
- `.github/workflows/ci.yml` (portal job), `CONTRIBUTING.md` (its CI table row).
- The files the first real lint flagged: unused imports and helpers in 11 test files, `src/lib/useKeyboard.ts` (a
  stale disable directive).

## Current state

Re-checked at c95f4bfc7. The audit also said `scripts/orphans.mjs` was referenced by nothing; that is wrong: CI's
portal job runs it ("No unreachable source files") and CONTRIBUTING.md lists it, so it stays.

## Plan

1. `eslint.config.mjs`: flat config loading `next/core-web-vitals` and `next/typescript` through FlatCompat
   (eslint-config-next 15 ships eslintrc configs), `_`-prefixed parameters allowed as unused.
2. `"lint": "eslint . --max-warnings 0"`; CI runs it after the type check; CONTRIBUTING's row says so.
3. Clear what it reports (unused imports and test helpers, one stale directive; one test's unread counter becomes an
   assertion).
4. Drop the `/ws` rewrite and the route-handler comment. `next build` now lints as well (Next's default once a
   config exists; it fails only on errors).

## Done when

- The `[[verify]]` passes: the config exists, the script and CI step run ESLint, the rewrite is gone, and
  `npm run lint` passes with no warnings. The portal's tests and `npm run build:export` still pass.

## Notes

- Source: `tmp/refactor-2026-12-09/r4/audit/portal.md` PORTAL-11 (refactor round 4, 2026-12-30).
- Other branches that add portal code (round 4's r4-portal-guard, r4-portal-fold) must pass `npm run lint` once
  merged: an unused import now fails CI.
