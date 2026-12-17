/**
 * Tries: each task's tries in this run, oldest first. A try starts with its agent (`agent_spawned` names the attempt:
 * a Graph task's second try is a new agent_spawned, not a second task_started) and is settled by `attempt_settled`:
 * the model that made it, how it ended, the check that failed it and whether it moved the task up a model. These
 * are the try lines of a task's details (design system §4.8's fold). Settling a try also ends its calls' live spend
 * (`./spend.ts`).
 */

import { endLiveTry } from './spend';
import type { EventOf, RunState, TryRun } from './state';
import { taskKey } from './state';

/** Verdicts of a try that counts as a pass. */
const PASSED_VERDICTS = new Set(['passed', 'already_satisfied', 'passed_with_preexisting_failures']);

/**
 * `tries` with try `attempt` started on `model`. An earlier try still running counts as failed: a Graph task
 * starts a new try only once the last one did not pass.
 */
export function startTry(tries: readonly TryRun[], attempt: number, model: string | null): TryRun[] {
  if (tries.some((t) => t.attempt === attempt)) {
    return tries.map((t) => (t.attempt === attempt ? { ...t, model: model ?? t.model } : t));
  }
  const fresh: TryRun = {
    attempt,
    model,
    state: 'running',
    failedCheck: null,
    detail: null,
    costUsd: null,
    durationMs: null,
    climbed: false,
  };
  return [
    ...tries.map((t) => (t.state === 'running' && t.attempt < attempt ? { ...t, state: 'failed' as const } : t)),
    fresh,
  ].sort((x, y) => x.attempt - y.attempt);
}

/** `tries` with try `attempt` settled as its attempt_settled event says. */
function settleTry(tries: readonly TryRun[], attempt: number, event: EventOf<'attempt_settled'>): TryRun[] {
  const started = startTry(tries, attempt, event.model || null);
  return started.map((t) =>
    t.attempt === attempt
      ? {
          ...t,
          model: event.model || t.model,
          state: PASSED_VERDICTS.has(event.verdict ?? '') ? ('passed' as const) : ('failed' as const),
          failedCheck: event.failed_check ?? null,
          detail: event.detail ?? null,
          costUsd: event.cost_usd ?? null,
          durationMs: event.duration_ms ?? null,
          climbed: event.climbed ?? false,
        }
      : t,
  );
}

/**
 * `attempt_settled`: one try of a task ended; an event that names no attempt settles the latest. Its calls stop
 * counting live, whether or not the page holds the task.
 */
export function attemptSettled(state: RunState, event: EventOf<'attempt_settled'>): RunState {
  const key = taskKey(event.plan_id, event.task_id);
  const task = state.tasks[key];
  const before = task?.tries ?? [];
  const attempt = event.attempt ?? Math.max(1, before.length);
  const ended = endLiveTry(state, event.plan_id, event.task_id, attempt);
  if (!task) return ended;
  const tries = settleTry(before, attempt, event);
  return {
    ...ended,
    tasks: { ...ended.tasks, [key]: { ...task, tries, attempts: Math.max(task.attempts, tries.length) } },
  };
}
