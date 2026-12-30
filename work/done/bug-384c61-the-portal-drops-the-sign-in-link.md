+++
id = "bug-384c61"
kind = "bug"
title = "The portal drops the sign-in link's launch token from the address bar only after the session exchange answers, and the exchange has no timeout"
status = "done"
triage = "verified"
severity = "p2"
goal = "release"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "9796e4fcf"
source = "audit portal PORTAL-04 part 1 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-04"
anchors = ["apps/portal/src/lib/bootstrap.ts::startLiveState", "apps/portal/src/hooks/useStateHubSSE.ts::useStateHubSSE"]
links = { depends_on = [], blocks = [], related = ["bug-9f2ef7"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'drops the fragment before the exchange answers' apps/portal/src/lib/bootstrap.test.ts && cd apps/portal && npx vitest run src/lib/bootstrap.test.ts src/lib/bootstrap.signIn.test.tsx"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T17:56:57Z"
commit = "9796e4fcf"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "9796e4fcf: doSession (apps/portal/src/lib/bootstrap.ts) calls dropFragment before postSession, and the hook gives the exchange fetch AbortSignal.timeout(10 s), which reads as a refused sign-in. Red first: bootstrap.test.ts drops-the-fragment-before-the-exchange-answers (an exchange that never answers) failed with dropFragment called 0 times. Green: it passes with the other 43 tests of bootstrap.test.ts and bootstrap.signIn.test.tsx (which checks the exchange carries an AbortSignal); portal suite and tsc pass. Headless Chrome against a stand-in serve that held the exchange 3 s: the address bar showed no fragment (location.href ended in /) while it ran. Part (2) is dec-8f8537, for Will."
+++

## Problem

The sign-in link carries serve's launch token, an admin credential for serve's whole life. The portal's startup
read it from the fragment, awaited `POST /api/auth/session`, and only then called `history.replaceState` to drop
the fragment. While the exchange was in flight, or if it hung (serve busy: the `fetch` had no timeout), the token
stayed in the address bar.

## Why it matters

A bearer credential with admin scope showing for as long as serve takes to answer, or forever if it never does.
Audit finding PORTAL-04 (p2), part (1). Part (2), a single-use link code in place of the launch token, changes
what `roko serve link` and serve's start line give Hermes, so it is a separate decision item.

## Where

- `apps/portal/src/lib/bootstrap.ts::startLiveState` (`doSession`): `dropFragment` runs before `postSession`.
- `apps/portal/src/hooks/useStateHubSSE.ts::useStateHubSSE` (`postSession`): the exchange's `fetch` takes
  `AbortSignal.timeout(SESSION_TIMEOUT_MS)` (10 s); a timeout reads as a refused sign-in.

## Current state

Fixed on `work/r4-portal-guard`.

## Plan

Done as above.

## Done when

`bootstrap.test.ts`'s "drops the fragment before the exchange answers" (an exchange that never answers: the
fragment is already gone and no session result is set) passes; it failed before the fix (`dropFragment` called 0
times). `bootstrap.signIn.test.tsx` checks the exchange carries an `AbortSignal`. In headless Chrome, with the
exchange held 3 s by a stand-in serve, the address bar shows no fragment while it is in flight.

## Notes

What the browser recorded before the page ran (global history, sync) still holds the link: only part (2) removes
that.
