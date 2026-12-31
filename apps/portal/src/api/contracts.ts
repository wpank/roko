/**
 * Roko Portal — Wire Contracts
 *
 * The subset of roko-serve's wire shapes that the portal reads, copied by hand
 * from the Rust types below. Field names are snake_case, matching serde's
 * default serialisation. A field or event that is not typed here may still be
 * sent: the event fold (lib/runState/) ignores event types it does not know,
 * and `WireDashboardEvent` types only the events the portal reads. The golden
 * replies in src/test/wire/ (src/test/wire.test.ts) are one run as roko serve
 * sends it, read through these types.
 *
 * Rust authority:
 *   crates/roko-core/src/dashboard_snapshot.rs   — DashboardEvent, DashboardSnapshot, *State, *Stats
 *   crates/roko-serve/src/plan_types.rs           — PlanSummaryDto, PlanTaskDto, PlanTasksDto
 *   crates/roko-serve/src/projection_contract.rs  — state_frame (WireStateHubSnapshotResponse)
 *   crates/roko-serve/src/routes/sse.rs           — gap payload (WireGapPayload)
 *   crates/roko-serve/src/routes/plans/merge.rs   — task reviews and diffs (WireTaskDiff, WireReviewDecision)
 *
 * Types only — no runtime code except the TASK_OUTCOME_* constants.
 */

// ---------------------------------------------------------------------------
// Task outcome constant (mirrors the Rust string literal used as outcome)
// ---------------------------------------------------------------------------

/** Outcome string emitted when a task completed despite gate warnings. */
export const TASK_OUTCOME_ACCEPTED_WITH_FAILURES = 'accepted_with_failures' as const;

/** Outcome string emitted when a task completed without a verify step judging it. */
export const TASK_OUTCOME_UNVERIFIED = 'unverified' as const;

/**
 * Outcome string emitted when a task passed its verify steps apart from tests that also failed on
 * the plan run's start commit (gap-161be1). Counted as passed; its own outcome keeps those
 * failures in view.
 */
export const TASK_OUTCOME_PASSED_WITH_PREEXISTING_FAILURES = 'passed_with_preexisting_failures' as const;

/**
 * Outcome string emitted when a task's work was already there: its attempt changed nothing,
 * and its verify steps passed on the tree as it was.
 */
export const TASK_OUTCOME_ALREADY_SATISFIED = 'already_satisfied' as const;

/**
 * Outcome string of a task that will not run: a task it depends on failed, or it did not start.
 * Counted as neither done nor failed.
 */
export const TASK_OUTCOME_BLOCKED = 'blocked' as const;

/**
 * Outcome string of a task that was still running when its run ended other than by cancellation
 * (bug-60ccba). Counted as failed: it did not finish.
 */
export const TASK_OUTCOME_INTERRUPTED = 'interrupted' as const;

/**
 * The prefix of an `efficiency_event` metric that reports one side call's cost in USD (SIDE_CALL_USD_METRIC_PREFIX in
 * roko-core, bug-11e54b): a model call a try makes beside its own dispatch, such as a helper's, an audit check's or
 * one its provider refused before the try failed over. Its row bills the plan; the try's own `cost_usd` leaves it
 * out. The call's role follows the prefix: `side_call_usd.failover_refused`.
 */
export const SIDE_CALL_USD_METRIC_PREFIX = 'side_call_usd.' as const;

/**
 * The side-call role of a call that a try's provider refused before the try failed over (FAILOVER_REFUSED_SIDE_CALL
 * in roko-core). It is one of the try's own calls, so the try's `call_cost` figure holds its spend too.
 */
export const FAILOVER_REFUSED_SIDE_CALL = 'failover_refused' as const;

// ---------------------------------------------------------------------------
// Dashboard events
// ---------------------------------------------------------------------------

/**
 * Entry in the plan-set index.
 *
 * Mirrors PlanSetEntry in crates/roko-core/src/dashboard_snapshot.rs.
 * wave: scheduling wave (0 = no prerequisites in the set).
 * depends_on: plan_ids in this set that must succeed before this one starts.
 * conflicts_with: plan_ids that this plan never runs beside (same output files).
 */
export interface WirePlanSetEntry {
  plan_id: string;
  /** The plan's title; its id when it declares none. */
  title: string;
  tasks_total: number;
  wave: number;
  depends_on: string[];
  conflicts_with: string[];
}

/**
 * Union of all DashboardEvent variants.
 * Discriminated on the `type` field (serde tag = "type", rename_all = "snake_case").
 */
export type WireDashboardEvent =
  | { type: 'plan_set_loaded'; plans: WirePlanSetEntry[] }
  | { type: 'plan_started'; plan_id: string; tasks_total?: number }
  | {
      type: 'plan_completed';
      plan_id: string;
      success: boolean;
      /**
       * How the plan ended, in `run_completed`'s words (`succeeded`, `failed`, `unverified`, `blocked`, `cancelled`,
       * `interrupted`), when roko says. A plan a stop cut off closes `cancelled` or `interrupted` before its run ends
       * (bug-8f1297). Absent from a publisher that knows no more than `success`.
       */
      outcome?: string;
    }
  | {
      type: 'run_completed';
      /** The run that ended, when roko says (gap-6f0eca). */
      run_id?: string;
      outcome: string;
      duration_ms: number;
      cleanup_degraded?: boolean;
      surviving_agent_ids?: string[];
      /**
       * Why the run ended so, when its outcome alone does not say: what stopped an `interrupted` run, its roko process
       * dying or roko serve shutting down (gap-77d076). Absent otherwise, and from an older roko.
       */
      reason?: string;
    }
  | { type: 'task_started'; plan_id: string; task_id: string; title?: string; phase: string }
  | { type: 'task_completed'; plan_id: string; task_id: string; outcome: string }
  | {
      type: 'task_blocked';
      plan_id: string;
      task_id: string;
      title?: string;
      /** The failed task that blocked this one; absent when it did not start for another reason. */
      blocked_by?: string;
      reason?: string;
    }
  | {
      type: 'task_phase_changed';
      plan_id: string;
      task_id: string;
      old_phase: string;
      new_phase: string;
    }
  | {
      type: 'agent_spawned';
      agent_id: string;
      plan_id?: string;
      task_id?: string;
      attempt?: number;
      role: string;
      model?: string;
      provider?: string;
    }
  | {
      type: 'agent_output';
      agent_id: string;
      plan_id?: string;
      task_id?: string;
      attempt?: number;
      content: string;
    }
  | { type: 'agent_completed'; agent_id: string; plan_id?: string; task_id?: string; attempt?: number }
  | { type: 'agent_heartbeat'; agent_id: string; plan_id: string; task_id: string; elapsed_ms: number }
  | { type: 'gate_rung_started'; plan_id: string; task_id: string; rung_name: string }
  | { type: 'gate_output_line'; plan_id: string; task_id: string; gate: string; line: string }
  | {
      type: 'gate_result';
      plan_id: string;
      task_id: string;
      gate: string;
      passed: boolean;
      output_text?: string | null;
    }
  | {
      type: 'efficiency_event';
      plan_id: string;
      task_id: string;
      /** The try the metric is of, from 1, when it is one try's (gap-1430ea); absent for a task's or plan's metric. */
      attempt?: number;
      /** `cost_usd`, `input_tokens`, `output_tokens`, a side call's `side_call_usd.<role>`, … */
      metric: string;
      value: number;
    }
  | {
      /** One try of a Graph task, settled: how it ended and what it used (AttemptSettled in roko-core). */
      type: 'attempt_settled';
      plan_id: string;
      task_id: string;
      attempt?: number;
      /** `passed`, `gate_failed`, `turn_cap`, `timeout`, `provider_error`, `budget_exhausted`, `cancelled`, … */
      verdict?: string;
      /** The check that failed it (`verify:0/test`), when one did. */
      failed_check?: string | null;
      /** The first line of why it failed, when it did. */
      detail?: string | null;
      model?: string;
      cost_usd?: number | null;
      duration_ms?: number | null;
      /** Whether this try moved the task up to a stronger model. */
      climbed?: boolean;
    }
  | {
      /** A plan's own check, run on its delivered work (PlanCheckFinished in roko-core). */
      type: 'plan_check_finished';
      plan_id: string;
      passed: boolean;
      name?: string;
      step?: number;
      steps?: number;
      elapsed_ms?: number;
    }
  | {
      /** A model call of a try returned (CallCost in roko-core, gap-5c3347): the try's priced calls so far. */
      type: 'call_cost';
      plan_id: string;
      task_id: string;
      attempt?: number;
      call?: number;
      model?: string;
      cost_usd?: number | null;
      attempt_cost_usd?: number;
    }
  | {
      /**
       * A resumed plan's run carried what its earlier processes spent (BudgetCarried in roko-core, bug-b7f6a8), and
       * how long they ran, in ms (gap-2cd0ec; absent when they recorded no run time).
       */
      type: 'budget_carried';
      plan_id: string;
      carried_usd: number;
      carried_ms?: number;
      settled_usd?: number;
      ceiling_usd?: number | null;
      detail?: string;
    }
  | {
      /** A line of roko serve's event log: `plan_generate.started`, `.completed`, `.failed`, `.cancelled`, … */
      type: 'event_log_entry';
      event_type: string;
      plan_id: string;
      task_id?: string;
      message?: string;
      timestamp_ms?: number;
    }
  | { type: 'snapshot_rebased'; revision: number; source?: string }
  | { type: 'error'; message: string };

/**
 * A dashboard event as `/api/events` sends it: the server stamps each data frame with the time its
 * hub published the event (gap-8a1fb3, `dashboard_event` in roko-serve's routes/sse.rs).
 */
export type WireDashboardFrame = WireDashboardEvent & { ts_millis: number };

// ---------------------------------------------------------------------------
// Dashboard snapshot — fields the portal reads
// ---------------------------------------------------------------------------

/**
 * Live state of one plan (PlanDisplayState / PlanState in Rust). The run
 * fields describe the plan's latest run.
 */
export interface WirePlanDisplayState {
  plan_id: string;
  phase: string;
  tasks_total: number;
  /**
   * Tasks that finished without failing: passed, already satisfied, accepted with failures,
   * unverified or skipped.
   */
  tasks_done: number;
  tasks_failed: number;
  /** Tasks accepted although their verification failed. */
  tasks_accepted_with_failures: number;
  /** Tasks that passed their verify steps. */
  tasks_passed: number;
  /** Tasks whose work was already there; their verify steps passed on the unchanged tree. */
  tasks_already_satisfied: number;
  /** Tasks that completed without a verify step judging them. */
  tasks_unverified: number;
  /** Tasks that never ran. */
  tasks_skipped: number;
  active: boolean;
  /** When the run started (Unix ms); null until it starts. */
  started_at_ms: number | null;
  /** When the run ended (Unix ms); null until it ends. */
  finished_at_ms: number | null;
  /** What the run's settled tries and side calls have cost so far, in USD. */
  cost_usd: number;
  /** What earlier processes of a resumed run spent, in USD (`budget_carried`); absent when nothing was carried. */
  carried_usd?: number;
  /** How long earlier processes of a resumed run ran, in ms (`budget_carried`); absent when nothing was carried. */
  carried_ms?: number;
  /** The run's running tries, keyed `"<task>/<attempt>"`: what their calls have cost so far; absent when none runs. */
  live_tries?: Record<string, WireLiveTry>;
  /**
   * The plan's own check on the run: the latest result of each step that has ended, in step order. A failed step
   * ends the check, so no step after it reports. Absent until a step ends, and again once the plan's next run starts.
   */
  plan_checks?: WirePlanCheckResult[];
}

/**
 * A running try of a plan's run (LiveTry in Rust). It adds `calls_usd - refused_usd` to its plan's SPENT: the
 * refused calls count already in the plan's `cost_usd`, as side calls.
 */
export interface WireLiveTry {
  /** What the try's priced calls have cost so far: the largest `call_cost.attempt_cost_usd` it reported. */
  calls_usd: number;
  /** What of that its provider refused before the try failed over; absent when nothing was refused. */
  refused_usd?: number;
}

/** How one step of a plan's own check ended (PlanCheckResult in Rust). */
export interface WirePlanCheckResult {
  /** The step, from 1. */
  step: number;
  /** How many steps the check has. */
  steps: number;
  name: string;
  passed: boolean;
}

/** Live state of one task (TaskState in Rust). */
export interface WireTaskState {
  task_id: string;
  /** May be empty when the title was not supplied at TaskStarted time. */
  title?: string;
  plan_id: string;
  phase: string;
  outcome: string | null;
  /** The failed task that blocked this one, when it will not run because of it (gap-f59fe9); absent otherwise. */
  blocked_by?: string;
  /** Why the task will not run, when it is blocked (gap-f59fe9); absent otherwise. */
  blocked_reason?: string;
}

/** Live state of one agent (AgentState in Rust). */
export interface WireAgentState {
  agent_id: string;
  role: string;
  active: boolean;
  model: string;
  provider: string;
  input_tokens: number;
  output_tokens: number;
  cost_usd: number;
  current_task: string;
  current_plan: string;
  attempt: number;
  spawned_at_ms: number;
  elapsed_ms: number;
}

/** A single gate verdict in the ring buffer (GateVerdictView in Rust). */
export interface WireGateVerdictView {
  plan_id: string;
  task_id: string;
  gate: string;
  passed: boolean;
  ts_millis: number;
}

/** The latest output of one verify step (gate) of one task (TaskGateOutput in Rust). */
export interface WireTaskGateOutput {
  plan_id: string;
  task_id: string;
  gate: string;
  passed: boolean;
  lines: string[];
}

/** A recent error entry (ErrorEntry in Rust). */
export interface WireErrorEntry {
  message: string;
  ts_millis: number;
}

/**
 * Aggregate counters (SnapshotStats in Rust).
 * Only the fields the portal reads are listed; additional fields may be present.
 */
export interface WireSnapshotStats {
  cost_usd_total: number;
  total_input_tokens: number;
  total_output_tokens: number;
  plans_active?: number;
  plans_completed?: number;
  plans_failed?: number;
  tasks_active?: number;
  tasks_completed?: number;
  tasks_failed?: number;
  agents_active?: number;
  gates_passed?: number;
  gates_failed?: number;
  errors_total?: number;
  episodes_total?: number;
}

/** The plan set the latest run announced (PlanSetState in Rust, DashboardSnapshot.plan_set). */
export interface WirePlanSet {
  plans: WirePlanSetEntry[];
  tasks_total: number;
  loaded_at_ms: number;
}

/**
 * The materialized dashboard snapshot (DashboardSnapshot in Rust).
 * Only the fields the portal reads are typed here.
 */
export interface WireDashboardSnapshot {
  /** Active and recently completed plans, keyed by plan_id. */
  plans: Record<string, WirePlanDisplayState>;
  /** The plan set the latest run announced; null until a run announces one. */
  plan_set?: WirePlanSet | null;
  /** Active tasks, keyed by "plan_id/task_id". */
  tasks: Record<string, WireTaskState>;
  /** Active and recently completed agents, keyed by agent_id. */
  agents: Record<string, WireAgentState>;
  /** Recent gate verdicts (ring of last 256). */
  gates: WireGateVerdictView[];
  /** The latest output of each verify step, per task and gate (bounded). */
  task_gate_outputs?: WireTaskGateOutput[];
  /** Live task output lines, keyed by task_id. */
  task_outputs?: Record<string, string[]>;
  /** Recent errors (ring of last 64). */
  errors: WireErrorEntry[];
  /** Aggregate counters. */
  stats: WireSnapshotStats;
  /** Wall-clock duration of the last completed runner invocation, in ms. */
  run_duration_ms?: number;
  /** Terminal outcome string for the last runner invocation. */
  run_outcome?: string;
}

// ---------------------------------------------------------------------------
// StateHub snapshot response — GET /api/statehub/snapshot
// ---------------------------------------------------------------------------

/**
 * Response body from GET /api/statehub/snapshot.
 * Built by RuntimeProjectionSet.state_frame() in projection_contract.rs.
 */
export interface WireStateHubSnapshotResponse {
  /** Monotonic event-bus cursor in lowercase hex, e.g. "0x1f". */
  cursor: string;
  /** The materialized dashboard snapshot. */
  state: WireDashboardSnapshot;
  /** True when the snapshot was recovered from disk rather than built from live events. */
  recovered?: boolean;
}

// ---------------------------------------------------------------------------
// SSE gap payload — emitted when the client missed events
// ---------------------------------------------------------------------------

/**
 * Payload emitted on the SSE stream when the client's cursor is too old
 * and missed events cannot be replayed.
 * Defined in crates/roko-serve/src/routes/sse.rs.
 */
export interface WireGapPayload {
  missed_events: number;
  last_materialized_seq: number;
  snapshot: WireDashboardSnapshot;
}

// ---------------------------------------------------------------------------
// Plan list — GET /api/plans
// ---------------------------------------------------------------------------

/**
 * Wire shape for a plan summary (PlanSummaryDto in plan_types.rs).
 * Optional fields are absent when the plan has none.
 */
export interface WirePlanSummary {
  id: string;
  title: string;
  task_count: number;
  tasks_done: number;
  tasks_failed: number;
  completed: boolean;
  status: string;
  superseded_by?: string;
  old_format: boolean;
  last_error?: string;
  /** The plan set the plan is in, relative to the plans root (e.g. `portal-programme`); absent for a top-level plan. */
  group?: string;
  /** Estimated wall-clock minutes for the whole plan; absent when the plan gives no estimate. */
  estimated_minutes?: number;
  /**
   * A plan being written, which `GET /api/plans?writing=true` lists until its plan is on disk (gap-6774b5): its
   * row has `status: 'writing'` and no tasks.
   */
  writing?: WirePlanWriting;
}

/** What a plan being written is doing, in its plan list row (gap-6774b5). */
export interface WirePlanWriting {
  /** The write's operation id: `GET /api/operations/{id}` follows it, `POST /api/plans/{id}/cancel` stops it. */
  run_id: string;
  /** `planning`, `retrying`, `fixing`, `regenerating`, `writing` or `recording`, once the write reports one. */
  stage?: string | null;
  elapsed_secs?: number;
  /** The planner calls that have settled. */
  calls?: number | null;
  /** What those calls cost, in USD. */
  cost_usd?: number | null;
  /** The most the write may spend, in USD; null when nothing caps it. */
  max_usd?: number | null;
}

/**
 * The run a plan's Graph checkpoint records (CheckpointRun in roko-serve's runtime.rs, bug-cbdb6b): what a
 * resume continues, or what a run that starts the plan over sets aside.
 */
export interface WireCheckpointRun {
  run_id: string;
  /** `failed`, `interrupted`, `cancelled`, `running`, `succeeded` or `unverified`. */
  status: string;
  /** Tasks the checkpoint recorded as passed. */
  passed_tasks: string[];
  /** Tasks a resume runs. */
  tasks_left: string[];
  /** Whether a resume would continue the run: it stopped part way with tasks passed. */
  resumable: boolean;
  /** Every task passed, but the run stopped before it delivered them (bug-4fadf8). Absent when false. */
  delivery_pending?: boolean;
  /** Whether a resume continues the checkpoint at all (bug-b7f6a8). */
  continues?: boolean;
  /** Why a resume cannot continue it, when it cannot. */
  reason?: string;
  /** What the run spent before it stopped, in USD, when its cost ledger can be read. */
  spent_usd?: number;
  /**
   * What the run may spend, in USD: the cap its request set (a chat host's `max_usd`), while serve holds the run
   * (gap-acfe4b); absent when it set none.
   */
  max_usd?: number;
  /**
   * When roko accepted the run, RFC 3339, while serve holds it (gap-c1726f): TIME counts from it, as roko's own
   * `run_completed.duration_ms` does.
   */
  started_at?: string;
  /**
   * On a resumed run, the run time of its parts before the one `started_at` names, in ms (gap-2cd0ec): TIME adds it.
   * Absent when nothing was carried, or when the parts recorded no run time.
   */
  carried_ms?: number;
}

/** Response body from GET /api/plans/{id}: the plan's summary, with its last run and the run a resume would continue. */
export interface WirePlanDetail extends WirePlanSummary {
  /** The plan's last run when a resume would continue it, else null (gap-b78706). */
  resumable_run: WireCheckpointRun | null;
  /** The plan's last run, whatever became of it, else null (gap-6d2dd2). */
  last_run: WireCheckpointRun | null;
  /**
   * What a run of the plan may spend when its request sets no cap: the workspace's `[budget] max_plan_usd`, or null
   * when it sets none (PORTAL-14).
   */
  plan_cap_usd: number | null;
}

// ---------------------------------------------------------------------------
// Runs — GET /api/runs/{run_id}/summary and /diff (crates/roko-serve/src/routes/run_result.rs)
// ---------------------------------------------------------------------------

/** Where a finished run's verified work is: its batch branch, what it changes, and how to take it (gap-8409d0). */
export interface WireRunResult {
  /**
   * The run's batch branch as roko recorded it, e.g. `roko/work/greeting` (gap-b67fdd); older runs keep
   * `roko/batch/<run-id>`. Read it from here, never build it from a run id.
   */
  branch: string;
  commit: string;
  base?: string;
  diffstat?: { files: number; insertions: number; deletions: number };
  files_changed?: string[];
  /** Whether the checkout's HEAD already has the work. */
  merged: boolean;
  /** The command that takes the work, while the checkout lacks it. */
  merge_command?: string;
  /** A promoted run's tag, and the branch it was promoted into. */
  tag?: string;
  promoted_into?: string;
  /** The branch holds part of the run's work: a plan that did not pass delivered only its verified tasks. */
  partial?: boolean;
}

/** Response body from GET /api/runs/{run_id}/summary: only what the portal reads. */
export interface WireRunSummary {
  result?: WireRunResult | null;
  /**
   * The models whose rates estimated some of the run's calls, on models roko has no price for (roko's fallback rate,
   * SL-02): its spend includes estimates when this names any (gap-fc9855). Empty when none was estimated.
   */
  cost_priced_as: string[];
}

/** One changed file of a run's diff. */
export interface WireRunDiffFile {
  path: string;
  status: string;
  additions: number;
  deletions: number;
  binary: boolean;
  /** The unified patch; null for a binary file. */
  patch: string | null;
  truncated?: boolean;
}

/** Response body from GET /api/runs/{run_id}/diff: each file the run's batch changes from its base. */
export interface WireRunDiff {
  run_id: string;
  branch: string;
  files: WireRunDiffFile[];
  totals: { files: number; additions: number; deletions: number };
  truncated: boolean;
}

// ---------------------------------------------------------------------------
// Plan tasks — GET /api/plans/{id}/tasks
// ---------------------------------------------------------------------------

/** A single verify step within a task. */
export interface WireVerifyStep {
  phase: string;
  command: string;
  fail_msg?: string;
  timeout_ms?: number;
}

/**
 * Wire shape for one task (PlanTaskDto in plan_types.rs).
 * Optional fields are absent when the task does not set them.
 */
export interface WirePlanTask {
  id: string;
  title: string;
  description?: string;
  role?: string;
  tier: string;
  status: string;
  depends_on: string[];
  files: string[];
  completed: boolean;
  verify_phases: string[];
  verify: WireVerifyStep[];
  estimated_minutes?: number;
  model_hint?: string;
}

/** Wire envelope for the tasks route (PlanTasksDto in plan_types.rs). */
export interface WirePlanTasks {
  plan_id: string;
  task_count: number;
  tasks: WirePlanTask[];
  /** The plan's title, as the plan list gives it; null when the runtime gives none. */
  title: string | null;
  max_parallel: number;
  /** The plan's own checks (`[meta] verify`), run once every task has passed (gap-c1726f). */
  plan_checks: WireVerifyStep[];
  /** Whether the plan's tasks run the workspace's rungs after their own steps. */
  workspace_rungs: boolean;
  /**
   * The workspace rungs each task runs after its own steps, by name (`[[gates.rungs]]`: the required ones that run a
   * command); empty when the plan opts out.
   */
  workspace_rung_names: string[];
}

// ---------------------------------------------------------------------------
// Plan source — raw TOML for the editor
// ---------------------------------------------------------------------------

/** Raw plan source file as served to the editor. */
export interface WirePlanSource {
  id: string;
  path: string;
  toml: string;
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

/** A single diagnostic message from plan validation. */
export interface WireDiagnostic {
  severity: 'error' | 'warning';
  rule_id: string;
  plan_id?: string;
  task_id?: string;
  message: string;
}

/** Response body from the plan validation endpoint. */
export interface WireValidation {
  valid: boolean;
  errors: string[];
  warnings: string[];
  diagnostics: WireDiagnostic[];
}

/** Response body (200) from saving a plan source. */
export interface WireSourceSaved {
  saved: boolean;
  errors: string[];
  warnings: string[];
  diagnostics: WireDiagnostic[];
}

// ---------------------------------------------------------------------------
// Operations and run control
// ---------------------------------------------------------------------------

/** One key a revision changed, each side as TOML text; `null` where absent. */
export interface WireKeyChange {
  key: string;
  before: string | null;
  after: string | null;
}

/** The keys of one task that a revision changed. */
export interface WireTaskChange {
  id: string;
  keys: WireKeyChange[];
}

/** What a revision changed in a plan, task by task (`PlanDiffDto`, 3216). */
export interface WirePlanDiff {
  meta: WireKeyChange[];
  added: string[];
  removed: string[];
  changed: WireTaskChange[];
}

/** What a plan write that completed made (`crates/roko-serve/src/routes/plans/authoring.rs`): its plan. */
export interface WireWriteResult {
  slug: string;
  task_count: number;
  /** A revision's plan diff (3229), null when it has none; a generate sends none. */
  diff?: WirePlanDiff | null;
  /** What a generate's planner calls cost, in USD. */
  cost_usd?: number;
}

/**
 * A plan write's operation as `GET /api/operations/{id}` reports it (`status_json` in roko-serve's operations.rs):
 * `running`; `completed`, with what it made; `failed`, with why when serve knows; or `cancelled`, a write that was
 * stopped (bug-36ce72).
 */
export type WireOperation = {
  id: string;
  kind?: string;
  elapsed_secs?: number;
  /** What a plan write is doing, as it last said (gap-11d870); it stays once the write ends. */
  progress?: WireWriteProgress | null;
} & (
  | { status: 'running' | 'cancelled' }
  | { status: 'completed'; result: WireWriteResult }
  | { status: 'failed'; error?: string | null }
);

/** A plan write's progress (PlanProgress in roko-cli's plan_generate): its stage, and what its settled calls cost. */
export interface WireWriteProgress {
  stage?: string;
  attempt?: number;
  attempts?: number;
  model?: string;
  calls?: number;
  cost_usd?: number;
  max_usd?: number | null;
  elapsed_ms?: number;
}

/** The answer to `POST /api/plans/{id}/cancel` for a plan write (bug-36ce72). */
export interface WireWriteCancelled {
  cancelled: true;
  run_id: string;
  plan_id: string;
  state: 'cancelled';
  /** What the write's settled calls cost, in USD; a call the cancel stopped returned no usage. */
  cost_usd: number | null;
  /** The write had been cancelled before this cancel came. */
  already_ended?: boolean;
}

/**
 * Response body from a run's start: `POST /api/plans/execute` (a plan set) or `POST /api/plans/{id}/execute`.
 * - order:             plan execution order for a multi-plan run
 * - resume:            whether this resumes a prior run
 * - max_parallel_plans: effective concurrency limit for the run
 * - set_aside:         the run a plan run that started over set aside (bug-cbdb6b)
 */
export interface WireAccepted {
  id: string;
  order?: string[];
  resume?: boolean;
  max_parallel_plans?: number;
  set_aside?: WireCheckpointRun | null;
}

/**
 * Response body from a plan write's start, `POST /api/plans/generate` or `POST /api/plans/{id}/revise`: the write's
 * operation id and its plan's id, which a generate names before it writes the plan.
 */
export interface WireWriteAccepted {
  id: string;
  plan_id: string;
  /** A generate's cap, in USD (gap-33d458); null when nothing caps it. A revise sends none. */
  max_usd?: number | null;
}

/** Response body from GET /api/status. */
export interface WireStatus {
  workdir: string;
  git_branch?: string | null;
}

// ---------------------------------------------------------------------------
// Task reviews — a Graph run holds a verified attempt for approval
// ---------------------------------------------------------------------------

/** One changed file of a task's diff. */
export interface WireDiffFile {
  path: string;
  status: string;
  additions: number;
  deletions: number;
  patch: string;
}

/** Response body from GET /api/plans/{id}/tasks/{task_id}/diff ('review_hold' for a held attempt). */
export interface WireTaskDiff {
  task_id: string;
  file_count: number;
  total_additions: number;
  total_deletions: number;
  files: WireDiffFile[];
  source?: string;
  status?: string;
}

/** Request body of POST /api/plans/{id}/tasks/{task_id}/review (ReviewDecision). */
export interface WireReviewDecision {
  decision: 'approve' | 'reject' | 'skip';
  comment?: string;
}
