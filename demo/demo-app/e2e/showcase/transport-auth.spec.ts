import { expect, test } from '@playwright/test';
import {
  CSRF_HEADER,
  RokoApi,
  SESSION_PATH,
  goToLogin,
  loginHref,
  routeToLoginIfLoggedOut,
  type LoginRouting,
  type SessionProbe,
} from '../../src/transport/api';

/**
 * The client half of session auth (S10 §6 T14, S11 §4.6, 9331), run in Node with a stubbed
 * `fetch`.
 */

test.describe.configure({ mode: 'serial' });

type FetchCall = { url: string; init: RequestInit };

/** Replace `fetch` for the duration of `run`, answering every call with `answer`. */
async function withFetch(
  answer: (url: string) => Response,
  run: (calls: FetchCall[]) => Promise<void>,
): Promise<void> {
  const original = globalThis.fetch;
  const calls: FetchCall[] = [];
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    calls.push({ url, init: init ?? {} });
    return answer(url);
  }) as typeof fetch;
  try {
    await run(calls);
  } finally {
    globalThis.fetch = original;
  }
}

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

const LOGGED_OUT: SessionProbe = {
  authenticated: false,
  login: 'passphrase',
  showcase_mode: true,
  scopes: [],
  expires_at: null,
};

function fakeRouting(pathname: string): LoginRouting & { visited: string[] } {
  const visited: string[] = [];
  return { location: { pathname, search: '?bundle=b-1' }, assign: (href) => visited.push(href), visited };
}

test('a non-GET carries the CSRF header, and every request the same-origin cookie', async () => {
  await withFetch(() => json({ ok: true }), async (calls) => {
    const client = new RokoApi('http://serve.test');
    await client.post('/api/showcase/runs', { arm: 'roko_fixed' });
    await client.delete('/api/auth/session');
    await client.get('/api/showcase/manifest');

    const [post, del, get] = calls.map((call) => call.init);
    const header = (init: RequestInit) => (init.headers as Record<string, string>)[CSRF_HEADER];
    expect(header(post)).toBe('1');
    expect(header(del)).toBe('1');
    expect(header(get)).toBeUndefined();
    for (const init of [post, del, get]) expect(init.credentials).toBe('same-origin');
  });
});

test('a 401 calls onUnauthorized, except from the session endpoint itself', async () => {
  await withFetch(() => json({ error: 'unauthorized' }, 401), async () => {
    let unauthorized = 0;
    const client = new RokoApi('http://serve.test', { onUnauthorized: () => { unauthorized += 1; } });
    const result = await client.get('/api/showcase/manifest');
    expect(result.ok).toBe(false);
    expect(unauthorized).toBe(1);
    await client.get(SESSION_PATH);
    expect(unauthorized).toBe(1);
  });
});

test('a logged-out showcase visitor goes to the login page, with the way back', async () => {
  expect(loginHref('/demo/p1/head-to-head', '/demo/')).toBe(
    '/demo/login?next=%2Fdemo%2Fp1%2Fhead-to-head',
  );
  expect(loginHref('/p2/audits', '/')).toBe('/login?next=%2Fp2%2Faudits');

  await withFetch(() => json(LOGGED_OUT), async (calls) => {
    const routing = fakeRouting('/demo/p1/head-to-head');
    expect(await routeToLoginIfLoggedOut('http://serve.test', routing)).toBe(true);
    expect(calls[0].url).toBe(`http://serve.test${SESSION_PATH}`);
    expect(routing.visited).toEqual([
      `${loginHref('/demo/p1/head-to-head?bundle=b-1')}`,
    ]);
  });

  // A server with token logins, or a live session, is not sent to the passphrase page.
  for (const probe of [{ ...LOGGED_OUT, login: 'token' }, { ...LOGGED_OUT, authenticated: true }]) {
    await withFetch(() => json(probe), async () => {
      const routing = fakeRouting('/demo/');
      expect(await routeToLoginIfLoggedOut('http://serve.test', routing)).toBe(false);
      expect(routing.visited).toEqual([]);
    });
  }

  // The login page never sends a visitor to itself.
  const onLogin = fakeRouting('/demo/login');
  goToLogin(onLogin);
  expect(onLogin.visited).toEqual([]);
});
