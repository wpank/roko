+++
id = "bug-57c627"
kind = "bug"
title = "After the portal signs in again (a pasted link, or another tab), the 'Not signed in' alert its plan list raised while signed out stays until closed"
status = "done"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "3bfbf8e56"
source = "r4-portal-guard browser proof of PORTAL-02 (refactor round 4, 2026-12-30)"
discovered_from = "bug-9f2ef7"
anchors = ["apps/portal/src/components/shell/Workspace.tsx::Workspace", "apps/portal/src/lib/alerts.ts::pickAlert"]
links = { depends_on = [], blocks = [], related = ["bug-9f2ef7"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rq 'clears the sign-in notice once signed in' apps/portal/src && cd apps/portal && npx vitest run -t 'clears the sign-in notice once signed in'"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T21:33:32Z"
commit = "3bfbf8e56"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "3bfbf8e56: Workspace no longer copies the plan list error into requestError; the alert is the list query current error (listError, pickAlert rank 1a after requestError, own key), so it goes once the list reads again, and Workspace reads a failed list again when the stream connects (a sign-in by pasted link or another tab). Red first: bootstrap.signIn.test.tsx clears the sign-in notice once signed in failed on main (rail read No plans yet and the band still said Not signed in); green with the fix, plus an alerts.test.ts order case. vitest -t clears the sign-in notice once signed in: 1 passed; vitest bootstrap.signIn, alerts and components/shell: 12 files 65 tests passed; tsc clean; eslint clean on the changed files."
+++

## Problem

While the portal is signed out (sessions die with `roko serve`), its plan-list query fails with 401, and
`Workspace`'s effect on `plansError` turns that into `requestError`, the alert "Not signed in to this roko serve.
Open its sign-in link, …". Once the tab signs in again (the link pasted into it, bug-9f2ef7, or opened in another
tab, whose cookie this tab's stream then picks up), the workspace shows, the plan list reads again, and the alert
stays: `requestError` is component state that only its Close clears. Seen in headless Chrome on 2026-12-30: after
pasting the link, the stream reads "idle", the list "No plans yet", and the top of the main column still says "Not
signed in".

## Why it matters

The page says the opposite of what is true right after the person did the right thing. Found by r4-portal-guard's
browser proof of PORTAL-02.

## Where

`apps/portal/src/components/shell/Workspace.tsx::Workspace`: the `plansError` effect and `reportRequestError`;
`apps/portal/src/lib/alerts.ts::pickAlert`.

## Current state

Open. The connection alert (`connection:unauthorized`) already clears itself when the stream connects; the request
alert does not.

## Plan

Clear a request error that was the sign-in hint (`SIGN_IN_HINT`) when the connection turns `connected`, or derive
the plan-list alert from the query's current error instead of copying it into state. Test: render `Workspace` with a
plan-list 401, then connect and answer the list; the alert is gone. Name the test "clears the sign-in notice once
signed in".

## Done when

The test passes; the verify command finds and runs it.

## Notes

r4-portal-live (PORTAL-06) adds plan-list invalidation on stream (re)connect in round 4, which refetches the list
but does not clear `requestError`.
