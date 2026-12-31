/**
 * Tasks: each task's status and phase, and its plan's counts of them, which TASKS reads (done of total). A task that
 * starts again after it ended is a retry when its plan's current run saw it end, and a fresh first attempt when it
 * ended in an earlier run (its generation is older); either way its old status leaves the plan's counts first. A
 * blocked task never ran and counted nothing, and a cancelled one, which a stop cut off, counts nothing either.
 * Outcomes are classified as the server classifies them (`classify_task_outcome` in
 * crates/roko-core/src/dashboard_snapshot.rs).
 */

import {
  TASK_OUTCOME_ACCEPTED_WITH_FAILURES,
  TASK_OUTCOME_ALREADY_SATISFIED,
  TASK_OUTCOME_BLOCKED,
  TASK_OUTCOME_INTERRUPTED,
  TASK_OUTCOME_PASSED_WITH_PREEXISTING_FAILURES,
  TASK_OUTCOME_UNVERIFIED,
} from '@/api/contracts';
import type { AttemptDivider } from '@/lib/streamRecord';
import type { EventOf, RunState, TaskRun, TaskStatus, Transcript, TryRun } from './state';
import { taskKey } from './state';
import { appendTranscript } from './transcripts';
import { startTry } from './tries';

const TERMINAL: Set<TaskStatus> = new Set([
  'passed',
  'passed_with_preexisting_failures',
  'failed',
  'interrupted',
  'accepted_with_failures',
  'already_satisfied',
  'unverified',
  'skipped',
  'cancelled',
]);

/**
 * Classify a task outcome string into a TaskStatus.
 * Mirrors `classify_task_outcome` in the Rust source: only an outcome that
 * names a pass is 'passed' (or 'passed_with_preexisting_failures', which
 * counts as passed but is shown apart), and any outcome it does not recognise
 * is 'unverified'. The accepted_with_failures, already_satisfied and
 * passed_with_preexisting_failures checks run first: two of them contain
 * "fail". An interrupted task is a failure with its own status. A task a stop
 * cut off (bug-1d09e8) is 'cancelled', neither done nor failed; the cancel
 * check runs before the failure words, as the server's does.
 * src/test/wire.test.ts checks this against the server's own table.
 */
export function classifyOutcome(outcome: string): TaskStatus {
  const lo = outcome.toLowerCase();
  if (lo === TASK_OUTCOME_ACCEPTED_WITH_FAILURES) return 'accepted_with_failures';
  if (lo === TASK_OUTCOME_ALREADY_SATISFIED) return 'already_satisfied';
  if (lo === TASK_OUTCOME_PASSED_WITH_PREEXISTING_FAILURES) return 'passed_with_preexisting_failures';
  // A blocked task (gap-f59fe9) shows as skipped: the portal has no blocked state.
  if (lo.includes('skipped') || lo === 'unknown' || lo === TASK_OUTCOME_BLOCKED) return 'skipped';
  if (lo === 'passed' || lo === 'succeeded' || lo.startsWith('success')) return 'passed';
  if (lo === TASK_OUTCOME_INTERRUPTED) return 'interrupted';
  if (lo.includes('cancel')) return 'cancelled';
  if (['fail', 'error', 'halt', 'interrupt'].some((word) => lo.includes(word))) return 'failed';
  return TASK_OUTCOME_UNVERIFIED;
}

/** Whether a status counts in its plan's tasksFailed: a failure, an interrupted task included. */
export function countsAsFailed(status: TaskStatus | null): boolean {
  return status === 'failed' || status === 'interrupted';
}

/**
 * Whether a task that ended with `status` counts in TASKS, the run reading beside TIME, SPENT and CHECKS (design
 * system §4.8): its verdict passed. That is a pass, a pass over failures its run's base already had, or work that was
 * already there; a task that finished with no check judging it, or went through on a failing check, did not pass.
 * roko counts it so on every surface (`TaskOutcomeClass::passed` in crates/roko-core/src/dashboard_snapshot.rs,
 * bug-d7afee).
 */
export function countsAsPassed(status: TaskStatus | 'pending' | 'marked_done' | null): boolean {
  return status === 'passed' || status === 'passed_with_preexisting_failures' || status === 'already_satisfied';
}

/** `task_started`: a task begins, begins again (a retry or a new run's first attempt), or changes phase. */
export function taskStarted(state: RunState, event: EventOf<'task_started'>, nowMs: number): RunState {
  const key = taskKey(event.plan_id, event.task_id);
  const existing = state.tasks[key];
  const plan = state.plans[event.plan_id];
  const planGeneration = plan?.generation ?? 0;

  // A task whose generation predates the current run is a fresh start, not a retry.
  const isOlderGeneration =
    existing !== undefined && (existing.generation ?? 0) < planGeneration;
  // A blocked task never ran and counted nothing (gap-f59fe9): its start
  // is no retry, and there is no count to take back.
  const wasBlocked = existing?.phase === TASK_OUTCOME_BLOCKED;
  // Only a terminal record from the *current* generation starting again is a retry.
  const isRetry =
    !isOlderGeneration &&
    existing !== undefined &&
    TERMINAL.has(existing.status) &&
    !wasBlocked;

  const attempts = isRetry ? existing.attempts + 1 : 1;
  // Preserve title when the event's title is empty
  const title =
    event.title && event.title.length > 0 ? event.title : (existing?.title ?? '');

  // Keep agent/cost/token stats across phase changes, but reset on new-generation starts.
  const keepStats = !isOlderGeneration && !!existing;

  // Resolve agentId/role/model in a way that is independent of whether
  // agent_spawned or task_started arrives first.
  //
  // agent_spawned already links an existing task record (see `./agents.ts`).
  // But when agent_spawned arrives *before* task_started, there is no task
  // record yet, so the spawn is recorded only in state.agents. When
  // task_started then arrives, we must backfill from state.agents; otherwise
  // the task starts with agentId=null and the stream pane never shows
  // "agent working" nor marks live steps as live.
  //
  // The rule: use the existing record's agent only when it already points at
  // an *active* agent (i.e. a phase change, not a fresh start or retry).
  // In all other cases scan state.agents for an active agent whose planId and
  // taskId match this event. An inactive agent is never picked (guards retries
  // from inheriting the finished agent) and another task's agent is never
  // picked (planId+taskId must both match).
  const existingAgentIsActive =
    keepStats &&
    existing!.agentId != null &&
    state.agents[existing!.agentId]?.active === true;

  let resolvedAgentId: string | null = keepStats ? existing!.agentId : null;
  let resolvedRole: string | null = keepStats ? existing!.role : null;
  let resolvedModel: string | null = keepStats ? existing!.model : null;

  // Tries: kept across a phase change or an old-style restart, cleared for a new run. An agent announced
  // before this start begins its try here.
  let tries: TryRun[] = keepStats ? (existing!.tries ?? []) : [];

  if (!existingAgentIsActive) {
    const earlyAgent = Object.values(state.agents).find(
      (a) => a.active && a.planId === event.plan_id && a.taskId === event.task_id,
    );
    if (earlyAgent) {
      resolvedAgentId = earlyAgent.agentId;
      resolvedRole = earlyAgent.role;
      resolvedModel = earlyAgent.model;
      tries = startTry(tries, earlyAgent.attempt ?? 1, earlyAgent.model || null);
    }
  }

  const task: TaskRun = {
    planId: event.plan_id,
    taskId: event.task_id,
    title,
    status: 'active',
    phase: event.phase,
    attempts,
    startedAtMs: nowMs,
    finishedAtMs: null,
    agentId: resolvedAgentId,
    role: resolvedRole,
    model: resolvedModel,
    costUsd: keepStats ? existing!.costUsd : 0,
    inputTokens: keepStats ? existing!.inputTokens : 0,
    outputTokens: keepStats ? existing!.outputTokens : 0,
    // Clear checks on retry or new-generation start; preserve for phase changes
    checks: (isRetry || isOlderGeneration) ? [] : (existing?.checks ?? []),
    generation: planGeneration,
    tries,
  };
  task.attempts = Math.max(task.attempts, tries.length);

  // Append a divider to the transcript on retry;
  // clear the transcript on new-generation start.
  let newTranscripts = state.transcripts;
  if (isRetry) {
    const divider: AttemptDivider = { kind: 'divider', attempt: attempts };
    const transcript = state.transcripts[key] ?? { entries: [], dropped: 0 };
    newTranscripts = {
      ...state.transcripts,
      [key]: appendTranscript(transcript, divider),
    };
  } else if (isOlderGeneration && state.transcripts[key]) {
    const next: Record<string, Transcript> = { ...state.transcripts };
    delete next[key];
    newTranscripts = next;
  }

  // Counters: when a terminal record starts again (retry or new generation),
  // remove it from its old bucket first — never below zero.
  let newPlans = state.plans;
  if (plan) {
    let { tasksDone, tasksFailed, tasksAccepted } = plan;
    let tasksUnverified = plan.tasksUnverified ?? 0;
    const wasTerminal =
      existing !== undefined && TERMINAL.has(existing.status) && !wasBlocked;
    if (wasTerminal && (isRetry || isOlderGeneration)) {
      if (existing!.status === 'accepted_with_failures') {
        tasksDone = Math.max(0, tasksDone - 1);
        tasksAccepted = Math.max(0, tasksAccepted - 1);
      } else if (existing!.status === 'unverified') {
        tasksDone = Math.max(0, tasksDone - 1);
        tasksUnverified = Math.max(0, tasksUnverified - 1);
      } else if (countsAsFailed(existing!.status)) {
        tasksFailed = Math.max(0, tasksFailed - 1);
      } else if (existing!.status !== 'cancelled') {
        // passed (with or without pre-existing failures), already
        // satisfied or skipped; a cancelled task counted nothing
        tasksDone = Math.max(0, tasksDone - 1);
      }
    }

    // plan.tasksTotal = max(tasksTotal, count of known tasks for this plan)
    const planTaskCount = Object.values({ ...state.tasks, [key]: task }).filter(
      (t) => t.planId === event.plan_id,
    ).length;

    newPlans = {
      ...state.plans,
      [event.plan_id]: {
        ...plan,
        tasksDone,
        tasksFailed,
        tasksAccepted,
        tasksUnverified,
        tasksTotal: Math.max(plan.tasksTotal, planTaskCount),
      },
    };
  }

  return {
    ...state,
    tasks: { ...state.tasks, [key]: task },
    transcripts: newTranscripts,
    plans: newPlans,
  };
}

/** `task_completed`: a task ended with its outcome, counted in its plan once. */
export function taskCompleted(state: RunState, event: EventOf<'task_completed'>, nowMs: number): RunState {
  const key = taskKey(event.plan_id, event.task_id);
  const existing = state.tasks[key];
  // A blocked task counted nothing, so the outcome of a later run that
  // settles it counts (gap-f59fe9).
  const wasBlocked = existing?.phase === TASK_OUTCOME_BLOCKED;

  // Ignore already-terminal tasks (idempotent)
  if (existing && TERMINAL.has(existing.status) && !wasBlocked) return state;

  const status = classifyOutcome(event.outcome);
  const plan = state.plans[event.plan_id];
  // A task can complete without a task_started this state saw: it never ran
  // (skipped), it started before the page connected, or the start event was
  // dropped. As in the server's snapshot, it counts all the same, with an
  // unknown start time.
  // The try still running ends with the task (attempt_settled usually said so already).
  const passedLike = status !== 'failed' && status !== 'interrupted' && status !== 'cancelled';
  const finishedTries = (existing?.tries ?? []).map((t) =>
    t.state === 'running' ? { ...t, state: passedLike ? ('passed' as const) : ('failed' as const) } : t,
  );
  const task: TaskRun = existing
    ? {
        ...existing,
        status,
        finishedAtMs: nowMs,
        tries: finishedTries,
        ...(wasBlocked ? { phase: 'completed', blockedBy: null, blockedReason: null } : {}),
      }
    : {
        planId: event.plan_id,
        taskId: event.task_id,
        title: '',
        status,
        phase: 'completed',
        attempts: 1,
        startedAtMs: null,
        finishedAtMs: nowMs,
        agentId: null,
        role: null,
        model: null,
        costUsd: 0,
        inputTokens: 0,
        outputTokens: 0,
        checks: [],
        generation: plan?.generation ?? 0,
      };
  const newTasks = { ...state.tasks, [key]: task };

  // Update plan counters
  let newPlans = state.plans;
  if (plan) {
    let { tasksDone, tasksFailed, tasksAccepted } = plan;
    let tasksUnverified = plan.tasksUnverified ?? 0;
    if (status === 'accepted_with_failures') {
      tasksDone += 1;
      tasksAccepted += 1;
    } else if (status === 'unverified') {
      tasksDone += 1;
      tasksUnverified += 1;
    } else if (countsAsFailed(status)) {
      tasksFailed += 1;
    } else if (status !== 'cancelled' && event.outcome.toLowerCase() !== TASK_OUTCOME_BLOCKED) {
      // passed (with or without pre-existing failures), already satisfied
      // and skipped all count as done; blocked and cancelled count as
      // neither done nor failed
      tasksDone += 1;
    }
    // A task first seen here can raise the plan's total, as in task_started.
    const planTaskCount = Object.values(newTasks).filter(
      (t) => t.planId === event.plan_id,
    ).length;
    newPlans = {
      ...state.plans,
      [event.plan_id]: {
        ...plan,
        tasksDone,
        tasksFailed,
        tasksAccepted,
        tasksUnverified,
        tasksTotal: Math.max(plan.tasksTotal, planTaskCount),
      },
    };
  }

  return { ...state, tasks: newTasks, plans: newPlans };
}

/** `task_blocked`: a task that will not run, with what blocked it. */
export function taskBlocked(state: RunState, event: EventOf<'task_blocked'>, nowMs: number): RunState {
  // A task that will not run: a task it depends on failed, or it did not
  // start (gap-f59fe9). It shows as skipped with its blocker and, as in
  // the server's snapshot, counts as neither done nor failed.
  const key = taskKey(event.plan_id, event.task_id);
  const existing = state.tasks[key];
  const plan = state.plans[event.plan_id];
  const blocked = {
    status: 'skipped' as const,
    phase: TASK_OUTCOME_BLOCKED,
    blockedBy: event.blocked_by ?? null,
    blockedReason: event.reason || null,
  };
  const task: TaskRun = existing
    ? { ...existing, ...blocked, title: existing.title || event.title || '' }
    : {
        planId: event.plan_id,
        taskId: event.task_id,
        title: event.title ?? '',
        ...blocked,
        attempts: 1,
        startedAtMs: null,
        finishedAtMs: nowMs,
        agentId: null,
        role: null,
        model: null,
        costUsd: 0,
        inputTokens: 0,
        outputTokens: 0,
        checks: [],
        generation: plan?.generation ?? 0,
      };
  const newTasks = { ...state.tasks, [key]: task };

  let newPlans = state.plans;
  if (plan) {
    let { tasksDone, tasksFailed, tasksAccepted } = plan;
    let tasksUnverified = plan.tasksUnverified ?? 0;
    // The status poll can report the task skipped before its blocker is
    // known: take back what that completion counted. A repeat counts
    // nothing.
    const counted =
      existing !== undefined && existing.phase !== TASK_OUTCOME_BLOCKED ? existing.status : null;
    if (countsAsFailed(counted)) {
      tasksFailed = Math.max(0, tasksFailed - 1);
    } else if (
      counted === 'passed' ||
      counted === 'passed_with_preexisting_failures' ||
      counted === 'already_satisfied' ||
      counted === 'skipped' ||
      counted === 'accepted_with_failures' ||
      counted === 'unverified'
    ) {
      tasksDone = Math.max(0, tasksDone - 1);
      if (counted === 'accepted_with_failures') tasksAccepted = Math.max(0, tasksAccepted - 1);
      if (counted === 'unverified') tasksUnverified = Math.max(0, tasksUnverified - 1);
    }
    const planTaskCount = Object.values(newTasks).filter(
      (t) => t.planId === event.plan_id,
    ).length;
    newPlans = {
      ...state.plans,
      [event.plan_id]: {
        ...plan,
        tasksDone,
        tasksFailed,
        tasksAccepted,
        tasksUnverified,
        tasksTotal: Math.max(plan.tasksTotal, planTaskCount),
      },
    };
  }

  return { ...state, tasks: newTasks, plans: newPlans };
}

/** `task_phase_changed`: a known task moves to its next phase. */
export function taskPhaseChanged(state: RunState, event: EventOf<'task_phase_changed'>): RunState {
  const key = taskKey(event.plan_id, event.task_id);
  const existing = state.tasks[key];
  if (!existing) return state;
  return {
    ...state,
    tasks: { ...state.tasks, [key]: { ...existing, phase: event.new_phase } },
  };
}
