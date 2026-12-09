+++
id = "bug-ffb037"
kind = "bug"
title = "Two formatter families in the portal: the Resume question and the set-aside notice print spend as $0.0012 where SPENT reads <$0.01, and the agent working clock reads 2m14s where every other time reads 2m 14s (lib/formatters.ts beside lib/words.ts)"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "6df1b2aff"
source = "tmp/refactor-2026-12-09/audit/portal.md PORT-03 (portal audit, refactor round 2026-12-09)"
discovered_from = "agent:audit-portal (refactor round 2026-12-09)"
anchors = ["apps/portal/src/lib/words.ts::money", "apps/portal/src/lib/resumable.ts::resumeQuestion", "apps/portal/src/components/stream/Transcript.tsx::Transcript"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e apps/portal/src/lib/formatters.ts && grep -q \"money(run.spent_usd)\" apps/portal/src/lib/resumable.ts && grep -q \"duration(elapsed)\" apps/portal/src/components/stream/Transcript.tsx && (cd apps/portal && npx vitest run src/lib/resumable.test.ts src/components/stream/streamDesign.test.tsx src/lib/words.test.ts)"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:13:53Z"
commit = "6df1b2aff"
forced = false
evidence = "6df1b2aff on work/refactor-portal. resumable.ts names spend with words.money and Transcript.tsx the working clock with words.duration; PlanPage kilo moved unchanged into words.ts as tokens; lib/formatters.ts, formatters.test.ts and the formatSpan and shortModel cases of helpers.accept.test.ts are deleted; the stale symbols anchor of plans/portal-programme/05-portal-foundation T01 is dropped so roko plan validate passes it. Red first: resumable.test.ts read the old four-decimal spend and streamDesign.test.tsx read 2m14s; both pass. tsc clean, vitest 737 of 737, orphans none, all 35 tracked plans validate and the plans index is current."
+++

## Problem

The portal had two families of number formatters. `lib/words.ts` holds the design system's §6.3 formats ("the
same on every surface"): `money(0.0012)` is `<$0.01`, `duration(134_000)` is `2m 14s`. `lib/formatters.ts`
predated it: `formatCost(0.00123)` is `$0.0012`, `compactDuration(134_000)` is `2m14s`, `formatDuration` rounds.
Two production callers still used the old family:

- `lib/resumable.ts` (`formatCost`): the Resume / Start over question said "the $0.0012 it spent stays spent" and
  the "Started over" notice "spent $0.0012", where the run card's SPENT reads `<$0.01`;
- `components/stream/Transcript.tsx` (`compactDuration`): "agent working · 2m14s", where every other time reads
  `2m 14s`.

`formatTokens`, `formatDuration`, `middleEllipsis`, `formatSpan` and `shortModel` had no production caller, and
`PlanPage.tsx` had its own inline `kilo()` token formatter.

## Why it matters

§4.8 and §6.3 of `tmp/hermes-roko-v8/design/roko-design-system.md`: SPENT and every time read the same everywhere;
a second formatter family invites a third. Found by the 2026-12-09 portal audit (PORT-03).

## Where

`apps/portal/src/lib/formatters.ts` (deleted), `apps/portal/src/lib/words.ts`, `apps/portal/src/lib/resumable.ts`,
`apps/portal/src/components/stream/Transcript.tsx`, `apps/portal/src/components/plan/PlanPage.tsx` (`PlanFacts`).

## Current state

Fixed in this change: the callers use `words.ts` (`money`, `duration`, and `tokens`, PlanPage's `kilo` moved
unchanged); `formatters.ts`, `formatters.test.ts` and the formatter cases of `helpers.accept.test.ts` are deleted.
`plans/portal-programme/05-portal-foundation` T01's `symbols` anchor named the deleted functions, which made
`roko plan validate` fail on that plan (PLAN_CONTEXT_SYMBOL, and so the Plan Validate CI job on the next
`tasks.toml` change); the stale anchor is dropped, the plan being history.

## Plan

Done as above.

## Done when

`apps/portal/src/lib/formatters.ts` does not exist; `resumable.test.ts` (sub-cent spend reads `<$0.01`) and the
Transcript case in `streamDesign.test.tsx` (`agent working · 2m 14s`) pass; every tracked plan passes
`roko plan validate`.

## Notes

Only portal text changes: the Resume question, the set-aside notice and the agent's working clock.
