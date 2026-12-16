/**
 * Checks: what the run reports of each task's checks and of the plan's own check, the passed side of CHECKS. Design
 * system §4.8: CHECKS is "x of y"; y is fixed from the start by what the plan declares (the tasks route), and x is
 * the checks that passed, each counted once, on its task's last try. `lib/runCard.ts` counts x from what this keeps:
 * - a task's `checks`, one per gate rung by name, in index order: a new try runs them afresh, so a task's start
 *   (`./tasks.ts`) or a new try's agent (`./agents.ts`) clears them, and the last try's verdict lives on in its try;
 * - a plan's `planChecks`, each step's own latest result, however late it reports; the plan's start clears them
 *   (`./run.ts`).
 */

import type { CheckRun, EventOf, PlanCheckRun, RunState } from './state';
import { taskKey } from './state';

/**
 * Parse a structured index/phase out of a gate rung name.
 *
 * "verify[3:compile]" → { index: 3, phase: 'compile' }
 * "verify[2]"         → { index: 2, phase: '' }
 * "anything else"     → { index: null, phase: 'anything else' }
 */
export function parseCheckName(name: string): { index: number | null; phase: string } {
  const m = /\[(\d+)(?::([^\]]*))?\]$/.exec(name);
  if (!m) return { index: null, phase: name };
  return { index: parseInt(m[1]!, 10), phase: m[2] ?? '' };
}

/** Sort checks by index, nulls last. Stable relative to original order for ties. */
export function sortChecks(checks: CheckRun[]): CheckRun[] {
  return [...checks].sort((a, b) => {
    if (a.index === null && b.index === null) return 0;
    if (a.index === null) return 1;
    if (b.index === null) return -1;
    return a.index - b.index;
  });
}

/**
 * Upsert a check by name, applying `update` to the existing or a fresh blank
 * check, then re-sort the array.
 */
function upsertCheck(
  checks: CheckRun[],
  name: string,
  update: (check: CheckRun) => CheckRun,
): CheckRun[] {
  const { index, phase } = parseCheckName(name);
  const idx = checks.findIndex((c) => c.name === name);
  if (idx >= 0) {
    const updated = [...checks];
    updated[idx] = update(checks[idx]!);
    return sortChecks(updated);
  }
  const blank: CheckRun = { name, index, phase, status: 'running', output: '' };
  return sortChecks([...checks, update(blank)]);
}

/** `gate_rung_started`: a check begins, running, with no output yet. */
export function gateRungStarted(state: RunState, event: EventOf<'gate_rung_started'>): RunState {
  const key = taskKey(event.plan_id, event.task_id);
  const task = state.tasks[key];
  if (!task) return state;
  const { index, phase } = parseCheckName(event.rung_name);
  const check: CheckRun = { name: event.rung_name, index, phase, status: 'running', output: '' };
  const checks = upsertCheck(task.checks, event.rung_name, () => check);
  return { ...state, tasks: { ...state.tasks, [key]: { ...task, checks } } };
}

/** `gate_output_line`: a line a check printed, added to its output (a check not yet begun begins with it). */
export function gateOutputLine(state: RunState, event: EventOf<'gate_output_line'>): RunState {
  const key = taskKey(event.plan_id, event.task_id);
  const task = state.tasks[key];
  if (!task) return state;
  const checks = upsertCheck(task.checks, event.gate, (c) => ({
    ...c,
    output: c.output + event.line + '\n',
  }));
  return { ...state, tasks: { ...state.tasks, [key]: { ...task, checks } } };
}

/** `gate_result`: a check's verdict, with its whole output when the event carries it. */
export function gateResult(state: RunState, event: EventOf<'gate_result'>): RunState {
  const key = taskKey(event.plan_id, event.task_id);
  const task = state.tasks[key];
  if (!task) return state;
  const checks = upsertCheck(task.checks, event.gate, (c) => ({
    ...c,
    status: event.passed ? ('passed' as const) : ('failed' as const),
    output: event.output_text != null ? event.output_text : c.output,
  }));
  return { ...state, tasks: { ...state.tasks, [key]: { ...task, checks } } };
}

/** `plan_check_finished`: one step of the plan's own check ended. */
export function planCheckFinished(state: RunState, event: EventOf<'plan_check_finished'>): RunState {
  // Each step keeps its own latest result, however late it reports: the delivery's regression check runs after
  // the plan's own end. A server that names no step ran a one-step check.
  const plan = state.plans[event.plan_id];
  if (!plan) return state;
  const step = event.step ?? 1;
  const result: PlanCheckRun = { step, steps: event.steps ?? step, name: event.name ?? null, passed: event.passed };
  const planChecks = [...(plan.planChecks ?? []).filter((c) => c.step !== step), result].sort(
    (a, b) => a.step - b.step,
  );
  return { ...state, plans: { ...state.plans, [event.plan_id]: { ...plan, planChecks } } };
}
