/**
 * apiErrors — shared helpers for classifying and describing API errors.
 *
 * Keep this module pure (no React, no side-effects) so it can be used from
 * both components and tests without a DOM environment.
 */

import { ApiError } from '@/api/client';
import { SIGN_IN_HINT } from '@/lib/bootstrap';

// ---------------------------------------------------------------------------
// shouldRetryQuery
// ---------------------------------------------------------------------------

/**
 * React Query `retry` callback.
 *
 * - Never retries 4xx responses — they will not fix themselves.
 * - Retries server errors and network failures up to 2 times (failureCount
 *   starts at 0 after the first failure, so `< 2` means up to two retries).
 */
export function shouldRetryQuery(failureCount: number, err: unknown): boolean {
  if (err instanceof ApiError && err.status >= 400 && err.status <= 499) {
    return false;
  }
  return failureCount < 2;
}

// ---------------------------------------------------------------------------
// describeRequestError
// ---------------------------------------------------------------------------

/**
 * Converts an arbitrary caught error into a one-sentence operator-facing
 * string.  Never shows the raw `ApiError` message ("HTTP 405 …").
 *
 * The portal ships inside the roko serve it talks to, so every route it calls
 * is there: a 404 or 405 is an error like any other, said in serve's words
 * when it sent some.
 *
 * Priority order:
 *  1. 401 Unauthorized → SIGN_IN_HINT
 *  2. ApiError with a string `body.message` → that message
 *  3. ApiError with a non-empty string body → that string
 *  4. Any other ApiError → "Request failed with status N."
 *  5. Any other Error → err.message
 *  6. Anything else → String(err)
 */
export function describeRequestError(err: unknown): string {
  if (err instanceof ApiError) {
    if (err.status === 401) return SIGN_IN_HINT;

    // Check for a server-supplied message in the body.
    const body = err.body;
    if (body !== null && typeof body === 'object') {
      const b = body as Record<string, unknown>;
      if (typeof b['message'] === 'string' && b['message'].length > 0) {
        return b['message'];
      }
    }
    if (typeof body === 'string' && body.length > 0) {
      return body;
    }

    return `Request failed with status ${err.status}.`;
  }

  if (err instanceof Error) return err.message;

  return String(err);
}
