/**
 * Spend: the parts of SPENT, and token counts. Design system §4.8: SPENT is what the run's calls have cost so far,
 * each settled try's cost plus each running try's latest `call_cost.attempt_cost_usd`, plus, on a resume, what the
 * run's earlier parts spent. The parts stay apart on the plan and `lib/runReadings.ts`'s runSpentUsd adds them:
 * - `costUsd`: the `cost_usd` rows of its settled tries and the cost rows of its side calls (`side_call_usd.<role>`:
 *   a helper's, an audit's, a call refused before a failover), that arrive while the plan runs. Spend outside a run,
 *   such as writing or revising the plan, is not the run's.
 * - `liveTries`: each running try's calls so far, keyed `"<task>/<attempt>"`. A try leaves at its own cost row (which
 *   names it) or its `attempt_settled`, whichever comes first, so a settling try counts once. Its refused calls are
 *   in `costUsd` already, so it adds its calls less those.
 * - `carriedUsd`: what a resume carried (`budget_carried`).
 *
 * This is the server's fold of the same events (`PlanDisplayState::spent_usd` in
 * crates/roko-core/src/dashboard_snapshot.rs, which roko serve, the TUI and Hermes read), so the page reads the
 * server's SPENT live and after a reload (src/test/wire.test.ts replays roko's own record). Where the server starts
 * the parts over, so does the page: at `plan_set_loaded`, for a plan not running (`startSpendOver`, which `./run.ts`
 * calls). A `plan_started` alone does not: a plan run again within its run (gap-c002bb) keeps counting the run's
 * spend. A task's and an agent's `costUsd` are their tries' own `cost_usd` rows.
 */

import { FAILOVER_REFUSED_SIDE_CALL, SIDE_CALL_USD_METRIC_PREFIX } from '@/api/contracts';
import type { EventOf, LiveTry, PlanRun, RunState } from './state';
import { taskKey } from './state';

/** The `liveTries` key of `taskId`'s try `attempt`, as the server keys `live_tries`. */
function liveTryKey(taskId: string, attempt: number): string {
  return `${taskId}/${attempt}`;
}

/** What a running try adds to its plan's SPENT: its calls so far, less those its plan counts already as refused. */
export function liveTrySpentUsd(live: LiveTry): number {
  return Math.max(live.callsUsd - live.refusedUsd, 0);
}

/** The role a side call's cost `metric` names (`side_call_usd.helper` → `helper`), or null for any other metric. */
function sideCallRole(metric: string): string | null {
  if (!metric.startsWith(SIDE_CALL_USD_METRIC_PREFIX)) return null;
  const role = metric.slice(SIDE_CALL_USD_METRIC_PREFIX.length);
  return role === '' ? null : role;
}

/** The `liveTries` key of `taskId`'s running try with the highest attempt, for a refused call's row that names none. */
function latestLiveTry(plan: PlanRun, taskId: string): string | null {
  let latest: { attempt: number; key: string } | null = null;
  for (const key of Object.keys(plan.liveTries ?? {})) {
    // `<task>/<attempt>`: the task is all before the last slash.
    const parts = /^(.*)\/(\d+)$/.exec(key);
    if (!parts || parts[1] !== taskId) continue;
    const attempt = Number(parts[2]);
    if (!latest || attempt > latest.attempt) latest = { attempt, key };
  }
  return latest?.key ?? null;
}

/** `plan` with its running try `key` changed by `change` (which gets the try, or no calls yet). */
function withLiveTry(plan: PlanRun, key: string, change: (live: LiveTry) => LiveTry): PlanRun {
  const live = plan.liveTries?.[key] ?? { callsUsd: 0, refusedUsd: 0 };
  return { ...plan, liveTries: { ...plan.liveTries, [key]: change(live) } };
}

/** `plan` without its running try `key`: the try settled, and its own cost counts in its place. */
function withoutLiveTry(plan: PlanRun, key: string): PlanRun {
  if (!plan.liveTries || !Object.hasOwn(plan.liveTries, key)) return plan;
  const liveTries = { ...plan.liveTries };
  delete liveTries[key];
  return { ...plan, liveTries };
}

/**
 * `plan` with no spend: the run a `plan_set_loaded` announces starts SPENT over, as the server's does, and carries no
 * earlier part's run time until its own `budget_carried` says so.
 */
export function startSpendOver(plan: PlanRun): PlanRun {
  const fresh: PlanRun = { ...plan, costUsd: 0 };
  delete fresh.carriedUsd;
  delete fresh.carriedMs;
  delete fresh.liveTries;
  return fresh;
}

/** `state` with `planId`'s try `attempt` of `taskId` settled: its calls stop counting, while the plan runs. */
export function endLiveTry(state: RunState, planId: string, taskId: string, attempt: number): RunState {
  const plan = state.plans[planId];
  if (plan?.phase !== 'running') return state;
  const ended = withoutLiveTry(plan, liveTryKey(taskId, attempt));
  return ended === plan ? state : { ...state, plans: { ...state.plans, [planId]: ended } };
}

/** `call_cost`: a call of a running try returned, with what the try's calls have cost so far. */
export function callCost(state: RunState, event: EventOf<'call_cost'>): RunState {
  // A running try's calls as they return (gap-5c3347): SPENT moves with them (gap-c1726f), while the plan runs.
  const plan = state.plans[event.plan_id];
  const soFar = event.attempt_cost_usd;
  if (plan?.phase !== 'running' || typeof soFar !== 'number') return state;
  const key = liveTryKey(event.task_id, event.attempt ?? 1);
  const counted = withLiveTry(plan, key, (live) => ({ ...live, callsUsd: Math.max(live.callsUsd, soFar) }));
  return { ...state, plans: { ...state.plans, [event.plan_id]: counted } };
}

/**
 * `efficiency_event`: a try's settled cost or tokens, added to its task and the task's agent; a settled try's or a
 * side call's cost, added to its plan's run while it runs.
 */
export function efficiencyEvent(state: RunState, event: EventOf<'efficiency_event'>): RunState {
  const { metric, value, plan_id, task_id } = event;
  const sideCall = sideCallRole(metric);
  if (metric !== 'input_tokens' && metric !== 'output_tokens' && metric !== 'cost_usd' && sideCall === null) {
    return state;
  }

  const isCost = metric === 'cost_usd';

  // ── task
  const key = taskKey(plan_id, task_id);
  const task = state.tasks[key];
  let newTasks = state.tasks;
  let agentId: string | null = null;
  if (task && sideCall === null) {
    agentId = task.agentId;
    newTasks = {
      ...state.tasks,
      [key]: {
        ...task,
        costUsd: isCost ? task.costUsd + value : task.costUsd,
        inputTokens:
          metric === 'input_tokens' ? task.inputTokens + value : task.inputTokens,
        outputTokens:
          metric === 'output_tokens' ? task.outputTokens + value : task.outputTokens,
      },
    };
  }

  // ── agent (the one working the task)
  let newAgents = state.agents;
  if (agentId) {
    const agent = state.agents[agentId];
    if (agent) {
      newAgents = {
        ...state.agents,
        [agentId]: {
          ...agent,
          costUsd: isCost ? agent.costUsd + value : agent.costUsd,
          inputTokens:
            metric === 'input_tokens' ? agent.inputTokens + value : agent.inputTokens,
          outputTokens:
            metric === 'output_tokens' ? agent.outputTokens + value : agent.outputTokens,
        },
      };
    }
  }

  // ── plan (cost only, while it runs: every cost that names it is its run's, whatever spent it)
  const plan = state.plans[plan_id];
  let newPlans = state.plans;
  if (plan?.phase === 'running' && (isCost || sideCall !== null)) {
    let spent: PlanRun = { ...plan, costUsd: plan.costUsd + value };
    if (isCost && event.attempt !== undefined) {
      // A try's cost row names it: from here its cost counts in place of its calls.
      spent = withoutLiveTry(spent, liveTryKey(task_id, event.attempt));
    } else if (sideCall === FAILOVER_REFUSED_SIDE_CALL) {
      // One of the try's own calls, which its calls so far hold too: count it once.
      const tryKey = event.attempt !== undefined ? liveTryKey(task_id, event.attempt) : latestLiveTry(plan, task_id);
      if (tryKey !== null) {
        spent = withLiveTry(spent, tryKey, (live) => ({ ...live, refusedUsd: live.refusedUsd + value }));
      }
    }
    newPlans = { ...state.plans, [plan_id]: spent };
  }

  if (newTasks === state.tasks && newAgents === state.agents && newPlans === state.plans) return state;
  return { ...state, tasks: newTasks, agents: newAgents, plans: newPlans };
}

/**
 * `budget_carried`: what a resumed run's earlier processes spent and how long they ran, said between its plan set and
 * the plan's start. SPENT counts the spend (`carriedUsd`), TIME the run time (`carriedMs`, gap-2cd0ec).
 */
export function budgetCarried(state: RunState, event: EventOf<'budget_carried'>): RunState {
  const ms = event.carried_ms ?? 0;
  const plan = state.plans[event.plan_id];
  if (plan) {
    const carried: PlanRun = { ...plan, carriedUsd: event.carried_usd };
    if (ms > 0) carried.carriedMs = ms;
    else delete carried.carriedMs;
    return { ...state, plans: { ...state.plans, [event.plan_id]: carried } };
  }
  // A plan the page does not know yet takes it as it starts (`./run.ts`).
  const carried = { usd: event.carried_usd, ...(ms > 0 ? { ms } : {}) };
  return { ...state, carried: { ...state.carried, [event.plan_id]: carried } };
}
