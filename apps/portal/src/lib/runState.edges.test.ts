/**
 * The run-state fold's edges: each branch of `applyEvent` and `fromSnapshot` that the other runState tests leave
 * unexercised, as the fold behaves today, so that reshaping its modules cannot change what it does. The SPENT cases
 * read the run through `runSpentUsd`, the one definition the page shows (design system §4.8).
 */
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import type {
  WireAgentState,
  WireDashboardEvent,
  WireDashboardFrame,
  WireDashboardSnapshot,
  WirePlanDisplayState,
} from '@/api/contracts';
import { applyEvent, fromSnapshot, initialRunState, taskKey } from '@/lib/runState';
import type { RunState } from '@/lib/runState';
import { runClock, runSpentUsd } from '@/lib/runReadings';
import { STREAM_RECORD_PREFIX } from '@/lib/streamRecord';

/** `events` folded onto `run`, one millisecond apart from `atMs`. */
function fold(events: readonly WireDashboardEvent[], run: RunState = initialRunState(), atMs = 1_000): RunState {
  return events.reduce((state, event, i) => applyEvent(state, event, atMs + i), run);
}

function snapshot(extra: Partial<WireDashboardSnapshot> = {}): WireDashboardSnapshot {
  return {
    plans: {},
    tasks: {},
    agents: {},
    gates: [],
    errors: [],
    stats: { cost_usd_total: 0, total_input_tokens: 0, total_output_tokens: 0 },
    ...extra,
  };
}

function planState(planId: string, extra: Partial<WirePlanDisplayState> = {}): WirePlanDisplayState {
  return {
    plan_id: planId,
    phase: 'started',
    active: true,
    tasks_total: 1,
    tasks_done: 0,
    tasks_failed: 0,
    tasks_accepted_with_failures: 0,
    tasks_passed: 0,
    tasks_already_satisfied: 0,
    tasks_unverified: 0,
    tasks_skipped: 0,
    started_at_ms: null,
    finished_at_ms: null,
    cost_usd: 0,
    ...extra,
  };
}

function agentState(agentId: string, extra: Partial<WireAgentState> = {}): WireAgentState {
  return {
    agent_id: agentId,
    role: 'implementer',
    active: true,
    model: 'glm-4.7',
    provider: 'fake-model',
    input_tokens: 0,
    output_tokens: 0,
    cost_usd: 0,
    current_task: '',
    current_plan: '',
    attempt: 1,
    spawned_at_ms: 1_000,
    elapsed_ms: 0,
    ...extra,
  };
}

const PLAN_STARTED: WireDashboardEvent = { type: 'plan_started', plan_id: 'p', tasks_total: 1 };
const TASK_STARTED: WireDashboardEvent = { type: 'task_started', plan_id: 'p', task_id: 't', phase: 'implement' };
const KEY = taskKey('p', 't');
/** Agent `a` announced on task `t` of plan `p`. */
const spawned = (extra: Partial<Extract<WireDashboardEvent, { type: 'agent_spawned' }>> = {}): WireDashboardEvent => ({
  type: 'agent_spawned',
  agent_id: 'a',
  plan_id: 'p',
  task_id: 't',
  role: 'impl',
  ...extra,
});

describe('plans and the run', () => {
  it('fills in the title of a running plan that has none, and keeps a title it has', () => {
    let run = fold([PLAN_STARTED]);
    const entry = { plan_id: 'p', tasks_total: 1, wave: 0, depends_on: [], conflicts_with: [] };
    run = applyEvent(run, { type: 'plan_set_loaded', plans: [{ ...entry, title: 'First' }] }, 2_000);
    expect(run.plans.p).toMatchObject({ phase: 'running', title: 'First' });
    run = applyEvent(run, { type: 'plan_set_loaded', plans: [{ ...entry, title: 'Second' }] }, 3_000);
    expect(run.plans.p!.title).toBe('First');
  });

  it("begins a finished plan's next run at pending, at the title and total its set entry gives", () => {
    const entry = (planId: string, title: string, tasksTotal: number) => ({
      plan_id: planId,
      title,
      tasks_total: tasksTotal,
      wave: 0,
      depends_on: [],
      conflicts_with: [],
    });
    let run = fold([
      { type: 'plan_set_loaded', plans: [entry('p', 'Hello', 2)] },
      { type: 'plan_started', plan_id: 'p', tasks_total: 2 },
      { type: 'plan_completed', plan_id: 'p', success: true },
      { type: 'plan_started', plan_id: 'q' },
      { type: 'plan_completed', plan_id: 'q', success: false },
    ]);
    run = applyEvent(run, { type: 'plan_set_loaded', plans: [entry('p', 'Hello again', 3), entry('q', 'q', 1), entry('r', 'r', 1)] }, 9_000);
    expect(run.planSet).toMatchObject({ planIds: ['p', 'q', 'r'], tasksTotal: 5, loadedAtMs: 9_000 });
    expect(run.plans.p).toMatchObject({
      phase: 'pending',
      title: 'Hello again',
      tasksTotal: 3,
      generation: 1,
      startedAtMs: null,
      finishedAtMs: null,
    });
    expect(run.plans.q).toMatchObject({ phase: 'pending', title: 'q', tasksTotal: 1, generation: 1 });
    expect(run.plans.r).toMatchObject({ phase: 'pending', title: 'r', tasksTotal: 1 });
    expect(run.plans.r!.generation).toBeUndefined();
  });

  it('starts a plan whose start names no total at the total it knows', () => {
    let run = fold([
      { type: 'plan_set_loaded', plans: [{ plan_id: 'p', title: 'p', tasks_total: 3, wave: 0, depends_on: [], conflicts_with: [] }] },
    ]);
    run = applyEvent(run, { type: 'plan_started', plan_id: 'p' }, 2_000);
    expect(run.plans.p).toMatchObject({ phase: 'running', tasksTotal: 3, startedAtMs: 2_000 });
    expect(applyEvent(initialRunState(), { type: 'plan_started', plan_id: 'q' }, 2_000).plans.q!.tasksTotal).toBe(0);

    // A finished plan that starts again without a total keeps its own.
    let again = fold([
      { type: 'plan_started', plan_id: 'p', tasks_total: 4 },
      { type: 'plan_completed', plan_id: 'p', success: true },
    ]);
    again = applyEvent(again, { type: 'plan_started', plan_id: 'p' }, 5_000);
    expect(again.plans.p).toMatchObject({ phase: 'running', tasksTotal: 4, generation: 1, startedAtMs: 5_000 });
  });

  it("ends a task still running in a plan that already ended: counted failed, the plan's phase kept", () => {
    let run = fold([
      PLAN_STARTED,
      { type: 'plan_started', plan_id: 'q', tasks_total: 1 },
      TASK_STARTED,
      { type: 'plan_completed', plan_id: 'p', success: false },
      { type: 'plan_completed', plan_id: 'q', success: true },
    ]);
    const q = run.plans.q;
    run = applyEvent(run, { type: 'run_completed', outcome: 'failed', duration_ms: 500 }, 9_000);
    expect(run.tasks[KEY]).toMatchObject({ status: 'interrupted', finishedAtMs: 9_000 });
    expect(run.plans.p).toMatchObject({ phase: 'failed', tasksFailed: 1, finishedAtMs: 1_003 });
    expect(run.plans.q).toBe(q);
  });

  it('resumes a failed plan with the tasks that ended well, counting accepted and unverified ones', () => {
    let run = fold([
      { type: 'plan_started', plan_id: 'p', tasks_total: 5 },
      { type: 'task_started', plan_id: 'p', task_id: 'accepted', phase: 'implement' },
      { type: 'task_completed', plan_id: 'p', task_id: 'accepted', outcome: 'accepted_with_failures' },
      { type: 'task_started', plan_id: 'p', task_id: 'unverified', phase: 'implement' },
      { type: 'task_completed', plan_id: 'p', task_id: 'unverified', outcome: 'unverified' },
      { type: 'task_started', plan_id: 'p', task_id: 'failed', phase: 'implement' },
      { type: 'agent_output', agent_id: 'a', plan_id: 'p', task_id: 'failed', content: 'tried' },
      { type: 'task_completed', plan_id: 'p', task_id: 'failed', outcome: 'failed' },
      { type: 'task_blocked', plan_id: 'p', task_id: 'blocked', blocked_by: 'failed', reason: 'its dependency failed' },
      { type: 'plan_completed', plan_id: 'p', success: false },
    ]);
    expect(run.plans.p).toMatchObject({ tasksDone: 2, tasksFailed: 1, tasksAccepted: 1, tasksUnverified: 1 });
    expect(run.transcripts[taskKey('p', 'failed')]).toBeDefined();

    run = applyEvent(run, { type: 'plan_started', plan_id: 'p', tasks_total: 5 }, 9_000);
    expect(run.plans.p).toMatchObject({
      phase: 'running',
      generation: 1,
      tasksDone: 2,
      tasksFailed: 0,
      tasksAccepted: 1,
      tasksUnverified: 1,
      costUsd: 0,
      startedAtMs: 9_000,
      finishedAtMs: null,
      planChecks: [],
    });
    expect(Object.keys(run.tasks).sort()).toEqual([taskKey('p', 'accepted'), taskKey('p', 'unverified')]);
    expect(run.transcripts[taskKey('p', 'failed')]).toBeUndefined();
  });
});

describe('tasks', () => {
  it('a retry takes an accepted or unverified task back out of its counts', () => {
    for (const [outcome, count] of [
      ['accepted_with_failures', 'tasksAccepted'],
      ['unverified', 'tasksUnverified'],
    ] as const) {
      let run = fold([PLAN_STARTED, TASK_STARTED, { type: 'task_completed', plan_id: 'p', task_id: 't', outcome }]);
      expect(run.plans.p, outcome).toMatchObject({ tasksDone: 1, [count]: 1 });
      run = applyEvent(run, TASK_STARTED, 2_000);
      expect(run.tasks[KEY], outcome).toMatchObject({ status: 'active', attempts: 2 });
      expect(run.plans.p, outcome).toMatchObject({ tasksDone: 0, [count]: 0 });
    }
  });

  it("starts a task kept from the plan's last run as a first attempt, with its stats and transcript cleared", () => {
    let run = fold([
      { type: 'plan_started', plan_id: 'p', tasks_total: 2 },
      { type: 'task_started', plan_id: 'p', task_id: 'kept', phase: 'implement' },
      { type: 'agent_output', agent_id: 'a', plan_id: 'p', task_id: 'kept', content: 'first run' },
      { type: 'gate_result', plan_id: 'p', task_id: 'kept', gate: 'verify[0:test]', passed: true },
      { type: 'efficiency_event', plan_id: 'p', task_id: 'kept', metric: 'cost_usd', value: 0.5 },
      { type: 'task_completed', plan_id: 'p', task_id: 'kept', outcome: 'passed' },
      { type: 'task_started', plan_id: 'p', task_id: 'other', phase: 'implement' },
      { type: 'task_completed', plan_id: 'p', task_id: 'other', outcome: 'failed' },
      { type: 'plan_completed', plan_id: 'p', success: false },
      { type: 'plan_started', plan_id: 'p', tasks_total: 2 },
    ]);
    const kept = taskKey('p', 'kept');
    expect(run.plans.p).toMatchObject({ generation: 1, tasksDone: 1 });
    expect(run.transcripts[kept]?.entries).toHaveLength(1);

    run = applyEvent(run, { type: 'task_started', plan_id: 'p', task_id: 'kept', phase: 'implement' }, 9_000);
    expect(run.tasks[kept]).toMatchObject({
      status: 'active',
      attempts: 1,
      generation: 1,
      checks: [],
      costUsd: 0,
      startedAtMs: 9_000,
    });
    expect(run.transcripts[kept]).toBeUndefined();
    expect(run.plans.p!.tasksDone).toBe(0);
  });

  it('keeps the agent, tries and checks of a task the page met in a snapshot when its phase changes', () => {
    const reloaded = fromSnapshot(
      snapshot({
        plans: { p: planState('p') },
        tasks: { [KEY]: { task_id: 't', plan_id: 'p', phase: 'implement', outcome: null, title: 'Greet' } },
        agents: { a: agentState('a', { current_plan: 'p', current_task: 't' }) },
        gates: [{ plan_id: 'p', task_id: 't', gate: 'verify[0:test]', passed: true, ts_millis: 1 }],
      }),
    );
    expect(reloaded.tasks[KEY]!.generation).toBeUndefined();
    const run = applyEvent(reloaded, { type: 'task_started', plan_id: 'p', task_id: 't', phase: 'verify' }, 2_000);
    expect(run.tasks[KEY]).toMatchObject({
      title: 'Greet',
      status: 'active',
      phase: 'verify',
      attempts: 1,
      agentId: 'a',
      generation: 0,
      checks: [expect.objectContaining({ name: 'verify[0:test]', status: 'passed' })],
    });
    expect(run.tasks[KEY]!.tries?.map((t) => [t.attempt, t.state])).toEqual([[1, 'running']]);
  });

  it('keeps a task of a plan it does not know, with no plan to count it in', () => {
    let run = applyEvent(initialRunState(), TASK_STARTED, 1_000);
    expect(run.tasks[KEY]).toMatchObject({ status: 'active', attempts: 1, generation: 0 });
    run = applyEvent(run, { type: 'task_blocked', plan_id: 'p', task_id: 'b', blocked_by: 't' }, 2_000);
    expect(run.tasks[taskKey('p', 'b')]).toMatchObject({
      status: 'skipped',
      phase: 'blocked',
      blockedBy: 't',
      generation: 0,
    });
    expect(run.plans).toEqual({});
  });

  it('takes back a failed, accepted or unverified count when the task turns out blocked', () => {
    for (const outcome of ['failed', 'accepted_with_failures', 'unverified']) {
      let run = fold([PLAN_STARTED, { type: 'task_completed', plan_id: 'p', task_id: 't', outcome }]);
      run = applyEvent(run, { type: 'task_blocked', plan_id: 'p', task_id: 't' }, 2_000);
      expect(run.plans.p, outcome).toMatchObject({ tasksDone: 0, tasksFailed: 0, tasksAccepted: 0, tasksUnverified: 0 });
      expect(run.tasks[KEY], outcome).toMatchObject({
        status: 'skipped',
        phase: 'blocked',
        title: '',
        blockedBy: null,
        blockedReason: null,
      });
    }
  });
});

describe('agents and transcripts', () => {
  it('names an agent’s role by its model when it has none, else impl', () => {
    const run = fold([
      { type: 'agent_spawned', agent_id: 'a', role: '', model: 'glm-4.7' },
      { type: 'agent_spawned', agent_id: 'b', role: '' },
    ]);
    expect(run.agents.a).toMatchObject({ role: 'glm-4.7', model: 'glm-4.7', planId: null, taskId: null, attempt: 1 });
    expect(run.agents.b).toMatchObject({ role: 'impl', model: '' });
  });

  it('keeps the clock of an agent announced again on the same try, and starts one the snapshot had no time for', () => {
    let run = fold([spawned({ attempt: 1 })], undefined, 4_000);
    run = applyEvent(run, spawned({ attempt: 1 }), 6_000);
    expect(run.agents.a!.spawnedAtMs).toBe(4_000);

    const reloaded = fromSnapshot(snapshot({ agents: { a: agentState('a', { spawned_at_ms: 0 }) } }));
    expect(reloaded.agents.a!.spawnedAtMs).toBeNull();
    const respawned = applyEvent(reloaded, { type: 'agent_spawned', agent_id: 'a', role: 'impl', attempt: 1 }, 7_000);
    expect(respawned.agents.a!.spawnedAtMs).toBe(7_000);
  });

  it('starts the first try of a task whose agent it met only by a heartbeat, and keeps the clock the heartbeat set', () => {
    const heartbeat: WireDashboardEvent = {
      type: 'agent_heartbeat',
      agent_id: 'a',
      plan_id: 'p',
      task_id: 't',
      elapsed_ms: 500,
    };
    let run = fold([PLAN_STARTED, heartbeat], undefined, 5_000);
    expect(run.agents.a).toMatchObject({ role: 'impl', model: '', spawnedAtMs: 4_501 });
    expect(run.agents.a!.attempt).toBeUndefined();
    run = applyEvent(run, TASK_STARTED, 6_000);
    expect(run.tasks[KEY]).toMatchObject({ agentId: 'a', role: 'impl', model: '' });
    expect(run.tasks[KEY]!.tries?.map((t) => [t.attempt, t.state, t.model])).toEqual([[1, 'running', null]]);
    run = applyEvent(run, spawned({ attempt: 1 }), 7_000);
    expect(run.agents.a!.spawnedAtMs).toBe(4_501);
  });

  it('starts the first try of a task the page met in a snapshot', () => {
    const reloaded = fromSnapshot(
      snapshot({
        plans: { p: planState('p') },
        tasks: { [KEY]: { task_id: 't', plan_id: 'p', phase: 'implement', outcome: null } },
      }),
    );
    expect(reloaded.tasks[KEY]!.tries).toBeUndefined();
    const run = applyEvent(reloaded, spawned({ model: 'm', attempt: 1 }), 2_000);
    expect(run.tasks[KEY]).toMatchObject({ agentId: 'a', attempts: 1 });
    expect(run.tasks[KEY]!.tries?.map((t) => [t.attempt, t.state, t.model])).toEqual([[1, 'running', 'm']]);
  });

  it('draws one divider when a restart of the task already drew it for the new try', () => {
    const run = fold([
      PLAN_STARTED,
      TASK_STARTED,
      spawned({ attempt: 1 }),
      { type: 'agent_output', agent_id: 'a', plan_id: 'p', task_id: 't', content: 'first try' },
      { type: 'task_completed', plan_id: 'p', task_id: 't', outcome: 'failed' },
      TASK_STARTED,
      spawned({ attempt: 2 }),
    ]);
    expect(run.transcripts[KEY]!.entries).toEqual([
      { kind: 'raw', text: 'first try', malformed: false },
      { kind: 'divider', attempt: 2 },
    ]);
    expect(run.tasks[KEY]!.attempts).toBe(2);
  });

  it('drops unscreened content from every transcript when its agent ends, and when the run ends', () => {
    const unscreened = (taskId: string): WireDashboardEvent => ({
      type: 'agent_output',
      agent_id: 'a',
      plan_id: 'p',
      task_id: taskId,
      content:
        STREAM_RECORD_PREFIX +
        JSON.stringify({ kind: 'text', live: true, screened: false, attempt: 1, payload: { text: 'draft' } }),
    });
    const run = fold([
      { type: 'plan_started', plan_id: 'p', tasks_total: 3 },
      TASK_STARTED,
      { type: 'task_started', plan_id: 'p', task_id: 'u', phase: 'implement' },
      spawned(),
      { type: 'agent_output', agent_id: 'a', plan_id: 'p', task_id: 'v', content: 'screened' },
      unscreened('t'),
      unscreened('u'),
    ]);
    const kinds = (state: RunState) =>
      Object.fromEntries(Object.entries(state.transcripts).map(([key, t]) => [key, t.entries.map((e) => e.kind)]));
    expect(kinds(run)).toEqual({ 'p/v': ['raw'], 'p/t': ['unscreened'], 'p/u': ['unscreened'] });
    for (const end of [
      { type: 'agent_completed', agent_id: 'a' },
      { type: 'run_completed', outcome: 'failed', duration_ms: 10 },
    ] as WireDashboardEvent[]) {
      const ended = applyEvent(run, end, 2_000);
      expect(kinds(ended), end.type).toEqual({ 'p/v': ['raw'], 'p/t': [], 'p/u': [] });
      expect(ended.transcripts['p/v'], end.type).toBe(run.transcripts['p/v']);
    }
  });

  it("files output that names no task under its agent's task, and drops output with no task to file it under", () => {
    let run = fold([
      PLAN_STARTED,
      TASK_STARTED,
      spawned(),
      { type: 'agent_spawned', agent_id: 'idle', role: 'impl' },
      { type: 'agent_spawned', agent_id: 'planOnly', plan_id: 'p', role: 'impl' },
    ]);
    run = applyEvent(run, { type: 'agent_output', agent_id: 'a', content: 'hello' }, 2_000);
    expect(run.transcripts[KEY]!.entries).toEqual([{ kind: 'raw', text: 'hello', malformed: false }]);
    for (const agentId of ['idle', 'planOnly', 'nobody']) {
      expect(applyEvent(run, { type: 'agent_output', agent_id: agentId, content: 'lost' }, 2_001), agentId).toBe(run);
    }
  });
});

describe('checks', () => {
  it('keeps checks without an index after the indexed ones, in the order they began', () => {
    const run = fold([
      PLAN_STARTED,
      TASK_STARTED,
      { type: 'gate_rung_started', plan_id: 'p', task_id: 't', rung_name: 'fmt' },
      { type: 'gate_rung_started', plan_id: 'p', task_id: 't', rung_name: 'clippy' },
      { type: 'gate_rung_started', plan_id: 'p', task_id: 't', rung_name: 'verify[0]' },
      { type: 'gate_result', plan_id: 'p', task_id: 't', gate: 'fmt', passed: true },
    ]);
    expect(run.tasks[KEY]!.checks.map((c) => [c.name, c.status])).toEqual([
      ['verify[0]', 'running'],
      ['fmt', 'passed'],
      ['clippy', 'running'],
    ]);
  });

  it('reads a plan check step that names no step, count or name as a one-step check', () => {
    const run = fold([
      PLAN_STARTED,
      { type: 'plan_check_finished', plan_id: 'p', passed: false },
      { type: 'plan_check_finished', plan_id: 'p', passed: true, step: 2 },
    ]);
    expect(run.plans.p!.planChecks).toEqual([
      { step: 1, steps: 1, name: null, passed: false },
      { step: 2, steps: 2, name: null, passed: true },
    ]);
  });
});

describe('tries', () => {
  it('settles the latest try when the settlement names none, and a settlement with no verdict as failed', () => {
    const run = fold([
      PLAN_STARTED,
      TASK_STARTED,
      spawned({ model: 'm', attempt: 1 }),
      spawned({ model: 'm', attempt: 2 }),
      { type: 'attempt_settled', plan_id: 'p', task_id: 't' },
    ]);
    const unsettled = { failedCheck: null, detail: null, costUsd: null, durationMs: null, climbed: false };
    expect(run.tasks[KEY]!.tries).toEqual([
      { attempt: 1, model: 'm', state: 'failed', ...unsettled },
      { attempt: 2, model: 'm', state: 'failed', ...unsettled },
    ]);
  });

  it('settles the first try of a task whose agent it never saw, live or after a reload', () => {
    const settled: WireDashboardEvent = {
      type: 'attempt_settled',
      plan_id: 'p',
      task_id: 't',
      verdict: 'passed',
      model: 'x',
    };
    const live = fold([PLAN_STARTED, TASK_STARTED, settled]);
    expect(live.tasks[KEY]!.tries?.map((t) => [t.attempt, t.state, t.model])).toEqual([[1, 'passed', 'x']]);
    expect(live.tasks[KEY]!.attempts).toBe(1);

    const reloaded = fromSnapshot(
      snapshot({
        plans: { p: planState('p') },
        tasks: { [KEY]: { task_id: 't', plan_id: 'p', phase: 'implement', outcome: null } },
      }),
    );
    const run = applyEvent(reloaded, { ...settled, attempt: 2 }, 2_000);
    expect(run.tasks[KEY]!.tries?.map((t) => [t.attempt, t.state, t.model])).toEqual([[2, 'passed', 'x']]);
    expect(run.tasks[KEY]!.attempts).toBe(1);
  });

  it("keeps a try's model when its agent is announced again without one", () => {
    const run = fold([
      PLAN_STARTED,
      TASK_STARTED,
      spawned({ model: 'glm-4.7', attempt: 1 }),
      spawned({ attempt: 1 }),
    ]);
    expect(run.tasks[KEY]!.tries?.map((t) => [t.attempt, t.model])).toEqual([[1, 'glm-4.7']]);
  });
});

describe('SPENT: settled tries, the running tries’ calls so far, what a resume carried (§4.8)', () => {
  it("drops a try's calls so far when that try settles, and keeps another try's", () => {
    const run = fold([
      PLAN_STARTED,
      TASK_STARTED,
      spawned({ attempt: 2 }),
      { type: 'call_cost', plan_id: 'p', task_id: 't', attempt: 2, attempt_cost_usd: 0.25 },
    ]);
    expect(run.plans.p!.liveTries).toEqual({ 't/2': { callsUsd: 0.25, refusedUsd: 0 } });
    const settled = (attempt: number): WireDashboardEvent => ({
      type: 'attempt_settled',
      plan_id: 'p',
      task_id: 't',
      attempt,
    });
    const other = applyEvent(run, settled(1), 3_000);
    expect(other.plans.p!.liveTries).toEqual({ 't/2': { callsUsd: 0.25, refusedUsd: 0 } });
    expect(runSpentUsd(other, 'p')).toBe(0.25);
    const own = applyEvent(run, settled(2), 3_000);
    expect(own.plans.p!.liveTries).toEqual({});
    expect(runSpentUsd(own, 'p')).toBe(0);
  });

  it("keeps a try's largest figure so far, and counts calls only while the plan runs", () => {
    const call = (soFar: number): WireDashboardEvent => ({
      type: 'call_cost',
      plan_id: 'p',
      task_id: 't',
      attempt: 1,
      attempt_cost_usd: soFar,
    });
    const run = fold([PLAN_STARTED, TASK_STARTED, call(0.5), call(0.25)]);
    expect(runSpentUsd(run, 'p')).toBe(0.5);
    const ended = fold([{ type: 'plan_completed', plan_id: 'p', success: false }], run);
    expect(applyEvent(ended, call(1), 9_000)).toBe(ended);
    expect(runSpentUsd(ended, 'p')).toBe(0.5);
  });

  it('counts a call that names no try toward the first, and ignores one with no price', () => {
    const run = fold([PLAN_STARTED, TASK_STARTED]);
    expect(applyEvent(run, { type: 'call_cost', plan_id: 'p', task_id: 't', attempt: 1, cost_usd: null }, 2_000)).toBe(run);
    const priced = applyEvent(run, { type: 'call_cost', plan_id: 'p', task_id: 't', attempt_cost_usd: 0.5 }, 2_000);
    expect(priced.plans.p!.liveTries).toEqual({ 't/1': { callsUsd: 0.5, refusedUsd: 0 } });
    expect(runSpentUsd(priced, 'p')).toBe(0.5);
  });

  it('takes what a resume carried at once when the plan already runs', () => {
    const run = fold([PLAN_STARTED, { type: 'budget_carried', plan_id: 'p', carried_usd: 1.5 }]);
    expect(run.plans.p!.carriedUsd).toBe(1.5);
    expect(run.carried).toBeUndefined();
    expect(runSpentUsd(run, 'p')).toBe(1.5);
  });

  // bug-1b238f: the server's fold (crates/roko-core/src/dashboard_snapshot.rs) sets a plan's carried spend at
  // `budget_carried` and resets it, with the rest of SPENT, at `plan_set_loaded` for a plan not running.
  it('starts a fresh run after a resumed one at nothing carried, before any call', () => {
    const run = fold([
      { type: 'budget_carried', plan_id: 'p', carried_usd: 1.5 },
      PLAN_STARTED,
      { type: 'plan_completed', plan_id: 'p', success: true },
      { type: 'run_completed', outcome: 'succeeded', duration_ms: 1_000 },
      { type: 'plan_set_loaded', plans: [{ plan_id: 'p', title: 'P', tasks_total: 1, wave: 0, depends_on: [], conflicts_with: [] }] },
      PLAN_STARTED,
    ]);
    expect(runSpentUsd(run, 'p')).toBe(0);
  });

  it('counts what a resume carried from the moment roko says it, before the plan starts', () => {
    const set: WireDashboardEvent = { type: 'plan_set_loaded', plans: [{ plan_id: 'p', title: 'P', tasks_total: 1, wave: 0, depends_on: [], conflicts_with: [] }] };
    const run = fold([set, { type: 'budget_carried', plan_id: 'p', carried_usd: 1.5 }]);
    expect(runSpentUsd(run, 'p')).toBe(1.5);
    expect(runSpentUsd(fold([PLAN_STARTED], run), 'p')).toBe(1.5);
    // A plan set announced after it starts the plan's spend over, as the server's does.
    expect(runSpentUsd(fold([set, PLAN_STARTED], run), 'p')).toBe(0);
  });

  it("keeps counting the run's spend when its plan runs again within the run, as the server's does", () => {
    // The operator runs a failed plan again before the run ends (gap-c002bb): no plan set comes before its start.
    const run = fold([
      { type: 'plan_set_loaded', plans: [{ plan_id: 'p', title: 'P', tasks_total: 1, wave: 0, depends_on: [], conflicts_with: [] }] },
      PLAN_STARTED,
      TASK_STARTED,
      { type: 'efficiency_event', plan_id: 'p', task_id: 't', attempt: 1, metric: 'cost_usd', value: 0.25 },
      { type: 'plan_completed', plan_id: 'p', success: false },
      PLAN_STARTED,
      TASK_STARTED,
      { type: 'call_cost', plan_id: 'p', task_id: 't', attempt: 2, attempt_cost_usd: 0.125 },
    ]);
    expect(runSpentUsd(run, 'p')).toBe(0.375);
  });

  it('reads the carried spend and the running tries’ calls from a snapshot, as the live fold counts them', () => {
    const live = fold([
      { type: 'plan_set_loaded', plans: [{ plan_id: 'p', title: 'P', tasks_total: 1, wave: 0, depends_on: [], conflicts_with: [] }] },
      { type: 'budget_carried', plan_id: 'p', carried_usd: 1.5 },
      PLAN_STARTED,
      TASK_STARTED,
      spawned({ attempt: 1 }),
      { type: 'call_cost', plan_id: 'p', task_id: 't', attempt: 1, attempt_cost_usd: 0.25 },
    ]);
    const reloaded = fromSnapshot(
      snapshot({
        plans: { p: planState('p', { carried_usd: 1.5, live_tries: { 't/1': { calls_usd: 0.25 } } }) },
        tasks: { [KEY]: { task_id: 't', plan_id: 'p', phase: 'implement', outcome: null } },
      }),
    );
    expect(runSpentUsd(live, 'p')).toBe(1.75);
    expect(runSpentUsd(reloaded, 'p')).toBe(1.75);
    // The try's own cost then counts in place of its calls, on both.
    const costRow: WireDashboardEvent = {
      type: 'efficiency_event',
      plan_id: 'p',
      task_id: 't',
      attempt: 1,
      metric: 'cost_usd',
      value: 0.25,
    };
    expect(runSpentUsd(applyEvent(live, costRow, 9_000), 'p')).toBe(1.75);
    expect(runSpentUsd(applyEvent(reloaded, costRow, 9_000), 'p')).toBe(1.75);
  });

  it('counts a call refused before a failover once: in the plan’s cost as a side call, not again in its try’s calls', () => {
    // The server's run_spent_counts_a_call_refused_before_failover_once, with its figures.
    const refused = 'side_call_usd.failover_refused';
    for (const attempt of [1, undefined]) {
      const call = (n: number, soFar: number): WireDashboardEvent => ({
        type: 'call_cost',
        plan_id: 'p',
        task_id: 't',
        attempt: n,
        attempt_cost_usd: soFar,
      });
      const row = (metric: string, value: number, named?: number): WireDashboardEvent => ({
        type: 'efficiency_event',
        plan_id: 'p',
        task_id: 't',
        ...(named === undefined ? {} : { attempt: named }),
        metric,
        value,
      });
      let run = fold([PLAN_STARTED, TASK_STARTED, call(1, 0.25), row(refused, 0.25, attempt)]);
      expect(runSpentUsd(run, 'p'), `${attempt}`).toBe(0.25);
      run = fold([call(1, 0.375)], run);
      expect(runSpentUsd(run, 'p'), `${attempt}`).toBe(0.375);
      // It settles at $0.125, its own calls without the refused one.
      run = fold([{ type: 'attempt_settled', plan_id: 'p', task_id: 't', attempt: 1 }, row('cost_usd', 0.125)], run);
      expect(runSpentUsd(run, 'p'), `${attempt}`).toBe(0.375);
      run = fold([call(2, 0.5)], run);
      expect(runSpentUsd(run, 'p'), `${attempt}`).toBe(0.875);
    }
  });

  it('counts a side call in the plan’s spend, and no other metric that names dollars', () => {
    const row = (metric: string, value: number): WireDashboardEvent => ({
      type: 'efficiency_event',
      plan_id: 'p',
      task_id: 't',
      metric,
      value,
    });
    const run = fold([
      PLAN_STARTED,
      row('side_call_usd.helper', 0.125),
      row('side_call_usd.audit', 0.25),
      row('side_call_usd.', 1),
      row('budget_remaining_usd', 4),
    ]);
    expect(runSpentUsd(run, 'p')).toBe(0.375);
  });

  it('keeps counting a try’s calls past a cost row that names no try, until the try settles, as the server’s does', () => {
    const run = fold([
      PLAN_STARTED,
      TASK_STARTED,
      { type: 'call_cost', plan_id: 'p', task_id: 't', attempt: 1, attempt_cost_usd: 0.25 },
      { type: 'efficiency_event', plan_id: 'p', task_id: 't', metric: 'cost_usd', value: 0.125 },
    ]);
    expect(runSpentUsd(run, 'p')).toBe(0.375);
    const settled = applyEvent(run, { type: 'attempt_settled', plan_id: 'p', task_id: 't', attempt: 1 }, 9_000);
    expect(runSpentUsd(settled, 'p')).toBe(0.125);
  });

  it("counts tokens on the task and its agent without touching the spend or the try's calls", () => {
    const run = fold([
      PLAN_STARTED,
      TASK_STARTED,
      spawned(),
      { type: 'call_cost', plan_id: 'p', task_id: 't', attempt: 1, attempt_cost_usd: 0.1 },
      { type: 'efficiency_event', plan_id: 'p', task_id: 't', metric: 'output_tokens', value: 7 },
      { type: 'efficiency_event', plan_id: 'p', task_id: 't', metric: 'output_tokens', value: 5 },
    ]);
    expect(run.tasks[KEY]).toMatchObject({ outputTokens: 12, inputTokens: 0, costUsd: 0 });
    expect(run.agents.a).toMatchObject({ outputTokens: 12, inputTokens: 0, costUsd: 0 });
    expect(run.plans.p!.costUsd).toBe(0);
    expect(run.plans.p!.liveTries).toEqual({ 't/1': { callsUsd: 0.1, refusedUsd: 0 } });
    expect(runSpentUsd(run, 'p')).toBe(0.1);
  });

  it("leaves a task's and its agent's cost to the task's own tries: a side call is the plan's spend", () => {
    const run = fold([
      PLAN_STARTED,
      TASK_STARTED,
      spawned(),
      { type: 'efficiency_event', plan_id: 'p', task_id: 't', attempt: 1, metric: 'side_call_usd.helper', value: 0.25 },
    ]);
    expect(run.tasks[KEY]!.costUsd).toBe(0);
    expect(run.agents.a!.costUsd).toBe(0);
    expect(runSpentUsd(run, 'p')).toBe(0.25);
  });

  it("leaves out spend outside the plan's run, such as writing or revising the plan", () => {
    const run = fold([
      { type: 'plan_set_loaded', plans: [{ plan_id: 'hello', title: 'hello', tasks_total: 1, wave: 0, depends_on: [], conflicts_with: [] }] },
      { type: 'efficiency_event', plan_id: 'hello', task_id: 'generate', metric: 'cost_usd', value: 0.5 },
      { type: 'plan_started', plan_id: 'hello', tasks_total: 1 },
      { type: 'task_started', plan_id: 'hello', task_id: 'T1', phase: 'implement' },
      { type: 'efficiency_event', plan_id: 'hello', task_id: 'T1', metric: 'cost_usd', value: 0.25 },
      { type: 'task_completed', plan_id: 'hello', task_id: 'T1', outcome: 'passed' },
      { type: 'plan_completed', plan_id: 'hello', success: true },
      { type: 'run_completed', outcome: 'succeeded', duration_ms: 1_000 },
      { type: 'efficiency_event', plan_id: 'hello', task_id: 'revise', metric: 'cost_usd', value: 1 },
    ]);
    expect(run.plans.hello!.costUsd).toBe(0.25);
    expect(runSpentUsd(run, 'hello')).toBe(0.25);
  });

  it("cost restarts with each run of the plan, and after a reload is the plan's own, never the lifetime total", () => {
    const cost = (value: number): WireDashboardEvent => ({
      type: 'efficiency_event',
      plan_id: 'hello',
      task_id: 'T1',
      metric: 'cost_usd',
      value,
    });
    const start: WireDashboardEvent[] = [
      { type: 'plan_set_loaded', plans: [{ plan_id: 'hello', title: 'hello', tasks_total: 1, wave: 0, depends_on: [], conflicts_with: [] }] },
      { type: 'plan_started', plan_id: 'hello', tasks_total: 1 },
      { type: 'task_started', plan_id: 'hello', task_id: 'T1', phase: 'implement' },
    ];
    const first = fold([
      ...start,
      cost(4),
      cost(6),
      { type: 'task_completed', plan_id: 'hello', task_id: 'T1', outcome: 'passed' },
      { type: 'plan_completed', plan_id: 'hello', success: true },
      { type: 'run_completed', outcome: 'succeeded', duration_ms: 1_000 },
    ]);
    expect(runSpentUsd(first, 'hello')).toBe(10);
    const second = fold(start, first);
    expect(runSpentUsd(second, 'hello')).toBe(0);
    expect(runSpentUsd(fold([cost(0.25)], second), 'hello')).toBe(0.25);

    const reloaded = fromSnapshot(
      snapshot({
        plans: { hello: planState('hello', { tasks_total: 2, tasks_done: 1, started_at_ms: 500, cost_usd: 0.21 }) },
        stats: { cost_usd_total: 10.21, total_input_tokens: 0, total_output_tokens: 0 },
      }),
    );
    expect(runSpentUsd(reloaded, 'hello')).toBe(0.21);
  });
});

// gap-2cd0ec: TIME's carried part moves as SPENT's does. roko says how long a resumed run's earlier parts ran in the
// same `budget_carried` as their spend, the server's snapshot keeps it (`carried_ms`), and a plan set that starts the
// plan over drops it.
describe('TIME: what a resume carried of its earlier parts’ run time (§4.8)', () => {
  const carried: WireDashboardEvent = { type: 'budget_carried', plan_id: 'p', carried_usd: 1.5, carried_ms: 60_000 };
  const set: WireDashboardEvent = { type: 'plan_set_loaded', plans: [{ plan_id: 'p', title: 'P', tasks_total: 1, wave: 0, depends_on: [], conflicts_with: [] }] };
  // TIME at 1 s after the plan started, counted from its start.
  const timeOf = (run: RunState) => runClock(run, 'p', null, run.plans.p!.startedAtMs! + 1_000)?.ms;

  it('takes it at once when the page knows the plan, and as the plan starts when it does not', () => {
    expect(fold([PLAN_STARTED, carried]).plans.p!.carriedMs).toBe(60_000);
    const said = fold([set, carried]);
    expect(said.plans.p!.carriedMs).toBe(60_000);
    expect(timeOf(fold([PLAN_STARTED], said))).toBe(61_000);
    // A page that missed the plan set: the plan takes it as it starts.
    const unknown = fold([carried]);
    expect(unknown.carried).toEqual({ p: { usd: 1.5, ms: 60_000 } });
    const started = fold([PLAN_STARTED], unknown);
    expect(started.carried).toEqual({});
    expect(timeOf(started)).toBe(61_000);
    // A plan set announced after it starts the plan over, as the server's does.
    expect(timeOf(fold([set, PLAN_STARTED], said))).toBe(1_000);
  });

  it('carries none into a fresh run after a resumed one', () => {
    const run = fold([
      set,
      carried,
      PLAN_STARTED,
      { type: 'plan_completed', plan_id: 'p', success: true },
      { type: 'run_completed', outcome: 'succeeded', duration_ms: 1_000 },
      set,
      PLAN_STARTED,
    ]);
    expect(run.plans.p!.carriedMs).toBeUndefined();
    expect(timeOf(run)).toBe(1_000);
  });

  it('reads it from a snapshot, as the live fold counts it', () => {
    const live = fold([set, carried, PLAN_STARTED]);
    const reloaded = fromSnapshot(
      snapshot({ plans: { p: planState('p', { carried_usd: 1.5, carried_ms: 60_000, started_at_ms: 1_002 }) } }),
    );
    expect(reloaded.plans.p!.carriedMs).toBe(60_000);
    expect(timeOf(reloaded)).toBe(timeOf(live));
  });
});

describe('reload from a snapshot', () => {
  it('reads every plan phase the server writes, a live plan as running whatever its phase says', () => {
    const phases: [string, boolean, string][] = [
      ['pending', false, 'pending'],
      ['completed', false, 'completed'],
      ['complete', false, 'completed'],
      ['failed', false, 'failed'],
      ['cancelled', false, 'cancelled'],
      ['started', false, 'pending'],
      ['failed', true, 'running'],
    ];
    const plans = Object.fromEntries(
      phases.map(([phase, active], i) => [`p${i}`, planState(`p${i}`, { phase, active })]),
    );
    const run = fromSnapshot(snapshot({ plans }));
    expect(phases.map((_, i) => run.plans[`p${i}`]!.phase)).toEqual(phases.map(([, , expected]) => expected));
  });

  it('reads a plan check step with no name as unnamed', () => {
    const run = fromSnapshot(
      snapshot({ plans: { p: planState('p', { plan_checks: [{ step: 1, steps: 1, name: '', passed: true }] }) } }),
    );
    expect(run.plans.p!.planChecks).toEqual([{ step: 1, steps: 1, name: null, passed: true }]);
  });

  it("links each agent to its task, its role by its model else impl, and a failed task's tries as failed", () => {
    const run = fromSnapshot(
      snapshot({
        plans: { p: planState('p', { tasks_total: 2 }) },
        tasks: {
          [KEY]: { task_id: 't', plan_id: 'p', phase: 'implement', outcome: null },
          [taskKey('p', 'u')]: { task_id: 'u', plan_id: 'p', phase: 'completed', outcome: 'gate_failed' },
        },
        agents: {
          a: agentState('a', { role: '', model: 'glm-4.7', current_plan: 'p', current_task: 't', attempt: 0 }),
          b: agentState('b', { role: '', model: '', current_plan: 'p', current_task: 'u', attempt: 2, active: false }),
          c: agentState('c', { role: 'reviewer', model: 'm' }),
        },
      }),
    );
    expect(run.agents.a).toMatchObject({ role: 'glm-4.7', attempt: 1, planId: 'p', taskId: 't' });
    expect(run.agents.b).toMatchObject({ role: 'impl', attempt: 2 });
    expect(run.agents.c).toMatchObject({ role: 'reviewer', planId: null, taskId: null });
    expect(run.tasks[KEY]).toMatchObject({ agentId: 'a', role: 'glm-4.7', model: 'glm-4.7', attempts: 1 });
    expect(run.tasks[KEY]!.tries?.map((t) => [t.attempt, t.state, t.model])).toEqual([[1, 'running', 'glm-4.7']]);
    const u = run.tasks[taskKey('p', 'u')]!;
    expect(u).toMatchObject({ status: 'failed', agentId: 'b', role: 'impl', model: '', attempts: 2 });
    expect(u.tries?.map((t) => [t.attempt, t.state, t.model])).toEqual([
      [1, 'failed', null],
      [2, 'failed', null],
    ]);
  });

  it("reads each check's latest verdict, with its output when the snapshot has it, and skips unknown tasks' checks", () => {
    const run = fromSnapshot(
      snapshot({
        plans: { p: planState('p') },
        tasks: { [KEY]: { task_id: 't', plan_id: 'p', phase: 'completed', outcome: 'gate_failed' } },
        gates: [
          { plan_id: 'p', task_id: 't', gate: 'verify[0:test]', passed: true, ts_millis: 1 },
          { plan_id: 'p', task_id: 't', gate: 'verify[1:lint]', passed: false, ts_millis: 2 },
          { plan_id: 'p', task_id: 't', gate: 'verify[0:test]', passed: false, ts_millis: 3 },
          { plan_id: 'p', task_id: 'gone', gate: 'verify[0:test]', passed: true, ts_millis: 4 },
        ],
        task_gate_outputs: [{ plan_id: 'p', task_id: 't', gate: 'verify[0:test]', passed: false, lines: ['boom', 'bang'] }],
      }),
    );
    expect(run.tasks[KEY]!.checks).toEqual([
      { name: 'verify[0:test]', index: 0, phase: 'test', status: 'failed', output: 'boom\nbang' },
      { name: 'verify[1:lint]', index: 1, phase: 'lint', status: 'failed', output: '' },
    ]);
    expect(run.tasks[taskKey('p', 'gone')]).toBeUndefined();
  });

  it("keeps a finished task's screened output, and an agent whose task the snapshot no longer holds", () => {
    const run = fromSnapshot(
      snapshot({
        plans: { p: planState('p', { phase: 'completed', active: false }) },
        tasks: { [taskKey('p', 'done')]: { task_id: 'done', plan_id: 'p', phase: 'completed', outcome: 'passed' } },
        agents: { a: agentState('a', { active: false, current_plan: 'p', current_task: 'gone' }) },
        task_outputs: { done: ['all good'] },
      }),
    );
    expect(run.transcripts[taskKey('p', 'done')]!.entries).toEqual([{ kind: 'raw', text: 'all good', malformed: false }]);
    expect(run.agents.a).toMatchObject({ planId: 'p', taskId: 'gone', active: false });
    expect(Object.keys(run.tasks)).toEqual([taskKey('p', 'done')]);
  });

  it('keeps a transcript only for a task id that one plan holds', () => {
    const run = fromSnapshot(
      snapshot({
        plans: { p: planState('p'), q: planState('q') },
        tasks: {
          [KEY]: { task_id: 't', plan_id: 'p', phase: 'implement', outcome: null },
          [taskKey('q', 't')]: { task_id: 't', plan_id: 'q', phase: 'implement', outcome: null },
          [taskKey('p', 'solo')]: { task_id: 'solo', plan_id: 'p', phase: 'implement', outcome: null },
        },
        task_outputs: { t: ['whose?'], solo: ['mine'], ghost: ['nobody’s'] },
      }),
    );
    expect(Object.keys(run.transcripts)).toEqual([taskKey('p', 'solo')]);
    expect(run.transcripts[taskKey('p', 'solo')]!.entries).toEqual([{ kind: 'raw', text: 'mine', malformed: false }]);
  });
});

describe('the fold as a whole', () => {
  const WIRE = join(dirname(fileURLToPath(import.meta.url)), '..', 'test', 'wire');
  const frames = (name: string): WireDashboardFrame[] =>
    readFileSync(join(WIRE, name), 'utf8')
      .split('\n')
      .filter((line) => line.trim() !== '')
      .map((line) => JSON.parse(line) as WireDashboardFrame);
  const FRAMES = frames('run-events.jsonl');
  /** A run that stops and resumes, a fresh run after it, and its plan run again within it: every part of SPENT. */
  const RESUME = frames('resume-events.jsonl');
  const SNAPSHOT = JSON.parse(readFileSync(join(WIRE, 'dashboard-snapshot.json'), 'utf8')) as WireDashboardSnapshot;

  /** `value`, frozen all the way down, so that any write to it throws. */
  function deepFreeze<T>(value: T): T {
    if (value && typeof value === 'object' && !Object.isFrozen(value)) {
      Object.freeze(value);
      for (const inner of Object.values(value)) deepFreeze(inner);
    }
    return value;
  }

  /** An event of each type the fold reads, on top of the golden run: a retry, a block and a resume among them. */
  const EDGES: WireDashboardEvent[] = [
    { type: 'budget_carried', plan_id: 'p', carried_usd: 1 },
    { type: 'plan_set_loaded', plans: [{ plan_id: 'p', title: 'P', tasks_total: 3, wave: 0, depends_on: [], conflicts_with: [] }] },
    PLAN_STARTED,
    TASK_STARTED,
    spawned({ model: 'm', attempt: 1 }),
    { type: 'agent_heartbeat', agent_id: 'a', plan_id: 'p', task_id: 't', elapsed_ms: 5 },
    { type: 'agent_output', agent_id: 'a', content: 'hello' },
    { type: 'task_phase_changed', plan_id: 'p', task_id: 't', old_phase: 'implement', new_phase: 'verify' },
    { type: 'gate_rung_started', plan_id: 'p', task_id: 't', rung_name: 'verify[0:test]' },
    { type: 'gate_output_line', plan_id: 'p', task_id: 't', gate: 'verify[0:test]', line: 'ok' },
    { type: 'gate_result', plan_id: 'p', task_id: 't', gate: 'verify[0:test]', passed: false },
    { type: 'call_cost', plan_id: 'p', task_id: 't', attempt: 1, attempt_cost_usd: 0.1 },
    { type: 'efficiency_event', plan_id: 'p', task_id: 't', metric: 'cost_usd', value: 0.1 },
    { type: 'attempt_settled', plan_id: 'p', task_id: 't', attempt: 1, verdict: 'gate_failed' },
    spawned({ model: 'm', attempt: 2 }),
    { type: 'agent_completed', agent_id: 'a' },
    { type: 'task_completed', plan_id: 'p', task_id: 't', outcome: 'passed' },
    TASK_STARTED,
    { type: 'task_blocked', plan_id: 'p', task_id: 'b', blocked_by: 't', reason: 'its dependency failed' },
    { type: 'plan_check_finished', plan_id: 'p', passed: true, step: 1, steps: 1, name: 'runs' },
    { type: 'error', message: 'oops' },
    { type: 'plan_completed', plan_id: 'p', success: false },
    { type: 'run_completed', outcome: 'failed', duration_ms: 50 },
    PLAN_STARTED,
  ];

  it('never changes a state it is given: live, after a reload, and over every edge above', () => {
    const foldFrozen = (events: readonly WireDashboardEvent[], from: RunState): RunState =>
      events.reduce((run, event, i) => applyEvent(deepFreeze(run), event, 1_000 + i), from);
    expect(() => foldFrozen([...FRAMES, ...EDGES, ...RESUME], initialRunState())).not.toThrow();
    expect(() => foldFrozen([...FRAMES, ...EDGES, ...RESUME], fromSnapshot(SNAPSHOT))).not.toThrow();
  });

  it('leaves the state as it is for an event about a plan, task or agent it does not know', () => {
    const run = fold([PLAN_STARTED, TASK_STARTED, spawned()]);
    const unknown: WireDashboardEvent[] = [
      { type: 'plan_completed', plan_id: 'q', success: true },
      { type: 'plan_check_finished', plan_id: 'q', passed: true, step: 1, steps: 1 },
      { type: 'task_phase_changed', plan_id: 'p', task_id: 'u', old_phase: 'implement', new_phase: 'verify' },
      { type: 'gate_rung_started', plan_id: 'p', task_id: 'u', rung_name: 'verify[0:test]' },
      { type: 'gate_output_line', plan_id: 'p', task_id: 'u', gate: 'verify[0:test]', line: 'ok' },
      { type: 'gate_result', plan_id: 'p', task_id: 'u', gate: 'verify[0:test]', passed: true },
      { type: 'attempt_settled', plan_id: 'p', task_id: 'u', attempt: 1, verdict: 'passed' },
      { type: 'call_cost', plan_id: 'q', task_id: 'u', attempt: 1, attempt_cost_usd: 0.1 },
      { type: 'efficiency_event', plan_id: 'q', task_id: 'u', attempt: 1, metric: 'side_call_usd.helper', value: 0.1 },
      { type: 'agent_completed', agent_id: 'b' },
    ];
    for (const event of unknown) expect(applyEvent(run, event, 9_000), event.type).toBe(run);
  });

  it("counts the calls of a running plan's task it holds no record of, as the server's does", () => {
    // After a reload, say: the snapshot's plans hold SPENT's parts, whatever its tasks hold.
    const run = fold([PLAN_STARTED, { type: 'call_cost', plan_id: 'p', task_id: 'u', attempt: 1, attempt_cost_usd: 0.1 }]);
    expect(runSpentUsd(run, 'p')).toBe(0.1);
    const settled = applyEvent(run, { type: 'attempt_settled', plan_id: 'p', task_id: 'u', attempt: 1 }, 9_000);
    expect(runSpentUsd(settled, 'p')).toBe(0);
    expect(settled.tasks).toEqual(run.tasks);
  });

  it('leaves the state as it is for an event it does not read, whatever its type is called', () => {
    const run = fold(FRAMES);
    const types = ['plan_check_started', 'event_log_entry', 'snapshot_rebased', 'constructor', 'toString', '__proto__'];
    for (const type of types) {
      expect(applyEvent(run, { type } as unknown as WireDashboardEvent, 9_000), type).toBe(run);
    }
  });
});
