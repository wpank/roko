/**
 * queryClient — shared QueryClient factory.
 *
 * Call `createQueryClient()` once per session (e.g. inside a `useState`
 * initialiser) instead of constructing a QueryClient inline, so the retry
 * policy is defined in one place and can be imported by tests.
 */

import { QueryClient } from '@tanstack/react-query';
import { shouldRetryQuery } from '@/lib/apiErrors';

/**
 * Returns a new QueryClient with the portal's standard defaults:
 *  - `staleTime: 30_000`   — data stays fresh for 30 s
 *  - `retry: shouldRetryQuery` — never retries 4xx; retries others up to twice
 *  - `refetchOnWindowFocus: false` — the event stream carries what runs do. It
 *    carries no file, so the reads of the plans' files turn focus refetch on
 *    themselves, and the stream's plan events invalidate them (queries.ts).
 */
export function createQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: {
        staleTime: 30_000,
        retry: shouldRetryQuery,
        refetchOnWindowFocus: false,
      },
    },
  });
}
