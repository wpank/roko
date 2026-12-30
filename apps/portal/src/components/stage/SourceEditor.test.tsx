// @vitest-environment jsdom
/**
 * A rejected save lists each diagnostic with its rule id, and a task id that
 * jumps to that task's `[[task]]` line (design §4a, gap-cb9274).
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import type { QueryClient } from '@tanstack/react-query';
import type { WireDiagnostic } from '@/api/contracts';
import { queryKeys } from '@/api/queries';
import { SourceEditor, findTaskLine } from '@/components/stage/SourceEditor';
import { renderWithClient, stubFetch, textOf } from '@/test/dom';

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

/** Three tasks, each `id` spelled differently. */
const TOML = [
  '[meta]',
  'plan = "hello"',
  '',
  '[[task]]',
  'id = "T01"',
  'title = "Scaffold the project"',
  '',
  '[[task.verify]]',
  'phase = "structural"',
  'command = "test -f hello/Cargo.toml"',
  '',
  '[[task]]',
  'title = "Print hello world"',
  "id='T02'",
  'depends_on = ["T99"]',
  '',
  '[[task]]   # the last one',
  '  id   =   "T03"',
  '',
].join('\n');

/** Offset of the n-th (0-based) `[[task]]` line in TOML. */
function taskLine(n: number): number {
  let at = -1;
  for (let i = 0; i <= n; i++) at = TOML.indexOf('[[task]]', at + 1);
  return at;
}

const DIAGNOSTICS: WireDiagnostic[] = [
  { severity: 'error', rule_id: 'PLAN_005', task_id: 'T02', message: "task 'T02' depends on unknown task 'T99'" },
  { severity: 'warning', rule_id: 'PLAN_031', task_id: 'T01', message: "task 'T01' reads 'docs/missing.md', which does not exist" },
  { severity: 'warning', rule_id: 'PLAN_020', message: 'the plan has no estimate' },
];

describe('findTaskLine', () => {
  it('finds a task whatever the spacing and quotes of its id', () => {
    expect(findTaskLine(TOML, 'T01')).toBe(taskLine(0));
    expect(findTaskLine(TOML, 'T02')).toBe(taskLine(1));
    expect(findTaskLine(TOML, 'T03')).toBe(taskLine(2));
  });

  it('ignores ids outside a task’s own table, and unknown tasks', () => {
    expect(findTaskLine(TOML, 'T99')).toBeNull();
    expect(findTaskLine('[[task]]\nid = "T01"\n\n[task.context]\nid = "T04"\n', 'T04')).toBeNull();
    expect(findTaskLine('[meta]\nid = "T05"\n', 'T05')).toBeNull();
  });
});

describe('SourceEditor diagnostics', () => {
  async function rejectSave() {
    stubFetch([
      { path: '/api/plans/hello/source', body: { id: 'hello', path: 'plans/hello/tasks.toml', toml: TOML } },
      {
        method: 'PUT',
        path: '/api/plans/hello/source',
        status: 422,
        body: {
          code: 'invalid_plan',
          message: DIAGNOSTICS[0]!.message,
          errors: ["PLAN_005: task 'T02' depends on unknown task 'T99'"],
          warnings: [],
          diagnostics: DIAGNOSTICS,
        },
      },
    ]);
    renderWithClient(<SourceEditor planId="hello" running={false} onClose={() => {}} />);
    const editor = (await screen.findByLabelText('Plan source TOML')) as HTMLTextAreaElement;
    await waitFor(() => expect(editor.value).toBe(TOML));
    fireEvent.click(document.querySelector('[data-action="save-source"]')!);
    await waitFor(() => expect(document.querySelectorAll('[data-diagnostic]')).toHaveLength(3));
    return editor;
  }

  it('shows the rule id and the task of each diagnostic after a rejected save', async () => {
    await rejectSave();
    const rows = [...document.querySelectorAll('[data-diagnostic]')];
    expect(rows.map((row) => textOf(row.querySelector('[data-rule-id]')))).toEqual([
      'PLAN_005',
      'PLAN_031',
      'PLAN_020',
    ]);
    expect(textOf(rows[0]!)).toBe("error PLAN_005 T02: task 'T02' depends on unknown task 'T99'");
    const link = rows[0]!.querySelector('[data-task-link]')!;
    expect(link.tagName).toBe('BUTTON');
    expect(link.getAttribute('data-task-link')).toBe('T02');
    expect(rows[2]!.querySelector('[data-task-link]')).toBeNull();
  });

  it('moves the caret to the first task named once the save is rejected', async () => {
    const editor = await rejectSave();
    await waitFor(() => expect(editor.selectionStart).toBe(taskLine(1)));
    expect(document.activeElement).toBe(editor);
  });

  it('clicking a task id moves the caret to that task’s [[task]] line', async () => {
    const editor = await rejectSave();
    fireEvent.click(document.querySelector('[data-task-link="T01"]')!);
    expect(document.activeElement).toBe(editor);
    expect(editor.selectionStart).toBe(taskLine(0));
    expect(editor.selectionEnd).toBe(taskLine(0));

    fireEvent.click(document.querySelector('[data-task-link="T02"]')!);
    expect(editor.selectionStart).toBe(taskLine(1));
    expect(editor.value).toBe(TOML);
  });
});

describe('SourceEditor and the file on disk (PORTAL-06)', () => {
  const PATH = '/api/plans/hello/source';
  const source = (toml: string) => ({ id: 'hello', path: 'plans/hello/tasks.toml', toml });
  /** The file as a terminal left it while the editor was open. */
  const CHANGED = TOML.replace('title = "Scaffold the project"', 'title = "Scaffold the workspace"');
  const MINE = TOML + '\n# my edit\n';
  const SAVED = { saved: true, errors: [], warnings: [], diagnostics: [] };
  const puts = (fetch: ReturnType<typeof stubFetch>) =>
    fetch.mock.calls.filter(([, init]) => (init?.method ?? 'GET') === 'PUT');
  const notice = () => document.querySelector('[data-region="changed-on-disk"]');
  /** What the event stream and a focused window do: mark the source stale, so the editor reads it again. */
  const readAgain = (client: QueryClient) =>
    act(() => client.invalidateQueries({ queryKey: queryKeys.planSource('hello') }));

  /** Open the editor on TOML and type an edit; the file then says CHANGED. */
  async function editThenChangeOnDisk(onClose = () => {}, onDirtyChange = vi.fn()) {
    stubFetch([{ path: PATH, body: source(TOML) }]);
    const { client } = renderWithClient(
      <SourceEditor planId="hello" running={false} onClose={onClose} onDirtyChange={onDirtyChange} />,
    );
    const editor = (await screen.findByLabelText('Plan source TOML')) as HTMLTextAreaElement;
    await waitFor(() => expect(editor.value).toBe(TOML));
    fireEvent.change(editor, { target: { value: MINE } });
    const fetch = stubFetch([
      { path: PATH, body: source(CHANGED) },
      { method: 'PUT', path: PATH, body: SAVED },
    ]);
    return { client, editor, fetch };
  }

  it('reads the file again before a save, and replaces nothing that changed on disk since it opened', async () => {
    const onClose = vi.fn();
    const { editor, fetch } = await editThenChangeOnDisk(onClose);
    fireEvent.click(document.querySelector('[data-action="save-source"]')!);
    await waitFor(() => expect(notice()).not.toBeNull());
    expect(textOf(notice())).toContain('plans/hello/tasks.toml changed on disk');
    expect(puts(fetch)).toHaveLength(0);
    expect(editor.value).toBe(MINE);
    expect(onClose).not.toHaveBeenCalled();
  });

  it('saves over the change only when asked to', async () => {
    const onClose = vi.fn();
    const { fetch } = await editThenChangeOnDisk(onClose);
    fireEvent.click(document.querySelector('[data-action="save-source"]')!);
    await waitFor(() => expect(notice()).not.toBeNull());
    fireEvent.click(document.querySelector('[data-action="save-anyway"]')!);
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
    expect(puts(fetch).map(([, init]) => JSON.parse(String(init!.body)).toml)).toEqual([MINE]);
  });

  it('loads the changed file in place of the edits when asked to', async () => {
    const onDirtyChange = vi.fn();
    const { editor, fetch } = await editThenChangeOnDisk(() => {}, onDirtyChange);
    fireEvent.click(document.querySelector('[data-action="save-source"]')!);
    await waitFor(() => expect(notice()).not.toBeNull());
    fireEvent.click(document.querySelector('[data-action="load-file"]')!);
    expect(editor.value).toBe(CHANGED);
    expect(notice()).toBeNull();
    expect(onDirtyChange).toHaveBeenLastCalledWith(false);
    expect(puts(fetch)).toHaveLength(0);
  });

  it('says so as soon as it reads the change under unsaved edits, before any save', async () => {
    const { client, editor } = await editThenChangeOnDisk();
    await readAgain(client);
    await waitFor(() => expect(notice()).not.toBeNull());
    expect(editor.value).toBe(MINE);
  });

  it('follows the file while it holds no edits', async () => {
    stubFetch([{ path: PATH, body: source(TOML) }]);
    const onDirtyChange = vi.fn();
    const { client } = renderWithClient(
      <SourceEditor planId="hello" running={false} onClose={() => {}} onDirtyChange={onDirtyChange} />,
    );
    const editor = (await screen.findByLabelText('Plan source TOML')) as HTMLTextAreaElement;
    await waitFor(() => expect(editor.value).toBe(TOML));
    stubFetch([{ path: PATH, body: source(CHANGED) }]);
    await readAgain(client);
    await waitFor(() => expect(editor.value).toBe(CHANGED));
    expect(notice()).toBeNull();
    expect(onDirtyChange).not.toHaveBeenCalledWith(true);
  });
});
