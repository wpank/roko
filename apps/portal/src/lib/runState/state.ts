/**
 * The run state's shape: what the portal knows of a run, its plans, tasks, tries, agents and transcripts. The
 * reducers beside this module fill it from roko serve's dashboard events (`./fold.ts`), and `./snapshot.ts` reads it
 * from the server's own fold of them. A reducer never changes a state it is given and never reads the clock.
 */

import type { WireDashboardEvent } from '@/api/contracts';
import type { TranscriptEntry } from '@/lib/streamRecord';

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

/**
 * A plan's phase. `interrupted`: its run ended because its roko process stopped (a crash, or `roko serve`
 * stopping it), not because anything failed; it can be resumed, as a cancelled one can (bug-a4b5bd).
 */
export type PlanPhase = 'pending' | 'running' | 'completed' | 'failed' | 'cancelled' | 'interrupted';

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
  /** What the run's settled tries and side calls have cost so far (SPENT's settled part, `./spend.ts`). */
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
  /** How long earlier processes of a resumed run ran, which its TIME counts with this process's (gap-2cd0ec). */
  carriedMs?: number;
  /**
   * The run's running tries, keyed `"<task>/<attempt>"` as the server keys them: what each one's calls have cost so
   * far, until its own cost counts (`./spend.ts`). Absent or empty when none runs.
   */
  liveTries?: Record<string, LiveTry>;
}

/** A running try's calls so far, as a plan's `liveTries` keeps them (LiveTry in the server's fold). */
export interface LiveTry {
  /** What its priced calls have cost so far: the largest `call_cost.attempt_cost_usd` it reported. */
  callsUsd: number;
  /** What of that its provider refused before the try failed over, which its plan's `costUsd` counts already. */
  refusedUsd: number;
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
  /**
   * The run: when it started, and once it ended, roko's own duration and outcome and, when the outcome alone does not
   * say why it ended so, roko's reason (`run_completed.reason`: what stopped an interrupted run, gap-77d076).
   */
  run: { startedAtMs: number | null; durationMs: number | null; outcome: string | null; reason?: string | null };
  /**
   * What a resume carried, by plan, for a plan the page did not know when roko said it (`budget_carried`, just
   * before `plan_started`): the plan takes it as it starts, and a `plan_set_loaded` drops it (gap-c1726f).
   */
  carried?: Record<string, Carried>;
}

/** What a resume carried of its run's earlier parts (`budget_carried`): their spend, and their run time when said. */
export interface Carried {
  usd: number;
  ms?: number;
}

/** The dashboard event whose `type` is `T`. */
export type EventOf<T extends WireDashboardEvent['type']> = Extract<WireDashboardEvent, { type: T }>;

/**
 * Folds one event of type `T` into `state` at `nowMs`. It returns new objects where something changed and keeps the
 * rest by identity (`state` itself when nothing changed); it never writes to `state` or reads the clock.
 */
export type Reducer<T extends WireDashboardEvent['type']> = (
  state: RunState,
  event: EventOf<T>,
  nowMs: number,
) => RunState;

/**
 * Compound key for the `tasks` and `transcripts` records.
 * e.g. taskKey('plan1', 'task1') → 'plan1/task1'
 */
export function taskKey(planId: string, taskId: string): string {
  return `${planId}/${taskId}`;
}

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
  };
}
