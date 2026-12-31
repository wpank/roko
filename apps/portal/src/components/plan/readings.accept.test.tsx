// @vitest-environment jsdom
/**
 * Acceptance for gap-c1726f: the glass's TIME and CHECKS follow the one definition every surface uses.
 * - TIME runs from when roko accepted the run (`last_run.started_at`) and, once it has ended, reads roko's own
 *   `run_completed.duration_ms`.
 * - CHECKS is "x of y": y counts each task's steps, the workspace's rungs when the plan runs them and the plan's
 *   own checks, from the start. x counts those that passed, each once.
 * Phase 7's shape: steps that share a phase word are matched by their place, not counted twice.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, waitFor } from '@testing-library/react';
import type { WireDashboardEvent, WireDashboardSnapshot, WirePlanTasks } from '@/api/contracts';
import { queryKeys } from '@/api/queries';
import { fromSnapshot, initialRunState } from '@/lib/runState';
import { setStore, stubFetch } from '@/test/dom';
import { planSummary, planTasks, renderPlanPage } from '@/test/plan';

const PLAN = planSummary('p7-ship', 'P7 · Ship', 2);
/** Phase 7's plan: T1 has four `test` steps, T2 three, the plan one check of its own, and no workspace rungs. */
const TASKS: WirePlanTasks = (() => {
  const tasks = planTasks('p7-ship', [
    ['T1', 'Split the Fast attack times', []],
    ['T2', 'Keep the strict pluginval report', ['T1']],
  ]);
  const steps = (n: number) => Array.from({ length: n }, (_, i) => ({ phase: 'test', command: `tools/spec.sh ${i}` }));
  return {
    ...tasks,
    tasks: [
      { ...tasks.tasks[0]!, verify: steps(4), verify_phases: Array(4).fill('test') },
      { ...tasks.tasks[1]!, verify: steps(3), verify_phases: Array(3).fill('test') },
    ],
    plan_checks: [{ phase: 'plan', command: 'tools/check.sh --plugin' }],
    workspace_rungs: false,
  };
})();
const gate = (task: string, i: number): WireDashboardEvent => ({
  type: 'gate_result',
  plan_id: 'p7-ship',
  task_id: task,
  gate: `verify[${i}:test]`,
  passed: true,
});
const T1_PASSED: WireDashboardEvent[] = [
  { type: 'plan_started', plan_id: 'p7-ship', tasks_total: 2 },
  { type: 'task_started', plan_id: 'p7-ship', task_id: 'T1', phase: 'implement' },
  gate('T1', 0), gate('T1', 1), gate('T1', 2), gate('T1', 3),
  { type: 'task_completed', plan_id: 'p7-ship', task_id: 'T1', outcome: 'passed' },
  { type: 'task_started', plan_id: 'p7-ship', task_id: 'T2', phase: 'implement' },
];
const PASSED: WireDashboardEvent[] = [
  ...T1_PASSED,
  gate('T2', 0), gate('T2', 1), gate('T2', 2),
  { type: 'task_completed', plan_id: 'p7-ship', task_id: 'T2', outcome: 'passed' },
  { type: 'plan_check_finished', plan_id: 'p7-ship', passed: true, name: 'check.sh', step: 1, steps: 1 },
  { type: 'plan_completed', plan_id: 'p7-ship', success: true },
  { type: 'run_completed', outcome: 'succeeded', duration_ms: 379_014 },
];

beforeEach(() => setStore(initialRunState()));
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const label = (name: string) =>
  document.querySelector(`[data-reading="${name}"] svg`)?.getAttribute('aria-label') ?? '';
const detail = (startedAtMs: number) => ({
  ...PLAN,
  last_run: {
    run_id: '31e52490-4366-4ca8-9aa5-7e1e81b45fc1',
    status: 'running',
    passed_tasks: [],
    tasks_left: ['T1', 'T2'],
    resumable: false,
    max_usd: 1,
    started_at: new Date(startedAtMs).toISOString(),
  },
});
const seed = { seed: [[queryKeys.planTasks('p7-ship'), TASKS] as const] };

describe('CHECKS', () => {
  it('counts each step once, by its place, and the plan’s own check, from the start', async () => {
    stubFetch([{ path: '/api/plans/p7-ship', body: detail(Date.now() - 60_000) }]);
    renderPlanPage(PLAN, TASKS, T1_PASSED, seed);
    expect(label('checks')).toBe('checks: 4 of 8 checks passed');
  });

  it('reads 8 of 8 once the run has passed, as roko counted it', () => {
    stubFetch([{ path: '/api/plans/p7-ship', body: detail(Date.now() - 400_000) }]);
    renderPlanPage(PLAN, TASKS, PASSED, seed);
    expect(label('checks')).toBe('checks: 8 of 8 checks passed');
  });
});

/** The same plan with three checks of its own, which roko runs in order once both tasks passed. */
const TASKS3: WirePlanTasks = {
  ...TASKS,
  plan_checks: [
    { phase: 'plan', command: 'cargo build' },
    { phase: 'plan', command: 'cargo test' },
    { phase: 'plan', command: 'tools/check.sh --plugin' },
  ],
};
const seed3 = { seed: [[queryKeys.planTasks('p7-ship'), TASKS3] as const] };
const planStep = (step: number, passed: boolean): WireDashboardEvent => ({
  type: 'plan_check_finished',
  plan_id: 'p7-ship',
  passed,
  name: `step ${step}`,
  step,
  steps: 3,
});
const TASKS_PASSED: WireDashboardEvent[] = [
  ...T1_PASSED,
  gate('T2', 0), gate('T2', 1), gate('T2', 2),
  { type: 'task_completed', plan_id: 'p7-ship', task_id: 'T2', outcome: 'passed' },
];
/** The last `n` pips of CHECKS: `pass`, `fail`, `live`, or `waiting` for a hollow one. */
const lastPips = (n: number) =>
  [...document.querySelectorAll('[data-reading="checks"] .rk-pips i')]
    .slice(-n)
    .map((pip) => pip.getAttribute('data-state') ?? 'waiting');

describe('CHECKS counts the plan’s own checks one step at a time', () => {
  it('counts a passed first step as one check, while the other two wait', () => {
    stubFetch([{ path: '/api/plans/p7-ship', body: detail(Date.now() - 60_000) }]);
    renderPlanPage(PLAN, TASKS3, [...TASKS_PASSED, planStep(1, true)], seed3);
    expect(label('checks')).toBe('checks: 8 of 10 checks passed');
    expect(lastPips(3)).toEqual(['pass', 'waiting', 'waiting']);
  });

  it('keeps the passed step when the next one fails, and the step after it never runs', () => {
    stubFetch([{ path: '/api/plans/p7-ship', body: detail(Date.now() - 400_000) }]);
    renderPlanPage(
      PLAN,
      TASKS3,
      [
        ...TASKS_PASSED,
        planStep(1, true),
        planStep(2, false),
        { type: 'plan_completed', plan_id: 'p7-ship', success: false },
        { type: 'run_completed', outcome: 'failed', duration_ms: 379_014 },
      ],
      seed3,
    );
    expect(label('checks')).toBe('checks: 8 of 10 checks passed');
    expect(lastPips(3)).toEqual(['pass', 'fail', 'waiting']);
  });

  it('comes back after a reload, from the plan’s check results in the snapshot', () => {
    stubFetch([{ path: '/api/plans/p7-ship', body: detail(Date.now() - 400_000) }]);
    const snapshot: WireDashboardSnapshot = {
      plans: {
        'p7-ship': {
          plan_id: 'p7-ship',
          phase: 'completed',
          active: false,
          tasks_total: 2,
          tasks_done: 2,
          tasks_failed: 0,
          tasks_accepted_with_failures: 0,
          tasks_passed: 2,
          tasks_already_satisfied: 0,
          tasks_unverified: 0,
          tasks_skipped: 0,
          started_at_ms: 10_000,
          finished_at_ms: 389_014,
          cost_usd: 0.4,
          plan_checks: [
            { step: 1, steps: 3, name: 'cargo build', passed: true },
            { step: 2, steps: 3, name: 'cargo test', passed: true },
            { step: 3, steps: 3, name: 'check.sh', passed: true },
          ],
        },
      },
      tasks: {
        'p7-ship/T1': { task_id: 'T1', plan_id: 'p7-ship', phase: 'done', outcome: 'passed' },
        'p7-ship/T2': { task_id: 'T2', plan_id: 'p7-ship', phase: 'done', outcome: 'passed' },
      },
      agents: {},
      gates: [],
      errors: [],
      stats: { cost_usd_total: 0.4, total_input_tokens: 0, total_output_tokens: 0 },
      run_duration_ms: 379_014,
      run_outcome: 'succeeded',
    };
    renderPlanPage(PLAN, TASKS3, [], seed3);
    // A reload: the page's state is rebuilt from GET /api/statehub/snapshot, with none of the run's events.
    act(() => setStore(fromSnapshot(snapshot)));
    expect(label('checks')).toBe('checks: 10 of 10 checks passed');
  });
});

describe('SPENT', () => {
  it('moves as each call returns, and counts a settled try once', () => {
    const call = (n: number, usd: number, total: number): WireDashboardEvent => ({
      type: 'call_cost',
      plan_id: 'p7-ship',
      task_id: 'T1',
      attempt: 1,
      call: n,
      cost_usd: usd,
      attempt_cost_usd: total,
    });
    stubFetch([{ path: '/api/plans/p7-ship', body: detail(Date.now() - 60_000) }]);
    const start: WireDashboardEvent[] = [
      { type: 'plan_started', plan_id: 'p7-ship', tasks_total: 2 },
      { type: 'task_started', plan_id: 'p7-ship', task_id: 'T1', phase: 'implement' },
      call(1, 0.05, 0.05),
      call(2, 0.07, 0.12),
    ];
    const { unmount } = renderPlanPage(PLAN, TASKS, start, seed);
    expect(label('spent')).toMatch(/^spent: \$0\.12/);
    unmount();
    renderPlanPage(
      PLAN,
      TASKS,
      [
        ...start,
        { type: 'efficiency_event', plan_id: 'p7-ship', task_id: 'T1', metric: 'cost_usd', value: 0.12 },
        { type: 'attempt_settled', plan_id: 'p7-ship', task_id: 'T1', attempt: 1, verdict: 'passed', cost_usd: 0.12 },
      ],
      seed,
    );
    expect(label('spent')).toMatch(/^spent: \$0\.12/);
  });
});

describe('a resumed run', () => {
  it('counts the whole run: what earlier processes spent, and the checks of the tasks it kept', () => {
    stubFetch([{ path: '/api/plans/p7-ship', body: detail(Date.now() - 60_000) }]);
    renderPlanPage(
      PLAN,
      TASKS,
      [
        // roko says what the run's earlier processes spent just before the plan starts again.
        { type: 'budget_carried', plan_id: 'p7-ship', carried_usd: 3, ceiling_usd: 9, detail: '' },
        { type: 'plan_started', plan_id: 'p7-ship', tasks_total: 2 },
        // T1 passed in an earlier process: the resume keeps it, with no results of its own here.
        { type: 'task_completed', plan_id: 'p7-ship', task_id: 'T1', outcome: 'passed' },
        { type: 'task_started', plan_id: 'p7-ship', task_id: 'T2', phase: 'implement' },
        { type: 'efficiency_event', plan_id: 'p7-ship', task_id: 'T2', metric: 'cost_usd', value: 0.22 },
        gate('T2', 0), gate('T2', 1),
      ],
      seed,
    );
    expect(label('spent')).toMatch(/^spent: \$3\.22/);
    expect(label('checks')).toBe('checks: 6 of 8 checks passed');
  });
});

describe('TIME', () => {
  it('runs from when roko accepted the run, not from when its tasks began', async () => {
    const now = Date.now();
    stubFetch([{ path: '/api/plans/p7-ship', body: detail(now - 128_000) }]);
    // The tasks began 28 s after roko accepted the run: its spec gate ran first.
    renderPlanPage(PLAN, TASKS, T1_PASSED, { ...seed, startMs: now - 100_000 });
    await waitFor(() => expect(label('time')).toMatch(/^time: 2 minutes (8|9) seconds$/));
  });

  it('reads roko’s own duration once the run has ended', () => {
    stubFetch([{ path: '/api/plans/p7-ship', body: detail(Date.now() - 400_000) }]);
    renderPlanPage(PLAN, TASKS, PASSED, { ...seed, startMs: Date.now() - 351_000 });
    expect(label('time')).toBe('time: 6 minutes 19 seconds');
  });
});
