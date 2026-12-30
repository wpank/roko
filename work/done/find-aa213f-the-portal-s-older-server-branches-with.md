+++
id = "find-aa213f"
kind = "finding"
title = "The portal's older-server branches with no other reader (the session's unavailable result, OUTDATED_SERVER, validation unavailable, NO_STOP) can never run: the portal ships inside its own serve"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "2b86a2023"
source = "audit portal PORTAL-12 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-12"
anchors = ["apps/portal/src/lib/bootstrap.ts::SessionResult", "apps/portal/src/lib/apiErrors.ts::describeRequestError", "apps/portal/src/components/stage/ValidationBadge.tsx::ValidationBadge", "apps/portal/src/components/stage/Writing.tsx::Writing"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE \"OUTDATED_SERVER|NO_STOP|validation unavailable|'unavailable'\" apps/portal/src && cd apps/portal && npm run typecheck && npx vitest run src/lib/bootstrap.test.ts src/lib/helpers.accept.test.ts src/components/stage/validation.test.tsx src/components/stage/writing.accept.test.tsx"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T17:57:45Z"
commit = "2b86a2023"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "2b86a2023: removed the portal branches only an older serve could reach that no other file reads: SessionResult unavailable (bootstrap.ts; any answer but 204 reads rejected), OUTDATED_SERVER and its invalid_json branch (apiErrors.ts; serve message shows), validation unavailable (ValidationBadge.tsx; reads validation failed with the reason), NO_STOP and the hidden stop key (Writing.tsx; serve reason shows, key stays). Tests that pinned the old words pin the new behaviour (bootstrap.test.ts, helpers.accept, noticeClose.accept, authoring.accept, validation.test, writing.accept; the badge tests left missingRoutes.accept). apps/portal: tsc clean, vitest 86 files 797 tests passed; grep finds none of the four in apps/portal/src. The rest of PORTAL-12 is find-351f94."
+++

## Problem

The portal carries branches for an "older roko serve" (one without a route, or one that rejects today's request
shapes), but it ships only inside its own serve: the export is embedded at build time and served same-origin by that
binary (bug-a5cc52), so a newer portal never meets an older serve outside `next dev`. Such a branch can never run
in production, adds a UI state, and hides real breakage: a request serve fails reads as "older server". Four of them
had no reader beyond themselves:

- `bootstrap.ts`: a 404 or 405 from the session exchange read as a fourth session result, `'unavailable'`;
- `apiErrors.ts`: `OUTDATED_SERVER`, the sentence for a 400 `invalid_json` ("probably older than this portal.
  Update roko"), which a body serve cannot read today gets from the portal's own mistake;
- `ValidationBadge.tsx`: a 404 or 405 from validate showed "validation unavailable";
- `Writing.tsx`: a 404 or 405 from a write's stop hid the stop key and said `NO_STOP`.

## Why it matters

Audit finding PORTAL-12 (p3) of the round-4 portal audit. The rest of the finding is a follow-up item: its sites sit
in files other round-4 workers changed.

## Where

`apps/portal/src/lib/bootstrap.ts::SessionResult`, `apps/portal/src/lib/apiErrors.ts::describeRequestError`,
`apps/portal/src/components/stage/ValidationBadge.tsx::ValidationBadge`,
`apps/portal/src/components/stage/Writing.tsx::Writing`.

## Current state

Done on `work/r4-portal-guard`: the four branches are gone. Any session answer but 204 reads `'rejected'`; a 400 reads
as serve's own message ("request body must be valid JSON"); a validate failure reads "validation failed" with serve's
reason as its title; a stop serve cannot place shows serve's reason and keeps the stop key. The tests that pinned the
older-server words now pin those (`bootstrap.test.ts`, `helpers.accept.test.ts`, `noticeClose.accept.test.tsx`,
`authoring.accept.test.tsx`, `validation.test.tsx`, `writing.accept.test.tsx`; the badge's two tests left
`missingRoutes.accept.test.tsx`).

## Plan

Done as above.

## Done when

`OUTDATED_SERVER`, `NO_STOP`, `'unavailable'` and "validation unavailable" appear nowhere in `apps/portal/src`, and
the portal's tests and typecheck pass.

## Notes

The follow-up item lists the rest: the missing-route notices (`isMissingRoute`, `unsupportedMessage`,
`requestNotice`, the editor's load notice), `operation.ts`'s `plan_id`/`slug` fallbacks, the store's
`ts_millis ?? Date.now()`, `contracts.ts`'s "older servers" optionals, and two runState sites.
