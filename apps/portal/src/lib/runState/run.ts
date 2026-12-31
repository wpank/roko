/**
 * The run and its plans: a plan set loading, each plan starting and ending, the run ending, and the run's errors.
 * TIME (design system §4.8) runs from roko accepting the run (`last_run.started_at`, from roko serve's plan detail,
 * not the event stream) to its end. Beside that, `lib/runReadings.ts`'s runClock reads three things kept here: a
 * plan's `startedAtMs` (its start when the acceptance time is unknown), its `finishedAtMs` (the first time it was
 * seen to end), and the run's `durationMs`, roko's own `run_completed.duration_ms`, which is TIME once a run that
 * held the plan alone has ended.
 *
 * A plan that starts again after it ended begins a new run (`beginNewRun`): afresh after a completed run, or as a
 * resume after a failed, cancelled or interrupted one, which keeps the tasks that ended well and counts only them, as
 * the server's snapshot does (`begin_next_run` in crates/roko-core/src/dashboard_snapshot.rs, bug-12b511), so a plan
 * reads the same live and after a reload. Either way its plan check starts over. Its spend (SPENT's parts,
 * `./spend.ts`) starts over where the server's does: when a `plan_set_loaded` announces the run. A `plan_started` with
 * no plan set before it, a plan run again within its run (gap-c002bb), keeps counting the run's spend; a resume's
 * earlier spend comes back as `carriedUsd`, and its earlier parts' run time, which TIME adds (gap-2cd0ec), as
 * `carriedMs`.
 */

import { TASK_OUTCOME_BLOCKED } from '@/api/contracts';
import { startSpendOver } from './spend';
import type {
  AgentRun,
  EventOf,
  PlanPhase,
  PlanRun,
  PlanSetMember,
  RunState,
  TaskRun,
  TaskStatus,
  Transcript,
} from './state';
import { countsAsFailed } from './tasks';
import { dropUnscreened } from './transcripts';

export const MAX_ERRORS = 50;

const TERMINAL_PLAN_PHASES = new Set<PlanPhase>(['completed', 'failed', 'cancelled', 'interrupted']);

/**
 * Transition a finished plan into a new run.
 *
 * After 'completed': fresh run — all task records and transcripts for the plan
 * are removed and all counters reset to zero.
 *
 * After 'failed', 'cancelled' or 'interrupted': resume — task records whose status is
 * 'passed', 'passed_with_preexisting_failures', 'already_satisfied',
 * 'unverified', 'skipped' (but not blocked), or 'accepted_with_failures' are
 * kept and counted; every other task record (and its transcript) is removed,
 * as roko runs those tasks again. The server's snapshot keeps the same tasks
 * (bug-12b511).
 *
 * The plan's generation is incremented in both cases. Its spend is left as it is: `planSetLoaded` starts it over.
 */
function beginNewRun(
  existing: PlanRun,
  newTasksTotal: number | null | undefined,
  phase: PlanPhase,
  startedAtMs: number | null,
  allTasks: Record<string, TaskRun>,
  allTranscripts: Record<string, Transcript>,
  planId: string,
): { plan: PlanRun; tasks: Record<string, TaskRun>; transcripts: Record<string, Transcript> } {
  const generation = (existing.generation ?? 0) + 1;
  const tasksTotal = newTasksTotal ?? existing.tasksTotal;

  const basePlan: PlanRun = {
    ...existing,
    phase,
    tasksTotal,
    tasksDone: 0,
    tasksFailed: 0,
    tasksAccepted: 0,
    tasksUnverified: 0,
    startedAtMs,
    finishedAtMs: null,
    generation,
    planChecks: [],
  };

  const planTaskKeys = Object.keys(allTasks).filter((k) => allTasks[k]!.planId === planId);

  if (existing.phase === 'completed') {
    // Fresh run: remove all tasks and transcripts for this plan
    const tasks = { ...allTasks };
    const transcripts = { ...allTranscripts };
    for (const k of planTaskKeys) {
      delete tasks[k];
      delete transcripts[k];
    }
    return { plan: basePlan, tasks, transcripts };
  } else {
    // Resume: keep tasks that finished well, remove the rest
    const GOOD: Set<TaskStatus> = new Set([
      'passed',
      'passed_with_preexisting_failures',
      'already_satisfied',
      'unverified',
      'skipped',
      'accepted_with_failures',
    ]);
    let tasksDone = 0;
    let tasksAccepted = 0;
    let tasksUnverified = 0;
    const tasks = { ...allTasks };
    const transcripts = { ...allTranscripts };
    for (const k of planTaskKeys) {
      const t = allTasks[k]!;
      // A blocked task did not run, so the resume runs it (gap-f59fe9).
      if (GOOD.has(t.status) && t.phase !== TASK_OUTCOME_BLOCKED) {
        tasksDone += 1;
        if (t.status === 'accepted_with_failures') tasksAccepted += 1;
        if (t.status === 'unverified') tasksUnverified += 1;
      } else {
        delete tasks[k];
        delete transcripts[k];
      }
    }
    return {
      plan: { ...basePlan, tasksDone, tasksAccepted, tasksUnverified },
      tasks,
      transcripts,
    };
  }
}

/** `plan_set_loaded`: the plans a run will run, in order, with what each waits for; the run starts here. */
export function planSetLoaded(state: RunState, event: EventOf<'plan_set_loaded'>, nowMs: number): RunState {
  const planIds = event.plans.map((p) => p.plan_id);
  const tasksTotal = event.plans.reduce((s, p) => s + (p.tasks_total ?? 0), 0);

  const members: Record<string, PlanSetMember> = {};
  for (let i = 0; i < event.plans.length; i++) {
    const entry = event.plans[i]!;
    members[entry.plan_id] = {
      dependsOn: entry.depends_on ?? [],
      conflictsWith: entry.conflicts_with ?? [],
    };
  }

  const newPlans: Record<string, PlanRun> = { ...state.plans };
  let newTasks = state.tasks;
  let newTranscripts = state.transcripts;
  let carried = state.carried;
  for (const entry of event.plans) {
    const existing = newPlans[entry.plan_id];
    if (existing?.phase === 'running') {
      // Keep the running plan; only fill in the title if missing
      if (entry.title && !existing.title) {
        newPlans[entry.plan_id] = { ...existing, title: entry.title };
      }
      continue;
    }
    // The run this set announces starts the plan's spend over, a carry roko said before it included.
    if (carried?.[entry.plan_id] !== undefined) {
      carried = { ...carried };
      delete carried[entry.plan_id];
    }
    if (existing && TERMINAL_PLAN_PHASES.has(existing.phase)) {
      // Plan finished — begin a new run at 'pending' (plan_started will advance to 'running')
      const result = beginNewRun(
        existing,
        entry.tasks_total,
        'pending',
        null,
        newTasks,
        newTranscripts,
        entry.plan_id,
      );
      newPlans[entry.plan_id] = startSpendOver({
        ...result.plan,
        title: entry.title ?? existing.title ?? null,
      });
      newTasks = result.tasks;
      newTranscripts = result.transcripts;
    } else {
      newPlans[entry.plan_id] = {
        planId: entry.plan_id,
        title: entry.title ?? null,
        phase: 'pending',
        tasksTotal: entry.tasks_total ?? 0,
        tasksDone: 0,
        tasksFailed: 0,
        tasksAccepted: 0,
        startedAtMs: null,
        finishedAtMs: null,
        costUsd: 0,
      };
    }
  }

  return {
    ...state,
    planSet: { planIds, tasksTotal, loadedAtMs: nowMs, members },
    plans: newPlans,
    tasks: newTasks,
    transcripts: newTranscripts,
    run: { startedAtMs: nowMs, durationMs: null, outcome: null },
    ...(carried !== state.carried ? { carried } : {}),
  };
}

/**
 * `plan_started`: a plan begins to run, a new run of it when it had ended. A start published again while the plan
 * runs (a duplicate publication) leaves it alone, as the server's snapshot does: its clock, its plan check and the
 * run's start stay, and only a larger total counts.
 */
export function planStarted(state: RunState, event: EventOf<'plan_started'>, nowMs: number): RunState {
  const existing = state.plans[event.plan_id];
  if (existing?.phase === 'running') {
    const tasksTotal = Math.max(existing.tasksTotal, event.tasks_total ?? 0);
    return tasksTotal === existing.tasksTotal
      ? state
      : { ...state, plans: { ...state.plans, [event.plan_id]: { ...existing, tasksTotal } } };
  }

  let plan: PlanRun;
  let newTasks = state.tasks;
  let newTranscripts = state.transcripts;

  if (existing && TERMINAL_PLAN_PHASES.has(existing.phase)) {
    // Plan finished — begin a fresh or resume run at 'running'
    const result = beginNewRun(
      existing,
      event.tasks_total,
      'running',
      nowMs,
      state.tasks,
      state.transcripts,
      event.plan_id,
    );
    plan = result.plan;
    newTasks = result.tasks;
    newTranscripts = result.transcripts;
  } else {
    const tasksTotal = Math.max(existing?.tasksTotal ?? 0, event.tasks_total ?? 0);
    plan = existing
      ? { ...existing, phase: 'running', tasksTotal, startedAtMs: nowMs, planChecks: [] }
      : {
          planId: event.plan_id,
          title: null,
          phase: 'running',
          tasksTotal,
          tasksDone: 0,
          tasksFailed: 0,
          tasksAccepted: 0,
          startedAtMs: nowMs,
          finishedAtMs: null,
          costUsd: 0,
        };
  }

  // Only reset run when the plan is not already part of the planSet
  const inPlanSet = state.planSet?.planIds.includes(event.plan_id) ?? false;
  const newRun = inPlanSet
    ? state.run
    : { startedAtMs: nowMs, durationMs: null, outcome: null };

  // A resume carries what the run's earlier processes spent (gap-c1726f) and how long they ran (gap-2cd0ec), which
  // roko said before the page knew the plan (`./spend.ts`).
  const said = state.carried?.[event.plan_id];
  if (said !== undefined) {
    plan = { ...plan, carriedUsd: said.usd, ...(said.ms !== undefined ? { carriedMs: said.ms } : {}) };
  }
  const carried = said !== undefined ? { ...state.carried } : state.carried;
  if (carried && said !== undefined) delete carried[event.plan_id];

  return {
    ...state,
    plans: { ...state.plans, [event.plan_id]: plan },
    tasks: newTasks,
    transcripts: newTranscripts,
    run: newRun,
    ...(carried !== state.carried ? { carried } : {}),
  };
}

/**
 * The phase a plan ends in when it, or its run, ended with `outcome`: a stop is no failure. A cancelled one ends
 * `cancelled`, and one whose roko process stopped (a crash, or `roko serve` stopping it) `interrupted`
 * (bug-a4b5bd), as the server's snapshot says.
 */
function planPhaseForOutcome(outcome: string): PlanPhase {
  if (outcome === 'succeeded') return 'completed';
  if (outcome === 'cancelled') return 'cancelled';
  if (outcome === 'interrupted') return 'interrupted';
  return 'failed';
}

/**
 * `plan_completed`: a plan ended. A plan a stop cut off closes before its run ends and says how, cancelled or
 * interrupted (bug-8f1297); otherwise it ended completed or failed. An event from a roko that says no outcome reads
 * by `success` alone.
 */
export function planCompleted(state: RunState, event: EventOf<'plan_completed'>, nowMs: number): RunState {
  const existing = state.plans[event.plan_id];
  if (!existing) return state;
  // A repeated completion keeps the first end time, as the server does.
  const finishedAtMs =
    TERMINAL_PLAN_PHASES.has(existing.phase) && existing.finishedAtMs !== null
      ? existing.finishedAtMs
      : nowMs;
  const stop = event.outcome === 'cancelled' || event.outcome === 'interrupted' ? event.outcome : null;
  const phase: PlanPhase = stop ? planPhaseForOutcome(stop) : event.success ? 'completed' : 'failed';
  return {
    ...state,
    plans: {
      ...state.plans,
      [event.plan_id]: {
        ...existing,
        phase,
        finishedAtMs,
      },
    },
  };
}

/**
 * `run_completed`: the run ended, with roko's own duration and outcome, and why when the outcome alone does not say
 * (gap-77d076); what still ran ends with it, but for the agents whose processes a degraded cleanup left running.
 */
export function runCompleted(state: RunState, event: EventOf<'run_completed'>, nowMs: number): RunState {
  // The first end stands, as the server's snapshot keeps it: a repeated publication changes nothing.
  const newRun =
    state.run.durationMs === null
      ? {
          ...state.run,
          durationMs: event.duration_ms,
          outcome: event.outcome,
          ...(event.reason ? { reason: event.reason } : {}),
        }
      : state.run;

  // A task still running when the run ends did not finish: it ends with
  // the run, cancelled or interrupted, never passed (bug-60ccba). As in
  // the server's snapshot, an interrupted task counts as failed.
  const endedStatus: TaskStatus = event.outcome === 'cancelled' ? 'cancelled' : 'interrupted';
  const newTasks: Record<string, TaskRun> = {};
  const interruptedByPlan: Record<string, number> = {};
  for (const [key, task] of Object.entries(state.tasks)) {
    if (task.status !== 'active') {
      newTasks[key] = task;
      continue;
    }
    newTasks[key] = { ...task, status: endedStatus, finishedAtMs: nowMs };
    if (countsAsFailed(endedStatus)) {
      interruptedByPlan[task.planId] = (interruptedByPlan[task.planId] ?? 0) + 1;
    }
  }

  // Running plans → terminal phase based on outcome.
  const newPlans: Record<string, PlanRun> = {};
  for (const [id, plan] of Object.entries(state.plans)) {
    const tasksFailed = plan.tasksFailed + (interruptedByPlan[id] ?? 0);
    if (plan.phase === 'running') {
      newPlans[id] = {
        ...plan,
        phase: planPhaseForOutcome(event.outcome),
        finishedAtMs: nowMs,
        tasksFailed,
      };
    } else {
      newPlans[id] = tasksFailed === plan.tasksFailed ? plan : { ...plan, tasksFailed };
    }
  }

  // Every agent ends with the run, unless the run's cleanup degraded and could not stop its process: an agent the
  // run's end names as surviving runs on, as the server's snapshot says, whether or not it had ended before.
  const survivors = new Set(event.cleanup_degraded ? (event.surviving_agent_ids ?? []) : []);
  const newAgents: Record<string, AgentRun> = {};
  for (const [id, agent] of Object.entries(state.agents)) {
    const active = survivors.has(id);
    newAgents[id] = agent.active === active ? agent : { ...agent, active };
  }

  return {
    ...state,
    run: newRun,
    plans: newPlans,
    tasks: newTasks,
    agents: newAgents,
    // Remove all unscreened entries from all transcripts on run end
    transcripts: dropUnscreened(state.transcripts),
  };
}

/** `error`: an error the run reported, the latest MAX_ERRORS kept. */
export function errorReported(state: RunState, event: EventOf<'error'>, nowMs: number): RunState {
  const next = [...state.errors, { message: event.message, atMs: nowMs }];
  return {
    ...state,
    errors: next.length > MAX_ERRORS ? next.slice(-MAX_ERRORS) : next,
  };
}
