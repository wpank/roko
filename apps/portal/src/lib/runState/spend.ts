/**
 * Spend: the parts of SPENT, and token counts. Design system §4.8: SPENT is what the run's calls have cost so far,
 * each settled try's cost plus each running try's latest `call_cost.attempt_cost_usd`, plus, on a resume, what the
 * run's earlier parts spent. The parts stay apart here and `lib/runReadings.ts`'s runSpentUsd adds them:
 * - a plan's `costUsd`: its settled tries, from the `cost_usd` efficiency rows that arrive while the plan runs
 *   (spend outside a run, such as writing or revising the plan, is not the run's); a new run starts it at 0
 *   (`./run.ts`);
 * - a task's `liveCall`: its running try's calls so far, until that try's own cost row replaces them (or its
 *   settlement ends them, `./tries.ts`), so a settling try counts once;
 * - a plan's `carriedUsd`: what a resume carried (`budget_carried`), taken when the plan starts (`./run.ts`).
 */

import type { EventOf, RunState } from './state';
import { taskKey } from './state';

/** `call_cost`: a call of a running try returned, with what the try's calls have cost so far. */
export function callCost(state: RunState, event: EventOf<'call_cost'>): RunState {
  // A running try's calls as they return (gap-5c3347): SPENT moves with them (gap-c1726f).
  const key = taskKey(event.plan_id, event.task_id);
  const task = state.tasks[key];
  if (!task || typeof event.attempt_cost_usd !== 'number') return state;
  const liveCall = { attempt: event.attempt ?? 1, usd: event.attempt_cost_usd };
  return { ...state, tasks: { ...state.tasks, [key]: { ...task, liveCall } } };
}

/** `efficiency_event`: a try's settled cost or tokens, added to its task, the task's agent and (cost) its plan. */
export function efficiencyEvent(state: RunState, event: EventOf<'efficiency_event'>): RunState {
  const { metric, value, plan_id, task_id } = event;

  // Only handle the three metrics we track
  if (metric !== 'input_tokens' && metric !== 'output_tokens' && metric !== 'cost_usd') {
    return state;
  }

  const isCost = metric === 'cost_usd';

  // ── task
  const key = taskKey(plan_id, task_id);
  const task = state.tasks[key];
  let newTasks = state.tasks;
  let agentId: string | null = null;
  if (task) {
    agentId = task.agentId;
    newTasks = {
      ...state.tasks,
      [key]: {
        ...task,
        costUsd: isCost ? task.costUsd + value : task.costUsd,
        // The settled try's own cost now counts its calls (gap-c1726f).
        liveCall: isCost ? null : task.liveCall,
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

  // ── plan (cost only, while it runs: spend outside a run, such as a
  //    plan revision, is not the run's — as in the snapshot)
  const plan = state.plans[plan_id];
  let newPlans = state.plans;
  if (plan && isCost && plan.phase === 'running') {
    newPlans = {
      ...state.plans,
      [plan_id]: { ...plan, costUsd: plan.costUsd + value },
    };
  }

  return { ...state, tasks: newTasks, agents: newAgents, plans: newPlans };
}

/** `budget_carried`: what a resumed run's earlier processes spent. */
export function budgetCarried(state: RunState, event: EventOf<'budget_carried'>): RunState {
  // Said just before the resumed plan starts; a plan already running takes it at once (gap-c1726f).
  const plan = state.plans[event.plan_id];
  if (plan?.phase === 'running') {
    return { ...state, plans: { ...state.plans, [event.plan_id]: { ...plan, carriedUsd: event.carried_usd } } };
  }
  return { ...state, carried: { ...state.carried, [event.plan_id]: event.carried_usd } };
}
