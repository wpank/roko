+++
id = "bug-a5cc52"
kind = "bug"
title = "The portal REST client honours two localStorage keys nothing writes any more (roko-connection-url, roko-api-key), so a key left by an older build sends REST and the startup snapshot to another server or with a stale Bearer key while the cookie and the event stream use the page origin"
status = "open"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
hold = "The fix reverses a recorded decision: gap-eb4a65 (decision 9 of 2026-10-15) keeps the Bearer API key path for cross-origin portal profiles. Will or the lead picks an option in Plan first."
subsystem = ["apps/portal"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "f042f6fac"
source = "tmp/refactor-2026-12-09/audit/portal.md PORT-01 (portal audit, refactor round 2026-12-09)"
discovered_from = "agent:audit-portal (refactor round 2026-12-09)"
anchors = ["apps/portal/src/lib/env.ts::getRokoServeUrl", "apps/portal/src/api/client.ts::RokoApiClient", "apps/portal/src/hooks/useStateHubSSE.ts::useStateHubSSE"]
links = { depends_on = [], blocks = [], related = ["gap-eb4a65"], supersedes = [], duplicate_of = "" }
+++

## Problem

The portal's REST client can talk to a different server, or with different credentials, than its session cookie
and its event stream:

- `apps/portal/src/lib/env.ts::getRokoServeUrl` returns `localStorage['roko-connection-url']` first, then
  `NEXT_PUBLIC_ROKO_SERVE_URL`; `apps/portal/src/api/client.ts` prefixes every REST call with it, and adds
  `Authorization: Bearer localStorage['roko-api-key']`. `fetchSnapshot` goes through that client too.
- The sign-in exchange, the probe and the event stream are hard-wired to the page's own origin
  (`apps/portal/src/hooks/useStateHubSSE.ts`: `fetch('/api/auth/session')`, `fetch('/api/status')`,
  `new SseClient('', …)`).
- Nothing in the portal writes either key: their writer (`setRokoServeUrl`, `updateConnection`) was deleted in
  1c5ad508d (2026-09-29), and the readers were left. A key can only be left over from an older portal build at the
  same origin (both are per-origin, e.g. `localhost:6677`) or set by hand in devtools.

So a browser that kept either key sends REST calls (and the startup snapshot) to another host, or with a stale
Bearer key, while the cookie and the stream go to this serve: the page shows one server's plans and snapshot and
another's live events, or 401s on every query after a successful sign-in. Under `next start` with
`NEXT_PUBLIC_ROKO_SERVE_URL` set, REST goes straight to that URL without the cookie (401 unless a key is stored),
while the stream goes through the Next proxy with it.

## Why it matters

A split-brain page or a wall of 401s after a good sign-in, with no UI to see or clear the cause. Found by the
2026-12-09 portal audit (PORT-01).

## Where

`apps/portal/src/lib/env.ts` (`ROKO_CONNECTION_URL_KEY`, `getRokoServeUrl`), `apps/portal/src/api/client.ts`
(`STORAGE_KEY_API_KEY`, `apiKey`, the `Authorization` header), `apps/portal/src/hooks/useStateHubSSE.ts` (the
same-origin `fetch` calls and `SseClient('')`), `apps/portal/next.config.ts` (the dev proxy).

## Current state

Unchanged: the audit's fix would reverse a recorded decision, so the worker stopped (refactor round 2026-12-09,
NB2). gap-eb4a65 (`work/closed/`, wontfix 2026-10-15) records Will's decision 9 of 2026-10-15
(`tmp/status-quo/2026-10-15/DECISIONS-2026-10-15.md`, delegated to the coordinator's recommendation): "API key
only. The cookie flow stays same-origin … Cross-origin profiles (a saved roko-connection-url, or
NEXT_PUBLIC_ROKO_SERVE_URL) use the Bearer API key path, which already works." The audit's entry says "reverses:
none", but deleting the keys and the Bearer header removes that path. The decision's premise was only half true:
the Bearer path reaches REST and the snapshot, but the stream (EventSource cannot send a header) and the sign-in
always use the page's origin, so a cross-origin profile never had a coherent live view.

## Plan

Needs a decision first (Will, or the lead under decision 9's veto clause):

1. Reverse it: delete `ROKO_CONNECTION_URL_KEY` and the localStorage branch of `getRokoServeUrl`, delete
   `STORAGE_KEY_API_KEY`/`apiKey`/the `Authorization` header, keep one base-URL rule for everything (same origin;
   the Next proxy in dev and under `next start`) and pass it to `SseClient` and the two bare `fetch` calls;
   optionally clear the two stale keys once at startup. About -30/+5 lines.
2. Keep the cross-origin profile, and make it coherent: the stream, the sign-in and the probe follow the same base
   URL as REST. A cross-origin stream then reads `unauthorized` (no cookie, and EventSource cannot send Bearer)
   unless serve accepts another credential for it.
3. Keep it as it is.

## Done when

The chosen option is in, and `rg -n "localStorage" apps/portal/src --glob '!*.test.*'` lists only what that option
keeps; `npx vitest run src/lib/bootstrap.test.ts src/lib/bootstrap.signIn.test.tsx` in apps/portal passes.

## Notes

Reverses a recorded decision (gap-eb4a65 / decision 9 of 2026-10-15): take it to the lead or Will before any code.
