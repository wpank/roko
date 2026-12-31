// @vitest-environment jsdom
/**
 * Acceptance: the editor shows a source it cannot load as an error, a route roko serve lacks included, with a way
 * out, and it reports unsaved text honestly.
 * From plans/portal-programme/08d-portal-legibility/accept/.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { SourceEditor } from '@/components/stage/SourceEditor';
import { renderWithClient, stubFetch, textOf } from '@/test/dom';

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const TOML = '[meta]\nplan = "hello"\n';
const notice = () => document.querySelector('[data-notice="error"]');

describe('SourceEditor', () => {
  it('shows a missing source route as an error like any other, with a way out, and reports no unsaved text', async () => {
    stubFetch([
      { path: '/api/plans/hello/source', status: 404, body: { error: 'not_found', message: 'No route matches /api/plans/hello/source' } },
    ]);
    const onDirtyChange = vi.fn();
    renderWithClient(<SourceEditor planId="hello" running={false} onClose={() => {}} onDirtyChange={onDirtyChange} />);
    await waitFor(() => expect(notice()).not.toBeNull());
    expect(textOf(notice())).toContain('No route matches /api/plans/hello/source');
    expect(screen.getByRole('button', { name: 'Close' })).toBeTruthy();
    expect(onDirtyChange).not.toHaveBeenCalledWith(true);
  });

  it('reports unsaved text while it differs from what loaded', async () => {
    stubFetch([{ path: '/api/plans/hello/source', body: { id: 'hello', path: 'plans/hello/tasks.toml', toml: TOML } }]);
    const onDirtyChange = vi.fn();
    renderWithClient(<SourceEditor planId="hello" running={false} onClose={() => {}} onDirtyChange={onDirtyChange} />);
    const editor = (await screen.findByLabelText('Plan source TOML')) as HTMLTextAreaElement;
    await waitFor(() => expect(editor.value).toBe(TOML));
    fireEvent.change(editor, { target: { value: TOML + '# edit\n' } });
    expect(onDirtyChange).toHaveBeenLastCalledWith(true);
    fireEvent.change(editor, { target: { value: TOML } });
    expect(onDirtyChange).toHaveBeenLastCalledWith(false);
  });
});
