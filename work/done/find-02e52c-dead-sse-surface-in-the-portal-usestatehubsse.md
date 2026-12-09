+++
id = "find-02e52c"
kind = "finding"
title = "Dead SSE surface in the portal: useStateHubSSE returns a reconnect nobody calls, kept with a client ref, SseClient.forceReconnect and getStatus exist only for it and a test, and the hook doc shows a ConnectionBadge that does not exist"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "9db03f409"
source = "tmp/refactor-2026-12-09/audit/portal.md PORT-04 (portal audit, refactor round 2026-12-09)"
discovered_from = "agent:audit-portal (refactor round 2026-12-09)"
anchors = ["apps/portal/src/hooks/useStateHubSSE.ts::useStateHubSSE", "apps/portal/src/api/sse-client.ts::SseClient"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE \"forceReconnect|getStatus|sseClientRef\" apps/portal/src && (cd apps/portal && npx vitest run src/api/sse-client.test.ts src/lib/bootstrap.test.ts src/lib/bootstrap.signIn.test.tsx)"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:15:51Z"
commit = "9db03f409"
forced = false
evidence = "9db03f409 on work/refactor-portal. useStateHubSSE returns nothing; sseClientRef, reconnect, UseStateHubSSEResult, SseClient.forceReconnect, SseClient.getStatus and the forceReconnect test are deleted, and the hook doc block no longer shows a ConnectionBadge. Behaviour unchanged (the client reconnects by itself). tsc clean, vitest 736 of 736; grep finds no forceReconnect, getStatus or sseClientRef in apps/portal/src."
+++

## Problem

`useStateHubSSE` returned `{ status, reconnect }`, but its one caller (`app/providers.tsx`, `useStateHubSSE();`)
drops the result. `reconnect` called `SseClient.forceReconnect()` through a `sseClientRef` kept only for it, and
`SseClient.getStatus()` had no caller at all; `forceReconnect` was exercised by one test. The hook's doc block
showed a `<ConnectionBadge onRetry={reconnect}>` that does not exist.

## Why it matters

About 40 lines and a doc example describing a UI that isn't there; the ref bookkeeping in `openStream`'s
`close()` existed only for the unused `reconnect`. Found by the 2026-12-09 portal audit (PORT-04).

## Where

`apps/portal/src/hooks/useStateHubSSE.ts` (the hook, its doc block), `apps/portal/src/api/sse-client.ts`
(`forceReconnect`, `getStatus`), `apps/portal/src/api/sse-client.test.ts`.

## Current state

Fixed in this change: the hook returns nothing (the status goes to the store, where TopBar, Workspace and Stage
read it), and `sseClientRef`, `reconnect`, `UseStateHubSSEResult`, `forceReconnect`, `getStatus` and the
`forceReconnect` test are deleted. Behaviour is unchanged: the client still reconnects by itself with backoff.

## Plan

Done as above.

## Done when

`grep -rn 'forceReconnect\|getStatus\|sseClientRef' apps/portal/src` finds nothing, and the SSE and bootstrap tests
pass.

## Notes

None.
