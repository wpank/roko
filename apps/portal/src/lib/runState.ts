/**
 * runState.ts — pure fold that assembles live RunState from dashboard events.
 *
 * `applyEvent` mirrors `DashboardSnapshot::apply_with_ts` in
 * `crates/roko-core/src/dashboard_snapshot.rs`.
 *
 * Rules:
 * - Never mutate the input state — always return new objects.
 * - Never call Date.now() — time is passed in as `nowMs`.
 */

import type { WireDashboardEvent, WireDashboardSnapshot } from '@/api/contracts';
import {
  TASK_OUTCOME_ACCEPTED_WITH_FAILURES,
  TASK_OUTCOME_ALREADY_SATISFIED,
  TASK_OUTCOME_BLOCKED,
  TASK_OUTCOME_INTERRUPTED,
  TASK_OUTCOME_PASSED_WITH_PREEXISTING_FAILURES,
  TASK_OUTCOME_UNVERIFIED,
} from '@/api/contracts';
import { decodeFrame } from '@/lib/streamRecord';
import type { Frame, TranscriptEntry, AttemptDivider, ToolStep, UnscreenedEntry } from '@/lib/streamRecord';

// ── Constants ──────────────────────────────────────────────────────────────────

export const MAX_TRANSCRIPT_ENTRIES = 2000;
export const MAX_ERRORS = 50;
export const MAX_USAGE_SAMPLES = 600;

// ── Types ──────────────────────────────────────────────────────────────────────

export type TaskStatus =
  | 'active'
  | 'passed'
  // Passed apart from tests that also failed on the run's start commit
  // (gap-161be1): counted as passed, shown apart.
  | 'passed_with_preexisting_failures'
  | 'failed'
  // Still running when its run ended other than by cancellation (bug-60ccba):
  // counted as failed, shown apart.
  | 'interrupted'
  | 'accepted_with_failures'
  | 'already_satisfied'
  | 'unverified'
  | 'skipped'
  | 'cancelled';

export type PlanPhase = 'pending' | 'running' | 'completed' | 'failed' | 'cancelled';

export interface CheckRun {
  name: string;
  index: number | null;
  phase: string;
  status: 'running' | 'passed' | 'failed';
  output: string;
}

export interface TaskRun {
  planId: string;
  taskId: string;
  title: string;
  status: TaskStatus;
  phase: string;
  attempts: number;
  startedAtMs: number | null;
  finishedAtMs: number | null;
  agentId: string | null;
  role: string | null;
  model: string | null;
  costUsd: number;
  inputTokens: number;
  outputTokens: number;
  checks: CheckRun[];
  /** Monotonically increasing per plan; absent/0 means generation 0. */
  generation?: number;
  /** For a blocked task (shown as skipped): the failed task that blocked it, if one did. */
  blockedBy?: string | null;
  /** For a blocked task: why it will not run. */
  blockedReason?: string | null;
  /** Its tries in this run, oldest first: one per agent_spawned attempt, settled by attempt_settled. */
  tries?: TryRun[];
  /**
   * What its running try's calls have cost so far, as each returned (call_cost): SPENT counts it until the try
   * settles and its own cost counts (gap-c1726f).
   */
  liveCall?: { attempt: number; usd: number } | null;
}

/** One try at a task: the model that made it and how it ended. */
export interface TryRun {
  /** The attempt, from 1. */
  attempt: number;
  model: string | null;
  state: 'running' | 'passed' | 'failed';
  /** The check that failed it, as roko names it (`verify:0/usage`), when one did. */
  failedCheck: string | null;
  /** The first line of why it failed, when it did. */
  detail: string | null;
  costUsd: number | null;
  durationMs: number | null;
  /** Whether it moved the task up to a stronger model for the next try. */
  climbed: boolean;
}

export interface PlanRun {
  planId: string;
  title: string | null;
  phase: PlanPhase;
  tasksTotal: number;
  tasksDone: number;
  tasksFailed: number;
  tasksAccepted: number;
  /** Tasks that completed without a verify step judging them; also in tasksDone. Absent means 0. */
  tasksUnverified?: number;
  startedAtMs: number | null;
  finishedAtMs: number | null;
  etaMinutes: number | null;
  costUsd: number;
  /** Incremented each time a finished plan starts a new run. Absent/0 means generation 0. */
  generation?: number;
  /**
   * The plan's own check on this run: the latest result of each step that has ended, in step order. CHECKS counts
   * each step once from these; a failed step ends the check, so the steps after it never report.
   */
  planChecks?: PlanCheckRun[];
  /** What earlier processes of a resumed run spent, which its SPENT counts with this process's (gap-c1726f). */
  carriedUsd?: number;
}

/** How one step of a plan's own check ended (`plan_check_finished`, or the snapshot's `plan_checks`). */
export interface PlanCheckRun {
  /** The step, from 1. */
  step: number;
  /** How many steps the check has. */
  steps: number;
  name: string | null;
  passed: boolean;
}

export interface AgentRun {
  agentId: string;
  planId: string | null;
  taskId: string | null;
  role: string;
  model: string;
  /** The task's attempt this agent works, from 1. */
  attempt?: number;
  active: boolean;
  spawnedAtMs: number | null;
  costUsd: number;
  inputTokens: number;
  outputTokens: number;
}

export interface Transcript {
  entries: TranscriptEntry[];
  dropped: number;
}

export interface PlanSetMember {
  position: number;
  wave: number;
  dependsOn: string[];
  conflictsWith: string[];
}

export interface RunState {
  planSet: { planIds: string[]; tasksTotal: number; loadedAtMs: number; members?: Record<string, PlanSetMember> } | null;
  plans: Record<string, PlanRun>;
  tasks: Record<string, TaskRun>;
  agents: Record<string, AgentRun>;
  transcripts: Record<string, Transcript>;
  errors: { message: string; atMs: number }[];
  run: { startedAtMs: number | null; durationMs: number | null; outcome: string | null };
  /** Everything the server has recorded since it started; see `runCostUsd` for a run's cost. */
  totals: { costUsd: number; inputTokens: number; outputTokens: number };
  usage: { atMs: number; tokens: number }[];
  /**
   * What a resume carried, by plan, waiting for the plan's start: roko says it just before `plan_started`, which
   * begins the plan's run afresh (gap-c1726f).
   */
  carried?: Record<string, number>;
}

// ── Terminal statuses ──────────────────────────────────────────────────────────

const TERMINAL: Set<TaskStatus> = new Set([
  'passed',
  'passed_with_preexisting_failures',
  'failed',
  'interrupted',
  'accepted_with_failures',
  'already_satisfied',
  'unverified',
  'skipped',
  'cancelled',
]);

const TERMINAL_PLAN_PHASES = new Set<PlanPhase>(['completed', 'failed', 'cancelled']);

// ── Helpers ────────────────────────────────────────────────────────────────────

/**
 * Compound key for the `tasks` and `transcripts` records.
 * e.g. taskKey('plan1', 'task1') → 'plan1/task1'
 */
export function taskKey(planId: string, taskId: string): string {
  return `${planId}/${taskId}`;
}

/**
 * Parse a structured index/phase out of a gate rung name.
 *
 * "verify[3:compile]" → { index: 3, phase: 'compile' }
 * "verify[2]"         → { index: 2, phase: '' }
 * "anything else"     → { index: null, phase: 'anything else' }
 */
export function parseCheckName(name: string): { index: number | null; phase: string } {
  const m = /\[(\d+)(?::([^\]]*))?\]$/.exec(name);
  if (!m) return { index: null, phase: name };
  return { index: parseInt(m[1]!, 10), phase: m[2] ?? '' };
}

/**
 * Classify a task outcome string into a TaskStatus.
 * Mirrors `classify_task_outcome` in the Rust source: only an outcome that
 * names a pass is 'passed' (or 'passed_with_preexisting_failures', which
 * counts as passed but is shown apart), and any outcome it does not recognise
 * is 'unverified'. The accepted_with_failures, already_satisfied and
 * passed_with_preexisting_failures checks run first: two of them contain
 * "fail". An interrupted task is a failure with its own status.
 */
function classifyOutcome(outcome: string): TaskStatus {
  const lo = outcome.toLowerCase();
  if (lo === TASK_OUTCOME_ACCEPTED_WITH_FAILURES) return 'accepted_with_failures';
  if (lo === TASK_OUTCOME_ALREADY_SATISFIED) return 'already_satisfied';
  if (lo === TASK_OUTCOME_PASSED_WITH_PREEXISTING_FAILURES) return 'passed_with_preexisting_failures';
  // A blocked task (gap-f59fe9) shows as skipped: the portal has no blocked state.
  if (lo.includes('skipped') || lo === 'unknown' || lo === TASK_OUTCOME_BLOCKED) return 'skipped';
  if (lo === 'passed' || lo === 'succeeded' || lo.startsWith('success')) return 'passed';
  if (lo === TASK_OUTCOME_INTERRUPTED) return 'interrupted';
  if (['fail', 'error', 'cancel', 'halt', 'interrupt'].some((word) => lo.includes(word))) return 'failed';
  return TASK_OUTCOME_UNVERIFIED;
}

/** Whether a status counts in its plan's tasksFailed: a failure, an interrupted task included. */
function countsAsFailed(status: TaskStatus | null): boolean {
  return status === 'failed' || status === 'interrupted';
}

/** Append a TranscriptEntry to a Transcript, capping at MAX_TRANSCRIPT_ENTRIES. */
function appendTranscript(t: Transcript, entry: TranscriptEntry): Transcript {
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
function appendFrame(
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

/** Sort checks by index, nulls last. Stable relative to original order for ties. */
function sortChecks(checks: CheckRun[]): CheckRun[] {
  return [...checks].sort((a, b) => {
    if (a.index === null && b.index === null) return 0;
    if (a.index === null) return 1;
    if (b.index === null) return -1;
    return a.index - b.index;
  });
}

/**
 * Upsert a check by name, applying `update` to the existing or a fresh blank
 * check, then re-sort the array.
 */
function upsertCheck(
  checks: CheckRun[],
  name: string,
  update: (check: CheckRun) => CheckRun,
): CheckRun[] {
  const { index, phase } = parseCheckName(name);
  const idx = checks.findIndex((c) => c.name === name);
  if (idx >= 0) {
    const updated = [...checks];
    updated[idx] = update(checks[idx]!);
    return sortChecks(updated);
  }
  const blank: CheckRun = { name, index, phase, status: 'running', output: '' };
  return sortChecks([...checks, update(blank)]);
}

// ── Tries ──────────────────────────────────────────────────────────────────────

/** Verdicts of a try that counts as a pass. */
const PASSED_VERDICTS = new Set(['passed', 'already_satisfied', 'passed_with_preexisting_failures']);

/**
 * `tries` with try `attempt` started on `model`. An earlier try still running counts as failed: a Graph task
 * starts a new try only once the last one did not pass.
 */
function startTry(tries: readonly TryRun[], attempt: number, model: string | null): TryRun[] {
  if (tries.some((t) => t.attempt === attempt)) {
    return tries.map((t) => (t.attempt === attempt ? { ...t, model: model ?? t.model } : t));
  }
  const fresh: TryRun = {
    attempt,
    model,
    state: 'running',
    failedCheck: null,
    detail: null,
    costUsd: null,
    durationMs: null,
    climbed: false,
  };
  return [
    ...tries.map((t) => (t.state === 'running' && t.attempt < attempt ? { ...t, state: 'failed' as const } : t)),
    fresh,
  ].sort((x, y) => x.attempt - y.attempt);
}

/** `tries` with try `attempt` settled as its attempt_settled event says. */
function settleTry(
  tries: readonly TryRun[],
  attempt: number,
  event: Extract<WireDashboardEvent, { type: 'attempt_settled' }>,
): TryRun[] {
  const started = startTry(tries, attempt, event.model || null);
  return started.map((t) =>
    t.attempt === attempt
      ? {
          ...t,
          model: event.model || t.model,
          state: PASSED_VERDICTS.has(event.verdict ?? '') ? ('passed' as const) : ('failed' as const),
          failedCheck: event.failed_check ?? null,
          detail: event.detail ?? null,
          costUsd: event.cost_usd ?? null,
          durationMs: event.duration_ms ?? null,
          climbed: event.climbed ?? false,
        }
      : t,
  );
}

// ── beginNewRun ────────────────────────────────────────────────────────────────

/**
 * Transition a finished plan into a new run.
 *
 * After 'completed': fresh run — all task records and transcripts for the plan
 * are removed and all counters reset to zero.
 *
 * After 'failed' or 'cancelled': resume — task records whose status is
 * 'passed', 'passed_with_preexisting_failures', 'already_satisfied',
 * 'unverified', 'skipped' (but not blocked), or 'accepted_with_failures' are
 * kept and counted; every other task record (and its transcript) is removed.
 *
 * The plan's generation is incremented in both cases.
 */
function beginNewRun(
  existing: PlanRun,
  newTasksTotal: number | null | undefined,
  phase: PlanPhase,
  startedAtMs: number | null,
  allTasks: Record<string, TaskRun>,
  allTranscripts: Record<string, Transcript>,
  planId: string,
): { plan: PlanRun; tasks: Record<string, TaskRun>; transcripts: Record<string, Transcript> } {
  const generation = (existing.generation ?? 0) + 1;
  const tasksTotal = newTasksTotal ?? existing.tasksTotal;

  const basePlan: PlanRun = {
    ...existing,
    phase,
    tasksTotal,
    tasksDone: 0,
    tasksFailed: 0,
    tasksAccepted: 0,
    tasksUnverified: 0,
    startedAtMs,
    finishedAtMs: null,
    etaMinutes: null,
    costUsd: 0,
    generation,
    planChecks: [],
  };

  const planTaskKeys = Object.keys(allTasks).filter((k) => allTasks[k]!.planId === planId);

  if (existing.phase === 'completed') {
    // Fresh run: remove all tasks and transcripts for this plan
    const tasks = { ...allTasks };
    const transcripts = { ...allTranscripts };
    for (const k of planTaskKeys) {
      delete tasks[k];
      delete transcripts[k];
    }
    return { plan: basePlan, tasks, transcripts };
  } else {
    // Resume: keep tasks that finished well, remove the rest
    const GOOD: Set<TaskStatus> = new Set([
      'passed',
      'passed_with_preexisting_failures',
      'already_satisfied',
      'unverified',
      'skipped',
      'accepted_with_failures',
    ]);
    let tasksDone = 0;
    let tasksAccepted = 0;
    let tasksUnverified = 0;
    const tasks = { ...allTasks };
    const transcripts = { ...allTranscripts };
    for (const k of planTaskKeys) {
      const t = allTasks[k]!;
      // A blocked task did not run, so the resume runs it (gap-f59fe9).
      if (GOOD.has(t.status) && t.phase !== TASK_OUTCOME_BLOCKED) {
        tasksDone += 1;
        if (t.status === 'accepted_with_failures') tasksAccepted += 1;
        if (t.status === 'unverified') tasksUnverified += 1;
      } else {
        delete tasks[k];
        delete transcripts[k];
      }
    }
    return {
      plan: { ...basePlan, tasksDone, tasksAccepted, tasksUnverified },
      tasks,
      transcripts,
    };
  }
}

// ── initialRunState ────────────────────────────────────────────────────────────

/** Return a blank RunState with zero counters. */
export function initialRunState(): RunState {
  return {
    planSet: null,
    plans: {},
    tasks: {},
    agents: {},
    transcripts: {},
    errors: [],
    run: { startedAtMs: null, durationMs: null, outcome: null },
    totals: { costUsd: 0, inputTokens: 0, outputTokens: 0 },
    usage: [],
  };
}

// ── runCostUsd ─────────────────────────────────────────────────────────────────

/**
 * What the current run has cost (the last run's, once it ends): the cost of
 * the plans in its announced plan set, else of the running plans. Each plan's
 * cost restarts with its run, so this never carries earlier runs' spend.
 */
export function runCostUsd(state: RunState): number {
  const running = Object.values(state.plans).filter((p) => p.phase === 'running');
  const setIds = state.planSet?.planIds ?? [];
  // A plan running outside the announced set means the set is from an earlier run.
  const inSet = setIds.length > 0 && running.every((p) => setIds.includes(p.planId));
  const ids = inSet ? setIds : running.map((p) => p.planId);
  return ids.reduce((sum, id) => sum + (state.plans[id]?.costUsd ?? 0), 0);
}

// ── applyEvent ─────────────────────────────────────────────────────────────────

/**
 * Pure fold — returns a new RunState with the event applied.
 * Never mutates `state` or any nested object.
 */
export function applyEvent(
  state: RunState,
  event: WireDashboardEvent,
  nowMs: number,
): RunState {
  switch (event.type) {
    // ── plan_set_loaded ────────────────────────────────────────────────────────
    case 'plan_set_loaded': {
      const planIds = event.plans.map((p) => p.plan_id);
      const tasksTotal = event.plans.reduce((s, p) => s + (p.tasks_total ?? 0), 0);

      const members: Record<string, PlanSetMember> = {};
      for (let i = 0; i < event.plans.length; i++) {
        const entry = event.plans[i]!;
        members[entry.plan_id] = {
          position: i,
          wave: entry.wave ?? 0,
          dependsOn: entry.depends_on ?? [],
          conflictsWith: entry.conflicts_with ?? [],
        };
      }

      const newPlans: Record<string, PlanRun> = { ...state.plans };
      let newTasks = state.tasks;
      let newTranscripts = state.transcripts;
      for (const entry of event.plans) {
        const existing = newPlans[entry.plan_id];
        if (existing?.phase === 'running') {
          // Keep the running plan; only fill in the title if missing
          if (entry.title && !existing.title) {
            newPlans[entry.plan_id] = { ...existing, title: entry.title };
          }
        } else if (existing && TERMINAL_PLAN_PHASES.has(existing.phase)) {
          // Plan finished — begin a new run at 'pending' (plan_started will advance to 'running')
          const result = beginNewRun(
            existing,
            entry.tasks_total,
            'pending',
            null,
            newTasks,
            newTranscripts,
            entry.plan_id,
          );
          newPlans[entry.plan_id] = {
            ...result.plan,
            title: entry.title ?? existing.title ?? null,
          };
          newTasks = result.tasks;
          newTranscripts = result.transcripts;
        } else {
          newPlans[entry.plan_id] = {
            planId: entry.plan_id,
            title: entry.title ?? null,
            phase: 'pending',
            tasksTotal: entry.tasks_total ?? 0,
            tasksDone: 0,
            tasksFailed: 0,
            tasksAccepted: 0,
            startedAtMs: null,
            finishedAtMs: null,
            etaMinutes: null,
            costUsd: 0,
          };
        }
      }

      return {
        ...state,
        planSet: { planIds, tasksTotal, loadedAtMs: nowMs, members },
        plans: newPlans,
        tasks: newTasks,
        transcripts: newTranscripts,
        run: { startedAtMs: nowMs, durationMs: null, outcome: null },
      };
    }

    // ── plan_started ───────────────────────────────────────────────────────────
    case 'plan_started': {
      const existing = state.plans[event.plan_id];

      let plan: PlanRun;
      let newTasks = state.tasks;
      let newTranscripts = state.transcripts;

      if (existing && TERMINAL_PLAN_PHASES.has(existing.phase)) {
        // Plan finished — begin a fresh or resume run at 'running'
        const result = beginNewRun(
          existing,
          event.tasks_total,
          'running',
          nowMs,
          state.tasks,
          state.transcripts,
          event.plan_id,
        );
        plan = result.plan;
        newTasks = result.tasks;
        newTranscripts = result.transcripts;
      } else {
        const tasksTotal = Math.max(existing?.tasksTotal ?? 0, event.tasks_total ?? 0);
        plan = existing
          ? { ...existing, phase: 'running', tasksTotal, startedAtMs: nowMs, planChecks: [] }
          : {
              planId: event.plan_id,
              title: null,
              phase: 'running',
              tasksTotal,
              tasksDone: 0,
              tasksFailed: 0,
              tasksAccepted: 0,
              startedAtMs: nowMs,
              finishedAtMs: null,
              etaMinutes: null,
              costUsd: 0,
            };
      }

      // Only reset run when the plan is not already part of the planSet
      const inPlanSet = state.planSet?.planIds.includes(event.plan_id) ?? false;
      const newRun = inPlanSet
        ? state.run
        : { startedAtMs: nowMs, durationMs: null, outcome: null };

      // A resume carries what the run's earlier processes spent (gap-c1726f).
      const carriedUsd = state.carried?.[event.plan_id];
      if (carriedUsd !== undefined) plan = { ...plan, carriedUsd };
      const carried = carriedUsd !== undefined ? { ...state.carried } : state.carried;
      if (carried && carriedUsd !== undefined) delete carried[event.plan_id];

      return {
        ...state,
        plans: { ...state.plans, [event.plan_id]: plan },
        tasks: newTasks,
        transcripts: newTranscripts,
        run: newRun,
        ...(carried !== state.carried ? { carried } : {}),
      };
    }

    // ── plan_completed ─────────────────────────────────────────────────────────
    case 'plan_completed': {
      const existing = state.plans[event.plan_id];
      if (!existing) return state;
      // A repeated completion keeps the first end time, as the server does.
      const finishedAtMs =
        TERMINAL_PLAN_PHASES.has(existing.phase) && existing.finishedAtMs !== null
          ? existing.finishedAtMs
          : nowMs;
      return {
        ...state,
        plans: {
          ...state.plans,
          [event.plan_id]: {
            ...existing,
            phase: event.success ? 'completed' : 'failed',
            finishedAtMs,
          },
        },
      };
    }

    // ── run_completed ──────────────────────────────────────────────────────────
    case 'run_completed': {
      // durationMs/outcome set only when durationMs is currently null
      const newRun =
        state.run.durationMs === null
          ? { ...state.run, durationMs: event.duration_ms, outcome: event.outcome }
          : state.run;

      // A task still running when the run ends did not finish: it ends with
      // the run, cancelled or interrupted, never passed (bug-60ccba). As in
      // the server's snapshot, an interrupted task counts as failed.
      const endedStatus: TaskStatus = event.outcome === 'cancelled' ? 'cancelled' : 'interrupted';
      const newTasks: Record<string, TaskRun> = {};
      const interruptedByPlan: Record<string, number> = {};
      for (const [key, task] of Object.entries(state.tasks)) {
        if (task.status !== 'active') {
          newTasks[key] = task;
          continue;
        }
        newTasks[key] = { ...task, status: endedStatus, finishedAtMs: nowMs };
        if (countsAsFailed(endedStatus)) {
          interruptedByPlan[task.planId] = (interruptedByPlan[task.planId] ?? 0) + 1;
        }
      }

      // Running plans → terminal phase based on outcome
      const planPhaseForOutcome = (outcome: string): PlanPhase => {
        if (outcome === 'succeeded') return 'completed';
        if (outcome === 'cancelled') return 'cancelled';
        return 'failed';
      };

      const newPlans: Record<string, PlanRun> = {};
      for (const [id, plan] of Object.entries(state.plans)) {
        const tasksFailed = plan.tasksFailed + (interruptedByPlan[id] ?? 0);
        if (plan.phase === 'running') {
          newPlans[id] = {
            ...plan,
            phase: planPhaseForOutcome(event.outcome),
            finishedAtMs: nowMs,
            tasksFailed,
          };
        } else {
          newPlans[id] = tasksFailed === plan.tasksFailed ? plan : { ...plan, tasksFailed };
        }
      }

      // Every agent → inactive
      const newAgents: Record<string, AgentRun> = {};
      for (const [id, agent] of Object.entries(state.agents)) {
        newAgents[id] = agent.active ? { ...agent, active: false } : agent;
      }

      // Remove all unscreened entries from all transcripts on run end
      let newTranscripts = state.transcripts;
      for (const [key, transcript] of Object.entries(state.transcripts)) {
        const filtered = transcript.entries.filter((e) => e.kind !== 'unscreened');
        if (filtered.length !== transcript.entries.length) {
          if (newTranscripts === state.transcripts) {
            newTranscripts = { ...state.transcripts };
          }
          newTranscripts[key] = { entries: filtered, dropped: transcript.dropped };
        }
      }

      return {
        ...state,
        run: newRun,
        plans: newPlans,
        tasks: newTasks,
        agents: newAgents,
        transcripts: newTranscripts,
      };
    }

    // ── task_started ───────────────────────────────────────────────────────────
    case 'task_started': {
      const key = taskKey(event.plan_id, event.task_id);
      const existing = state.tasks[key];
      const plan = state.plans[event.plan_id];
      const planGeneration = plan?.generation ?? 0;

      // A task whose generation predates the current run is a fresh start, not a retry.
      const isOlderGeneration =
        existing !== undefined && (existing.generation ?? 0) < planGeneration;
      // A blocked task never ran and counted nothing (gap-f59fe9): its start
      // is no retry, and there is no count to take back.
      const wasBlocked = existing?.phase === TASK_OUTCOME_BLOCKED;
      // Only a terminal record from the *current* generation starting again is a retry.
      const isRetry =
        !isOlderGeneration &&
        existing !== undefined &&
        TERMINAL.has(existing.status) &&
        !wasBlocked;

      const attempts = isRetry ? existing.attempts + 1 : 1;
      // Preserve title when the event's title is empty
      const title =
        event.title && event.title.length > 0 ? event.title : (existing?.title ?? '');

      // Keep agent/cost/token stats across phase changes, but reset on new-generation starts.
      const keepStats = !isOlderGeneration && !!existing;

      // Resolve agentId/role/model in a way that is independent of whether
      // agent_spawned or task_started arrives first.
      //
      // agent_spawned already links an existing task record (see that case below).
      // But when agent_spawned arrives *before* task_started, there is no task
      // record yet, so the spawn is recorded only in state.agents. When
      // task_started then arrives, we must backfill from state.agents; otherwise
      // the task starts with agentId=null and the stream pane never shows
      // "agent working" nor marks live steps as live.
      //
      // The rule: use the existing record's agent only when it already points at
      // an *active* agent (i.e. a phase change, not a fresh start or retry).
      // In all other cases scan state.agents for an active agent whose planId and
      // taskId match this event. An inactive agent is never picked (guards retries
      // from inheriting the finished agent) and another task's agent is never
      // picked (planId+taskId must both match).
      const existingAgentIsActive =
        keepStats &&
        existing!.agentId != null &&
        state.agents[existing!.agentId]?.active === true;

      let resolvedAgentId: string | null = keepStats ? existing!.agentId : null;
      let resolvedRole: string | null = keepStats ? existing!.role : null;
      let resolvedModel: string | null = keepStats ? existing!.model : null;

      // Tries: kept across a phase change or an old-style restart, cleared for a new run. An agent announced
      // before this start begins its try here.
      let tries: TryRun[] = keepStats ? (existing!.tries ?? []) : [];

      if (!existingAgentIsActive) {
        const earlyAgent = Object.values(state.agents).find(
          (a) => a.active && a.planId === event.plan_id && a.taskId === event.task_id,
        );
        if (earlyAgent) {
          resolvedAgentId = earlyAgent.agentId;
          resolvedRole = earlyAgent.role;
          resolvedModel = earlyAgent.model;
          tries = startTry(tries, earlyAgent.attempt ?? 1, earlyAgent.model || null);
        }
      }

      const task: TaskRun = {
        planId: event.plan_id,
        taskId: event.task_id,
        title,
        status: 'active',
        phase: event.phase,
        attempts,
        startedAtMs: nowMs,
        finishedAtMs: null,
        agentId: resolvedAgentId,
        role: resolvedRole,
        model: resolvedModel,
        costUsd: keepStats ? existing!.costUsd : 0,
        inputTokens: keepStats ? existing!.inputTokens : 0,
        outputTokens: keepStats ? existing!.outputTokens : 0,
        // Clear checks on retry or new-generation start; preserve for phase changes
        checks: (isRetry || isOlderGeneration) ? [] : (existing?.checks ?? []),
        generation: planGeneration,
        tries,
      };
      task.attempts = Math.max(task.attempts, tries.length);

      // Append a divider to the transcript on retry;
      // clear the transcript on new-generation start.
      let newTranscripts = state.transcripts;
      if (isRetry) {
        const divider: AttemptDivider = { kind: 'divider', attempt: attempts };
        const transcript = state.transcripts[key] ?? { entries: [], dropped: 0 };
        newTranscripts = {
          ...state.transcripts,
          [key]: appendTranscript(transcript, divider),
        };
      } else if (isOlderGeneration && state.transcripts[key]) {
        const next: Record<string, Transcript> = { ...state.transcripts };
        delete next[key];
        newTranscripts = next;
      }

      // Counters: when a terminal record starts again (retry or new generation),
      // remove it from its old bucket first — never below zero.
      let newPlans = state.plans;
      if (plan) {
        let { tasksDone, tasksFailed, tasksAccepted } = plan;
        let tasksUnverified = plan.tasksUnverified ?? 0;
        const wasTerminal =
          existing !== undefined && TERMINAL.has(existing.status) && !wasBlocked;
        if (wasTerminal && (isRetry || isOlderGeneration)) {
          if (existing!.status === 'accepted_with_failures') {
            tasksDone = Math.max(0, tasksDone - 1);
            tasksAccepted = Math.max(0, tasksAccepted - 1);
          } else if (existing!.status === 'unverified') {
            tasksDone = Math.max(0, tasksDone - 1);
            tasksUnverified = Math.max(0, tasksUnverified - 1);
          } else if (countsAsFailed(existing!.status)) {
            tasksFailed = Math.max(0, tasksFailed - 1);
          } else {
            // passed (with or without pre-existing failures), already
            // satisfied or skipped
            tasksDone = Math.max(0, tasksDone - 1);
          }
        }

        // plan.tasksTotal = max(tasksTotal, count of known tasks for this plan)
        const planTaskCount = Object.values({ ...state.tasks, [key]: task }).filter(
          (t) => t.planId === event.plan_id,
        ).length;

        newPlans = {
          ...state.plans,
          [event.plan_id]: {
            ...plan,
            tasksDone,
            tasksFailed,
            tasksAccepted,
            tasksUnverified,
            tasksTotal: Math.max(plan.tasksTotal, planTaskCount),
          },
        };
      }

      return {
        ...state,
        tasks: { ...state.tasks, [key]: task },
        transcripts: newTranscripts,
        plans: newPlans,
      };
    }

    // ── task_completed ─────────────────────────────────────────────────────────
    case 'task_completed': {
      const key = taskKey(event.plan_id, event.task_id);
      const existing = state.tasks[key];
      // A blocked task counted nothing, so the outcome of a later run that
      // settles it counts (gap-f59fe9).
      const wasBlocked = existing?.phase === TASK_OUTCOME_BLOCKED;

      // Ignore already-terminal tasks (idempotent)
      if (existing && TERMINAL.has(existing.status) && !wasBlocked) return state;

      const status = classifyOutcome(event.outcome);
      const plan = state.plans[event.plan_id];
      // A task can complete without a task_started this state saw: it never ran
      // (skipped), it started before the page connected, or the start event was
      // dropped. As in the server's snapshot, it counts all the same, with an
      // unknown start time.
      // The try still running ends with the task (attempt_settled usually said so already).
      const passedLike = status !== 'failed' && status !== 'interrupted' && status !== 'cancelled';
      const finishedTries = (existing?.tries ?? []).map((t) =>
        t.state === 'running' ? { ...t, state: passedLike ? ('passed' as const) : ('failed' as const) } : t,
      );
      const task: TaskRun = existing
        ? {
            ...existing,
            status,
            finishedAtMs: nowMs,
            tries: finishedTries,
            ...(wasBlocked ? { phase: 'completed', blockedBy: null, blockedReason: null } : {}),
          }
        : {
            planId: event.plan_id,
            taskId: event.task_id,
            title: '',
            status,
            phase: 'completed',
            attempts: 1,
            startedAtMs: null,
            finishedAtMs: nowMs,
            agentId: null,
            role: null,
            model: null,
            costUsd: 0,
            inputTokens: 0,
            outputTokens: 0,
            checks: [],
            generation: plan?.generation ?? 0,
          };
      const newTasks = { ...state.tasks, [key]: task };

      // Update plan counters
      let newPlans = state.plans;
      if (plan) {
        let { tasksDone, tasksFailed, tasksAccepted } = plan;
        let tasksUnverified = plan.tasksUnverified ?? 0;
        if (status === 'accepted_with_failures') {
          tasksDone += 1;
          tasksAccepted += 1;
        } else if (status === 'unverified') {
          tasksDone += 1;
          tasksUnverified += 1;
        } else if (countsAsFailed(status)) {
          tasksFailed += 1;
        } else if (event.outcome.toLowerCase() !== TASK_OUTCOME_BLOCKED) {
          // passed (with or without pre-existing failures), already satisfied
          // and skipped all count as done; blocked counts as neither done nor
          // failed
          tasksDone += 1;
        }
        // A task first seen here can raise the plan's total, as in task_started.
        const planTaskCount = Object.values(newTasks).filter(
          (t) => t.planId === event.plan_id,
        ).length;
        newPlans = {
          ...state.plans,
          [event.plan_id]: {
            ...plan,
            tasksDone,
            tasksFailed,
            tasksAccepted,
            tasksUnverified,
            tasksTotal: Math.max(plan.tasksTotal, planTaskCount),
          },
        };
      }

      return { ...state, tasks: newTasks, plans: newPlans };
    }

    // ── task_blocked ───────────────────────────────────────────────────────────
    case 'task_blocked': {
      // A task that will not run: a task it depends on failed, or it did not
      // start (gap-f59fe9). It shows as skipped with its blocker and, as in
      // the server's snapshot, counts as neither done nor failed.
      const key = taskKey(event.plan_id, event.task_id);
      const existing = state.tasks[key];
      const plan = state.plans[event.plan_id];
      const blocked = {
        status: 'skipped' as const,
        phase: TASK_OUTCOME_BLOCKED,
        blockedBy: event.blocked_by ?? null,
        blockedReason: event.reason || null,
      };
      const task: TaskRun = existing
        ? { ...existing, ...blocked, title: existing.title || event.title || '' }
        : {
            planId: event.plan_id,
            taskId: event.task_id,
            title: event.title ?? '',
            ...blocked,
            attempts: 1,
            startedAtMs: null,
            finishedAtMs: nowMs,
            agentId: null,
            role: null,
            model: null,
            costUsd: 0,
            inputTokens: 0,
            outputTokens: 0,
            checks: [],
            generation: plan?.generation ?? 0,
          };
      const newTasks = { ...state.tasks, [key]: task };

      let newPlans = state.plans;
      if (plan) {
        let { tasksDone, tasksFailed, tasksAccepted } = plan;
        let tasksUnverified = plan.tasksUnverified ?? 0;
        // The status poll can report the task skipped before its blocker is
        // known: take back what that completion counted. A repeat counts
        // nothing.
        const counted =
          existing !== undefined && existing.phase !== TASK_OUTCOME_BLOCKED ? existing.status : null;
        if (countsAsFailed(counted)) {
          tasksFailed = Math.max(0, tasksFailed - 1);
        } else if (
          counted === 'passed' ||
          counted === 'passed_with_preexisting_failures' ||
          counted === 'already_satisfied' ||
          counted === 'skipped' ||
          counted === 'accepted_with_failures' ||
          counted === 'unverified'
        ) {
          tasksDone = Math.max(0, tasksDone - 1);
          if (counted === 'accepted_with_failures') tasksAccepted = Math.max(0, tasksAccepted - 1);
          if (counted === 'unverified') tasksUnverified = Math.max(0, tasksUnverified - 1);
        }
        const planTaskCount = Object.values(newTasks).filter(
          (t) => t.planId === event.plan_id,
        ).length;
        newPlans = {
          ...state.plans,
          [event.plan_id]: {
            ...plan,
            tasksDone,
            tasksFailed,
            tasksAccepted,
            tasksUnverified,
            tasksTotal: Math.max(plan.tasksTotal, planTaskCount),
          },
        };
      }

      return { ...state, tasks: newTasks, plans: newPlans };
    }

    // ── task_phase_changed ─────────────────────────────────────────────────────
    case 'task_phase_changed': {
      const key = taskKey(event.plan_id, event.task_id);
      const existing = state.tasks[key];
      if (!existing) return state;
      return {
        ...state,
        tasks: { ...state.tasks, [key]: { ...existing, phase: event.new_phase } },
      };
    }

    // ── agent_spawned ──────────────────────────────────────────────────────────
    case 'agent_spawned': {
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

    // ── agent_completed ────────────────────────────────────────────────────────
    case 'agent_completed': {
      const existing = state.agents[event.agent_id];
      if (!existing) return state;

      // Remove every unscreened entry belonging to this agent from all transcripts
      const completedId = event.agent_id;
      let newTranscripts = state.transcripts;
      for (const [key, transcript] of Object.entries(state.transcripts)) {
        const filtered = transcript.entries.filter(
          (e) => e.kind !== 'unscreened' || e.agentId !== completedId,
        );
        if (filtered.length !== transcript.entries.length) {
          if (newTranscripts === state.transcripts) {
            newTranscripts = { ...state.transcripts };
          }
          newTranscripts[key] = { entries: filtered, dropped: transcript.dropped };
        }
      }

      return {
        ...state,
        agents: { ...state.agents, [event.agent_id]: { ...existing, active: false } },
        transcripts: newTranscripts,
      };
    }

    // ── agent_heartbeat ────────────────────────────────────────────────────────
    case 'agent_heartbeat': {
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

    // ── agent_output ───────────────────────────────────────────────────────────
    case 'agent_output': {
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

    // ── gate_rung_started ──────────────────────────────────────────────────────
    case 'gate_rung_started': {
      const key = taskKey(event.plan_id, event.task_id);
      const task = state.tasks[key];
      if (!task) return state;
      const { index, phase } = parseCheckName(event.rung_name);
      const check: CheckRun = { name: event.rung_name, index, phase, status: 'running', output: '' };
      const checks = upsertCheck(task.checks, event.rung_name, () => check);
      return { ...state, tasks: { ...state.tasks, [key]: { ...task, checks } } };
    }

    // ── gate_output_line ───────────────────────────────────────────────────────
    case 'gate_output_line': {
      const key = taskKey(event.plan_id, event.task_id);
      const task = state.tasks[key];
      if (!task) return state;
      const checks = upsertCheck(task.checks, event.gate, (c) => ({
        ...c,
        output: c.output + event.line + '\n',
      }));
      return { ...state, tasks: { ...state.tasks, [key]: { ...task, checks } } };
    }

    // ── gate_result ────────────────────────────────────────────────────────────
    case 'gate_result': {
      const key = taskKey(event.plan_id, event.task_id);
      const task = state.tasks[key];
      if (!task) return state;
      const checks = upsertCheck(task.checks, event.gate, (c) => ({
        ...c,
        status: event.passed ? ('passed' as const) : ('failed' as const),
        output: event.output_text != null ? event.output_text : c.output,
      }));
      return { ...state, tasks: { ...state.tasks, [key]: { ...task, checks } } };
    }

    // ── attempt_settled ────────────────────────────────────────────────────────
    case 'attempt_settled': {
      const key = taskKey(event.plan_id, event.task_id);
      const task = state.tasks[key];
      if (!task) return state;
      const before = task.tries ?? [];
      const attempt = event.attempt ?? Math.max(1, before.length);
      const tries = settleTry(before, attempt, event);
      const liveCall = task.liveCall?.attempt === attempt ? null : task.liveCall;
      return {
        ...state,
        tasks: { ...state.tasks, [key]: { ...task, tries, attempts: Math.max(task.attempts, tries.length), liveCall } },
      };
    }

    // ── budget_carried ─────────────────────────────────────────────────────────
    case 'budget_carried': {
      // Said just before the resumed plan starts; a plan already running takes it at once (gap-c1726f).
      const plan = state.plans[event.plan_id];
      if (plan?.phase === 'running') {
        return { ...state, plans: { ...state.plans, [event.plan_id]: { ...plan, carriedUsd: event.carried_usd } } };
      }
      return { ...state, carried: { ...state.carried, [event.plan_id]: event.carried_usd } };
    }

    // ── plan_check_finished ────────────────────────────────────────────────────
    case 'plan_check_finished': {
      // Each step keeps its own latest result, however late it reports: the delivery's regression check runs after
      // the plan's own end. A server that names no step ran a one-step check.
      const plan = state.plans[event.plan_id];
      if (!plan) return state;
      const step = event.step ?? 1;
      const result: PlanCheckRun = { step, steps: event.steps ?? step, name: event.name ?? null, passed: event.passed };
      const planChecks = [...(plan.planChecks ?? []).filter((c) => c.step !== step), result].sort(
        (a, b) => a.step - b.step,
      );
      return { ...state, plans: { ...state.plans, [event.plan_id]: { ...plan, planChecks } } };
    }

    // ── call_cost ──────────────────────────────────────────────────────────────
    case 'call_cost': {
      // A running try's calls as they return (gap-5c3347): SPENT moves with them (gap-c1726f).
      const key = taskKey(event.plan_id, event.task_id);
      const task = state.tasks[key];
      if (!task || typeof event.attempt_cost_usd !== 'number') return state;
      const liveCall = { attempt: event.attempt ?? 1, usd: event.attempt_cost_usd };
      return { ...state, tasks: { ...state.tasks, [key]: { ...task, liveCall } } };
    }

    // ── efficiency_event ───────────────────────────────────────────────────────
    case 'efficiency_event': {
      const { metric, value, plan_id, task_id } = event;

      // Only handle the three metrics we track
      if (metric !== 'input_tokens' && metric !== 'output_tokens' && metric !== 'cost_usd') {
        return state;
      }

      const isTokens = metric === 'input_tokens' || metric === 'output_tokens';
      const isCost = metric === 'cost_usd';

      // ── task
      const key = taskKey(plan_id, task_id);
      const task = state.tasks[key];
      let newTasks = state.tasks;
      let agentId: string | null = null;
      if (task) {
        agentId = task.agentId;
        newTasks = {
          ...state.tasks,
          [key]: {
            ...task,
            costUsd: isCost ? task.costUsd + value : task.costUsd,
            // The settled try's own cost now counts its calls (gap-c1726f).
            liveCall: isCost ? null : task.liveCall,
            inputTokens:
              metric === 'input_tokens' ? task.inputTokens + value : task.inputTokens,
            outputTokens:
              metric === 'output_tokens' ? task.outputTokens + value : task.outputTokens,
          },
        };
      }

      // ── agent (the one working the task)
      let newAgents = state.agents;
      if (agentId) {
        const agent = state.agents[agentId];
        if (agent) {
          newAgents = {
            ...state.agents,
            [agentId]: {
              ...agent,
              costUsd: isCost ? agent.costUsd + value : agent.costUsd,
              inputTokens:
                metric === 'input_tokens' ? agent.inputTokens + value : agent.inputTokens,
              outputTokens:
                metric === 'output_tokens' ? agent.outputTokens + value : agent.outputTokens,
            },
          };
        }
      }

      // ── plan (cost only, while it runs: spend outside a run, such as a
      //    plan revision, is not the run's — as in the snapshot)
      const plan = state.plans[plan_id];
      let newPlans = state.plans;
      if (plan && isCost && plan.phase === 'running') {
        newPlans = {
          ...state.plans,
          [plan_id]: { ...plan, costUsd: plan.costUsd + value },
        };
      }

      // ── totals
      const newTotals = {
        costUsd: isCost ? state.totals.costUsd + value : state.totals.costUsd,
        inputTokens:
          metric === 'input_tokens' ? state.totals.inputTokens + value : state.totals.inputTokens,
        outputTokens:
          metric === 'output_tokens'
            ? state.totals.outputTokens + value
            : state.totals.outputTokens,
      };

      // ── usage ring (token metrics only)
      let newUsage = state.usage;
      if (isTokens) {
        const entry = { atMs: nowMs, tokens: value };
        const next = [...state.usage, entry];
        newUsage = next.length > MAX_USAGE_SAMPLES ? next.slice(-MAX_USAGE_SAMPLES) : next;
      }

      return {
        ...state,
        tasks: newTasks,
        agents: newAgents,
        plans: newPlans,
        totals: newTotals,
        usage: newUsage,
      };
    }

    // ── critical_path_eta_updated ──────────────────────────────────────────────
    case 'critical_path_eta_updated': {
      const plan = state.plans[event.plan_id];
      if (!plan) return state;
      return {
        ...state,
        plans: {
          ...state.plans,
          [event.plan_id]: { ...plan, etaMinutes: event.eta_minutes },
        },
      };
    }

    // ── error ──────────────────────────────────────────────────────────────────
    case 'error': {
      const next = [...state.errors, { message: event.message, atMs: nowMs }];
      return {
        ...state,
        errors: next.length > MAX_ERRORS ? next.slice(-MAX_ERRORS) : next,
      };
    }

    // ── snapshot_rebased and unknown ───────────────────────────────────────────
    case 'snapshot_rebased':
      return state;

    default:
      // Unknown event type — return unchanged
      return state;
  }
}

// ── fromSnapshot ───────────────────────────────────────────────────────────────

/**
 * Map a materialized `WireDashboardSnapshot` to a `RunState`.
 *
 * Mirrors the projection done by the Rust DashboardSnapshot fields.
 * `usage` starts empty — the burn-rate ring is only built from live events.
 */
export function fromSnapshot(snapshot: WireDashboardSnapshot, nowMs: number): RunState {
  void nowMs; // only used by callers who may pass it for consistency; unused here

  // ── Map plan phase ────────────────────────────────────────────────────────
  function mapPlanPhase(phase: string, active: boolean): PlanPhase {
    if (active) return 'running';
    switch (phase) {
      case 'pending':
        return 'pending';
      case 'completed':
      case 'complete':
        return 'completed';
      case 'failed':
        return 'failed';
      case 'cancelled':
        return 'cancelled';
      default:
        // Unknown phase and not active → pending
        return 'pending';
    }
  }

  // ── Plans ─────────────────────────────────────────────────────────────────
  const plans: Record<string, PlanRun> = {};
  for (const [id, p] of Object.entries(snapshot.plans)) {
    plans[id] = {
      planId: id,
      title: null,
      phase: mapPlanPhase(p.phase, p.active),
      tasksTotal: p.tasks_total,
      tasksDone: p.tasks_done,
      tasksFailed: p.tasks_failed,
      tasksAccepted: p.tasks_accepted_with_failures ?? 0,
      tasksUnverified: p.tasks_unverified ?? 0,
      startedAtMs: p.started_at_ms ?? null,
      finishedAtMs: p.finished_at_ms ?? null,
      etaMinutes: null,
      costUsd: p.cost_usd ?? 0,
      planChecks: (p.plan_checks ?? []).map((c) => ({
        step: c.step,
        steps: c.steps,
        name: c.name || null,
        passed: c.passed,
      })),
    };
  }

  // ── plan_set ──────────────────────────────────────────────────────────────
  const planSet = snapshot.plan_set
    ? (() => {
        const setEntries = snapshot.plan_set!.plans;
        const loadedAtMs = snapshot.plan_set!.loaded_at_ms;
        const members: Record<string, PlanSetMember> = {};
        for (let i = 0; i < setEntries.length; i++) {
          const entry = setEntries[i]!;
          members[entry.plan_id] = {
            position: i,
            wave: entry.wave ?? 0,
            dependsOn: entry.depends_on ?? [],
            conflictsWith: entry.conflicts_with ?? [],
          };
        }

        // Apply titles and timing from plan_set entries
        const isOnePlanSet = setEntries.length === 1;
        for (let i = 0; i < setEntries.length; i++) {
          const entry = setEntries[i]!;
          let plan = plans[entry.plan_id];
          if (!plan) continue;

          // Fill title from plan_set entry when non-empty
          if (entry.title) {
            plan = { ...plan, title: entry.title };
          }

          // Older servers send no plan times; derive what the set implies.
          const timesUnknown = plan.startedAtMs === null && plan.finishedAtMs === null;

          // Position 0 while running: startedAtMs = loadedAtMs
          if (timesUnknown && i === 0 && plan.phase === 'running') {
            plan = { ...plan, startedAtMs: loadedAtMs };
          }

          // One-plan set, not pending/running, run_duration_ms known: derive timing
          if (
            timesUnknown &&
            isOnePlanSet &&
            plan.phase !== 'pending' &&
            plan.phase !== 'running' &&
            snapshot.run_duration_ms != null
          ) {
            plan = {
              ...plan,
              startedAtMs: loadedAtMs,
              finishedAtMs: loadedAtMs + snapshot.run_duration_ms,
            };
          }

          plans[entry.plan_id] = plan;
        }

        return {
          planIds: setEntries.map((p) => p.plan_id),
          tasksTotal: snapshot.plan_set!.tasks_total,
          loadedAtMs,
          members,
        };
      })()
    : null;

  // ── Build task → plan mapping (for ambiguity detection in task_outputs) ───
  // task_outputs is keyed by task_id only; skip if one task_id belongs to multiple plans
  const taskIdToPlanIds = new Map<string, string[]>();
  for (const t of Object.values(snapshot.tasks)) {
    const ids = taskIdToPlanIds.get(t.task_id) ?? [];
    ids.push(t.plan_id);
    taskIdToPlanIds.set(t.task_id, ids);
  }

  // ── Tasks ─────────────────────────────────────────────────────────────────
  const tasks: Record<string, TaskRun> = {};
  for (const t of Object.values(snapshot.tasks)) {
    const key = taskKey(t.plan_id, t.task_id);
    const status: TaskStatus = t.outcome === null ? 'active' : classifyOutcome(t.outcome);
    tasks[key] = {
      planId: t.plan_id,
      taskId: t.task_id,
      title: t.title ?? '',
      status,
      phase: t.phase,
      attempts: 1,
      startedAtMs: null,
      finishedAtMs: null,
      agentId: null, // linked below from agents
      role: null,
      model: null,
      costUsd: 0,
      inputTokens: 0,
      outputTokens: 0,
      checks: [],
      ...(t.blocked_by ? { blockedBy: t.blocked_by } : {}),
      ...(t.blocked_reason ? { blockedReason: t.blocked_reason } : {}),
    };
  }

  // ── Agents + link agentId on tasks ───────────────────────────────────────
  const agents: Record<string, AgentRun> = {};
  for (const [id, a] of Object.entries(snapshot.agents)) {
    agents[id] = {
      agentId: id,
      planId: a.current_plan || null,
      taskId: a.current_task || null,
      role: a.role || a.model || 'impl',
      model: a.model,
      attempt: a.attempt || 1,
      active: a.active,
      spawnedAtMs: a.spawned_at_ms === 0 ? null : a.spawned_at_ms,
      costUsd: a.cost_usd,
      inputTokens: a.input_tokens,
      outputTokens: a.output_tokens,
    };

    if (a.current_plan && a.current_task) {
      const key = taskKey(a.current_plan, a.current_task);
      const task = tasks[key];
      if (task) {
        // The snapshot keeps each task's latest agent: its attempt says how many tries there were, though
        // only the last one's model is known.
        let tries: TryRun[] = task.tries ?? [];
        for (let attempt = 1; attempt <= (a.attempt || 1); attempt += 1) {
          tries = startTry(tries, attempt, attempt === (a.attempt || 1) ? a.model || null : null);
        }
        if (task.status !== 'active') {
          const passedLike = task.status !== 'failed' && task.status !== 'interrupted' && task.status !== 'cancelled';
          tries = tries.map((t) =>
            t.state === 'running' ? { ...t, state: passedLike ? ('passed' as const) : ('failed' as const) } : t,
          );
        }
        tasks[key] = {
          ...task,
          agentId: id,
          role: a.role || a.model || 'impl',
          model: a.model,
          tries,
          attempts: Math.max(task.attempts, tries.length),
        };
      }
    }
  }

  // ── Gate output map: `plan/task/gate` → joined output ────────────────────
  const gateOutputMap = new Map<string, string>();
  for (const tgo of snapshot.task_gate_outputs ?? []) {
    const k = `${taskKey(tgo.plan_id, tgo.task_id)}/${tgo.gate}`;
    gateOutputMap.set(k, tgo.lines.join('\n'));
  }

  // ── Latest gate verdict per (task_key, gate) — later entries win ─────────
  const latestGate = new Map<
    string,
    { plan_id: string; task_id: string; gate: string; passed: boolean }
  >();
  for (const g of snapshot.gates) {
    const k = `${taskKey(g.plan_id, g.task_id)}/${g.gate}`;
    latestGate.set(k, g);
  }

  // Apply checks to tasks
  for (const [mapKey, verdict] of latestGate) {
    const tKey = taskKey(verdict.plan_id, verdict.task_id);
    const task = tasks[tKey];
    if (!task) continue;
    const output = gateOutputMap.get(mapKey) ?? '';
    const { index, phase } = parseCheckName(verdict.gate);
    const check: CheckRun = {
      name: verdict.gate,
      index,
      phase,
      status: verdict.passed ? 'passed' : 'failed',
      output,
    };
    tasks[tKey] = {
      ...task,
      checks: sortChecks([
        ...task.checks.filter((c) => c.name !== verdict.gate),
        check,
      ]),
    };
  }

  // ── Transcripts from task_outputs ─────────────────────────────────────────
  const transcripts: Record<string, Transcript> = {};
  for (const [taskId, lines] of Object.entries(snapshot.task_outputs ?? {})) {
    const planIds = taskIdToPlanIds.get(taskId) ?? [];
    if (planIds.length !== 1) continue; // ambiguous — skip
    const planId = planIds[0]!;
    const key = taskKey(planId, taskId);
    const taskActive = tasks[key]?.status === 'active';
    let t: Transcript = { entries: [], dropped: 0 };
    for (const line of lines) {
      const frame = decodeFrame(line);
      const frameAgentId = frame.agentId ?? '';
      const frameAttempt = frame.attempt ?? 0;
      t = appendFrame(t, frame, frameAgentId, frameAttempt);
    }
    // If the task is no longer active, drop all unscreened entries
    if (!taskActive) {
      const filtered = t.entries.filter((e) => e.kind !== 'unscreened');
      if (filtered.length !== t.entries.length) {
        t = { entries: filtered, dropped: t.dropped };
      }
    }
    transcripts[key] = t;
  }

  // ── Errors ────────────────────────────────────────────────────────────────
  const errors = snapshot.errors.map((e) => ({ message: e.message, atMs: e.ts_millis }));

  // ── Totals ────────────────────────────────────────────────────────────────
  const totals = {
    costUsd: snapshot.stats.cost_usd_total,
    inputTokens: snapshot.stats.total_input_tokens,
    outputTokens: snapshot.stats.total_output_tokens,
  };

  // ── Run ───────────────────────────────────────────────────────────────────
  const run = {
    startedAtMs: planSet?.loadedAtMs ?? null,
    durationMs: snapshot.run_duration_ms ?? null,
    outcome: snapshot.run_outcome ?? null,
  };

  // ── ETA → the running plan, when exactly one is running ───────────────────
  if (snapshot.critical_path_eta_minutes != null) {
    const runningIds = Object.keys(plans).filter((id) => plans[id]!.phase === 'running');
    if (runningIds.length === 1) {
      const id = runningIds[0]!;
      plans[id] = { ...plans[id]!, etaMinutes: snapshot.critical_path_eta_minutes };
    }
  }

  return {
    planSet,
    plans,
    tasks,
    agents,
    transcripts,
    errors,
    run,
    totals,
    usage: [], // usage ring starts empty — built from live events only
  };
}
