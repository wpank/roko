/**
 * The API client reads every response it gets, even an empty 204: Chrome reports a response nobody read as an
 * aborted request, which the CI browser check counts as a failure (gap-60f6b6). It calls the page's own origin
 * with the session cookie alone, whatever an older portal left in localStorage (bug-a5cc52).
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { api } from '@/api/client';

afterEach(() => vi.unstubAllGlobals());

describe('a connection URL and an API key an older portal left in localStorage', () => {
  it('change nothing: the request goes to the page origin, with no Authorization header', async () => {
    const stored: Record<string, string> = {
      'roko-connection-url': 'http://elsewhere.invalid:9999',
      'roko-api-key': 'stale-key',
    };
    vi.stubGlobal('window', { location: { href: 'http://localhost:6677/' } });
    vi.stubGlobal('localStorage', { getItem: (key: string) => stored[key] ?? null });
    const fetch = vi.fn(async (_url: string, _init?: RequestInit) => new Response('{}'));
    vi.stubGlobal('fetch', fetch);
    // The client is a module singleton: load a fresh one under these globals.
    vi.resetModules();
    const { api: fresh } = await import('@/api/client');

    await fresh.get('/api/status', { since: '7' });

    const [url, init] = fetch.mock.calls[0];
    expect(url).toBe('/api/status?since=7');
    expect(new Headers(init?.headers).has('Authorization')).toBe(false);
  });
});

describe('an empty 204', () => {
  it('is read, and comes back as undefined', async () => {
    const response = new Response(null, { status: 204 });
    const read = vi.spyOn(response, 'arrayBuffer');
    vi.stubGlobal('fetch', vi.fn(async () => response));
    await expect(api.post('/api/plans/greeting/cancel')).resolves.toBeUndefined();
    expect(read).toHaveBeenCalledOnce();
  });
});
