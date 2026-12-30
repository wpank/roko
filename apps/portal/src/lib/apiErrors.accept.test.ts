/**
 * Acceptance: request errors — client errors are never retried, a route roko serve answers 404 or 405 for is an
 * error like any other, and no alert shows a raw HTTP status line.
 * From plans/portal-programme/08b-portal-polish/accept/.
 */
import { describe, expect, it } from 'vitest';
import { ApiError } from '@/api/client';
import { createQueryClient } from '@/api/queryClient';
import { SIGN_IN_HINT } from '@/lib/bootstrap';
import { describeRequestError, shouldRetryQuery } from '@/lib/apiErrors';

const routeMissing = new ApiError(404, 'Not Found', {
  error: 'not_found',
  message: 'No route matches /api/plans/hello/source',
});
const planNotFound = new ApiError(404, 'Not Found', {
  code: 'not_found',
  message: "plan 'ghost' not found",
});
const methodNotAllowed = new ApiError(405, 'Method Not Allowed', null);

describe('shouldRetryQuery', () => {
  it('never retries a client error', () => {
    for (const status of [400, 401, 404, 405, 409, 422]) {
      expect(shouldRetryQuery(0, new ApiError(status, '', null))).toBe(false);
    }
  });

  it('retries server and network errors twice', () => {
    const serverError = new ApiError(503, 'Service Unavailable', null);
    expect(shouldRetryQuery(0, serverError)).toBe(true);
    expect(shouldRetryQuery(1, serverError)).toBe(true);
    expect(shouldRetryQuery(2, serverError)).toBe(false);
    expect(shouldRetryQuery(1, new TypeError('fetch failed'))).toBe(true);
    expect(shouldRetryQuery(2, new TypeError('fetch failed'))).toBe(false);
  });

  it('is the default retry policy of the portal query client', () => {
    expect(createQueryClient().getDefaultOptions().queries?.retry).toBe(shouldRetryQuery);
  });
});

describe('describeRequestError', () => {
  it('reads a missing route as an error like any other, in its own words', () => {
    // The portal ships inside the serve it calls, so a route it lacks is a fault to show, not a feature to excuse.
    expect(describeRequestError(routeMissing)).toBe('No route matches /api/plans/hello/source');
    expect(describeRequestError(methodNotAllowed)).toBe('Request failed with status 405.');
  });

  it('sends a 401 to the sign-in hint', () => {
    expect(describeRequestError(new ApiError(401, 'Unauthorized', null))).toBe(SIGN_IN_HINT);
  });

  it("uses the server's message when it sent one", () => {
    const conflict = new ApiError(409, 'Conflict', {
      code: 'conflict',
      message: 'a plan-set run is already active',
    });
    expect(describeRequestError(conflict)).toBe('a plan-set run is already active');
    expect(describeRequestError(planNotFound)).toBe("plan 'ghost' not found");
    expect(describeRequestError(new ApiError(400, 'Bad Request', 'slug is required'))).toBe('slug is required');
  });

  it('never shows a raw HTTP status line', () => {
    const text = describeRequestError(new ApiError(502, 'Bad Gateway', null));
    expect(text).toBe('Request failed with status 502.');
    expect(text).not.toMatch(/HTTP \d{3}/);
  });

  it('falls back to the error message for other errors', () => {
    expect(describeRequestError(new TypeError('fetch failed'))).toBe('fetch failed');
    expect(describeRequestError('offline')).toBe('offline');
  });
});
