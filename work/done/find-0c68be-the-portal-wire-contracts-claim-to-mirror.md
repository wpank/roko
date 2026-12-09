+++
id = "find-0c68be"
kind = "finding"
title = "The portal wire contracts claim to mirror roko-serve exactly, hold a dead WireInvalidPlan, and type the SSE gap payload twice (WireGapPayload unused beside a local GapPayload in sse-client.ts)"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "405adaff0"
source = "tmp/refactor-2026-12-09/audit/portal.md PORT-05 (portal audit, refactor round 2026-12-09)"
discovered_from = "agent:audit-portal (refactor round 2026-12-09)"
anchors = ["apps/portal/src/api/contracts.ts::WireGapPayload", "apps/portal/src/api/sse-client.ts::SseClient"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE \"WireInvalidPlan|interface GapPayload\" apps/portal/src && grep -q \"WireGapPayload\" apps/portal/src/api/sse-client.ts && (cd apps/portal && npx tsc --noEmit && npx vitest run src/api/sse-client.test.ts)"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:17:48Z"
commit = "405adaff0"
forced = false
evidence = "405adaff0 on work/refactor-portal. WireInvalidPlan and the local GapPayload of sse-client.ts are deleted; gap frames are read as WireGapPayload, the shape of roko-serve GapPayload in routes/sse.rs; the contracts.ts header says it is the subset the portal reads and that the fold ignores unknown events. tsc clean, vitest 736 of 736, all 35 tracked plans validate."
+++

## Problem

`apps/portal/src/api/contracts.ts` claimed to hold "TypeScript types that exactly mirror what roko-serve sends", but
`WireDashboardEvent` types about 25 of the Rust enum's ~80 variants and drops fields the server sends (PORT-06,
PORT-09). It also held a dead type, `WireInvalidPlan` (its definition was its only mention in the repo), and
`WireGapPayload`, which nothing used: `api/sse-client.ts` declared its own `interface GapPayload` with the same
three fields instead.

## Why it matters

Readers trust the header and conclude that an untyped event or field is not sent. Found by the 2026-12-09 portal
audit (PORT-05).

## Where

`apps/portal/src/api/contracts.ts` (the header, `WireInvalidPlan`, `WireGapPayload`), `apps/portal/src/api/sse-client.ts`
(the local `GapPayload`, `handleGapFrame`). The Rust shape is `GapPayload` in `crates/roko-serve/src/routes/sse.rs`.

## Current state

Fixed in this change: `WireInvalidPlan` and the local `GapPayload` are deleted, sse-client.ts reads gap frames as
`WireGapPayload`, and the header says the file is the subset the portal reads and that the fold ignores events it
does not know (`applyEvent`'s default case).

## Plan

Done as above.

## Done when

`grep -rn 'WireInvalidPlan\|interface GapPayload' apps/portal/src` finds nothing, and `npm run typecheck` and the
SSE client tests pass.

## Notes

None.
