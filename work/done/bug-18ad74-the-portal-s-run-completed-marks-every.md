+++
id = "bug-18ad74"
kind = "bug"
title = "The portal's run_completed marks every agent inactive, ignoring cleanup_degraded and surviving_agent_ids, so an agent whose process outlived the run reads as stopped until a reload (PORTAL-08)"
status = "done"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "6259a4e3a"
source = "audit portal PORTAL-08 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-08"
anchors = ["apps/portal/src/lib/runState/run.ts::runCompleted"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'keeps active the agents a degraded cleanup left running' apps/portal/src/lib/runState.test.ts && (cd apps/portal && npx vitest run src/lib/runState.test.ts -t 'degraded cleanup')"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:06:11Z"
commit = "6259a4e3a"
executor = "claude-agent"
forced = false
evidence = "6259a4e3a: apps/portal/src/lib/runState/run.ts runCompleted keeps active exactly the agents a degraded cleanup names as surviving (cleanup_degraded and surviving_agent_ids), the hub rule, and ends every other agent with the run. In src/lib/runState.test.ts, keeps active the agents a degraded cleanup left running failed before and passes after. The run_id and reason card half is filed as gap-77d076. npm test all pass; tsc clean. Verify passes."
+++

## Problem

When a run's terminal cleanup degrades, `run_completed` carries `cleanup_degraded: true` and the ids of the agents
whose processes it could not stop (`surviving_agent_ids`). The hub's fold keeps exactly those agents active
(`agent.active = cleanup_degraded && surviving_agent_ids.contains(&agent.agent_id)`,
`crates/roko-core/src/dashboard_snapshot.rs`). The portal's `runCompleted` (`apps/portal/src/lib/runState/run.ts`)
marked every agent inactive, so live the portal said nothing ran while a reload (from the hub's snapshot) said the
survivors still ran.

## Why it matters

A process that outlived its run may still be spending; it is the one case where the operator needs to see it, and
the live portal hid it (and contradicted itself after a reload).

## Where

`apps/portal/src/lib/runState/run.ts::runCompleted`.

## Current state

Fixed on `work/r4-portal-fold`: the reducer applies the hub's rule. No roko publisher sets `cleanup_degraded` today
(every `RunCompleted` built in `crates/` says false), so the drift was latent; the wire contract and the hub's fold
carry it.

## Plan

Done as above. The audit's proposal also adds `run_id` and `reason` to the portal's `run_completed` contract and shows
`reason` on an interrupted run's card: that is UI work, filed apart.

## Done when

`keeps active the agents a degraded cleanup left running` passes in `src/lib/runState.test.ts` (it failed before), and
the stops record in `src/test/wire.test.ts` reads the same live and after a reload at its event 26, the degraded run
end.

## Notes

Audit finding PORTAL-08 (`tmp/refactor-2026-12-09/r4/audit/portal.md`).
