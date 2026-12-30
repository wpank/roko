/**
 * TIME and SPENT have one definition (lib/runReadings.ts), which every reading of a run on the page uses; the design
 * system's §4.8 says how they count.
 */
import { describe, expect, it } from 'vitest';
import type { WireDashboardEvent } from '@/api/contracts';
import { runClock, runSpentUsd } from '@/lib/runReadings';
import { clock } from '@/lib/words';
import { foldEvents } from '@/test/dom';

describe('runClock (TIME)', () => {
  it('runs from when roko accepted the run, else from when its tasks began', () => {
    const run = foldEvents([{ type: 'plan_started', plan_id: 'p', tasks_total: 1 }], 10_000);
    expect(runClock(run, 'p', 4_000, 70_000)).toEqual({ startedAtMs: 4_000, ms: 66_000, ended: false });
    expect(runClock(run, 'p', null, 70_000)).toEqual({ startedAtMs: 10_000, ms: 60_000, ended: false });
  });

  it('reads roko’s own duration once a run that held the plan alone has ended, whole seconds rounded down', () => {
    const run = foldEvents(
      [
        { type: 'plan_started', plan_id: 'p', tasks_total: 1 },
        { type: 'plan_completed', plan_id: 'p', success: true },
        { type: 'run_completed', outcome: 'succeeded', duration_ms: 1_333_588 },
      ],
      10_000,
    );
    const time = runClock(run, 'p', 4_000, 99_999_999);
    expect(time).toEqual({ startedAtMs: 4_000, ms: 1_333_588, ended: true });
    // §4.8: 1,333,588 ms reads 22:13, never 22:14.
    expect(clock(time!.ms)).toBe('22:13');
  });

  it('is null until the plan starts', () => {
    expect(runClock(foldEvents([]), 'p', 4_000, 70_000)).toBeNull();
  });

  // gap-2cd0ec, bug-29f52f: a resumed run's TIME is the sum of its parts' run times. roko says what its earlier
  // parts ran (`budget_carried.carried_ms`) before the plan starts again; the time it sat stopped doesn't count.
  it('adds the run time a resume carried, while the run goes and once it has ended', () => {
    const carried: WireDashboardEvent = {
      type: 'budget_carried',
      plan_id: 'p',
      carried_usd: 1,
      carried_ms: 711_416,
      ceiling_usd: null,
      detail: '',
    };
    const started: WireDashboardEvent = { type: 'plan_started', plan_id: 'p', tasks_total: 1 };
    const running = foldEvents([carried, started], 10_000);
    expect(runClock(running, 'p', 4_000, 70_000)).toEqual({ startedAtMs: 4_000, ms: 711_416 + 66_000, ended: false });

    const ended = foldEvents(
      [
        carried,
        started,
        { type: 'plan_completed', plan_id: 'p', success: true },
        { type: 'run_completed', outcome: 'succeeded', duration_ms: 1_543_382 },
      ],
      10_000,
    );
    const time = runClock(ended, 'p', 4_000, 99_999_999);
    expect(time).toEqual({ startedAtMs: 4_000, ms: 711_416 + 1_543_382, ended: true });
    expect(clock(time!.ms)).toBe('37:34');

    // A roko that says no run time carries none.
    const spendOnly: WireDashboardEvent = { type: 'budget_carried', plan_id: 'p', carried_usd: 1, detail: '' };
    expect(runClock(foldEvents([spendOnly, started], 10_000), 'p', 4_000, 70_000)?.ms).toBe(66_000);
  });
});

describe('runSpentUsd (SPENT)', () => {
  it('counts the settled tries, the running tries’ calls so far, and what a resume carried', () => {
    const run = foldEvents([
      { type: 'budget_carried', plan_id: 'p', carried_usd: 1, ceiling_usd: null, detail: '' },
      { type: 'plan_started', plan_id: 'p', tasks_total: 2 },
      { type: 'task_started', plan_id: 'p', task_id: 'T1', phase: 'implement' },
      { type: 'efficiency_event', plan_id: 'p', task_id: 'T1', metric: 'cost_usd', value: 0.25 },
      { type: 'task_started', plan_id: 'p', task_id: 'T2', phase: 'implement' },
      { type: 'call_cost', plan_id: 'p', task_id: 'T2', attempt: 1, call: 1, cost_usd: 0.125, attempt_cost_usd: 0.125 },
    ]);
    expect(runSpentUsd(run, 'p')).toBe(1.375);
    expect(runSpentUsd(run, 'other')).toBe(0);
  });
});
