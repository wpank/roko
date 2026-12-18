/**
 * Transcripts: what each task's agents wrote, keyed like tasks, capped at MAX_TRANSCRIPT_ENTRIES (the oldest entry
 * goes first and is counted in `dropped`). Live output follows the stream's screening rules: a live tool start is a
 * step that stays; live content not yet screened shows until that agent and try's screened record arrives, or the
 * agent or the run ends; any other live record is not kept. Retries add their dividers (`./tasks.ts`,
 * `./agents.ts`).
 */

import type { Frame, ToolStep, TranscriptEntry, UnscreenedEntry } from '@/lib/streamRecord';
import type { Transcript } from './state';

export const MAX_TRANSCRIPT_ENTRIES = 2000;

/** Append a TranscriptEntry to a Transcript, capping at MAX_TRANSCRIPT_ENTRIES. */
export function appendTranscript(t: Transcript, entry: TranscriptEntry): Transcript {
  if (t.entries.length < MAX_TRANSCRIPT_ENTRIES) {
    return { entries: [...t.entries, entry], dropped: t.dropped };
  }
  // Drop oldest entry and count it
  return {
    entries: [...t.entries.slice(1), entry],
    dropped: t.dropped + 1,
  };
}

/**
 * Fold one decoded Frame into a transcript, applying the live-output rules:
 * - live, not unscreened, tool_start  → ToolStep entry (never removed later)
 * - live, unscreened                  → UnscreenedEntry
 * - live, anything else               → ignore (return transcript unchanged)
 * - not live (screened record)        → remove same-agent/attempt unscreened
 *                                       entries first, then append the record
 */
export function appendFrame(
  t: Transcript,
  frame: Frame,
  agentId: string,
  attempt: number,
): Transcript {
  if (frame.live) {
    if (!frame.unscreened && frame.record.kind === 'tool_start') {
      const step: ToolStep = {
        kind: 'step',
        toolId: frame.record.toolId,
        tool: frame.record.tool,
        target: frame.target,
        agentId,
        attempt,
      };
      return appendTranscript(t, step);
    }
    if (frame.unscreened) {
      const entry: UnscreenedEntry = {
        kind: 'unscreened',
        record: frame.record,
        input: frame.input,
        agentId,
        attempt,
      };
      return appendTranscript(t, entry);
    }
    // Any other live record (non-unscreened, non-step) → ignore
    return t;
  }
  // Screened record: remove unscreened entries for this agentId+attempt, then append
  const before = t.entries;
  const filtered = before.filter(
    (e) => e.kind !== 'unscreened' || e.agentId !== agentId || e.attempt !== attempt,
  );
  const base: Transcript =
    filtered.length !== before.length ? { entries: filtered, dropped: t.dropped } : t;
  return appendTranscript(base, frame.record);
}

/** `t` without its unscreened entries (only `agentId`'s, when given), or `t` itself when it has none. */
export function withoutUnscreened(t: Transcript, agentId?: string): Transcript {
  const entries = t.entries.filter(
    (e) => e.kind !== 'unscreened' || (agentId !== undefined && e.agentId !== agentId),
  );
  return entries.length !== t.entries.length ? { entries, dropped: t.dropped } : t;
}

/**
 * Every transcript without its unscreened entries (only `agentId`'s, when given): what an ended agent or run never
 * screened goes. A transcript that had none keeps its identity, and so does the record when none had any.
 */
export function dropUnscreened(
  transcripts: Record<string, Transcript>,
  agentId?: string,
): Record<string, Transcript> {
  let next = transcripts;
  for (const [key, transcript] of Object.entries(transcripts)) {
    const kept = withoutUnscreened(transcript, agentId);
    if (kept !== transcript) {
      if (next === transcripts) {
        next = { ...transcripts };
      }
      next[key] = kept;
    }
  }
  return next;
}
