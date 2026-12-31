// @vitest-environment jsdom
/**
 * Acceptance: the whole screen against canned server answers — the preview
 * findings of 2026-09-28 (Run locked forever after one run, "undefined/1" in
 * the rail, frozen clocks, a raw "HTTP 405" alert) stay fixed.
 * Copied verbatim from plans/portal-programme/08b-portal-polish/accept/.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, screen } from '@testing-library/react';
import type { WireDashboardEvent, WirePlanSummary, WirePlanTasks, WireValidation } from '@/api/contracts';
import { queryKeys } from '@/api/queries';
import { Workspace } from '@/components/shell/Workspace';
import { initialRunState } from '@/lib/runState';
import { foldEvents, hasMissingValue, renderWithClient, setStore, stubFetch, textOf } from '@/test/dom';

vi.mock('next/navigation', () => ({
  useSearchParams: () => new URLSearchParams(window.location.search),
}));

const T0 = 1_780_000_000_000;

/** Plans as today's list route sends them: no tasks_done, group or estimate. */
const PLANS = [
  { id: 'a', title: 'Demo set: part A', task_count: 1 },
  { id: 'b', title: 'Demo set: part B', task_count: 1 },
  { id: 'hello', title: 'Hello world', task_count: 2 },
].map(
  (p) => ({ ...p, tasks_failed: 0, completed: false, status: 'pending', old_format: false }) as unknown as WirePlanSummary,
);

const STRUCTURAL = [{ phase: 'structural', command: 'test -f README.md' }];
const TASKS: WirePlanTasks = {
  plan_id: 'hello',
  task_count: 2,
  title: null,
  max_parallel: 1,
  plan_checks: [],
  workspace_rungs: true,
  workspace_rung_names: [],
  tasks: [
    { id: 'T01', title: 'Scaffold the hello project', tier: 'focused', status: 'pending', depends_on: [], files: [], completed: false, verify_phases: ['structural'], verify: STRUCTURAL },
    { id: 'T02', title: 'Print hello world', tier: 'focused', status: 'pending', depends_on: ['T01'], files: [], completed: false, verify_phases: ['structural'], verify: STRUCTURAL },
  ],
};

const VALID: WireValidation = { valid: true, errors: [], warnings: [], diagnostics: [] };

const SEED = [
  [queryKeys.plans, PLANS],
  [queryKeys.workspace, { name: 'preview-ws', path: '/tmp/preview-ws', branch: 'main' }],
  [queryKeys.planTasks('hello'), TASKS],
  [queryKeys.validation('hello'), VALID],
] as const;

const HELLO_RUNNING: WireDashboardEvent[] = [
  { type: 'plan_set_loaded', plans: [{ plan_id: 'hello', title: 'Hello world', tasks_total: 2, wave: 0, depends_on: [], conflicts_with: [] }] },
  { type: 'plan_started', plan_id: 'hello', tasks_total: 2 },
];
const HELLO_DONE: WireDashboardEvent[] = [
  ...HELLO_RUNNING,
  { type: 'plan_completed', plan_id: 'hello', success: true },
];

beforeEach(() => {
  window.history.replaceState(null, '', '/?plan=hello');
  setStore(initialRunState());
  vi.spyOn(window, 'confirm').mockReturnValue(true);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const runAll = () => document.querySelector('[data-action="run-all"]') as HTMLButtonElement;
const rail = () => document.querySelector('[data-region="rail"]');

describe('Workspace', () => {
  it('lays out header, rail and the selected plan without missing values', () => {
    stubFetch([]);
    renderWithClient(<Workspace />, { seed: SEED });
    expect(document.querySelector('header[data-region="header"]')).not.toBeNull();
    expect(rail()!.querySelectorAll('[data-plan-row]')).toHaveLength(3);
    expect(hasMissingValue(textOf(rail()))).toBe(false);
    expect(document.querySelector('[data-reading="tasks"] svg')!.getAttribute('aria-label')).toBe('tasks: 0 of 2 tasks done');
  });

  it('says a refused Run all in a sentence, a missing route included, never a raw status', async () => {
    stubFetch([{ method: 'POST', path: '/api/plans/execute', status: 405, statusText: 'Method Not Allowed' }]);
    renderWithClient(<Workspace />, { seed: SEED });
    fireEvent.click(runAll());
    const alert = await screen.findByText('Request failed with status 405.', {}, { timeout: 1_000 });
    expect(alert.closest('[data-region="alert"]')?.getAttribute('data-severity')).toBe('error');
    expect(textOf(document.body)).not.toMatch(/HTTP 405/);
  });

  it('locks Run all while a run is active and frees it, and Run again, once it is over', () => {
    stubFetch([]);
    setStore(foldEvents(HELLO_RUNNING, T0));
    const { unmount } = renderWithClient(<Workspace />, { seed: SEED });
    expect(runAll().disabled).toBe(true);
    unmount();

    setStore(foldEvents(HELLO_DONE, T0));
    renderWithClient(<Workspace />, { seed: SEED });
    expect(runAll().disabled).toBe(false);
    const again = document.querySelector('[data-action="run-again"]') as HTMLButtonElement;
    expect(again.disabled).toBe(false);
  });

  it('keeps the plan list’s clock of a running plan moving between events', () => {
    vi.useFakeTimers();
    vi.setSystemTime(T0);
    stubFetch([]);
    setStore(foldEvents(HELLO_RUNNING, T0 - 5_000, 0));
    renderWithClient(<Workspace />, { seed: SEED });
    const line = () => textOf(rail()!.querySelector('[data-plan-row="hello"] .pt-plan-line'));
    expect(line()).toBe('running · 0 of 2 · 0:05');
    act(() => {
      vi.advanceTimersByTime(3_000);
    });
    expect(line()).toBe('running · 0 of 2 · 0:08');
  });
});
