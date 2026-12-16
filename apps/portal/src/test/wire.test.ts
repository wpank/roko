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
 * Folded with the portal's own code, the run must read what roko counted, live and after a reload, so a wire change
 * that breaks the portal fails here rather than on someone's screen.
 */
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, waitFor } from '@testing-library/react';
import type {
  WireDashboardFrame,
  WireDashboardSnapshot,
  WirePlanDetail,
  WirePlanTasks,
} from '@/api/contracts';
import { queryKeys } from '@/api/queries';
import { applyEvent, fromSnapshot, initialRunState } from '@/lib/runState';
import type { RunState } from '@/lib/runState';
import { setStore, stubFetch } from '@/test/dom';
import { renderPlanPage } from '@/test/plan';

// Node's paths, not `new URL(…)`: under jsdom the global URL is jsdom's.
const WIRE = join(dirname(fileURLToPath(import.meta.url)), 'wire');
const read = (name: string) => readFileSync(join(WIRE, name), 'utf8');
const FRAMES: WireDashboardFrame[] = read('run-events.jsonl')
  .split('\n')
  .filter((line) => line.trim() !== '')
  .map((line) => JSON.parse(line) as WireDashboardFrame);
const SNAPSHOT = JSON.parse(read('dashboard-snapshot.json')) as WireDashboardSnapshot;
const TASKS = JSON.parse(read('plan-tasks.json')) as WirePlanTasks;
const DETAIL = JSON.parse(read('plan-detail.json')) as WirePlanDetail;

/** The run folded live, as the store folds each frame: at the time its hub published it. */
function liveRun(frames: readonly WireDashboardFrame[] = FRAMES): RunState {
  return frames.reduce((run, frame) => applyEvent(run, frame, frame.ts_millis ?? 0), initialRunState());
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
  renderPlanPage(DETAIL, TASKS, [], { seed: [[queryKeys.planCosts(DETAIL.id), null]] });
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
