/**
 * bootstrap.ts — three-step portal startup: sign in, fetch snapshot, stream.
 *
 * Step 1: Exchange the launch token from the URL fragment for a session cookie.
 *         The fragment leaves the address bar before the exchange is sent: the
 *         token is serve's admin credential for its whole life.
 * Step 2: Fetch GET /api/statehub/snapshot to get the materialized state and
 *         its cursor (the next sequence number in hex).
 * Step 3: Open the SSE stream from lastEventId = cursor - 1 (decimal).
 *
 * A sign-in link pasted into the open tab changes only the fragment, which
 * loads nothing, so the hook hands it to `signIn`: the same three steps again,
 * under the new session.
 *
 * The cursor from the snapshot is the *next* sequence number in hex (e.g. "0x1f"
 * means events 0..30 are already included). `/api/events?lastEventId=N` replays
 * from N+1, so we pass N = cursor - 1. "0x0" means the ring is empty; open the
 * stream with no lastEventId.
 *
 * A `snapshot_rebased` stream event means the server's ring was reset; refetch
 * the snapshot and reopen the stream from the new cursor.
 *
 * Sessions live in the server's memory, so a restarted `roko serve` answers
 * 401 to the old cookie. EventSource hides that status; after each failed
 * stream attempt `probe` asks, and a 401 reports 'unauthorized'.
 */

import type { WireDashboardEvent, WireDashboardSnapshot, WireStateHubSnapshotResponse } from '@/api/contracts';
import { ApiError } from '@/api/client';

// ---------------------------------------------------------------------------
// Exported types defined here (T09 will make the SSE client import these)
// ---------------------------------------------------------------------------

/** 'unauthorized': the server is up but refuses this session; it wants a sign-in link. */
export type ConnectionStatus = 'connecting' | 'connected' | 'disconnected' | 'error' | 'unauthorized';

/**
 * Events that flow through the live stream callback.
 *
 * The SSE client emits a synthetic `{type:'snapshot'}` when it receives a
 * `event: gap` frame from the server, so callers get a single dispatch path.
 */
export type PortalStreamEvent =
  | WireDashboardEvent
  | { type: 'snapshot'; snapshot: WireDashboardSnapshot; cursor: string };

// ---------------------------------------------------------------------------
// Session result
// ---------------------------------------------------------------------------

export type SessionResult = 'none' | 'signed-in' | 'rejected' | 'unavailable';

/**
 * Shown in the UI when the user needs to sign in by opening the portal link
 * printed by `roko serve`.
 */
export const SIGN_IN_HINT =
  'Not signed in to this roko serve. Open its sign-in link, the one ending in #token=…; in the project, roko serve link prints it.';

// ---------------------------------------------------------------------------
// Fragment / cursor helpers
// ---------------------------------------------------------------------------

/**
 * Extract the `token` parameter from a URL fragment string.
 *
 * @param hash - The `window.location.hash` value, e.g. `"#token=abc"` or
 *               `"#a=1&token=abc"`.  The leading `#` is optional.
 * @returns The token string, or `null` when absent or empty.
 */
export function parseLaunchToken(hash: string): string | null {
  const fragment = hash.startsWith('#') ? hash.slice(1) : hash;
  if (!fragment) return null;
  const params = new URLSearchParams(fragment);
  const token = params.get('token');
  return token !== null && token.length > 0 ? token : null;
}

/**
 * Convert a hex next-sequence cursor to the decimal `lastEventId` query
 * parameter value used by `/api/events`.
 *
 * The snapshot's `cursor` field holds the *next* sequence number in hex.
 * The stream endpoint replays from `lastEventId + 1`, so we pass
 * `cursor - 1` as a decimal string.
 *
 * @param cursor - Hex cursor from the snapshot response, e.g. `"0x1f"`.
 * @returns Decimal string, e.g. `"30"`, or `null` when the cursor is zero,
 *          absent, or unparsable (open the stream from the beginning).
 */
export function cursorToLastEventId(cursor: string | null | undefined): string | null {
  if (!cursor) return null;
  if (!cursor.startsWith('0x')) return null;
  const hexPart = cursor.slice(2);
  if (!hexPart) return null;
  const n = parseInt(hexPart, 16);
  if (Number.isNaN(n) || n <= 0) return null;
  return String(n - 1);
}

// ---------------------------------------------------------------------------
// Live-state dependencies (injected for testability)
// ---------------------------------------------------------------------------

export interface LiveDeps {
  /** Current `window.location.hash` (with or without the leading `#`). */
  hash: string;

  /** POST /api/auth/session — returns the HTTP status code. */
  postSession(token: string): Promise<number>;

  /** Remove the `#token=…` fragment from the address bar, before `postSession`. */
  dropFragment(): void;

  /** Called once the sign-in step resolves. */
  setSession(result: SessionResult): void;

  /** GET /api/statehub/snapshot */
  fetchSnapshot(): Promise<WireStateHubSnapshotResponse>;

  /** GET /api/status with the stream's credentials — the HTTP status, or 0 when unreachable. */
  probe(): Promise<number>;

  /**
   * Open the SSE stream.
   *
   * @param lastEventId - decimal cursor for `?lastEventId=`, or `null` to
   *                      start from the beginning.
   * @param onEvent     - invoked for every `PortalStreamEvent`.
   * @param onStatus    - invoked when the connection status changes.
   * @returns Handle that allows closing the stream.
   */
  openStream(
    lastEventId: string | null,
    onEvent: (e: PortalStreamEvent) => void,
    onStatus: (s: ConnectionStatus) => void,
  ): { close(): void };

  /** Install a full snapshot (replacing all state). */
  replace(snapshot: WireDashboardSnapshot): void;

  /** Fold one incremental dashboard event into the state. */
  apply(event: WireDashboardEvent): void;

  /** Update the UI connection-status indicator. */
  setStatus(s: ConnectionStatus): void;

  /** Await `ms` milliseconds (injectable so tests can resolve instantly). */
  sleep(ms: number): Promise<void>;
}

// ---------------------------------------------------------------------------
// startLiveState
// ---------------------------------------------------------------------------

const INITIAL_RETRY_MS = 1_000;
const MAX_RETRY_MS = 16_000;

/** What `startLiveState` returns. */
export interface LiveHandle {
  /** Close the stream and prevent any further retries or reconnections. */
  stop(): void;

  /**
   * Sign in with the link in `hash` (a fragment with `token=`), then fetch the
   * snapshot and open the stream again under the new session: the three steps
   * of a load, for a link pasted into the open tab. A fragment with no token
   * changes nothing.
   */
  signIn(hash: string): void;
}

/**
 * Drive the three-step portal startup and the live-streaming loop.
 *
 * Returns a handle: `stop()` closes the stream and prevents any further
 * retries or reconnections; `signIn(hash)` starts over with a sign-in link
 * that arrived after the start.
 */
export function startLiveState(deps: LiveDeps): LiveHandle {
  let stopped = false;
  let stream: { close(): void } | null = null;

  // Each sign-in starts the steps over. Whatever an earlier start left going
  // (a retry, a probe, the reports of the stream it opened) checks its own
  // number against this one and drops out.
  let epoch = 0;
  const superseded = (at: number): boolean => stopped || at !== epoch;

  // While signed out, every status short of 'connected' reads 'unauthorized',
  // so retries keep asking for the sign-in link instead of flickering.
  let signedOut = false;
  let latest: ConnectionStatus = 'connecting';

  function report(status: ConnectionStatus): void {
    latest = status;
    if (status === 'connected') signedOut = false;
    deps.setStatus(signedOut && status !== 'connected' ? 'unauthorized' : status);
  }

  async function checkSession(at: number): Promise<void> {
    const code = await deps.probe().catch(() => 0);
    if (superseded(at) || latest === 'connected') return;
    signedOut = code === 401;
    report(latest);
  }

  // ── Step 1: session ────────────────────────────────────────────────────────

  async function doSession(hash: string, at: number): Promise<void> {
    const token = parseLaunchToken(hash);

    if (!token) {
      deps.setSession('none');
      return;
    }

    // Out of the address bar before the exchange is sent, so a slow or hung
    // exchange never leaves the token showing.
    deps.dropFragment();

    let result: SessionResult;
    try {
      const status = await deps.postSession(token);
      if (status === 204) {
        result = 'signed-in';
      } else if (status === 404 || status === 405) {
        result = 'unavailable';
      } else {
        result = 'rejected';
      }
    } catch {
      result = 'rejected';
    }

    if (!superseded(at)) deps.setSession(result);
  }

  // ── Steps 2+3: fetch snapshot then open stream (with retry backoff) ────────

  async function fetchAndOpen(retryDelayMs: number, at: number): Promise<void> {
    if (superseded(at)) return;

    let resp: WireStateHubSnapshotResponse;
    try {
      resp = await deps.fetchSnapshot();
    } catch (err) {
      if (superseded(at)) return;
      signedOut = err instanceof ApiError && err.status === 401;
      report('error');
      await deps.sleep(retryDelayMs);
      await fetchAndOpen(Math.min(retryDelayMs * 2, MAX_RETRY_MS), at);
      return;
    }

    if (superseded(at)) return;
    signedOut = false;

    // Install the snapshot BEFORE opening the stream.
    deps.replace(resp.state);

    if (superseded(at)) return;

    const lastEventId = cursorToLastEventId(resp.cursor);

    stream = deps.openStream(
      lastEventId,
      (event: PortalStreamEvent) => {
        if (superseded(at)) return;

        if (event.type === 'snapshot') {
          // Synthetic gap-recovery event from the SSE client.
          deps.replace(
            (event as { type: 'snapshot'; snapshot: WireDashboardSnapshot; cursor: string })
              .snapshot,
          );
        } else if (event.type === 'snapshot_rebased') {
          // Server reset its ring — close and start over.
          closeStream();
          void fetchAndOpen(INITIAL_RETRY_MS, at);
        } else {
          deps.apply(event as WireDashboardEvent);
        }
      },
      (status: ConnectionStatus) => {
        if (superseded(at)) return;
        report(status);
        if (status === 'disconnected' || status === 'error') void checkSession(at);
      },
    );
  }

  // ── Entry point ────────────────────────────────────────────────────────────

  async function run(hash: string): Promise<void> {
    const at = epoch;
    await doSession(hash, at);
    await fetchAndOpen(INITIAL_RETRY_MS, at);
  }

  function closeStream(): void {
    if (stream) {
      stream.close();
      stream = null;
    }
  }

  void run(deps.hash);

  return {
    stop(): void {
      stopped = true;
      closeStream();
    },

    signIn(hash: string): void {
      if (stopped || parseLaunchToken(hash) === null) return;
      // Bump first: the stream closing below reports 'disconnected' as it goes.
      epoch += 1;
      closeStream();
      void run(hash);
    },
  };
}
