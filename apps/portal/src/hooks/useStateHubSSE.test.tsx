// @vitest-environment jsdom
/**
 * PORTAL-06: the event stream carries runs, not files, so the portal reads the plans' files again (the plan list,
 * the open plan's tasks) when the stream says they may have changed: a plan write, a run loading its plans, a run
 * ending, or a snapshot that replaces what the stream could not replay. Other events, and the page's own first
 * snapshot, read nothing again.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, waitFor } from '@testing-library/react';
import type { WireDashboardEvent, WireDashboardSnapshot } from '@/api/contracts';
import { usePlans, usePlanTasks } from '@/api/queries';
import { useStateHubSSE } from '@/hooks/useStateHubSSE';
import { initialRunState } from '@/lib/runState';
import { renderWithClient, setStore, stubFetch } from '@/test/dom';

interface Frame {
  data: string;
  lastEventId: string;
}

/** Stands in for the browser's EventSource; the test opens it and sends it frames. */
class FakeEventSource {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSED = 2;

  readyState = FakeEventSource.CONNECTING;
  onopen: (() => void) | null = null;
  onmessage: ((frame: Frame) => void) | null = null;
  onerror: (() => void) | null = null;
  private readonly listeners = new Map<string, (frame: Frame) => void>();

  constructor(readonly url: string) {
    streams.push(this);
  }

  addEventListener(type: string, listener: (frame: Frame) => void): void {
    this.listeners.set(type, listener);
  }

  close(): void {
    this.readyState = FakeEventSource.CLOSED;
  }

  open(): void {
    this.readyState = FakeEventSource.OPEN;
    this.onopen?.();
  }

  /** Send `event` as roko serve does, stamped with when its hub published it. */
  send(event: WireDashboardEvent, id: string): void {
    this.onmessage?.({ data: JSON.stringify({ ...event, ts_millis: 1_000 + Number(id) }), lastEventId: id });
  }

  gap(snapshot: WireDashboardSnapshot, id: string): void {
    const payload = { missed_events: 3, last_materialized_seq: Number(id), snapshot };
    this.listeners.get('gap')?.({ data: JSON.stringify(payload), lastEventId: id });
  }
}

let streams: FakeEventSource[] = [];

const SNAPSHOT: WireDashboardSnapshot = {
  plans: {},
  tasks: {},
  agents: {},
  gates: [],
  errors: [],
  stats: { cost_usd_total: 0, total_input_tokens: 0, total_output_tokens: 0 },
};

/** The plan list and the open plan's tasks, as a page holds them, beside the live state. */
function Page() {
  useStateHubSSE();
  usePlans();
  usePlanTasks('hello');
  return null;
}

let fetchMock: ReturnType<typeof stubFetch>;

/** How many times `path` was read. */
const reads = (path: string) =>
  fetchMock.mock.calls.filter(([input]) => new URL(String(input), 'http://localhost').pathname === path).length;

/** Render the page and open its stream once the first snapshot is in. */
async function openPage(): Promise<FakeEventSource> {
  renderWithClient(<Page />);
  await waitFor(() => expect(streams).toHaveLength(1));
  const stream = streams[0]!;
  act(() => stream.open());
  await waitFor(() => expect(reads('/api/plans/hello/tasks')).toBe(1));
  return stream;
}

/** Let queued promises and React updates run. */
const settle = () =>
  act(async () => {
    for (let i = 0; i < 20; i++) await Promise.resolve();
  });

beforeEach(() => {
  streams = [];
  window.history.replaceState(null, '', '/');
  setStore(initialRunState());
  vi.stubGlobal('EventSource', FakeEventSource);
  fetchMock = stubFetch([
    { path: '/api/statehub/snapshot', body: { cursor: '0x5', state: SNAPSHOT } },
    { path: '/api/plans', body: [] },
    { path: '/api/plans/hello/tasks', body: { plan_id: 'hello', task_count: 0, tasks: [] } },
  ]);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('what the plans’ files say, read again from the stream', () => {
  it('reads nothing again for the page’s own first snapshot', async () => {
    await openPage();
    await settle();
    expect(reads('/api/plans')).toBe(1);
    expect(reads('/api/plans/hello/tasks')).toBe(1);
  });

  it.each<[string, WireDashboardEvent]>([
    ['a run ends', { type: 'run_completed', outcome: 'succeeded', duration_ms: 1_000 }],
    [
      'a run loads its plans',
      {
        type: 'plan_set_loaded',
        plans: [
          { plan_id: 'written-elsewhere', title: 'written-elsewhere', tasks_total: 1, wave: 0, depends_on: [], conflicts_with: [] },
        ],
      },
    ],
    ['a plan write ends', { type: 'event_log_entry', event_type: 'plan_generate.completed', plan_id: 'written' }],
  ])('reads the plan list and the open plan’s tasks again when %s', async (_why, event) => {
    const stream = await openPage();
    act(() => stream.send(event, '5'));
    await waitFor(() => expect(reads('/api/plans')).toBe(2));
    await waitFor(() => expect(reads('/api/plans/hello/tasks')).toBe(2));
  });

  it('reads them again when a gap snapshot replaces the state, as after a restarted serve', async () => {
    const stream = await openPage();
    act(() => stream.gap(SNAPSHOT, '0'));
    await waitFor(() => expect(reads('/api/plans')).toBe(2));
    await waitFor(() => expect(reads('/api/plans/hello/tasks')).toBe(2));
  });

  it('reads nothing again for what a run does inside its plans', async () => {
    const stream = await openPage();
    act(() => stream.send({ type: 'task_started', plan_id: 'hello', task_id: 'T01', phase: 'implement' }, '5'));
    act(() => stream.send({ type: 'plan_completed', plan_id: 'hello', success: true }, '6'));
    await settle();
    expect(reads('/api/plans')).toBe(1);
    expect(reads('/api/plans/hello/tasks')).toBe(1);
  });
});
