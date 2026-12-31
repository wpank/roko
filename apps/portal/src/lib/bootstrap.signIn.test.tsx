// @vitest-environment jsdom
/**
 * A restarted `roko serve` no longer knows the portal's session and refuses
 * the event stream with a 401 that EventSource hides (bug-f47afb). The portal
 * asks GET /api/status why, and on a 401 asks for the new sign-in link instead
 * of saying it lost the server.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, waitFor } from '@testing-library/react';
import { ApiError } from '@/api/client';
import type { WireDashboardEvent, WirePlanSummary, WireStateHubSnapshotResponse } from '@/api/contracts';
import { queryKeys } from '@/api/queries';
import { Workspace } from '@/components/shell/Workspace';
import { useStateHubSSE } from '@/hooks/useStateHubSSE';
import { startLiveState, type ConnectionStatus } from '@/lib/bootstrap';
import { initialRunState } from '@/lib/runState';
import { useDashboardStore } from '@/stores/dashboard';
import { foldEvents, renderWithClient, setStore, stubFetch, textOf } from '@/test/dom';

vi.mock('next/navigation', () => ({
  useSearchParams: () => new URLSearchParams(window.location.search),
}));

const PLANS = [
  { id: 'hello', title: 'Hello world', task_count: 1, tasks_failed: 0, completed: false, status: 'pending', old_format: false },
] as unknown as WirePlanSummary[];

const SEED = [
  [queryKeys.plans, PLANS],
  [queryKeys.workspace, { name: 'hello', path: '/tmp/hello' }],
  [queryKeys.planTasks('hello'), { plan_id: 'hello', task_count: 1, tasks: [] }],
  [queryKeys.validation('hello'), { valid: true, errors: [], warnings: [], diagnostics: [] }],
] as const;

/** The last run failed: a stale task failure that the alert shows while connected. */
const FAILED_RUN: WireDashboardEvent[] = [
  { type: 'plan_started', plan_id: 'hello', tasks_total: 1 },
  { type: 'task_started', plan_id: 'hello', task_id: 'T01', phase: 'implement' },
  { type: 'task_completed', plan_id: 'hello', task_id: 'T01', outcome: 'failed' },
  { type: 'plan_completed', plan_id: 'hello', success: false },
];

const SNAPSHOT: WireStateHubSnapshotResponse = {
  cursor: '0x1',
  state: {
    plans: {},
    tasks: {},
    agents: {},
    gates: [],
    errors: [],
    stats: { cost_usd_total: 0, total_input_tokens: 0, total_output_tokens: 0 },
  },
};

const settle = () =>
  act(async () => {
    for (let i = 0; i < 20; i++) await Promise.resolve();
  });

/**
 * Start the live state against the store with a fake stream; returns a
 * function that reports a stream status and lets the probe answer.
 */
async function live(opts: {
  probe: () => Promise<number>;
  fetchSnapshot?: () => Promise<WireStateHubSnapshotResponse>;
}): Promise<(status: ConnectionStatus) => Promise<void>> {
  let onStatus: ((s: ConnectionStatus) => void) | null = null;
  const handle = startLiveState({
    hash: '',
    postSession: async () => 204,
    dropFragment: () => {},
    setSession: () => {},
    fetchSnapshot: opts.fetchSnapshot ?? (async () => SNAPSHOT),
    probe: opts.probe,
    openStream: (_lastEventId, _onEvent, s) => {
      onStatus = s;
      return { close() {} };
    },
    // The test keeps its own run state.
    replace: () => {},
    apply: () => {},
    setStatus: (s) => useDashboardStore.getState().setConnection(s),
    sleep: () => new Promise(() => {}),
  });
  stops.push(handle.stop);
  await settle();
  return async (status) => {
    act(() => onStatus!(status));
    await settle();
  };
}

let stops: Array<() => void> = [];

beforeEach(() => {
  window.history.replaceState(null, '', '/?plan=hello');
  setStore(foldEvents(FAILED_RUN));
  stubFetch([]);
});

afterEach(() => {
  stops.forEach((stop) => stop());
  stops = [];
  cleanup();
  vi.unstubAllGlobals();
});

const alert = () => document.querySelector('[data-region="alert"]');
const alertText = () => textOf(alert()?.querySelector('.pt-notice-text') ?? null);
const actions = () => [...(alert()?.querySelectorAll('[data-alert-action]') ?? [])].map((b) => textOf(b));
const chip = () => document.querySelector('[data-region="header"] .rk-chip') as HTMLElement;
const signIn = () => document.querySelector('[data-region="sign-in"]');

describe('after roko serve restarts', () => {
  it('asks for the new sign-in link once the stream is refused and the probe answers 401', async () => {
    const probe = vi.fn(async () => 401);
    renderWithClient(<Workspace />, { seed: SEED });
    const stream = await live({ probe });
    await stream('connected');
    expect(alertText()).toBe('Hello world: a task failed.');

    await stream('disconnected');
    expect(probe).toHaveBeenCalledTimes(1);
    // The sign-in page takes the whole screen; nothing else pretends to work.
    expect(textOf(signIn())).toContain('Open roko with its sign-in link');
    expect(alert()).toBeNull();
    expect(document.querySelector('[data-region="rail"]')).toBeNull();
    expect(chip().dataset.signal).toBe('off');
    expect(textOf(chip())).toBe('signed out');

    // A retry keeps asking, rather than flickering to another page.
    await stream('connecting');
    expect(signIn()).not.toBeNull();

    // The new link was opened in another tab: the next stream opens.
    await stream('connected');
    expect(signIn()).toBeNull();
    expect(alertText()).toBe('Hello world: a task failed.');
  });

  it('asks for the new sign-in link when a reload finds the session gone', async () => {
    // A fresh page: nothing cached, and the API refuses every request.
    stubFetch([
      { path: '/api/plans', status: 401 },
      { path: '/api/status', status: 401 },
    ]);
    renderWithClient(<Workspace />);
    await live({
      probe: async () => 401,
      fetchSnapshot: async () => {
        throw new ApiError(401, 'Unauthorized', null);
      },
    });
    // The sign-in page says how to get in, rather than "no plans" or a lost server.
    await waitFor(() => expect(signIn()).not.toBeNull());
    expect(textOf(signIn())).toContain('#token=…');
    expect(textOf(document.body)).not.toMatch(/Lost the server|No plans/);
  });

  it('clears the sign-in notice once signed in', async () => {
    // Signed out: roko serve refuses the plan list, as it refuses the stream.
    setStore(initialRunState(), { connection: 'unauthorized' });
    const refused = stubFetch([
      { path: '/api/plans', status: 401 },
      { path: '/api/status', status: 401 },
    ]);
    renderWithClient(<Workspace />);
    const stream = await live({ probe: async () => 401 });
    await stream('disconnected');
    await waitFor(() => expect(refused.mock.calls.some(([url]) => String(url).startsWith('/api/plans'))).toBe(true));
    await settle();
    expect(signIn()).not.toBeNull();

    // The sign-in link was opened, in this tab or another: the stream opens, and the list answers.
    stubFetch([
      { path: '/api/plans', body: PLANS },
      { path: '/api/status', body: { workdir: '/tmp/hello' } },
    ]);
    await stream('connected');
    await waitFor(() => expect(textOf(document.querySelector('[data-region="rail"]'))).toContain('Hello world'));
    expect(alert()).toBeNull();
  });

  it('still says it lost the server while the server is down', async () => {
    setStore(initialRunState());
    renderWithClient(<Workspace />, { seed: SEED });
    const stream = await live({ probe: async () => 0 });
    await stream('disconnected');
    expect(alertText()).toBe('Lost the server; reconnecting.');
    expect(actions()).toEqual(['reconnect']);
  });
});

/** An EventSource that never connects: here the stream only has to open. */
class IdleEventSource {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSED = 2;
  readyState = IdleEventSource.CONNECTING;
  onopen: (() => void) | null = null;
  onmessage: ((event: MessageEvent<string>) => void) | null = null;
  onerror: (() => void) | null = null;
  constructor(readonly url: string) {}
  addEventListener(): void {}
  close(): void {
    this.readyState = IdleEventSource.CLOSED;
  }
}

/** The portal's live state, as app/providers.tsx mounts it. */
function Live() {
  useStateHubSSE();
  return null;
}

describe('a sign-in link pasted into the open tab', () => {
  it('signs in with it: one session exchange, and the token leaves the address bar first', async () => {
    vi.stubGlobal('EventSource', IdleEventSource);
    const fetchMock = stubFetch([
      { method: 'POST', path: '/api/auth/session', status: 204 },
      { path: '/api/statehub/snapshot', body: SNAPSHOT },
      { path: '/api/status', status: 401 },
    ]);
    const exchanges = () =>
      fetchMock.mock.calls.filter(([url, init]) => url === '/api/auth/session' && init?.method === 'POST');
    window.history.replaceState(null, '', '/');
    renderWithClient(<Live />);
    await waitFor(() => expect(useDashboardStore.getState().session).toBe('none'));
    expect(exchanges()).toHaveLength(0);

    // Pasting the link changes only the fragment: the browser loads nothing.
    window.location.hash = '#token=pasted';

    await waitFor(() => expect(exchanges()).toHaveLength(1));
    const [, init] = exchanges()[0]!;
    expect(JSON.parse(String(init?.body))).toEqual({ token: 'pasted' });
    // The exchange gives up rather than hang.
    expect(init?.signal).toBeInstanceOf(AbortSignal);
    expect(window.location.hash).toBe('');
    await waitFor(() => expect(useDashboardStore.getState().session).toBe('signed-in'));
    expect(exchanges()).toHaveLength(1);
  });
});
