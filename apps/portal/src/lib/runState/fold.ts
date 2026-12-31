/**
 * applyEvent: one dashboard event folded into the run state by the reducer its type names. This is the portal's
 * copy of the server's fold (`DashboardSnapshot::apply_with_ts` in crates/roko-core/src/dashboard_snapshot.rs), so a
 * fix to one usually needs the other. src/test/wire.test.ts folds roko's golden records with this code and fails
 * when the live fold reads otherwise than a reload of the server's snapshot of the same moment (after every event of
 * its stops record, and at the end of its passing run), or classes a task outcome otherwise than the server. The
 * table is total over the event types contracts.ts declares: each has its reducer, or is named as one the run state
 * does not fold (`snapshot_rebased` has bootstrap.ts reload the snapshot, and lib/writing.ts follows
 * `event_log_entry`). roko sends more types than contracts.ts declares (`plan_check_started` is one); they, and any
 * type the table does not hold, leave the state as it is.
 */

import type { WireDashboardEvent } from '@/api/contracts';
import { agentCompleted, agentHeartbeat, agentOutput, agentSpawned } from './agents';
import { gateOutputLine, gateResult, gateRungStarted, planCheckFinished } from './checks';
import { errorReported, planCompleted, planSetLoaded, planStarted, runCompleted } from './run';
import { budgetCarried, callCost, efficiencyEvent } from './spend';
import type { Reducer, RunState } from './state';
import { taskBlocked, taskCompleted, taskPhaseChanged, taskStarted } from './tasks';
import { attemptSettled } from './tries';

/** The reducer of an event type the run state does not fold. */
function notFolded(state: RunState): RunState {
  return state;
}

const REDUCERS: { readonly [T in WireDashboardEvent['type']]: Reducer<T> } = {
  plan_set_loaded: planSetLoaded,
  plan_started: planStarted,
  plan_completed: planCompleted,
  run_completed: runCompleted,
  task_started: taskStarted,
  task_completed: taskCompleted,
  task_blocked: taskBlocked,
  task_phase_changed: taskPhaseChanged,
  agent_spawned: agentSpawned,
  agent_completed: agentCompleted,
  agent_heartbeat: agentHeartbeat,
  agent_output: agentOutput,
  gate_rung_started: gateRungStarted,
  gate_output_line: gateOutputLine,
  gate_result: gateResult,
  attempt_settled: attemptSettled,
  budget_carried: budgetCarried,
  plan_check_finished: planCheckFinished,
  call_cost: callCost,
  efficiency_event: efficiencyEvent,
  error: errorReported,
  event_log_entry: notFolded,
  snapshot_rebased: notFolded,
};

/**
 * Pure fold — returns a new RunState with the event applied.
 * Never mutates `state` or any nested object.
 */
export function applyEvent(state: RunState, event: WireDashboardEvent, nowMs: number): RunState {
  // Own keys only: a type named like an Object.prototype member (`constructor`) is not in the table either.
  if (!Object.hasOwn(REDUCERS, event.type)) return state;
  const reduce = REDUCERS[event.type] as (state: RunState, event: WireDashboardEvent, nowMs: number) => RunState;
  return reduce(state, event, nowMs);
}
