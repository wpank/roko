/**
 * A plan run's TIME and SPENT, one definition for every reading of the run on the page: the run card's glass, the
 * top bar's clock, the plan's row in the list and the header's "started" (gap-c1726f, bug-b6d5cb).
 */

import { liveTrySpentUsd } from '@/lib/runState';
import type { RunState } from '@/lib/runState';

/** When roko accepted each run, by plan id: the plans' `last_run.started_at`, which only roko serve knows. */
export type RunStarts = Readonly<Record<string, number>>;

export interface RunClock {
  /** When the clock started: when roko accepted the run, else when the plan's tasks began. */
  startedAtMs: number;
  /** The run's time so far or, once it has ended, its whole time. */
  ms: number;
  /** Whether the plan's run has ended. */
  ended: boolean;
}

/**
 * TIME: from when roko accepted the run (`acceptedAtMs`, else when the plan's tasks began) to its end. Once ended,
 * it is the run's own duration as roko counted it (`run_completed.duration_ms`) when the run held this plan alone.
 * On a resume it adds the run time of the run's earlier parts, which roko said as the plan resumed
 * (`budget_carried.carried_ms`, gap-2cd0ec): TIME is the sum of every part's run time, not the time the run sat
 * stopped between them. `startedAtMs` stays this part's start. Null when the plan hasn't started.
 */
export function runClock(run: RunState, planId: string, acceptedAtMs: number | null, nowMs: number): RunClock | null {
  const live = run.plans[planId];
  if (!live || live.startedAtMs === null) return null;
  const startedAtMs = acceptedAtMs ?? live.startedAtMs;
  const carriedMs = live.carriedMs ?? 0;
  if (live.finishedAtMs === null) return { startedAtMs, ms: carriedMs + nowMs - startedAtMs, ended: false };
  const aloneInRun = run.planSet
    ? run.planSet.planIds.length === 1 && run.planSet.planIds[0] === planId
    : run.run.startedAtMs !== null && run.run.startedAtMs === live.startedAtMs;
  const ms = aloneInRun && run.run.durationMs !== null ? run.run.durationMs : live.finishedAtMs - startedAtMs;
  return { startedAtMs, ms: carriedMs + ms, ended: true };
}

/**
 * SPENT: what the plan's run has cost so far, each call priced as it returns: on a resume, what the run's earlier
 * processes spent, then its settled tries and side calls, then its running tries' calls so far. It is the server's
 * `PlanDisplayState::spent_usd` (crates/roko-core/src/dashboard_snapshot.rs), added up in the same order.
 */
export function runSpentUsd(run: RunState, planId: string): number {
  const plan = run.plans[planId];
  if (!plan) return 0;
  const liveCalls = Object.values(plan.liveTries ?? {}).reduce((sum, live) => sum + liveTrySpentUsd(live), 0);
  return (plan.carriedUsd ?? 0) + plan.costUsd + liveCalls;
}
