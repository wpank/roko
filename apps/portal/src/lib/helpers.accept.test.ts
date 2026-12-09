/**
 * Acceptance: a human sentence instead of "request body must be valid JSON".
 * From plans/portal-programme/08d-portal-legibility/accept/. Times and amounts
 * read in lib/words.ts's words (the design system's §6), tested in words.test.ts.
 */
import { describe, expect, it } from 'vitest';
import { ApiError } from '@/api/client';
import { describeRequestError, OUTDATED_SERVER } from '@/lib/apiErrors';

describe('describeRequestError for an older server', () => {
  it('says the server is older instead of quoting the JSON parser', () => {
    const err = new ApiError(400, 'Bad Request', {
      code: 'invalid_json',
      details: { reason: 'missing field `slug` at line 1 column 47' },
      message: 'request body must be valid JSON',
    });
    const text = describeRequestError(err, 'generating plans');
    expect(text).toBe(OUTDATED_SERVER);
    expect(text).toMatch(/older/);
    expect(text).not.toMatch(/JSON/);
  });

  it('still passes other server messages through', () => {
    const err = new ApiError(400, 'Bad Request', { code: 'bad_request', message: 'prompt is empty' });
    expect(describeRequestError(err, 'generating plans')).toBe('prompt is empty');
  });
});
