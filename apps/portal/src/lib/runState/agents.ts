/**
 * Agents: who works each task, on which try and since when, and where their output goes. An agent's spawn links its
 * task and starts the task's try (`./tries.ts`): a Graph task's second try arrives as a new agent_spawned with
 * attempt 2, not as a second task_started, so this is where tries are counted, a new try's checks cleared and its
 * transcript divider drawn. Output is filed under the task it names, else its agent's task (`./transcripts.ts`).
 */

import { decodeFrame } from '@/lib/streamRecord';
import type { AttemptDivider } from '@/lib/streamRecord';
import type { AgentRun, EventOf, RunState } from './state';
import { taskKey } from './state';
import { appendFrame, appendTranscript, dropUnscreened } from './transcripts';
import { startTry } from './tries';

/** `agent_spawned`: an agent starts work on its task's try, or is announced again. */
export function agentSpawned(state: RunState, event: EventOf<'agent_spawned'>, nowMs: number): RunState {
  const role = event.role || event.model || 'impl';
  const model = event.model ?? '';
  const existing = state.agents[event.agent_id];
  // Start the clock on first spawn, restart or a new try; keep it when the same agent
  // is re-announced on the same try while still active (avoids jitter from duplicate events).
  const attempt = event.attempt ?? 1;
  const sameTry = existing?.active && (existing.attempt ?? 1) === attempt;
  const spawnedAtMs = sameTry ? (existing.spawnedAtMs ?? nowMs) : nowMs;
  const agent: AgentRun = {
    agentId: event.agent_id,
    planId: event.plan_id ?? null,
    taskId: event.task_id ?? null,
    role,
    model,
    attempt,
    active: true,
    spawnedAtMs,
    costUsd: existing?.costUsd ?? 0,
    inputTokens: existing?.inputTokens ?? 0,
    outputTokens: existing?.outputTokens ?? 0,
  };

  // Link the task's agentId/role/model on spawn, and start its try. A Graph task's second try arrives as a
  // new agent_spawned with attempt 2, not as a second task_started, so this is where tries are counted.
  let newTasks = state.tasks;
  let newTranscripts = state.transcripts;
  if (event.plan_id && event.task_id) {
    const key = taskKey(event.plan_id, event.task_id);
    const task = state.tasks[key];
    if (task) {
      const before = task.tries ?? [];
      const tries = startTry(before, attempt, model || null);
      const isNewTry = before.length > 0 && !before.some((t) => t.attempt === attempt);
      newTasks = {
        ...state.tasks,
        [key]: {
          ...task,
          agentId: event.agent_id,
          role,
          model,
          tries,
          attempts: Math.max(task.attempts, tries.length),
          // A new try's checks run again: the last try's verdicts live on in its try line.
          checks: isNewTry ? [] : task.checks,
        },
      };
      // A new try after an earlier one gets its divider, unless a restart already drew it.
      const transcript = state.transcripts[key];
      const last = transcript?.entries[transcript.entries.length - 1];
      if (isNewTry && transcript && !(last?.kind === 'divider' && last.attempt === attempt)) {
        const divider: AttemptDivider = { kind: 'divider', attempt };
        newTranscripts = { ...state.transcripts, [key]: appendTranscript(transcript, divider) };
      }
    }
  }

  return {
    ...state,
    agents: { ...state.agents, [event.agent_id]: agent },
    tasks: newTasks,
    transcripts: newTranscripts,
  };
}

/** `agent_completed`: an agent stopped; what it wrote that was never screened goes. */
export function agentCompleted(state: RunState, event: EventOf<'agent_completed'>): RunState {
  const existing = state.agents[event.agent_id];
  if (!existing) return state;

  return {
    ...state,
    agents: { ...state.agents, [event.agent_id]: { ...existing, active: false } },
    // Remove every unscreened entry belonging to this agent from all transcripts
    transcripts: dropUnscreened(state.transcripts, event.agent_id),
  };
}

/** `agent_heartbeat`: an agent still works; one not seen before is taken as an implementer. */
export function agentHeartbeat(state: RunState, event: EventOf<'agent_heartbeat'>, nowMs: number): RunState {
  const existing = state.agents[event.agent_id];
  // Fill spawnedAtMs only when it is not yet known
  const spawnedAtMs =
    existing?.spawnedAtMs != null ? existing.spawnedAtMs : nowMs - event.elapsed_ms;

  const agent: AgentRun = existing
    ? { ...existing, spawnedAtMs }
    : {
        agentId: event.agent_id,
        planId: event.plan_id,
        taskId: event.task_id,
        role: 'impl',
        model: '',
        active: true,
        spawnedAtMs,
        costUsd: 0,
        inputTokens: 0,
        outputTokens: 0,
      };

  return { ...state, agents: { ...state.agents, [event.agent_id]: agent } };
}

/** `agent_output`: one record an agent wrote, filed under its task's transcript. */
export function agentOutput(state: RunState, event: EventOf<'agent_output'>): RunState {
  const frame = decodeFrame(event.content);
  const agentId = event.agent_id;
  const attempt = event.attempt ?? frame.attempt ?? 0;

  // Resolve the transcript key: prefer event's plan/task, then agent's current context
  let key: string | null = null;
  if (event.plan_id && event.task_id) {
    key = taskKey(event.plan_id, event.task_id);
  } else {
    const agent = state.agents[event.agent_id];
    if (agent?.planId && agent?.taskId) {
      key = taskKey(agent.planId, agent.taskId);
    }
  }

  // Drop if no context
  if (!key) return state;

  const transcript = state.transcripts[key] ?? { entries: [], dropped: 0 };
  const newTranscript = appendFrame(transcript, frame, agentId, attempt);
  // If appendFrame returned the same object (ignored live record), skip state copy
  if (newTranscript === transcript) return state;
  return {
    ...state,
    transcripts: {
      ...state.transcripts,
      [key]: newTranscript,
    },
  };
}
