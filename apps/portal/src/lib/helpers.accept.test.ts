/**
 * Acceptance: a request error reads as roko serve's own sentence. The portal ships inside the serve it talks to,
 * so a body serve could not read is the portal's mistake, said as serve says it, never "update the server".
 * From plans/portal-programme/08d-portal-legibility/accept/. Times and amounts read in lib/words.ts's words (the
 * design system's §6), tested in words.test.ts.
 */
import { describe, expect, it } from 'vitest';
import { ApiError } from '@/api/client';
import { describeRequestError } from '@/lib/apiErrors';

describe('describeRequestError', () => {
  it('passes the server messages through, a body it could not read included', () => {
    const unread = new ApiError(400, 'Bad Request', {
      code: 'invalid_json',
      details: { reason: 'missing field `slug` at line 1 column 47' },
      message: 'request body must be valid JSON',
    });
    expect(describeRequestError(unread, 'generating plans')).toBe('request body must be valid JSON');
    const err = new ApiError(400, 'Bad Request', { code: 'bad_request', message: 'prompt is empty' });
    expect(describeRequestError(err, 'generating plans')).toBe('prompt is empty');
  });
});
