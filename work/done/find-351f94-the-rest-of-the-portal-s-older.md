+++
id = "find-351f94"
kind = "finding"
title = "The rest of the portal's older-server code (the missing-route notices, operation.ts's plan_id and slug fallbacks, the store's ts_millis fallback, contracts.ts's optionals, two runState sites) waits for round 4's portal branches"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["apps/portal"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "22602c870"
source = "audit portal PORTAL-12, the part left by r4-portal-guard (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-12"
anchors = ["apps/portal/src/lib/apiErrors.ts::isMissingRoute", "apps/portal/src/components/stage/SourceEditor.tsx", "apps/portal/src/components/shell/Workspace.tsx", "apps/portal/src/lib/operation.ts::waitForOperation", "apps/portal/src/stores/dashboard.ts", "apps/portal/src/api/contracts.ts", "apps/portal/src/lib/runState/snapshot.ts"]
links = { depends_on = [], blocks = [], related = ["find-aa213f"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqiE 'older (roko|server)|isMissingRoute|unsupportedMessage' apps/portal/src && cd apps/portal && npm run typecheck && npm test"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T22:00:55Z"
commit = "22602c870"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "Done on work/r4-portal-next in five commits. 6a14553e1: a 404 or 405 is an ordinary error; isMissingRoute, unsupportedMessage, Workspace requestNotice (pickAlert rank 1b), PromptPanel noticeError, SourceEditor load-side notice and Notice kind unsupported are gone, describeRequestError takes the error alone; missingRoutes.accept deleted, four tests now say a missing route is an ordinary error. 18034790e: WireWriteAccepted (plan_id required) types the generate and revise answers apart from the run answers; WireOperation is a union whose completed variant carries its result; waitForOperation drops the plan_id and slug fallbacks and leadingWord (serve sends plain status words). 62854c4ba: WireDashboardFrame.ts_millis required from sse-client to the store, no Date.now fallback. 15414a3ae (parts 4 and 5): contracts.ts requires each field serve always sends (checked against dashboard_snapshot.rs, plan_types.rs, runtime.rs, routes/runs.rs) and rewords the rest; planSetLoaded, fromSnapshot and taskRows drop their defaults; timesUnknown is gone; run.ts planCompleted doc reworded; about 40 test files carry the fields serve sends. 22602c870: the last three test texts. WireDashboardSnapshot.plan_set and task_gate_outputs stay optional at r4-tasks-reading request (their wire.test.ts rewrite): find-0e5310. Checks: the verify grep finds nothing; apps/portal tsc clean, npm run lint clean, vitest 86 files 815 tests passed, scripts/orphans.mjs no orphans, build:export ok."
+++

## Problem

The rest of audit finding PORTAL-12: "older roko serve" compatibility code in a portal that only ships inside its own
serve (the export is embedded at build time and served same-origin by that binary, bug-a5cc52). Round 4 removed the
branches no other worker's files held (the session's `'unavailable'`, `OUTDATED_SERVER`, the badge's "validation
unavailable", the write view's `NO_STOP`); these remain because their files were being changed by
r4-portal-live (SourceEditor.tsx, queries.ts, the `apply` handler of useStateHubSSE.ts) or r4-portal-fold
(lib/runState/) at the same time:

1. **The missing-route notices**, one concept across several files: `apiErrors.ts`'s `isMissingRoute`,
   `unsupportedMessage` and `describeRequestError`'s branch 2 ("This roko serve does not support X yet");
   `SourceEditor.tsx`'s load-side notice (`loadIsUnsupported`, kind `'unsupported'`), its last caller once
   r4-portal-live's branch is in (that branch removes the save side); `Workspace.tsx`'s `requestNotice` slot and its
   `reportRequestError` routing, with `lib/alerts.ts`'s rank 1b; `PromptPanel.tsx`'s `noticeError`; the `Notice`
   kind `'unsupported'` if nothing else uses it. Tests that pin them: `missingRoutes.accept.test.tsx` (the editor
   test; delete the file), `noticeClose.accept.test.tsx` (the missing-route notice Close tests),
   `authoring.accept.test.tsx` ("not supported" the same way), `apiErrors.accept.test.ts`, `alerts.test.ts`.
2. **`lib/operation.ts::waitForOperation`**: `accepted.plan_id ?? accepted.id` and `op.result?.slug ?? planId`.
   Serve's generate and revise answers always carry `plan_id`, and a completed write's result always carries `slug`
   (`crates/roko-serve/src/routes/plans/authoring.rs`), but `WireAccepted` is shared with the run answers, which have
   no `plan_id`: type the write answer apart (`plan_id: string`), through `queries.ts`'s generate and revise
   mutations and `Writing`'s `accepted` prop, and drop the fallbacks and `operation.test.ts`'s two older-server tests.
3. **`stores/dashboard.ts`**: `e.ts_millis ?? Date.now()`. Serve stamps every `/api/events` frame
   (`routes/sse.rs`, gap-8a1fb3); the type that flows from the SSE client (`WireDashboardEvent` in `LiveDeps.apply`)
   does not say so. Give the stream's frames `ts_millis: number` from `sse-client.ts` to the store.
4. **`api/contracts.ts`**: about fifteen fields and doc comments say "absent on older servers". Make a field required
   where serve always sends it, else say when serve leaves it out. Found so far: `plan_completed.outcome` is omitted
   by publishers that know only `success` (stays optional; reword); `PlanDisplayState.plan_checks` and
   `TaskState.blocked_by`/`blocked_reason` are skipped when empty or unset (stay optional; reword);
   `DashboardSnapshot.plan_set` and `task_gate_outputs` are always sent (`plan_set` as null when none). Making a field
   required changes test fixtures that build snapshots by hand.
5. **`lib/runState/`** (r4-portal-fold's files in round 4): `snapshot.ts`'s `timesUnknown` ("Older servers send no
   plan times; derive what the set implies") and `run.ts`'s `planCompleted` doc ("a roko that says no outcome":
   serve itself omits `outcome` for some publishers, so that logic stays and only the wording is old).

## Why it matters

Each branch adds a UI state nobody can reach and hides real breakage: a field serve stops sending reads as an older
server, a missing route as "not supported yet". The golden wire tests (`src/test/wire.test.ts`) then fail loudly.

## Where

`apps/portal/src/lib/apiErrors.ts::isMissingRoute`, `apps/portal/src/components/stage/SourceEditor.tsx`,
`apps/portal/src/components/shell/Workspace.tsx`, `apps/portal/src/lib/alerts.ts`,
`apps/portal/src/components/stage/PromptPanel.tsx`, `apps/portal/src/lib/operation.ts::waitForOperation`,
`apps/portal/src/stores/dashboard.ts`, `apps/portal/src/api/contracts.ts`, `apps/portal/src/lib/runState/snapshot.ts`.

## Current state

Open. Do it once both r4-portal-guard and r4-portal-live are merged.

## Plan

As listed, one commit per numbered part; delete each branch with the tests that pin it.

## Done when

`rg -n -i 'older (roko|server)|isMissingRoute|unsupportedMessage' apps/portal/src` finds nothing but a test that says
a missing route is an ordinary error, and `npm run typecheck && npm test` pass in `apps/portal`.

## Notes

`next dev` pointed at an older serve then shows raw errors instead of soft states: dev only.
