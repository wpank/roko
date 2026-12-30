+++
id = "bug-9f2ef7"
kind = "bug"
title = "Pasting the sign-in link into the open, signed-out portal tab does nothing and leaves serve's launch token in the address bar"
status = "done"
triage = "verified"
severity = "p2"
goal = "visibility"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "9796e4fcf"
source = "audit portal PORTAL-02 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-02"
anchors = ["apps/portal/src/lib/bootstrap.ts::startLiveState", "apps/portal/src/hooks/useStateHubSSE.ts::useStateHubSSE"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'signIn(hash: string): void' apps/portal/src/lib/bootstrap.ts && cd apps/portal && npx vitest run src/lib/bootstrap.test.ts src/lib/bootstrap.signIn.test.tsx -t 'pasted into the open tab'"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T17:56:41Z"
commit = "9796e4fcf"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "9796e4fcf: startLiveState (apps/portal/src/lib/bootstrap.ts) returns a handle with signIn(hash), which runs the three startup steps again (sign in, snapshot, stream) under the new session, an epoch dropping whatever the earlier start left going; useStateHubSSE hands each hashchange to it and removes the listener on unmount. Red first: the new bootstrap.test.ts signIn tests failed (handle.signIn is not a function) and the bootstrap.signIn.test.tsx hook test saw no POST /api/auth/session after location.hash changed. Green: npx vitest run src/lib/bootstrap.test.ts src/lib/bootstrap.signIn.test.tsx, 44 passed; the portal suite (86 files, 797 tests) and tsc pass on the branch. Headless Chrome (Playwright 1.59) against the real export served with the serve headers: pasting the link into a signed-out tab sent exactly one exchange, left no fragment and signed the tab in."
+++

## Problem

Sessions live in serve's memory, so every `roko serve` restart signs the open portal tab out, and the page asks
for the sign-in link. Serve usually comes back on the same port, so the new link (`http://127.0.0.1:6677/#token=NEW`)
is the open tab's address plus a fragment. A URL that differs from the page's only in its fragment is a
same-document navigation: the browser loads nothing. The portal read `location.hash` once, at mount
(`useStateHubSSE`), and nothing listened for `hashchange`, so pasting the link into that tab did nothing: the tab
stayed signed out, and serve's admin launch token sat in the address bar and in the history entry, because the
fragment is dropped only by the startup that never ran. It worked only through `roko serve link --open` or a new tab.

## Why it matters

The common path after every serve restart, and it left a lifetime admin credential showing. Audit finding
PORTAL-02 (p2) of the round-4 portal audit; PORTAL-04 (the same token, dropped late) is its own item.

## Where

- `apps/portal/src/lib/bootstrap.ts::startLiveState`: its handle's `signIn(hash)` runs the startup's three steps
  again (sign in, snapshot, stream) under the new session; an `epoch` makes whatever the earlier start left going
  (a retry, a probe, the reports of the stream it closes) drop out.
- `apps/portal/src/hooks/useStateHubSSE.ts::useStateHubSSE`: a `hashchange` listener hands the new fragment to
  `handle.signIn`; the listener goes on unmount.

## Current state

Fixed on `work/r4-portal-guard`. A fragment with no `token=` changes nothing; `dropFragment` uses
`history.replaceState`, which fires no `hashchange`, so there is no loop.

## Plan

Done as above.

## Done when

`bootstrap.test.ts`'s "signIn with a link pasted into the open tab" tests and `bootstrap.signIn.test.tsx`'s "a
sign-in link pasted into the open tab" (the hook in jsdom: changing `location.hash` after mount sends exactly one
`POST /api/auth/session` and clears the fragment) pass; they failed before the fix (`handle.signIn is not a
function`; no exchange). In headless Chrome against the real export, pasting the link into a signed-out tab signs
in with one exchange and leaves no fragment.

## Notes

After the in-tab sign-in, the Workspace still shows the "Not signed in" notice that its plan-list query raised
while signed out, until it is closed: a separate item (the same happens after a sign-in in another tab).
