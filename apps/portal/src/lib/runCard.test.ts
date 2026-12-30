/**
 * The run card's words for a check (gap-60f6b6): the names a run reports, from gate results and from settled tries,
 * all read as the check's own word.
 */
import { describe, expect, it } from 'vitest';
import type { WireDashboardEvent, WirePlanSummary, WirePlanTask } from '@/api/contracts';
import { becauseOf, buildCard, checkWord, withSpendEstimate } from '@/lib/runCard';
import type { Card, Reading } from '@/lib/runCard';
import { applyEvent, initialRunState } from '@/lib/runState';
import type { TryRun } from '@/lib/runState';

describe('TASKS', () => {
  const PLAN: WirePlanSummary = {
    id: 'greeting', title: 'Greeting', task_count: 4, tasks_done: 0, tasks_failed: 0, completed: false,
    status: 'ready', old_format: false,
  };
  const task = (id: string, completed = false): WirePlanTask => ({
    id, title: `Task ${id}`, tier: 'focused', status: completed ? 'done' : 'ready', depends_on: [], files: [],
    completed, verify_phases: ['test'], verify: [{ phase: 'test', command: `make ${id.toLowerCase()}` }],
  });
  const tasksOf = (events: WireDashboardEvent[], tasks: WirePlanTask[]) =>
    buildCard({
      plan: PLAN,
      tasks,
      run: events.reduce((run, event, i) => applyEvent(run, event, 1_000 + i), initialRunState()),
      rungs: [],
      capUsd: null,
      nowMs: 9_000,
    }).readings.tasks;
  const ended = (id: string, outcome: string): WireDashboardEvent => ({
    type: 'task_completed', plan_id: 'greeting', task_id: id, outcome,
  });

  // bug-d7afee: the reading every surface shares counts the tasks whose verdict passed, of all of them. A task that
  // finished with no check judging it reads "not checked" and does not count; a task its plan file marks done, with
  // no run record, did not pass either.
  it('counts the tasks that passed, of all of them, and lights a pip for each of those alone', () => {
    const reading = tasksOf(
      [
        { type: 'plan_started', plan_id: 'greeting', tasks_total: 4 },
        ended('T1', 'passed'),
        ended('T2', 'unverified'),
        ended('T3', 'already_satisfied'),
      ],
      [task('T1'), task('T2'), task('T3'), task('T4', true)],
    );
    expect([reading.text, reading.label]).toEqual(['2/4', '2 of 4 tasks done']);
    expect(reading.pips).toEqual(['pass', 'still', 'pass', 'still']);
  });
});

describe('checkWord', () => {
  it('reads every name a run reports for a check as its word', () => {
    expect(checkWord('verify[0:usage]')).toBe('usage');
    expect(checkWord('verify:0/usage')).toBe('usage');
    expect(checkWord('custom:usage')).toBe('usage');
    expect(checkWord('rung[compile]')).toBe('compile');
    expect(checkWord('usage')).toBe('usage');
  });
});

describe('becauseOf', () => {
  const failed = (over: Partial<TryRun>): TryRun => ({
    attempt: 1, model: 'glm-4.7', state: 'failed', failedCheck: null, detail: null, costUsd: null, durationMs: null, climbed: false,
    ...over,
  });

  it('names the check that failed a try', () => {
    expect(becauseOf(failed({ failedCheck: 'custom:usage' }))).toBe('the usage check failed');
  });

  it('falls back to the first line of what roko said, then to a plain clause', () => {
    expect(becauseOf(failed({ detail: 'timeout: the agent ran out of time\nmore' }))).toBe('the agent ran out of time');
    expect(becauseOf(failed({}))).toBe('it did not pass');
  });
});

describe('withSpendEstimate', () => {
  const reading = (text: string, label: string, note: string): Reading => ({ text, label, tone: 'on', note });
  const card = (spentNote: string): Card => ({
    state: 'passed',
    pill: { signal: 'pass', word: 'passed' },
    readings: {
      tasks: reading('3/3', '3 of 3 tasks passed', ''),
      time: reading('4:05', '4 minutes', ''),
      spent: reading('$0.84', '$0.84 of $3.00', spentNote),
      checks: reading('7/7', '7 of 7 checks passed', ''),
    },
    steps: [],
    edges: [],
    now: [],
    rows: [],
    stopped: null,
  });

  it('marks a spend that holds estimates and keeps its number (gap-fc9855)', () => {
    const marked = withSpendEstimate(card('of $3.00'), ['claude-fable-5-1']).readings.spent;
    expect(marked.text).toBe('$0.84');
    expect(marked.note).toBe('of $3.00 · estimate');
    expect(marked.label).toBe(
      '$0.84 of $3.00, with estimates: calls on a model with no price, counted at the rates of claude-fable-5-1',
    );
    expect(withSpendEstimate(card(''), ['claude-fable-5-1']).readings.spent.note).toBe('estimate');
  });

  it('leaves a spend with no estimate as it is', () => {
    const plain = card('of $3.00');
    expect(withSpendEstimate(plain, [])).toBe(plain);
  });
});
