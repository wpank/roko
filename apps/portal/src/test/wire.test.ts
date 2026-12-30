// @vitest-environment jsdom
/**
 * The portal reads a run as roko serve sends it (golden wire replies).
 *
 * The files in ./wire/ hold one Graph run of a two-task plan: T1 fails its check once and passes on a second try, T2
 * passes at once, and the plan's two-step check passes.
 * - run-events.jsonl (each event as GET /api/events frames it) and dashboard-snapshot.json (what the same events fold
 *   into on the server: GET /api/statehub/snapshot's `state`) are written from roko's own types by roko-core's
 *   tests/portal_wire.rs, which fails when roko's shapes no longer match them; `ROKO_UPDATE_PORTAL_WIRE=1 cargo test
 *   -p roko-core --test portal_wire` rewrites them.
 * - plan-tasks.json (GET /api/plans/{id}/tasks) and plan-detail.json (GET /api/plans/{id}) are the replies those
 *   routes send for the same plan and run, written by roko-serve's routes/plans/tests.rs
 *   (`the_portal_s_golden_plan_replies_match_what_serve_sends`), which fails when the replies no longer match them;
 *   `ROKO_UPDATE_PORTAL_WIRE=1 cargo test -p roko-serve --lib the_portal_s_golden_plan_replies_match_what_serve_sends`
 *   rewrites them.
 *
 * - resume-events.jsonl and resume-states.jsonl, from the same roko-core test, hold a plan's next runs, around which
 *   SPENT's parts move: a run that stops and resumes, a fresh run after it, and that run's plan run again before it
 *   ends; after each event, what a reload reads of the hub's snapshot and the run's SPENT as roko counts it
 *   (`run_spent_usd`).
 * - stops-events.jsonl and stops-states.jsonl, from the same roko-core test, hold two runs that end other than by
 *   passing: a stop, a cleanup that leaves an agent running, a failed task blocking another, a roko process dying
 *   mid-task, and a plan's start published twice; after each event, what a reload reads of the hub's snapshot.
 * - task-outcomes.json, from the same roko-core test: how the hub classes each task outcome roko sends, and what a
 *   plan counts once a task ends with it.
 *
 * Folded with the portal's own code, the run must read what roko counted, live and after a reload, so a wire change
 * that breaks the portal fails here rather than on someone's screen. The portal's fold is a hand copy of the hub's
 * (lib/runState/fold.ts): after every event of the resume and the stops records, and at the end of the passing run,
 * the live fold must read what a reload reads from the hub's snapshot of that moment (gap-08decf, bug-12b511).
 */
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, waitFor } from '@testing-library/react';
import type {
  WireDashboardEvent,
  WireDashboardFrame,
  WireDashboardSnapshot,
  WirePlanDetail,
  WirePlanTasks,
} from '@/api/contracts';
import { runClock, runSpentUsd } from '@/lib/runReadings';
import { applyEvent, fromSnapshot, initialRunState } from '@/lib/runState';
import type { RunState, TaskStatus } from '@/lib/runState';
import { setStore, stubFetch } from '@/test/dom';
import { planSummary, planTasks, renderPlanPage } from '@/test/plan';

// Node's paths, not `new URL(…)`: under jsdom the global URL is jsdom's.
const WIRE = join(dirname(fileURLToPath(import.meta.url)), 'wire');
const read = (name: string) => readFileSync(join(WIRE, name), 'utf8');
const jsonLines = <T>(name: string): T[] =>
  read(name)
    .split('\n')
    .filter((line) => line.trim() !== '')
    .map((line) => JSON.parse(line) as T);
const FRAMES = jsonLines<WireDashboardFrame>('run-events.jsonl');
const SNAPSHOT = JSON.parse(read('dashboard-snapshot.json')) as WireDashboardSnapshot;
const TASKS = JSON.parse(read('plan-tasks.json')) as WirePlanTasks;
const DETAIL = JSON.parse(read('plan-detail.json')) as WirePlanDetail;

/** The run folded live, as the store folds each frame: at the time its hub published it. */
function liveRun(frames: readonly WireDashboardFrame[] = FRAMES): RunState {
  return frames.reduce((run, frame) => applyEvent(run, frame, frame.ts_millis ?? 0), initialRunState());
}

/**
 * What must read the same live and after a reload (design system §4.8): the plan set and the run's start and end;
 * each plan's phase, task counts, times, plan check and SPENT; each task's status; whether each agent still runs. A
 * reload knows less than the live fold of the rest (each task's tries and checks, transcripts, and why an interrupted
 * run stopped, which the hub's snapshot does not keep), so those are left out.
 */
function picture(run: RunState) {
  return {
    planSet: run.planSet?.planIds ?? null,
    run: { startedAtMs: run.run.startedAtMs, durationMs: run.run.durationMs, outcome: run.run.outcome },
    plans: Object.fromEntries(
      Object.entries(run.plans).map(([id, plan]) => [
        id,
        {
          phase: plan.phase,
          tasksTotal: plan.tasksTotal,
          tasksDone: plan.tasksDone,
          tasksFailed: plan.tasksFailed,
          tasksAccepted: plan.tasksAccepted,
          tasksUnverified: plan.tasksUnverified ?? 0,
          startedAtMs: plan.startedAtMs,
          finishedAtMs: plan.finishedAtMs,
          carriedMs: plan.carriedMs ?? 0,
          planChecks: plan.planChecks ?? [],
          spentUsd: runSpentUsd(run, id),
        },
      ]),
    ),
    tasks: Object.fromEntries(Object.entries(run.tasks).map(([key, task]) => [key, task.status])),
    agents: Object.fromEntries(Object.entries(run.agents).map(([id, agent]) => [id, agent.active])),
  };
}

/** What a reload reads of the hub's snapshot after an event of a record (`reload_state` in portal_wire.rs). */
type HubState = Pick<WireDashboardSnapshot, 'plans' | 'plan_set' | 'tasks' | 'agents' | 'run_duration_ms' | 'run_outcome'>;

/** The page reloaded from `hub`, what the hub's snapshot held. */
const reloadedFrom = (hub: HubState): RunState =>
  fromSnapshot({
    plans: hub.plans,
    plan_set: hub.plan_set ?? null,
    tasks: hub.tasks,
    agents: hub.agents,
    run_duration_ms: hub.run_duration_ms,
    run_outcome: hub.run_outcome,
    gates: [],
    errors: [],
    task_gate_outputs: [],
    stats: { cost_usd_total: 0, total_input_tokens: 0, total_output_tokens: 0 },
  });

/**
 * A page that reloads after any event of `frames` and then folds the rest live reads, after each later event, what a
 * reload then would read (`reloadedAfter`): a person who reloads mid-run sees what the hub sees from then on.
 */
function expectLiveOnFromAnyReload(
  frames: readonly WireDashboardFrame[],
  reloadedAfter: (i: number) => RunState,
): void {
  for (let i = 0; i < frames.length; i += 1) {
    let run = reloadedAfter(i);
    for (let j = i + 1; j < frames.length; j += 1) {
      run = applyEvent(run, frames[j]!, frames[j]!.ts_millis ?? 0);
      expect(picture(run), `reloaded after event ${i + 1}, live to event ${j + 1} (${frames[j]!.type})`).toEqual(
        picture(reloadedAfter(j)),
      );
    }
  }
}

const label = (name: string) =>
  document.querySelector(`[data-reading="${name}"] svg`)?.getAttribute('aria-label') ?? '';

/** The plan's page with `run` in the store and roko serve's replies for the plan. */
async function renderRun(run: RunState) {
  stubFetch([
    { path: `/api/plans/${DETAIL.id}`, body: DETAIL },
    { path: '/api/status', body: { workdir: '/work/greeting', git_branch: 'main' } },
  ]);
  // The cap comes from the plan detail's last run alone: the plan has no budget of its own.
  renderPlanPage(DETAIL, TASKS, []);
  act(() => setStore(run));
  await waitFor(() => expect(label('spent')).toContain(' of '));
}

beforeEach(() => setStore(initialRunState()));
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('the golden run', () => {
  it('is frames of one plan, each with its type and the time its hub published it', () => {
    expect(FRAMES.length).toBeGreaterThan(20);
    for (const frame of FRAMES) {
      expect(typeof frame.type).toBe('string');
      expect(typeof frame.ts_millis).toBe('number');
    }
    expect(SNAPSHOT.plans[TASKS.plan_id]).toBeDefined();
  });

  it('folds to the same state without the events the portal does not read', () => {
    // roko sends more event types than contracts.ts declares: `plan_check_started` is one.
    const typeOf = (frame: WireDashboardFrame): string => frame.type;
    const unread = FRAMES.filter((f) => typeOf(f) === 'plan_check_started');
    expect(unread).toHaveLength(2);
    expect(liveRun(FRAMES.filter((f) => !unread.includes(f)))).toEqual(liveRun());
  });

  it('reads the same live as from the snapshot the hub folded it into', () => {
    expect(picture(liveRun())).toEqual(picture(fromSnapshot(SNAPSHOT)));
  });
});

describe('the run card reads what roko counted', () => {
  const readings = () => ({
    tasks: label('tasks'),
    time: label('time'),
    spent: label('spent'),
    checks: label('checks'),
  });
  const COUNTED = {
    tasks: 'tasks: 2 of 2 tasks done',
    // roko's own duration, from accepting the run to its end.
    time: 'time: 7 seconds',
    // Each settled try once: $0.25 and $0.50 for T1's two tries, $0.125 for T2's one, against the run's cap.
    spent: 'spent: $0.88 of $3.00',
    // Each task's one verify step, on its last try, and the plan's own two steps.
    checks: 'checks: 4 of 4 checks passed',
  };

  it('live, from the event stream', async () => {
    await renderRun(liveRun());
    expect(readings()).toEqual(COUNTED);
  });

  it('after a reload, from the snapshot alone', async () => {
    await renderRun(fromSnapshot(SNAPSHOT));
    expect(readings()).toEqual(COUNTED);
  });
});

describe("a plan's next runs (bug-1b238f, bug-12b511)", () => {
  /** What a reload read of the hub's snapshot after each event of the record, and the run's SPENT as roko counts it. */
  type HubResume = HubState & { run_spent_usd: number };
  const RESUME = jsonLines<WireDashboardFrame>('resume-events.jsonl');
  const HUB = jsonLines<HubResume>('resume-states.jsonl');
  const PLAN = 'greeting';
  const counted = HUB.map((hub) => hub.run_spent_usd);

  /** The page reloaded after event `i`: what the hub's snapshot held then. */
  const reloadedAfter = (i: number): RunState => reloadedFrom(HUB[i]!);

  /** SPENT after each of `frames`, folded onto `run` as the store folds them. */
  const spentAlong = (run: RunState, frames: readonly WireDashboardFrame[]): number[] =>
    frames.map((frame) => {
      run = applyEvent(run, frame, frame.ts_millis ?? 0);
      return runSpentUsd(run, PLAN);
    });

  it('is one plan run three times, with what the hub held after each of its events', () => {
    expect(HUB).toHaveLength(RESUME.length);
    expect(new Set(RESUME.flatMap((frame) => ('plan_id' in frame ? [frame.plan_id] : [])))).toEqual(new Set([PLAN]));
    expect(RESUME.filter((frame) => frame.type === 'plan_started')).toHaveLength(4);
    // The stopped process's spend, carried; the plan run again within the fresh run.
    expect(counted).toContain(0.375);
    expect(counted.at(-1)).toBe(0.375);
  });

  // gap-2cd0ec: TIME's carried part rides on the same `budget_carried`: the stopped process ran 3 750 ms (its
  // `run_completed`), the resume 4 250 ms, and TIME is their sum.
  it('TIME adds the run time the resume carried, live and after a reload', () => {
    const carriedAt = RESUME.findIndex((frame) => frame.type === 'budget_carried');
    const resumeEnd = RESUME.findIndex((frame, i) => i > carriedAt && frame.type === 'run_completed');
    expect(RESUME[carriedAt]).toMatchObject({ carried_ms: 3_750 });
    const live = liveRun(RESUME.slice(0, resumeEnd + 1));
    expect(runClock(live, PLAN, null, 0)).toMatchObject({ ms: 3_750 + 4_250, ended: true });
    // The hub's snapshot holds it from the resume to the fresh run's plan set, which starts the plan over.
    const nextSet = RESUME.findIndex((frame, i) => i > resumeEnd && frame.type === 'plan_set_loaded');
    expect(reloadedAfter(carriedAt).plans[PLAN]?.carriedMs).toBe(3_750);
    expect(reloadedAfter(resumeEnd).plans[PLAN]?.carriedMs).toBe(3_750);
    expect(reloadedAfter(nextSet).plans[PLAN]?.carriedMs).toBeUndefined();
  });

  it("SPENT matches the server's after a resume, live and after a reload, at every event", () => {
    // Live, an event at a time.
    expect(spentAlong(initialRunState(), RESUME)).toEqual(counted);
    // A reload after each event, then the rest of the record live.
    for (let i = 0; i < RESUME.length; i += 1) {
      const reloaded = reloadedAfter(i);
      const seen = [runSpentUsd(reloaded, PLAN), ...spentAlong(reloaded, RESUME.slice(i + 1))];
      expect(seen, `reloaded after event ${i + 1} (${RESUME[i]!.type})`).toEqual(counted.slice(i));
    }
  });

  // bug-12b511: a resume keeps the tasks that ended well, counted, and drops the rest; a fresh run after a completed
  // one keeps none; a plan run again within its run drops its failed task, so it counts once when it ends again. The
  // hub's fold and this page's agree on each, so the plan reads the same live and after a reload.
  it("reads after every event what a reload reads from the hub's snapshot", () => {
    let live = initialRunState();
    RESUME.forEach((frame, i) => {
      live = applyEvent(live, frame, frame.ts_millis ?? 0);
      expect(picture(live), `after event ${i + 1} (${frame.type})`).toEqual(picture(reloadedAfter(i)));
    });
  });

  it('reads what the hub reads after every event, live on from a reload at any event', () => {
    expectLiveOnFromAnyReload(RESUME, reloadedAfter);
  });
});

describe('runs that end other than by passing', () => {
  const STOPS = jsonLines<WireDashboardFrame>('stops-events.jsonl');
  const HUB = jsonLines<HubState>('stops-states.jsonl');

  /** The page reloaded after event `i`: what the hub's snapshot held then. */
  const reloadedAfter = (i: number): RunState => reloadedFrom(HUB[i]!);

  it('is two runs of three plans, with what the hub held after each of their events', () => {
    expect(HUB).toHaveLength(STOPS.length);
    expect(STOPS.filter((frame) => frame.type === 'run_completed')).toHaveLength(2);
    expect(Object.keys(HUB.at(-1)!.plans).sort()).toEqual(['farewell', 'greeting', 'parting']);
  });

  it("reads after every event what a reload reads from the hub's snapshot", () => {
    let live = initialRunState();
    STOPS.forEach((frame, i) => {
      live = applyEvent(live, frame, frame.ts_millis ?? 0);
      expect(picture(live), `after event ${i + 1} (${frame.type})`).toEqual(picture(reloadedAfter(i)));
    });
  });

  it('reads what the hub reads after every event, live on from a reload at any event', () => {
    expectLiveOnFromAnyReload(STOPS, reloadedAfter);
  });

  // gap-77d076: an interrupted run waits for its person to resume it or not, and why it stopped is the first thing
  // they need. The record's second run ends interrupted, with roko's reason; parting's card says it.
  it('says why an interrupted run stopped', async () => {
    const ends = STOPS.flatMap((frame) => (frame.type === 'run_completed' ? [frame] : []));
    const reason = ends.at(-1)?.reason;
    expect(ends.at(-1)?.outcome).toBe('interrupted');
    expect(reason).toBeTruthy();
    const plan = planSummary('parting', 'Part ways cleanly', 3);
    const tasks = planTasks('parting', [
      ['P1', 'Close the open files', []],
      ['P2', 'Remove the lock file', ['P1']],
      ['P3', 'Flush the log', []],
    ]);
    stubFetch([
      { path: '/api/plans/parting', body: { ...plan, resumable_run: null, last_run: null, plan_cap_usd: null } },
      { path: '/api/status', body: { workdir: '/work/greeting', git_branch: 'main' } },
    ]);
    renderPlanPage(plan, tasks, []);
    act(() => setStore(liveRun(STOPS)));
    const sentence = () => document.querySelector('[data-region="status-line"] .pt-sentence')?.textContent ?? '';
    await waitFor(() => expect(sentence()).toContain(`${reason}, with 0 of 3 tasks passed.`));
  });
});

describe("roko's task outcome classes", () => {
  /** How the hub classes a task outcome roko sends, and what a plan counts once one task ends with it. */
  interface OutcomeClass {
    outcome: string;
    class: string;
    tasks_done: number;
    tasks_failed: number;
    tasks_accepted_with_failures: number;
    tasks_unverified: number;
  }
  const CLASSES = JSON.parse(read('task-outcomes.json')) as OutcomeClass[];
  /** The statuses this page shows each of the hub's classes as; it has no blocked status and shows one as skipped. */
  const SHOWN_AS: Readonly<Record<string, readonly TaskStatus[]>> = {
    Passed: ['passed', 'passed_with_preexisting_failures'],
    AcceptedWithFailures: ['accepted_with_failures'],
    AlreadySatisfied: ['already_satisfied'],
    Unverified: ['unverified'],
    Skipped: ['skipped'],
    Blocked: ['skipped'],
    Cancelled: ['cancelled'],
    Failed: ['failed', 'interrupted'],
  };

  it('names every class the hub has, and no other', () => {
    expect(new Set(CLASSES.map((row) => row.class))).toEqual(new Set(Object.keys(SHOWN_AS)));
  });

  it.each(CLASSES)('reads $outcome as the hub classes it ($class) and counts it so, live and after a reload', (row) => {
    const events: WireDashboardEvent[] = [
      { type: 'plan_started', plan_id: 'greeting', tasks_total: 1 },
      { type: 'task_started', plan_id: 'greeting', task_id: 'T1', phase: 'implement' },
      { type: 'task_completed', plan_id: 'greeting', task_id: 'T1', outcome: row.outcome },
    ];
    const live = events.reduce((run, event) => applyEvent(run, event, 1_000), initialRunState());
    const status = live.tasks['greeting/T1']!.status;
    expect(SHOWN_AS[row.class]).toContain(status);
    expect(live.plans.greeting).toMatchObject({
      tasksDone: row.tasks_done,
      tasksFailed: row.tasks_failed,
      tasksAccepted: row.tasks_accepted_with_failures,
      tasksUnverified: row.tasks_unverified,
    });
    const reloaded = fromSnapshot({
      plans: {},
      plan_set: null,
      tasks: { 'greeting/T1': { task_id: 'T1', plan_id: 'greeting', phase: 'completed', outcome: row.outcome } },
      agents: {},
      gates: [],
      task_gate_outputs: [],
      errors: [],
      stats: { cost_usd_total: 0, total_input_tokens: 0, total_output_tokens: 0 },
    });
    expect(reloaded.tasks['greeting/T1']!.status).toBe(status);
  });
});
