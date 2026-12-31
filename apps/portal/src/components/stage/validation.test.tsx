// @vitest-environment jsdom
/**
 * The validation badge, Run and the alert follow the server's report (ask P-3,
 * bug-48494b): the portal validates the saved plan without a body, an invalid
 * plan shows its errors and cannot run, and a failed validation request never
 * reads as valid.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, screen, waitFor } from '@testing-library/react';
import type { WirePlanSummary, WirePlanTasks, WireValidation } from '@/api/contracts';
import { createQueryClient } from '@/api/queryClient';
import { queryKeys } from '@/api/queries';
import { Workspace } from '@/components/shell/Workspace';
import { PlanPage } from '@/components/plan/PlanPage';
import { ValidationBadge, validationCounts } from '@/components/stage/ValidationBadge';
import { initialRunState } from '@/lib/runState';
import { renderWithClient, setStore, stubFetch, textOf } from '@/test/dom';
import type { FetchRoute } from '@/test/dom';

vi.mock('next/navigation', () => ({
  useSearchParams: () => new URLSearchParams(window.location.search),
}));

const VALIDATE = '/api/plans/live-b/validate';

const PLAN: WirePlanSummary = {
  id: 'live-b',
  title: 'Live B',
  task_count: 1,
  tasks_done: 0,
  tasks_failed: 0,
  completed: false,
  status: 'ready',
  old_format: false,
};

const TASKS: WirePlanTasks = {
  plan_id: 'live-b',
  task_count: 1,
  title: null,
  max_parallel: 1,
  plan_checks: [],
  workspace_rungs: true,
  workspace_rung_names: [],
  tasks: [
    {
      id: 'T01',
      title: 'Fixture task T01',
      tier: 'focused',
      status: 'pending',
      depends_on: ['T99'],
      files: [],
      completed: false,
      verify_phases: ['structural'],
      verify: [{ phase: 'structural', command: 'test -f README.md' }],
    },
  ],
};

const VALID: WireValidation = { valid: true, errors: [], warnings: [], diagnostics: [] };

/** The server's report for live-b edited to `depends_on = ["T99"]`. */
const INVALID: WireValidation = {
  valid: false,
  errors: ["PLAN_005: task 'T01' depends on unknown task 'T99'"],
  warnings: [],
  diagnostics: [
    { severity: 'error', rule_id: 'PLAN_005', task_id: 'T01', message: "task 'T01' depends on unknown task 'T99'" },
  ],
};

beforeEach(() => {
  setStore(initialRunState());
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function renderBadge(opts: { client?: ReturnType<typeof createQueryClient> } = {}) {
  return renderWithClient(<ValidationBadge planId="live-b" onSelectTask={() => {}} />, opts);
}

describe('validation badge', () => {
  it('validates the saved plan without a request body', async () => {
    const fetchMock = stubFetch([{ method: 'POST', path: VALIDATE, body: VALID }]);
    renderBadge({ client: createQueryClient() });
    expect(await screen.findByText('valid ✓')).toBeTruthy();
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const init = fetchMock.mock.calls[0]![1] as RequestInit;
    expect(init.method).toBe('POST');
    expect(init.body).toBeUndefined();
  });

  it('shows the error count of an invalid plan', async () => {
    stubFetch([{ method: 'POST', path: VALIDATE, body: INVALID }]);
    renderBadge();
    expect(await screen.findByText('1 error')).toBeTruthy();
    expect(textOf(document.body)).not.toContain('valid ✓');
  });

  it('counts errors and warnings from the diagnostics, a warning as no error', async () => {
    stubFetch([
      {
        method: 'POST',
        path: VALIDATE,
        body: {
          valid: false,
          errors: INVALID.errors,
          warnings: ["PLAN_031: task 'T01' reads a missing file"],
          diagnostics: [
            ...INVALID.diagnostics,
            { severity: 'warning', rule_id: 'PLAN_031', task_id: 'T01', message: "task 'T01' reads a missing file" },
          ],
        },
      },
    ]);
    renderBadge();
    expect(await screen.findByText('1 error')).toBeTruthy();
  });

  const failures: Array<[string, FetchRoute | null, string]> = [
    [
      'the server cannot read the body (400)',
      {
        method: 'POST',
        path: VALIDATE,
        status: 400,
        body: {
          code: 'invalid_json',
          message: 'request body must be valid JSON',
          details: { reason: 'missing field `toml` at line 1 column 2' },
        },
      },
      'request body must be valid JSON',
    ],
    [
      'the plan is gone (404)',
      { method: 'POST', path: VALIDATE, status: 404, body: { code: 'not_found', message: "plan 'live-b' not found" } },
      "plan 'live-b' not found",
    ],
    [
      'the server fails (500)',
      { method: 'POST', path: VALIDATE, status: 500, body: { code: 'internal_error', message: 'validate source for plan live-b: disk full' } },
      'validate source for plan live-b: disk full',
    ],
    ['the server is unreachable', null, `unexpected request: POST ${VALIDATE}`],
  ];

  it.each(failures)(
    'does not claim valid when the validation request fails: %s',
    async (_case, route, reason) => {
      stubFetch(route ? [route] : []);
      renderBadge();
      const failed = await screen.findByText('validation failed');
      expect(failed.getAttribute('title')).toBe(reason);
      expect(textOf(document.body)).not.toContain('valid ✓');
    },
  );
});

describe('validationCounts', () => {
  it('counts errors and warnings from the diagnostics', () => {
    expect(validationCounts(INVALID)).toEqual({ errors: 1, warnings: 0 });
    expect(validationCounts(VALID)).toEqual({ errors: 0, warnings: 0 });
    expect(validationCounts(undefined)).toEqual({ errors: 0, warnings: 0 });
  });

  it('counts a report the server did not call valid as at least one error', () => {
    expect(validationCounts({ valid: false, errors: [], warnings: [], diagnostics: [] })).toEqual({
      errors: 1,
      warnings: 0,
    });
    expect(validationCounts({ diagnostics: [] } as unknown as WireValidation).errors).toBe(1);
  });
});

describe('an invalid plan', () => {
  it('says it can’t run, with its problem in words, and offers edit plan in place of run', async () => {
    stubFetch([{ method: 'POST', path: VALIDATE, body: INVALID }]);
    renderWithClient(
      <PlanPage plan={PLAN} selectedTaskId={null} onSelectTask={() => {}} onRequestError={() => {}} />,
      { seed: [[queryKeys.planTasks('live-b'), TASKS]] },
    );
    await waitFor(() =>
      expect(textOf(document.querySelector('[data-region="run-summary"]'))).toBe(
        'This plan can’t run yet. Fix the problem below by editing the plan, or ask roko to revise it.',
      ),
    );
    expect(textOf(document.querySelector('[data-region="problems"] [data-problem-line]'))).toContain(
      'Task 1 waits for a task the plan doesn’t have (T99).',
    );
    expect(document.querySelector('[data-action="run"]')).toBeNull();
    const orange = [...document.querySelectorAll('[data-region="status-line"] [data-you]')].map((k) => k.getAttribute('data-action'));
    expect(orange).toEqual(['edit-plan']);
  });

  it('keeps the plan’s problems out of the notice band: its page says them', () => {
    window.history.replaceState(null, '', '/?plan=live-b');
    stubFetch([]);
    renderWithClient(<Workspace />, {
      seed: [
        [queryKeys.plans, [PLAN]],
        [queryKeys.workspace, { name: 'live-ws', path: '/tmp/live-ws', branch: 'main' }],
        [queryKeys.planTasks('live-b'), TASKS],
        [queryKeys.validation('live-b'), INVALID],
      ],
    });
    expect(document.querySelector('[data-region="alert"]')).toBeNull();
    expect(textOf(document.querySelector('[data-region="problems"]'))).toContain('Task 1 waits for a task the plan doesn’t have');
  });
});
