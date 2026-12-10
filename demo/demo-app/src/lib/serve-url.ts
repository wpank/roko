/** Resolve the browser-facing roko serve URL. */
function viteEnv(name: string): string | undefined {
  if (typeof import.meta === 'undefined') return undefined;
  const value = (import.meta as any).env?.[name];
  return typeof value === 'string' && value.length > 0 ? value : undefined;
}

/** `VITE_ROKO_SERVE_URL` when set, else the page's own origin (`''`, relative paths). */
function resolveServeUrl(): string {
  const env = viteEnv('VITE_ROKO_SERVE_URL');
  if (env) return env.replace(/\/$/, '');

  // Outside a browser (Node specs) or on a file: page there is no origin to share.
  if (typeof window === 'undefined' || window.location.protocol === 'file:') {
    return 'http://localhost:6677';
  }

  // The Vite dev server proxies /api to roko serve, and roko serve hosts the built app at
  // /demo/ itself (Docker, Fly): either way the page's own origin reaches it.
  return '';
}

export const SERVE_URL = resolveServeUrl();
