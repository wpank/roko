/**
 * Roko Portal — Base HTTP Client
 *
 * Thin wrapper around `fetch` that:
 *  - Sends every request to the page's own origin, as the sign-in exchange, the probe and the event
 *    stream do (`hooks/useStateHubSSE.ts`): roko serve hosts the exported portal, and `next dev`
 *    proxies `/api/*` to roko serve (`next.config.ts`). The session cookie goes with each request;
 *    there is no other credential and no other server to talk to (bug-a5cc52).
 *  - Deserialises JSON responses and throws typed `ApiError` on non-2xx
 */

// ---------------------------------------------------------------------------
// Error type
// ---------------------------------------------------------------------------

export class ApiError extends Error {
  constructor(
    public readonly status: number,
    public readonly statusText: string,
    public readonly body: unknown,
  ) {
    super(`HTTP ${status} ${statusText}`);
    this.name = 'ApiError';
  }
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

class RokoApiClient {
  /** `path` (absolute, such as `/api/plans`) with `params` set in its query, as a same-origin URL. */
  private url(path: string, params?: Record<string, string>): string {
    const url = new URL(path, 'http://same-origin.invalid');
    for (const [key, value] of Object.entries(params ?? {})) {
      url.searchParams.set(key, value);
    }
    return `${url.pathname}${url.search}`;
  }

  private async request<T>(
    method: string,
    path: string,
    options: {
      params?: Record<string, string>;
      body?: unknown;
    } = {},
  ): Promise<T> {
    const { params, body } = options;
    const response = await fetch(this.url(path, params), {
      method,
      headers: { 'Content-Type': 'application/json' },
      body: body !== undefined ? JSON.stringify(body) : undefined,
    });

    if (!response.ok) {
      let errorBody: unknown;
      try {
        errorBody = await response.json();
      } catch {
        errorBody = await response.text().catch(() => null);
      }
      throw new ApiError(response.status, response.statusText, errorBody);
    }

    // Some endpoints return 204 No Content. Read the empty body anyway: Chrome reports a response nobody read as
    // an aborted request.
    if (response.status === 204) {
      await response.arrayBuffer().catch(() => undefined);
      return undefined as unknown as T;
    }

    return response.json() as Promise<T>;
  }

  // -------------------------------------------------------------------------
  // Public HTTP verbs
  // -------------------------------------------------------------------------

  get<T>(path: string, params?: Record<string, string>): Promise<T> {
    return this.request<T>('GET', path, { params });
  }

  post<T>(path: string, body?: unknown): Promise<T> {
    return this.request<T>('POST', path, { body });
  }

  put<T>(path: string, body?: unknown): Promise<T> {
    return this.request<T>('PUT', path, { body });
  }

  delete<T>(path: string): Promise<T> {
    return this.request<T>('DELETE', path);
  }
}

// ---------------------------------------------------------------------------
// Singleton export
// ---------------------------------------------------------------------------

export const api = new RokoApiClient();
