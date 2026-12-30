+++
id = "find-0e5310"
kind = "finding"
title = "WireDashboardSnapshot.plan_set and task_gate_outputs are typed optional though roko serve always sends them, with planRows' tasks_done and wire.test.ts's ts_millis fallbacks: find-351f94's rest, left for after r4-tasks-reading's wire.test.ts rewrite"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "find-351f94 (refactor round 4 wave 3, r4-portal-next), deferred at r4-tasks-reading's request"
discovered_from = "find-351f94"
anchors = ["apps/portal/src/api/contracts.ts::WireDashboardSnapshot", "apps/portal/src/lib/runState/snapshot.ts::fromSnapshot", "apps/portal/src/lib/planRows.ts", "apps/portal/src/test/wire.test.ts"]
links = { depends_on = [], blocks = [], related = ["find-351f94"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'plan_set\\?:|task_gate_outputs\\?:' apps/portal/src/api/contracts.ts && ! grep -q 'task_gate_outputs ?? ' apps/portal/src/lib/runState/snapshot.ts && ! grep -q 'disk.tasks_done ??' apps/portal/src/lib/planRows.ts && ! grep -q 'ts_millis ?? 0' apps/portal/src/test/wire.test.ts && cd apps/portal && npm run typecheck && npx vitest run src/test/wire.test.ts src/lib/runState"
+++

## Problem

roko serve always sends `DashboardSnapshot.plan_set` (null until a run announces one) and `task_gate_outputs`
(`#[serde(default)]`, never skipped; `crates/roko-core/src/dashboard_snapshot.rs`), but
`apps/portal/src/api/contracts.ts`'s `WireDashboardSnapshot` still types both as optional, so `fromSnapshot` keeps
`snapshot.task_gate_outputs ?? []` and a hand-built snapshot without them type-checks. find-351f94 made the portal's
other always-sent wire fields required; these two stayed optional because round 4 wave 3's r4-tasks-reading was
rewriting `src/test/wire.test.ts`, whose `fromSnapshot({...})` literals lack them, and asked that no other branch
touch that file. Two more dead fallbacks wait on that worker's files: `lib/planRows.ts`'s
`disk.tasks_done ?? (disk.completed ? disk.task_count : 0)` (`WirePlanSummary.tasks_done` is required since
find-351f94) and wire.test.ts's three `frame.ts_millis ?? 0` (`WireDashboardFrame.ts_millis` is required).

## Why it matters

A field serve stops sending should fail typecheck and the golden wire tests, not read as absent (find-351f94, audit
PORTAL-12).

## Where

- `apps/portal/src/api/contracts.ts::WireDashboardSnapshot`: `plan_set?`, `task_gate_outputs?`.
- `apps/portal/src/lib/runState/snapshot.ts::fromSnapshot`: `snapshot.task_gate_outputs ?? []` (its
  `snapshot.plan_set ?` check stays: null is what serve sends when no run announced a set).
- `apps/portal/src/lib/planRows.ts`: the `tasks_done` fallback.
- `apps/portal/src/test/wire.test.ts`: the three `fromSnapshot` literals and the three `?? 0`.
- The snapshot literals tsc then names in other tests (sse-client.test.ts, bootstrap.test.ts,
  bootstrap.signIn.test.tsx, useStateHubSSE.test.tsx, the snapshot helpers of runState.edges.test.ts and
  runState.reload.test.ts, …).

## Current state

Open. Do it once r4-tasks-reading's branch and work/r4-portal-next (find-351f94) are both merged.

## Plan

1. Make `plan_set: WirePlanSet | null` and `task_gate_outputs: WireTaskGateOutput[]` required, and drop the `?? []`.
2. Give each snapshot literal tsc names `plan_set: null` (or its set) and `task_gate_outputs: []`.
3. Drop planRows.ts's `tasks_done` fallback and wire.test.ts's `?? 0`s.

## Done when

The verify passes: contracts.ts types neither field optional, snapshot.ts, planRows.ts and wire.test.ts have no such
fallback, and typecheck and the runState and wire tests pass.

## Notes

Other fields serve always sends that contracts.ts still types optional; they were not labelled "older server", so
find-351f94 left them. Check each against serve before tightening: `WireTaskState.title` (snapshot.ts reads
`t.title ?? ''`), `WireCheckpointRun.continues`, `WireSnapshotStats`' counters, `WireDashboardSnapshot`'s
`task_outputs`, `run_duration_ms` and `run_outcome` (null when none), and ValidationBadge's
`Array.isArray(report.diagnostics)` guard (`PlanValidationDto` always has `diagnostics`). And `Alert.severity`'s
`'info'` and `'warning'` are produced by nothing since find-351f94 removed the missing-route notice; AlertBand still
draws them.
