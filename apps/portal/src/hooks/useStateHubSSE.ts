'use client';

/**
 * Roko Portal — `useStateHubSSE` React Hook
 *
 * Drives the three-step portal startup (sign in → snapshot → stream) by
 * calling `startLiveState` with real browser/API dependencies wired up to
 * the `useDashboardStore` Zustand store.
 *
 * Lifecycle:
 *  1. On mount, `startLiveState` is called with concrete deps injected here.
 *     The returned handle's `stop()` is called on unmount.
 *  2. The `postSession` dep POSTs to `/api/auth/session` and returns the HTTP
 *     status code so `startLiveState` can classify the outcome.
 *  3. The `dropFragment` dep strips the `#token=…` fragment from the address
 *     bar after the sign-in exchange completes.
 *  4. The `fetchSnapshot` dep calls `GET /api/statehub/snapshot` via the
 *     shared `api` client.
 *  5. The `openStream` dep builds a `SseClient` seeded with `lastEventId` and
 *     calls `connect(onEvent, onStatus)`; the client reconnects by itself.
 *
 * It returns nothing: the connection status goes to the store (`setConnection`),
 * where the shell reads it. Mounted once, by `app/providers.tsx`.
 */

import { useEffect } from 'react';
import { useQueryClient } from '@tanstack/react-query';

import { startLiveState } from '@/lib/bootstrap';
import { SseClient } from '@/api/sse-client';
import { api } from '@/api/client';
import { invalidatePlanFiles, planFilesChangedBy } from '@/api/queries';
import type { WireStateHubSnapshotResponse } from '@/api/contracts';
import { useDashboardStore } from '@/stores/dashboard';

// ---------------------------------------------------------------------------
// Hook
// ---------------------------------------------------------------------------

export function useStateHubSSE(): void {
  // Grab stable action references from the Zustand store.
  const setSession = useDashboardStore((s) => s.setSession);
  const replaceFromSnapshot = useDashboardStore((s) => s.replaceFromSnapshot);
  const applyEvent = useDashboardStore((s) => s.applyEvent);
  const setConnection = useDashboardStore((s) => s.setConnection);
  const queryClient = useQueryClient();

  // Start the live-state machine on mount; stop it on unmount.
  useEffect(() => {
    // The first snapshot is the page's own load; any later one replaces state the stream could not replay.
    let loaded = false;
    const handle = startLiveState({
      hash: typeof window !== 'undefined' ? window.location.hash : '',

      postSession: async (token: string): Promise<number> => {
        const res = await fetch('/api/auth/session', {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify({ token }),
        });
        // Read the empty body: Chrome reports a response nobody read as an aborted request.
        await res.arrayBuffer().catch(() => undefined);
        return res.status;
      },

      dropFragment: () => {
        if (typeof window !== 'undefined') {
          window.history.replaceState(
            null,
            '',
            window.location.pathname + window.location.search,
          );
        }
      },

      setSession,

      fetchSnapshot: () =>
        api.get<WireStateHubSnapshotResponse>('/api/statehub/snapshot'),

      // Same origin and cookie as the event stream, whose refusal it explains.
      probe: () =>
        fetch('/api/status').then(
          async (res) => {
            await res.arrayBuffer().catch(() => undefined);
            return res.status;
          },
          () => 0,
        ),

      openStream: (lastEventId, onEvent, onStatus) => {
        const client = new SseClient('', { lastEventId });
        client.connect(onEvent, onStatus);
        return { close: () => client.disconnect() };
      },

      replace: (snapshot) => {
        replaceFromSnapshot(snapshot);
        // A gap, a reset ring or a restarted serve: what the plans' files say may have changed with the state.
        if (loaded) void invalidatePlanFiles(queryClient);
        loaded = true;
      },
      apply: (event) => {
        applyEvent(event);
        // The stream carries runs, not files: a plan write, a run loading its plans or a run ending can change what
        // the plans' files say (gap-f8c57a, PORTAL-06).
        if (planFilesChangedBy(event)) void invalidatePlanFiles(queryClient);
      },
      setStatus: setConnection,

      sleep: (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)),
    });

    return () => {
      handle.stop();
    };
    // setSession, replaceFromSnapshot, applyEvent, setConnection are stable
    // Zustand action references — they never change identity.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
}
