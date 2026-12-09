/**
 * The Resume question and the "Started over" notice name what a run spent in roko's money words (the design system's
 * §6), the same as the run card's SPENT: two decimals, and `<$0.01` for less than a cent.
 */
import { describe, expect, it } from 'vitest';
import type { WireCheckpointRun } from '@/api/contracts';
import { resumeQuestion, setAsideFacts, shortRunId, taskList } from '@/lib/resumable';

const RUN: WireCheckpointRun = {
  run_id: 'graph-greeting-8f3c2a1b-5d4e-4f00-9a2b-0c1d2e3f4a5b',
  status: 'interrupted',
  passed_tasks: ['T01'],
  tasks_left: ['T02', 'T03'],
  resumable: true,
};

describe('what the last run spent', () => {
  it('reads less than a cent as <$0.01, as SPENT does', () => {
    expect(resumeQuestion({ ...RUN, spent_usd: 0.0012 }).startOver).toBe(
      'Start over sets that run aside and runs every task again; the <$0.01 it spent stays spent.',
    );
    expect(setAsideFacts({ ...RUN, spent_usd: 0.0012 })).toBe(
      'Started over: set aside run 8f3c2a1b (interrupted; passed T01; left T02 and T03; spent <$0.01).',
    );
  });

  it('reads more in two decimals, and leaves nothing spent unsaid', () => {
    expect(resumeQuestion({ ...RUN, spent_usd: 0.163 }).startOver).toContain('; the $0.16 it spent stays spent.');
    expect(resumeQuestion({ ...RUN, spent_usd: 0 }).startOver).toBe(
      'Start over sets that run aside and runs every task again.',
    );
    expect(setAsideFacts(RUN)).toBe('Started over: set aside run 8f3c2a1b (interrupted; passed T01; left T02 and T03).');
  });
});

describe('how a run and its tasks are named', () => {
  it('names a run by the first 8 characters of its UUID, as roko does', () => {
    expect(shortRunId(RUN.run_id)).toBe('8f3c2a1b');
    expect(shortRunId('31e52490-4366-4ca8-9aa5-7e1e81b45fc1')).toBe('31e52490');
  });

  it('lists tasks as roko does', () => {
    expect(taskList([])).toBe('no tasks');
    expect(taskList(['T1', 'T2', 'T3'])).toBe('T1, T2 and T3');
    expect(taskList(['T1', 'T2', 'T3', 'T4', 'T5', 'T6', 'T7', 'T8'])).toBe('T1, T2, T3, T4, T5 and 3 more');
  });
});
