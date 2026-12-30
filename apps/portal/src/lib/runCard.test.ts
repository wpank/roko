/**
 * The run card's words for a check (gap-60f6b6): the names a run reports, from gate results and from settled tries,
 * all read as the check's own word.
 */
import { describe, expect, it } from 'vitest';
import { becauseOf, checkWord, withSpendEstimate } from '@/lib/runCard';
import type { Card, Reading } from '@/lib/runCard';
import type { TryRun } from '@/lib/runState';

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
