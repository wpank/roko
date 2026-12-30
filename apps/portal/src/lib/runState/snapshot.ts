/**
 * A reload: the run state read from roko serve's materialized snapshot (`GET /api/statehub/snapshot`'s `state`),
 * which the server folds from the same events (`DashboardSnapshot` in crates/roko-core/src/dashboard_snapshot.rs).
 * TIME, SPENT and CHECKS must read the same live and after a reload (src/test/wire.test.ts). SPENT's parts come over
 * whole: each plan's settled spend, its carried spend and its running tries' calls. The snapshot keeps less than the
 * live fold of the rest, so this fills in what it can: each task's latest agent alone (its earlier tries' models are
 * unknown), each check's latest verdict, and task output keyed by task id alone (a task id two plans share gets no
 * transcript).
 */

import type { WireDashboardSnapshot, WireLiveTry } from '@/api/contracts';
import { decodeFrame } from '@/lib/streamRecord';
import { parseCheckName, sortChecks } from './checks';
import type {
  AgentRun,
  CheckRun,
  LiveTry,
  PlanPhase,
  PlanRun,
  PlanSetMember,
  RunState,
  TaskRun,
  TaskStatus,
  Transcript,
  TryRun,
} from './state';
import { taskKey } from './state';
import { classifyOutcome } from './tasks';
import { appendFrame, withoutUnscreened } from './transcripts';
import { startTry } from './tries';

/** A snapshot plan's phase as the portal names it: a live plan runs, whatever its phase says. */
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
    case 'interrupted':
      return 'interrupted';
    default:
      // Unknown phase and not active → pending
      return 'pending';
  }
}

/** A snapshot plan's running tries, as a plan's `liveTries` keeps them. */
function liveTriesOf(wire: Record<string, WireLiveTry>): Record<string, LiveTry> {
  const tries: Record<string, LiveTry> = {};
  for (const [key, live] of Object.entries(wire)) {
    tries[key] = { callsUsd: live.calls_usd, refusedUsd: live.refused_usd ?? 0 };
  }
  return tries;
}

/**
 * Map a materialized `WireDashboardSnapshot` to a `RunState`.
 *
 * Mirrors the projection done by the Rust DashboardSnapshot fields.
 */
export function fromSnapshot(snapshot: WireDashboardSnapshot): RunState {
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
      costUsd: p.cost_usd ?? 0,
      ...(p.carried_usd ? { carriedUsd: p.carried_usd } : {}),
      ...(p.carried_ms ? { carriedMs: p.carried_ms } : {}),
      ...(p.live_tries ? { liveTries: liveTriesOf(p.live_tries) } : {}),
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
      t = withoutUnscreened(t);
    }
    transcripts[key] = t;
  }

  // ── Errors ────────────────────────────────────────────────────────────────
  const errors = snapshot.errors.map((e) => ({ message: e.message, atMs: e.ts_millis }));

  // ── Run ───────────────────────────────────────────────────────────────────
  const run = {
    startedAtMs: planSet?.loadedAtMs ?? null,
    durationMs: snapshot.run_duration_ms ?? null,
    outcome: snapshot.run_outcome ?? null,
  };

  return {
    planSet,
    plans,
    tasks,
    agents,
    transcripts,
    errors,
    run,
  };
}
