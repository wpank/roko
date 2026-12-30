//! One try of a task, phase by phase.
//!
//! roko-graph's task cell calls [`GraphTaskDispatcher::dispatch`] once per try
//! of a task and owns the retry loop; `dispatch` runs one try as these phases,
//! in this order, each a function below that says what it owns:
//!
//! 1. [`GraphTaskDispatcher::admit`]: a paused run holds the try (G10); then
//!    today's budget, the plan budget's hold for the try's calls (waited for
//!    while another call holds the rest, bug-0bc2b4), the task's own budget,
//!    and its role (a disabled role refuses it, bug-a843d4).
//! 2. [`GraphTaskDispatcher::reflex_match`]: with T0 reflexes on, a task no
//!    check judges may be served by a reflex rule, with no model call
//!    ([`GraphTaskDispatcher::serve_by_reflex`]).
//! 3. [`GraphTaskDispatcher::acquire_checkout`]: disk headroom (reg-7cf6f9),
//!    then the task's checkout (its worktree, one per task and generation so a
//!    retry continues its predecessor's work, or a scratch copy, 9135), the
//!    best try's tree put back (gap-fefdf5), a stale `index.lock` cleared
//!    (bug-109b5a), and the try registered among the running ones
//!    (gap-1920ba).
//! 4. [`GraphTaskDispatcher::open_try`]: the turn cap, the routing context,
//!    and the attempt opened **before its prompt is assembled** (S01 §4.2): a
//!    process that dies from here on leaves an abandoned attempt, which a
//!    resume settles from its hold on the plan budget (bug-b7f6a8).
//! 5. [`GraphTaskDispatcher::prepare_try`]: the prompt planned and routed,
//!    the timeout, the rung's allowance, the notes the last try left
//!    ([`ResumeNotes`]), and the agent request.
//! 6. [`GraphTaskDispatcher::call_agent`]: the dashboard row opens, and the
//!    agent runs under the watchdog and the conductor, failing over between
//!    providers.
//! 7. [`GraphTaskDispatcher::account_call`]: a call that ended without a
//!    result ends the try ([`GraphTaskDispatcher::end_failed_call`]);
//!    otherwise its spend is recorded and the plan budget's hold settled
//!    before the dashboard gets the transcript and the row closes, and an
//!    unsuccessful call that no judged bound explains ends the try
//!    ([`GraphTaskDispatcher::end_unsuccessful_call`]).
//! 8. [`GraphTaskDispatcher::verify_try`]: the task's checks judge the work
//!    the try left, and the attempt settles with their verdict.
//! 9. [`GraphTaskDispatcher::land`]: a passed try is accepted onto its plan
//!    branch, or its checkout handed on to the plan's gate.
//!
//! A plan run that began to stop launches no agent (spec-3cb55d): a try asks
//! before it is admitted, once admitted, once its checkout is ready (which it
//! then releases, kept), and before each provider call it would make, in
//! phase 6 ([`GraphTaskDispatcher::stopped_before_launch`]). A try stopped
//! before its attempt opened leaves no attempt; one stopped after settles its
//! attempt `cancelled`, which teaches nothing.
//!
//! A try whose attempt opened ends through [`GraphTaskDispatcher::finish`],
//! wherever it ends: the dashboard row closes if it is still open, the
//! attempt settles once (settling consumes it), the learners hear the call
//! (`emit_feedback`) or the settlement alone (`publish_settlement`, when no
//! provider result reached them or the harness failed), and a failed try's
//! checkout is kept for review (`RetainForFailure`). A failed provider call
//! settles at once; a successful one only after its checks, so learners see
//! the verified outcome. A try that ended at a bound is judged by the task's
//! checks on the work it left when they can judge it
//! ([`TryBound::judged_by_checks`]). The engine owns retries: the dispatcher
//! only leaves the next try its notes (the gate feedback, the
//! [`ResumeNotes`], the ladder's standing, the best try's tree).
//!
//! The try's guards end with it, in the order the phases took them, last
//! first: the task's left checks, the prompt treatments (which must outlive
//! `emit_feedback`), the in-flight registration, the scratch copy, the disk
//! reservation, and an unsettled hold on the plan budget.

use super::attempt::{AttemptContext, AttemptSetup};
use super::attempt_workspace::ScratchAttempt;
use super::budget::{AttemptAllowance, GraphPlanBudgetReservation};
use super::call_failure::{CallFailure, FailedCall};
use super::checkout_writes::CheckoutWritten;
use super::failover::{FailoverChain, LadderRoute};
use super::hand_off::SendBack;
use super::prompt_experiment::LaunchedTreatments;
use super::sibling_settle::InFlightGuard;
use super::task_checks::LeftChecks;
use super::try_allowance::RungAllowance;
use super::watchdog::AttemptInterrupted;
use super::*;
use crate::dispatch::AgentResultDispatch;
use crate::graph_execution::disk_admission::DiskReservation;

/// What admission gave a try: its task as this try runs it, and its hold on
/// the plan budget.
pub(super) struct Admitted<'a> {
    pub(super) task: TaskDef,
    pub(super) key: TaskRunKey,
    /// The try's hold on the plan budget, settled with its call's spend; a
    /// hold dropped unsettled is released.
    pub(super) reservation: GraphPlanBudgetReservation<'a>,
    /// What the hold lets the try's agent spend: roko's tool loop asks it
    /// before each model call (bug-4fabd0), and an agent that runs its own
    /// loop is priced as it streams (gap-ca1c92).
    pub(super) plan_allowance: Option<Arc<AttemptAllowance>>,
}

/// The checkout a try works in, from its acquisition to the try's end. Its
/// fields drop in the order they are declared, the in-flight registration
/// first and the disk reservation last.
pub(super) struct TryCheckout<'a> {
    /// The try is among the attempts running now until it ends: a sibling's
    /// failed verify step in the same working tree may wait for it to settle
    /// (gap-1920ba).
    _in_flight: InFlightGuard<'a>,
    /// Where the try works: its scratch copy, its worktree, or the shared
    /// workdir.
    pub(super) workdir: PathBuf,
    /// The try's worktree, when tasks run in worktrees of their own.
    pub(super) lease: Option<roko_graph::workspace::WorkspaceLease>,
    /// The try's copy of its data, for a `scratch_dir` task (9135).
    pub(super) scratch: Option<ScratchAttempt>,
    /// The disk headroom the try reserved (reg-7cf6f9).
    _disk: Option<DiskReservation>,
}

/// One try once its attempt is open: what it holds until it ends, and what
/// its end needs ([`GraphTaskDispatcher::finish`]). The attempt itself is
/// kept beside it, so that settling it, which consumes it, happens once.
pub(super) struct TryRun<'a> {
    pub(super) spec: &'a TaskExecutionSpec,
    pub(super) ctx: &'a CellContext,
    pub(super) task: TaskDef,
    /// The checkout, dropped before the hold on the plan budget.
    pub(super) checkout: TryCheckout<'a>,
    /// The hold on the plan budget until the call's spend settles it.
    reservation: Option<GraphPlanBudgetReservation<'a>>,
    /// The attempt number the prompt, the retry feedback and the checks
    /// count by ([`retry_feedback::RetryFeedbackBook::next_attempt`]).
    pub(super) attempt_number: u32,
    /// The routing context dispatch saw, for the routing observation of
    /// `emit_feedback`, which takes it.
    routing_ctx: Option<roko_learn::model_router::RoutingContext>,
    /// The model dispatch asked for, once the prompt is planned; empty
    /// before.
    model_requested: String,
    /// The dashboard row `agent_spawned` opened, while it is open.
    row: Option<AgentRow>,
}

/// The dashboard row a try's `agent_spawned` opened before its call (T04),
/// which closes once however the try ends: as the transcript is forwarded,
/// at [`GraphTaskDispatcher::finish`], or when the row is dropped, so that no
/// agent is left reading as running.
pub(super) struct AgentRow {
    tui: TuiBridge,
    /// The row's agent id: the task's (`plan/cell`), the same for every
    /// attempt, whose events carry their ordinal (bug-369c21).
    agent_id: String,
    plan_id: String,
    task_id: String,
    attempt: u32,
    open: bool,
}

impl AgentRow {
    /// Say `text` on the row.
    fn say(&self, text: &str) {
        self.tui.agent_output(
            &self.agent_id,
            &self.plan_id,
            &self.task_id,
            self.attempt,
            text,
        );
    }

    /// Close the row, once.
    fn close(&mut self) {
        if std::mem::take(&mut self.open) {
            self.tui
                .agent_completed(&self.agent_id, &self.plan_id, &self.task_id, self.attempt);
        }
    }
}

impl Drop for AgentRow {
    fn drop(&mut self) {
        self.close();
    }
}

/// What the try's last steps before its call settled: its prompt, routing
/// and bounds, and the request its agent runs.
pub(super) struct Prepared {
    pub(super) dispatch_plan: crate::dispatch::RunnerDispatchPlan,
    /// The try's turns: the tier's cap, raised after a turn-cap stop and cut
    /// to the rung's try allowance.
    pub(super) max_turns: u32,
    pub(super) timeout_ms: u64,
    /// The rung's bounds on the try (gap-3e770b, bug-f0007b).
    pub(super) rung_allowance: Option<RungAllowance>,
    /// Where the ladder routed the try, with the bounds of each rung above
    /// (bug-62ae1e).
    pub(super) route: Option<LadderRoute>,
    /// What the try may spend and how long it may run, which the agent's
    /// calls and the watchdog ask.
    pub(super) allowance: Option<Arc<TryAllowance>>,
    /// The hand-off check that sends an implementer back to its failing
    /// checks within the try (bug-cbbaa8).
    pub(super) send_back: Option<Arc<SendBack>>,
    /// The prompt treatments bound to the final prompt; an attempt that ends
    /// before `emit_feedback` abandons them as this drops, so it must
    /// outlive the try's settlement.
    _treatments: LaunchedTreatments,
}

/// What the agent's call left ([`GraphTaskDispatcher::call_agent`]).
pub(super) struct CallRan {
    /// The call's result, or the error it ended with.
    pub(super) result: Result<(AgentResultDispatch, FailoverChain)>,
    /// What stopped the call, when the watchdog, the conductor, an operator
    /// or a bound did.
    pub(super) ended_by: Option<AttemptInterrupted>,
    /// The call's progress, with the usage it streamed (bug-3a3b0f).
    pub(super) progress: AttemptProgress,
    pub(super) started_at: Instant,
    /// What the try changed in the person's checkout (reg-d2deba).
    pub(super) try_written: CheckoutWritten,
}

/// What opening the try settled for its dispatch context
/// ([`GraphTaskDispatcher::dispatch_context`]).
struct DispatchInputs<'i> {
    express_active: bool,
    routing_ctx: roko_learn::model_router::RoutingContext,
    prior_gate_feedback: Option<GateFeedback>,
    /// The budget routing sees: the hold's.
    routing_budget_usd: f64,
    prompt_experiment: Option<crate::dispatch::PromptExperimentContext>,
    ladder_step: u32,
    /// The outputs of the cells upstream of the task.
    input: &'i [Signal],
}

/// A call that returned a result, before it is accounted
/// ([`GraphTaskDispatcher::call_end`]).
pub(super) struct Returned {
    dispatch: AgentResultDispatch,
    /// The providers the call failed over between.
    failover: FailoverChain,
    /// The bound the watchdog stopped the call at, when the task's checks
    /// judge it.
    bounded: Option<TryBound>,
    /// Whether the task has verify steps of its own.
    has_checks: bool,
    started_at: Instant,
    try_written: CheckoutWritten,
}

/// A call that returned a result, as the try goes on with it.
pub(super) struct CallResult {
    pub(super) dispatch: AgentResultDispatch,
    /// The bound the try ended at, when the task's checks judge it.
    pub(super) bounded: Option<TryBound>,
    pub(super) wall_duration: std::time::Duration,
    /// What the try changed in the person's checkout (reg-d2deba).
    pub(super) try_written: CheckoutWritten,
}

/// How a try that opened its attempt ends ([`GraphTaskDispatcher::finish`]).
pub(super) enum TryEnd<'d> {
    /// The provider call reached the learners: its result goes to
    /// `emit_feedback` with the settlement.
    Call {
        settlement: Settlement,
        dispatch: &'d AgentResultDispatch,
        wall_duration: std::time::Duration,
        dispatch_plan: &'d crate::dispatch::RunnerDispatchPlan,
        /// The bound the try ended at, when the task's checks judged the
        /// work it left: its verdict says so.
        bound: Option<&'d TryBound>,
    },
    /// Only the settlement is published: no provider result reached the
    /// sinks that predate S01, or the harness failed the try.
    Settled {
        settlement: Settlement,
        dispatch: Option<&'d AgentResultDispatch>,
    },
}

impl GraphTaskDispatcher {
    /// Admit a try of `spec`'s task: hold it while the run is paused (G10),
    /// check today's budget, take the plan budget's hold for its calls, and
    /// check the task's own budget and its role. Nothing here needs undoing
    /// on a refusal: a hold dropped unsettled is released.
    pub(super) async fn admit(
        &self,
        spec: &TaskExecutionSpec,
        ctx: &CellContext,
    ) -> Result<Admitted<'_>> {
        // A paused run starts no attempt, a retry included (G10).
        operator_pause::hold_while_paused(ctx, &spec.plan_id, &spec.title).await?;
        self.admit_daily_budget(spec).await?;
        // A task that starts while another call holds the plan's remaining
        // budget waits for it to settle (bug-0bc2b4).
        let reservation = self
            .budget_ledger
            .reserve_waiting(&spec.plan_id, self.budget_policy, || ctx.is_cancelled())
            .await?;

        let task = self.task_for_try(spec)?;
        let key = TaskRunKey::of(spec, &task);
        let task_ceiling = self.admit_task_budget(spec, &task, &key.to_string(), ctx)?;
        // The plan's ceiling, the day's and the task's hold inside the
        // attempt: its agent's tool loop asks the reservation's hold before
        // each model call (bug-4fabd0, SL-02), and an agent that runs its own
        // loop is priced as it streams (gap-ca1c92).
        let plan_allowance =
            reservation.allowance(&self.budget_ledger, self.attempt_daily_view(), task_ceiling);

        // ── Role-enabled check ──────────────────────────────────────────
        //
        // When a role is disabled via `[agent.roles.<role>] enabled = false`,
        // the task fails without a dispatch (bug-a843d4). Completing it
        // would pass work that was never done, its verify steps unrun. The
        // rejection is not retried, and a resume runs the task again.
        if let Some(role_label) = task.role.as_deref() {
            if !crate::config_helpers::is_role_enabled(&self.config, role_label) {
                tracing::warn!(
                    plan_id = %spec.plan_id,
                    task_id = %task.id,
                    role = role_label,
                    "role is disabled in config; failing task"
                );
                return Err(RokoError::Rejected(format!(
                    "task `{}` was not run: its role `{role_label}` is disabled in config \
                     ([agent.roles.{role_label}] enabled = false); enable the role and \
                     resume the plan",
                    task.id
                )));
            }
        }
        Ok(Admitted {
            task,
            key,
            reservation,
            plan_allowance,
        })
    }

    /// The T0 reflex rule that serves this try of `task` with no model call,
    /// when one matches.
    ///
    /// With `[learning] t0_reflexes` on (off by default), check the reflex
    /// store for a matching deterministic rule before invoking the LLM. A
    /// rule fires when every populated field of its `ReflexCondition`
    /// matches the task's observable attributes. The observation is built
    /// from the task's role (→ `message_type`), title (→ `context`), and the
    /// unique file extensions present in `task.files` (→ `file_exts`). A
    /// match skips the agent call entirely; the rule's `action.args` is the
    /// cached output, stamped `Unverified`: no gate has run, so the rule
    /// earns no gate pass ([`Self::serve_by_reflex`]).
    ///
    /// This implements the "zero-cost repeated decisions" pattern: tasks
    /// that succeed repeatedly with the same structural signature can be
    /// served from the T0 store without an LLM round-trip.
    ///
    /// Reflexes skip the provider *and* the verify steps, so they only serve
    /// tasks that no verify step checks: a task with its own steps, or one
    /// the workspace rungs check, must earn its pass from them.
    pub(super) fn reflex_match(
        &self,
        spec: &TaskExecutionSpec,
        task: &TaskDef,
    ) -> Option<roko_learn::reflex_store::ReflexMatch> {
        let reflex_store = self.reflex_store.as_ref().filter(|_| {
            self.config.learning.t0_reflexes
                && self.verify_steps(spec, task).is_empty()
                && self.kind_rungs(spec, task).is_empty()
        })?;
        let file_exts: Vec<String> = task
            .files
            .iter()
            .filter_map(|f| {
                std::path::Path::new(f)
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| format!(".{ext}"))
            })
            .collect::<std::collections::HashSet<_>>()
            .into_iter()
            .collect();

        let observation = ReflexObservation {
            tool: None,
            args: None,
            context: Some(task.title.clone()),
            message_type: task.role.clone(),
            file_exts,
        };

        // A frozen run reads its reflexes and counts no hit (decision 2218).
        if self.learning_frozen() {
            reflex_store.peek_observation_with_id(&observation)
        } else {
            reflex_store.match_observation_with_id(&observation)
        }
    }

    /// Serve the admitted try with `reflex`'s cached output: its hold on the
    /// plan budget settles at no cost, and its attempt opens and settles
    /// `unverified`, which teaches the rule nothing; only the settled record
    /// credits or demotes the rule (`reflex_credit`).
    pub(super) async fn serve_by_reflex(
        &self,
        spec: &TaskExecutionSpec,
        ctx: &CellContext,
        admitted: Admitted<'_>,
        reflex: roko_learn::reflex_store::ReflexMatch,
    ) -> Result<Vec<Signal>> {
        let Admitted {
            task, reservation, ..
        } = admitted;
        let rule_id = reflex.rule_id;
        let cached_output = reflex.action.args.clone();
        tracing::info!(
            plan_id = %spec.plan_id,
            task_id = %task.id,
            %rule_id,
            "T0 reflex matched: skipping LLM dispatch, using cached output"
        );
        // Settle the budget reservation at zero cost (no LLM call).
        reservation.settle(0.0)?;
        // The rule serves this attempt, and only the attempt's settled
        // record credits or demotes it (`reflex_credit`). Unverified, it
        // teaches the rule nothing.
        let mut attempt = self.open_attempt(spec, &task, ctx);
        attempt.served_by_reflex(rule_id);
        let settlement = Settlement::verified(&Ok(TaskGateVerdict::Unverified));
        let settled = attempt.settle(settlement, "", None);
        self.publish_settlement(spec, &task, &settled).await;
        let output_signal = Signal::builder(Kind::AgentOutput)
            .body(Body::text(cached_output))
            .build();
        let mut outputs = vec![output_signal];
        TaskGateVerdict::Unverified.stamp(&mut outputs);
        Ok(outputs)
    }

    /// The checkout the try works in, and how long the try queued for it and
    /// took to prepare it (gap-6a319c): `entered` is when the try reached
    /// dispatch, after `slot_wait_ms` waiting for its agent slot.
    pub(super) async fn acquire_checkout(
        &self,
        spec: &TaskExecutionSpec,
        ctx: &CellContext,
        admitted: &Admitted<'_>,
        entered: Instant,
        slot_wait_ms: u64,
    ) -> Result<(TryCheckout<'_>, AttemptSetup)> {
        let task = &admitted.task;
        // ── Disk headroom (reg-7cf6f9) ───────────────────────────────────
        //
        // Reserve the space the attempt's worktree is expected to grow by,
        // waiting under disk pressure until running attempts end. The
        // reservation ends with this attempt.
        let disk = match &self.disk_admission {
            Some(admission) => Some(admission.admit().await),
            None => None,
        };

        let queue_ms = slot_wait_ms.saturating_add(elapsed_ms(entered));
        let acquiring = Instant::now();

        // ── Worktree isolation: acquire ─────────────────────────────────
        //
        // When a workspace provider is configured, acquire an isolated
        // worktree for this task attempt. The agent and verify steps will
        // run inside it instead of the shared repository root.
        let attempt_id = roko_graph::workspace::WorkspaceAttemptId {
            plan_id: spec.plan_id.clone(),
            task_id: task.id.clone(),
            // The task's checkout, not one attempt's: the provider's acquire
            // is idempotent, so every retry reuses it and resumes the work its
            // predecessor left, until the plan branch refuses that work (see
            // `worktree_generation`). The attempt itself is named by its key
            // (`open_attempt`).
            attempt: self.worktree_generation(&admitted.key),
        };
        // A scratch_dir task works in a copy of its data outside git, in
        // place of a worktree (9135).
        let scratch = match task.workspace_kind(&self.config) {
            roko_core::WorkspaceKind::ScratchDir => {
                Some(self.lease_scratch(task, ctx, attempt_id.attempt)?)
            }
            roko_core::WorkspaceKind::GitWorktree => None,
        };
        let provider = self
            .workspace_provider
            .as_ref()
            .filter(|_| scratch.is_none());
        let lease = if let Some(provider) = provider {
            // A task that depends on another starts from its accepted work:
            // its build trees come warm from that checkout (gap-b6b7a1).
            let seed = self.dependency_checkout(&spec.plan_id, task);
            let lease = provider
                .acquire_seeded(&attempt_id, seed.as_deref())
                .await
                .map_err(|e| RokoError::Agent {
                    backend: "worktree-isolation".to_string(),
                    message: format!("failed to acquire worktree for {attempt_id}: {e}"),
                })?;
            tracing::info!(
                plan_id = %spec.plan_id,
                task_id = %task.id,
                worktree = %lease.path.display(),
                "acquired isolated worktree for task"
            );
            Some(lease)
        } else {
            None
        };
        // Effective working directory: the scratch workspace or the worktree
        // when there is one, else the shared workdir.
        let workdir = match (&scratch, &lease) {
            (Some(scratch), _) => scratch.dir().to_path_buf(),
            (None, Some(lease)) => lease.path.clone(),
            (None, None) => self.workdir.clone(),
        };
        // gap-6a319c: the checkout's preparation and what made it warm.
        let setup = AttemptSetup {
            queue_ms: Some(queue_ms),
            workspace_ms: Some(elapsed_ms(acquiring)),
            workspace: lease
                .as_ref()
                .map(|lease| self.attempt_workspace(&lease.path)),
        };
        // A try that passed fewer verify steps than the task's best one left
        // its checkout to start from the best try's files (gap-fefdf5).
        if let Some(lease) = &lease {
            self.restore_best_try(spec, task, &lease.path).await;
        }
        // A git process killed mid-command (an earlier attempt's agent, a
        // crashed run) leaves `index.lock` behind, and every index-writing git
        // command here then fails: clear a stale one before the agent starts
        // (bug-109b5a). The shared checkout is the user's, whose own git may
        // hold the lock for minutes (a commit waiting on its editor), so a lock
        // there must be much older than in a roko-owned worktree.
        let stale_index_lock_after = if lease.is_some() {
            std::time::Duration::from_secs(roko_core::defaults::DEFAULT_STALE_LOCK_SECS)
        } else {
            std::time::Duration::from_mins(10)
        };
        crate::orchestrator::worktree::clear_stale_index_lock(&workdir, stale_index_lock_after);
        // Until this attempt ends, a sibling's failed verify step in the same
        // working tree may wait for it to settle. It starts editing once no
        // sibling runs a verify step that reads its files (gap-1920ba).
        let in_flight = self
            .in_flight
            .register_when_unread(
                &admitted.key.to_string(),
                &workdir,
                &task.files,
                std::time::Duration::from_secs(self.config.gates.sibling_settle_secs),
            )
            .await;
        Ok((
            TryCheckout {
                _in_flight: in_flight,
                workdir,
                lease,
                scratch,
                _disk: disk,
            },
            setup,
        ))
    }
}

/// What opening the try settled for its prompt
/// ([`GraphTaskDispatcher::open_try`]).
pub(super) struct Opened {
    express_active: bool,
    /// The try's turn cap so far: the tier's, cut for express tasks, raised
    /// after a turn-cap stop.
    max_turns: u32,
    /// The tier's cap, which a rung's try allowance is cut from.
    tier_turns: u32,
    /// The notes the last try left, as this try takes them.
    resume: ResumeNotes,
    routing_ctx: roko_learn::model_router::RoutingContext,
    prior_gate_feedback: Option<GateFeedback>,
    /// What the hold on the plan budget lets the try spend, until the try's
    /// allowance takes it.
    plan_allowance: Option<Arc<AttemptAllowance>>,
    /// The hold's budget, which routing sees.
    routing_budget_usd: f64,
}

impl TryRun<'_> {
    /// Settle the plan budget's hold on the try with `cost_usd`, the spend of
    /// its call; the hold settles once.
    fn settle_reservation(&mut self, cost_usd: f64) -> Result<()> {
        self.reservation
            .take()
            .map_or(Ok(()), |reservation| reservation.settle(cost_usd))
    }

    /// Close the try's dashboard row, if it is open.
    fn close_row(&mut self) {
        if let Some(row) = self.row.as_mut() {
            row.close();
        }
    }
}

impl GraphTaskDispatcher {
    /// Open the try's attempt: its turn cap, its routing context, and the
    /// attempt itself, opened before the prompt is assembled (S01 §4.2) so
    /// that a process that dies from here on leaves it abandoned, for a
    /// resume to settle with what its hold on the plan budget says it spent
    /// (bug-b7f6a8); then the tree the try starts from and the feedback the
    /// task's last try left.
    pub(super) async fn open_try<'a>(
        &self,
        spec: &'a TaskExecutionSpec,
        ctx: &'a CellContext,
        admitted: Admitted<'a>,
        checkout: TryCheckout<'a>,
        setup: AttemptSetup,
    ) -> (TryRun<'a>, AttemptContext, Opened) {
        let Admitted {
            task,
            reservation,
            plan_allowance,
            ..
        } = admitted;
        let role = task.role.as_deref().unwrap_or("implementer");

        // ── P3-AGT-2: Express mode check ────────────────────────────────
        //
        // When `conductor.express_mode = true` and the task tier is
        // "mechanical" or "trivial", bypass the full routing pipeline:
        //   - Route to `routing.fast_task_model` (cheapest available model).
        //   - Cap the agent turn limit at EXPRESS_MAX_TURNS (5).
        //   - Eval-generation is already skipped by the tier check above.
        // A CLI `--model` override (`cli_model_override`) takes precedence over
        // express routing so manual experiments are not silently replaced.
        let express_active = is_express_task(&self.config, &task);
        let mut max_turns = task_turn_limit_with(
            &self.config,
            Some(self.learned_tier_limits()),
            &task,
            express_active,
            self.turn_cap_mult(spec, &task, ctx),
        );
        // The tier's cap, which a rung's try allowance is cut from.
        let tier_turns = max_turns;
        // What the task's last try left this one to resume from, each note
        // taken where this try needs it and written into its prompt at once
        // ([`ResumeNotes`]).
        let mut resume = ResumeNotes::default();
        // The last attempt stopped at its turn cap with partial work on disk:
        // raise the cap and tell the agent to resume, never rerun the same cap.
        resume.turn_cap = self.take_turn_cap_retry(&spec.plan_id, &task.id);
        if let Some(previous) = resume.turn_cap {
            max_turns = max_turns.max(raised_turn_cap(previous.cap));
            tracing::info!(
                plan_id = %spec.plan_id,
                task_id = %task.id,
                previous_cap = previous.cap,
                max_turns,
                "previous attempt hit its turn cap; resuming with a raised cap"
            );
        }
        if express_active {
            tracing::info!(
                plan_id = %spec.plan_id,
                task_id = %task.id,
                tier = %task.tier,
                fast_model = %self.config.routing.fast_task_model,
                max_turns,
                "P3-AGT-2: express mode active — routing to fast model with reduced turn limit"
            );
        }

        // ── Routing context ──────────────────────────────────────────────
        let mut routing_ctx = build_routing_context(role, &task, &self.feedback.daimon_state);
        // Clone before the move into DispatchContext so emit_feedback can pass
        // the real dispatch-time context to the routing observation sink.
        // This ensures force_backend override outcomes are recorded with the
        // correct task category, complexity, and role rather than fallback defaults.
        let mut routing_ctx_for_feedback = routing_ctx.clone();

        // ── Gate retry context lookup ──────────────────────────────────
        //
        // If this task was previously dispatched and failed verification,
        // the gate_retry_context holds the structured errors. Injecting them
        // into the DispatchContext causes the prompt assembler to include a
        // "Previous attempt feedback" section with the actual
        // compile/test/clippy errors so the agent can fix them. The attempt
        // number counts every earlier dispatch, as the engine's retries do.
        //
        // The attempt opens before prompt assembly (S01 §4.2): if the process
        // dies from here on, the attempt keeps its key and counts as
        // abandoned, and a resume settles it with what its hold on the plan
        // budget says it spent (bug-b7f6a8).
        let mut attempt = self.open_attempt(spec, &task, ctx);
        reservation.bind_attempt(&attempt.key.attempt_key());
        attempt.record_setup(setup);
        // The tree the task starts from, before its agent runs, for the
        // pre-verify screen's diff (`red_flags`).
        self.record_diff_base(
            &attempt.key.attempt_key(),
            &checkout.workdir,
            checkout
                .lease
                .as_ref()
                .map(|lease| lease.base_revision.as_str()),
        )
        .await;
        let retry_feedback::NextAttempt {
            attempt: attempt_number,
            feedback: prior_gate_feedback,
        } = self.next_retry_attempt(&spec.plan_id, &task.id);

        if prior_gate_feedback.is_some() {
            tracing::info!(
                plan_id = %spec.plan_id,
                task_id = %task.id,
                attempt = attempt_number,
                has_gate_feedback = prior_gate_feedback.is_some(),
                "graph dispatch: injecting gate feedback from previous attempt"
            );
        }

        // gap-b62e95: the router and its observations know a retry from a
        // first attempt.
        routing_context::mark_attempt(&mut routing_ctx, &task, attempt_number);
        routing_context::mark_attempt(&mut routing_ctx_for_feedback, &task, attempt_number);

        let opened = Opened {
            express_active,
            max_turns,
            tier_turns,
            resume,
            routing_ctx,
            prior_gate_feedback,
            plan_allowance,
            routing_budget_usd: reservation.routing_budget_usd(),
        };
        let run = TryRun {
            spec,
            ctx,
            task,
            checkout,
            reservation: Some(reservation),
            attempt_number,
            routing_ctx: Some(routing_ctx_for_feedback),
            model_requested: String::new(),
            row: None,
        };
        (run, attempt, opened)
    }

    /// Prepare the try's call: route it and assemble its prompt
    /// ([`Self::plan_try`], whose failure fails the try before its agent
    /// runs), then its timeout and its rung's bounds ([`Self::try_bounds`]),
    /// the notes the last try left ([`ResumeNotes`]), and the request its
    /// agent runs ([`Self::agent_request`]). Returns the request beside what
    /// the rest of the try reads.
    pub(super) async fn prepare_try(
        &self,
        run: &mut TryRun<'_>,
        attempt: &mut AttemptContext,
        opened: Opened,
        input: &[Signal],
    ) -> Result<(Prepared, AgentDispatchRequest)> {
        let Opened {
            express_active,
            max_turns,
            tier_turns,
            mut resume,
            routing_ctx,
            prior_gate_feedback,
            plan_allowance,
            routing_budget_usd,
        } = opened;
        // Durable, attempt-scoped prompt treatments from the root workspace's
        // experiment store; settled with the attempt's outcome in
        // `emit_feedback`.
        let prompt_experiment = self
            .feedback
            .experiment_store_path
            .as_deref()
            .and_then(|store| prompt_experiment::context(store, &attempt.key));
        let ladder_step = self.ladder_step(run.spec, &run.task);
        let dispatch_ctx = self.dispatch_context(
            run,
            attempt,
            DispatchInputs {
                express_active,
                routing_ctx,
                prior_gate_feedback,
                routing_budget_usd,
                prompt_experiment: prompt_experiment.clone(),
                ladder_step,
                input,
            },
        );
        let dispatch_plan = self.plan_try(run, attempt, dispatch_ctx)?;
        run.model_requested.clone_from(&dispatch_plan.model.slug);
        attempt.prompt_assembled();
        self.record_attempt_ladder(attempt, run.spec, &run.task, &dispatch_plan, ladder_step);
        let spec = run.spec;
        let timeout_ms = self.try_timeout(run, &mut resume);
        let (max_turns, rung_allowance, route) = self.try_bounds(
            run,
            attempt,
            &dispatch_plan,
            ladder_step,
            max_turns,
            tier_turns,
            timeout_ms,
        );
        let above = route
            .as_ref()
            .map(|route| route.above.as_slice())
            .unwrap_or_default();
        let allowance = TryAllowance::new(plan_allowance, rung_allowance.as_ref(), above);
        self.record_planned_attempt(attempt, &run.task, &dispatch_plan);

        let mut prompt = dispatch_plan.prompt.user_prompt.clone();
        resume.stop = self.take_resume_stop(&spec.plan_id, &run.task.id);
        prompt.push_str(&resume.prompt_sections(max_turns, timeout_ms));
        // SC4: a hidden-suite canary in the composed prompt is a leak (7130).
        if let Some(audit) = self.attempts.audit() {
            audit.scan_prompt(&dispatch_plan.prompt.system_prompt, &prompt);
        }
        self.log_prompts(
            spec,
            &run.task.id,
            &dispatch_plan.prompt.system_prompt,
            &prompt,
        );
        // bug-cbbaa8: an implementer that hands back with its checks failing
        // goes back to them within the try.
        let send_back = self.send_back(&run.task);
        let request = self.agent_request(
            run,
            attempt,
            &dispatch_plan,
            prompt,
            max_turns,
            timeout_ms,
            allowance.as_ref(),
            send_back.as_ref(),
        );

        // Bind the prompt treatments to the exact final prompt before launch;
        // an attempt that ends before `emit_feedback` abandons them on drop.
        let treatments = prompt_experiment::LaunchedTreatments::bind(
            prompt_experiment,
            &dispatch_plan.prompt.diagnostics.experiment_assignments,
            &request.system_prompt,
            &request.prompt,
        )
        .await;
        let prepared = Prepared {
            dispatch_plan,
            max_turns,
            timeout_ms,
            rung_allowance,
            route,
            allowance,
            send_back,
            _treatments: treatments,
        };
        Ok((prepared, request))
    }

    /// The try's timeout: its tier's, unless the task's last try ran out of
    /// time with partial work on disk, which this try resumes with half again
    /// as long (bounded), never rerunning the budget that already ran out.
    /// The note it takes goes into `resume`.
    fn try_timeout(&self, run: &TryRun<'_>, resume: &mut ResumeNotes) -> u64 {
        let spec = run.spec;
        let base_timeout_ms =
            base_attempt_timeout_ms_with(&self.config, Some(self.learned_tier_limits()), spec);
        resume.timeout_ms = self.take_timeout_retry(&spec.plan_id, &run.task.id);
        resume.timeout_ms.map_or(base_timeout_ms, |previous_ms| {
            let raised = raised_attempt_timeout_ms(previous_ms, base_timeout_ms);
            tracing::info!(
                plan_id = %spec.plan_id,
                task_id = %run.task.id,
                previous_timeout_ms = previous_ms,
                timeout_ms = raised,
                "previous attempt timed out; resuming with an escalated timeout"
            );
            raised
        })
    }

    /// What the try's routing and prompt assembly read: what opening the try
    /// settled (`inputs`), its role and checkout, the model a pin forces,
    /// the workspace's map and context (computed once per run), its error
    /// patterns, the other running plans, and its plan's sources.
    fn dispatch_context(
        &self,
        run: &TryRun<'_>,
        attempt: &AttemptContext,
        inputs: DispatchInputs<'_>,
    ) -> DispatchContext {
        let DispatchInputs {
            express_active,
            routing_ctx,
            prior_gate_feedback,
            routing_budget_usd,
            prompt_experiment,
            ladder_step,
            input,
        } = inputs;
        let spec = run.spec;
        let task = &run.task;
        let role = task.role.as_deref().unwrap_or("implementer");
        let (cached_workspace_map, cached_workspace_context) =
            self.static_prompt_cache.get_or_init(|| {
                let ws_map =
                    crate::dispatch::prompt_builder::generate_workspace_map_pub(&self.workdir);
                let ws_ctx =
                    crate::dispatch::prompt_builder::generate_workspace_context_pub(&self.workdir);
                tracing::debug!(
                    ws_map_bytes = ws_map.len(),
                    ws_ctx_bytes = ws_ctx.len(),
                    "static_prompt_cache: computed once for this run"
                );
                (ws_map, ws_ctx)
            });
        // Express mode sets force_backend to the fast model unless the operator
        // has already supplied a --model override (cli_model_override takes
        // priority so manual experiments are not silently replaced).
        let express_force_backend = if express_active && self.cli_model_override.is_none() {
            Some(self.config.routing.fast_task_model.clone())
        } else {
            None
        };
        // M1's B4 (8125): the attempt's θ sets how many error patterns its
        // prompt shows.
        let error_patterns = self.task_error_patterns(spec, task, attempt.harness_params());
        DispatchContext {
            plan_id: spec.plan_id.clone(),
            role: role.to_string(),
            workdir: run.checkout.workdir.clone(),
            // Task-authored model_hint flows through to RoutingInputs where it
            // beats the cascade router but loses to force_backend.  When the
            // task has no hint we leave this None so the cascade router can
            // make its own decision rather than short-circuiting to the config
            // default.
            model_hint: task.model_hint.clone(),
            force_backend: self.cli_model_override.clone().or(express_force_backend),
            budget_remaining_usd: effective_routing_budget(
                run.ctx.budget_remaining,
                routing_budget_usd,
            ),
            attempt: run.attempt_number,
            ladder_step,
            prompt_experiment,
            gate_feedback: prior_gate_feedback,
            routing_context: Some(routing_ctx),
            dependency_outputs: upstream_outputs(input),
            error_patterns,
            cached_workspace_map: cached_workspace_map.clone(),
            cached_workspace_context: cached_workspace_context.clone(),
            concurrent_plans: self.concurrent_plans(&spec.plan_id),
            warm_build_trees: run
                .checkout
                .lease
                .as_ref()
                .map(|lease| self.checkout_build_trees(&lease.path))
                .unwrap_or_default(),
            attempt_key: Some(attempt.key.clone()),
            arm_set: attempt.arm_set(),
            knowledge_section: attempt.knowledge_section(),
            self_model_rung: None,
            skip_enrichment: self.plan_skips_enrichment(spec),
            source_documents: self.plan_sources(spec),
        }
    }

    /// Route the try and assemble its prompt: the self-model forecasts it
    /// first, and M1's θ may raise its start rung. Fails when no prompt can
    /// be planned for it ([`Self::plan_dispatch`]).
    fn plan_try(
        &self,
        run: &TryRun<'_>,
        attempt: &AttemptContext,
        mut dispatch_ctx: DispatchContext,
    ) -> Result<crate::dispatch::RunnerDispatchPlan> {
        let spec = run.spec;
        let task = &run.task;
        // M3: the self-model forecasts the attempt before it is routed (6128),
        // and in active mode proposes its start rung (6130).
        dispatch_ctx.self_model_rung = self.forecast_attempt(spec, task, &dispatch_ctx, attempt);
        // M1's B1 (8124): the attempt's θ may raise the task's start rung.
        let routed_task = self.routed_task(task, attempt);
        self.plan_dispatch(spec, &routed_task, &mut dispatch_ctx)
    }

    /// The try's bounds on the rung `dispatch_plan` routed it to, `step`
    /// rungs above its start rung: its turns, cut from `max_turns` to the
    /// rung's allowance; the allowance itself; and where the ladder routed
    /// it, with what it may use on each rung above.
    #[allow(clippy::too_many_arguments)]
    fn try_bounds(
        &self,
        run: &TryRun<'_>,
        attempt: &AttemptContext,
        dispatch_plan: &crate::dispatch::RunnerDispatchPlan,
        step: u32,
        mut max_turns: u32,
        tier_turns: u32,
        timeout_ms: u64,
    ) -> (u32, Option<RungAllowance>, Option<LadderRoute>) {
        let spec = run.spec;
        let task = &run.task;
        // A try on a rung the task can still climb from is bounded: it gets
        // the rung's turns, however many a turn-cap stop raised the cap to,
        // may spend no more than the rung's allowance (gap-3e770b), and may
        // run for a share of the attempt's time (bug-f0007b).
        let turn_cap = max_turns;
        let rung_allowance = self.rung_allowance(
            task,
            attempt,
            dispatch_plan,
            step,
            tier_turns,
            timeout_ms / 1_000,
        );
        if let Some(allowance) = &rung_allowance {
            if let Some(turns) = allowance.turns {
                max_turns = max_turns.min(turns);
            }
            tracing::info!(
                plan_id = %spec.plan_id,
                task_id = %task.id,
                rung = %allowance.rung,
                max_turns,
                max_usd = ?allowance.usd,
                max_secs = ?allowance.secs,
                "the try on this rung is bounded; a try that uses its allowance up fails on the \
                 rung"
            );
        }
        // Where the ladder routed the try, and what it may use on each rung
        // above: a substitute failover moves it to there runs under that
        // rung's bounds (bug-62ae1e).
        let route = failover::LadderRoute::of(task, dispatch_plan, step).map(|route| {
            let above = self.bounds_above(
                task,
                attempt,
                &route,
                turn_cap,
                tier_turns,
                timeout_ms / 1_000,
            );
            route.with_above(above)
        });
        (max_turns, rung_allowance, route)
    }

    /// The request the try's agent runs: `prompt` under the system prompt
    /// `dispatch_plan` assembled, in the try's checkout, within `max_turns`
    /// and `timeout_ms`, metering its calls by `allowance` and handing off
    /// through `send_back`; FAST bounds it further.
    #[allow(clippy::too_many_arguments)]
    fn agent_request(
        &self,
        run: &TryRun<'_>,
        attempt: &AttemptContext,
        dispatch_plan: &crate::dispatch::RunnerDispatchPlan,
        prompt: String,
        max_turns: u32,
        timeout_ms: u64,
        allowance: Option<&Arc<TryAllowance>>,
        send_back: Option<&Arc<SendBack>>,
    ) -> AgentDispatchRequest {
        let spec = run.spec;
        let task = &run.task;
        let role = task.role.as_deref().unwrap_or("implementer");
        let mut request = AgentDispatchRequest {
            model_key: self.dispatch_model_key(dispatch_plan, task),
            prompt,
            system_prompt: dispatch_plan.prompt.system_prompt.clone(),
            workdir: run.checkout.workdir.clone(),
            // Immune state (tool controls, evidence, the quarantine vault)
            // belongs to the workspace, not the attempt checkout, so it
            // survives checkout cleanup and the safety routes see it.
            immune_root: Some(self.workdir.clone()),
            // One id per attempt: an isolation the boundary records for this
            // attempt cannot deny the next one (decision 1107). The dashboard
            // row stays on plan/task (`pre_dispatch_agent_id`).
            agent_id: attempt_agent_id(
                &attempt.key,
                &spec.plan_id,
                run.ctx.cell_id.as_deref().unwrap_or(&task.id),
            ),
            command: None,
            timeout_ms: Some(timeout_ms),
            mcp_config: self.config.agent.mcp_config.clone(),
            env: Vec::new(),
            extra_args: Vec::new(),
            effort: Some(self.config.agent.default_effort.clone()),
            tools: None,
            agent_contract: Some(self.task_contract(role, spec, task)),
            bare_mode: self.config.agent.bare_mode,
            dangerously_skip_permissions: self.dangerously_skip_permissions,
            // Tier turn cap from `[pipeline.<tier>] max_turns`, lowered to
            // EXPRESS_MAX_TURNS for express tasks, raised after a turn-cap
            // stop, and cut to the rung's try allowance. Never unbounded.
            max_turns: Some(max_turns),
            live_output: None,
            attempt_key: Some(attempt.key.attempt_key()),
            knowledge_ids: decision_log::included_knowledge_ids(dispatch_plan),
            allowance: self.metered_calls(
                allowance
                    .cloned()
                    .map(|allowance| -> Arc<dyn crate::dispatch::CallAllowance> { allowance }),
                &spec.plan_id,
                &task.id,
                attempt.key.attempt,
            ),
            hand_off: send_back
                .cloned()
                .map(|check| -> Arc<dyn roko_agent::tool_loop::HandOffCheck> { check }),
        };
        // FAST lane: fewer turns, a shorter attempt, a patch-only prompt.
        self.fast_bound(&mut request);
        request
    }

    /// Open the try's dashboard row before its call (T04): publishing
    /// `agent_spawned` now shows the agent as active before the (potentially
    /// multi-minute) provider call starts; `forward_dispatch_events_to_tui`
    /// does not publish it.
    fn open_row(&self, run: &mut TryRun<'_>, agent_id: &str, attempt: u32, model_key: &str) {
        let Some(tui) = &self.tui_bridge else {
            return;
        };
        // The slug and provider the planned model key resolves to, as
        // dispatch resolves them (`glm-4.7` on `zai`, a Claude model on
        // the direct API on `anthropic`) and as a failover row names them
        // (backlog 1128), not the backend family's label, which named
        // every OpenAI-compatible model `codex_cli` and every Claude model
        // `claude_cli` (bug-2e5429); a model that does not resolve keeps
        // that label (backlog 1127).
        let planned = crate::dispatch::ProviderDispatchResolver::new(Arc::clone(&self.config))
            .resolve(model_key);
        tui.agent_spawned(
            agent_id,
            &run.spec.plan_id,
            &run.task.id,
            attempt,
            run.task.role.as_deref().unwrap_or("implementer"),
            &planned.model_slug,
            &planned.provider_id,
        );
        run.row = Some(AgentRow {
            tui: tui.clone(),
            agent_id: agent_id.to_string(),
            plan_id: run.spec.plan_id.clone(),
            task_id: run.task.id.clone(),
            attempt,
            open: true,
        });
    }

    /// Run the try's agent: open its dashboard row ([`Self::open_row`]),
    /// then run the call under the stall watchdog and the run's conductor,
    /// failing over between providers, and note what it changed in the
    /// person's checkout. Returns the task's checks left for the agent beside
    /// the call, for the try to keep until it is judged.
    pub(super) async fn call_agent(
        &self,
        run: &mut TryRun<'_>,
        attempt: &mut AttemptContext,
        prepared: &Prepared,
        mut request: AgentDispatchRequest,
    ) -> (CallRan, LeftChecks) {
        // Every attempt of a task keeps the task's agent id; its events say
        // which attempt they are by the attempt key's ordinal (bug-369c21).
        let pre_dispatch_agent_id = format!(
            "{}/{}",
            run.spec.plan_id,
            run.ctx.cell_id.as_deref().unwrap_or(&run.task.id)
        );
        let attempt_ordinal = attempt.key.attempt;
        self.open_row(
            run,
            &pre_dispatch_agent_id,
            attempt_ordinal,
            &request.model_key,
        );
        let spec = run.spec;
        let ctx = run.ctx;
        let task = &run.task;

        // ── Live output tap, stall watchdog and conductor ──────────────
        //
        // The agent's live output feeds the TUI, when a bridge and a
        // live-output setting are configured, the attempt's stall watchdog
        // (`[conductor] silence_timeout_secs`, `task_stall_secs`) and the
        // run's conductor. `forward_dispatch_events_to_tui` still publishes
        // the screened transcript after `run_bridge_with_failover` returns
        // (§4).
        let watched_key = attempt.key.attempt_key();
        let watched = WatchedAttempt {
            agent_id: &pre_dispatch_agent_id,
            plan_id: &spec.plan_id,
            task_id: &task.id,
            attempt_key: &watched_key,
            attempt: attempt_ordinal,
            stop: ctx.cancel_flag.as_deref(),
        };
        let stall_watch = self.stall_watch();
        // The attempt's progress, and so the usage its call streams, is
        // tracked even with both stall thresholds off: a call that is stopped
        // or cancelled then settles what it streamed (bug-3a3b0f).
        let progress = stall_watch
            .as_ref()
            .map_or_else(AttemptProgress::default, StallWatch::progress);
        let supervised = self.supervise_attempt(&watched);
        request.live_output = self.live_output_tap(
            &watched,
            Some(progress.clone()),
            supervised.as_ref().map(SupervisedAttempt::feed),
            Some(attempt.live_tool_calls()),
        );

        // gap-770cb5: the agent can run its task's checks mid-try. They stay
        // until the try is judged, which reads their runs (gap-56f761).
        let left_checks = self.leave_task_checks(task, &attempt.key.attempt_key());
        // reg-d2deba: the person's checkout over the try, when it runs in a
        // checkout of its own.
        let try_watch = self.watch_checkout(spec, &run.checkout.workdir).await;
        attempt.dispatch_started();
        attempt.record_effort(request.effort.clone());
        let started_at = Instant::now();
        // The planned model is a preference: an unusable or out-of-usage
        // provider fails over; `dispatch.target` names the model that ran.
        // While it runs, heartbeats keep the TUI's elapsed-time counter live.
        // The stall watchdog cancels an attempt that goes silent and the
        // conductor one it restarts; either then fails and retries under
        // `max_retries`, settled as what ended it (bug-4c553b).
        let watched_result = self
            .run_watched(
                self.run_bridge_with_failover(
                    spec,
                    &task.id,
                    attempt.key.attempt_key(),
                    request,
                    Some(&progress),
                    prepared.route.as_ref(),
                    prepared.allowance.as_deref(),
                    Some(failover::DashboardRow {
                        agent_id: &pre_dispatch_agent_id,
                        role: task.role.as_deref().unwrap_or("implementer"),
                        attempt: attempt_ordinal,
                    }),
                    attempt.harness_params(),
                ),
                &progress,
                stall_watch,
                supervised.as_ref(),
                &watched,
                prepared.allowance.as_deref(),
            )
            .await;
        let ended_by = watched_result.as_ref().err().cloned();
        let result = watched_result.unwrap_or_else(|interrupted| Err(interrupted.error(&watched)));
        attempt.dispatch_ended();
        // The calls a provider refused before the one that ran cost what
        // they used, which the verdict counts beside it (bug-8bcd98).
        attempt.record_refused_spend(progress.refused_usd());
        // What the try changed in the person's checkout, its own checks
        // included, said now: the try may end before its gate (reg-d2deba).
        let (try_written, try_findings) = self
            .try_checkout_written(
                spec,
                task,
                run.attempt_number,
                &attempt.key.attempt_key(),
                &run.checkout.workdir,
                try_watch,
            )
            .await;
        attempt.record_checkout_findings(try_findings);
        if let Some(continues) = prepared
            .send_back
            .as_ref()
            .and_then(|check| check.continues())
        {
            attempt.record_continues(continues);
        }
        if let Some(supervised) = supervised {
            supervised.end(matches!(&result, Ok((dispatch, _)) if dispatch.result.success));
        }
        let called = CallRan {
            result,
            ended_by,
            progress,
            started_at,
            try_written,
        };
        (called, left_checks)
    }

    /// Where the agent's call ended. A call that ended without a result ends
    /// the try ([`Self::end_failed_call`]), unless the watchdog stopped it at
    /// a bound the task's checks judge: then the try goes on with what the
    /// call streamed, as with a call that returned a result.
    async fn call_end(
        &self,
        run: &mut TryRun<'_>,
        attempt: AttemptContext,
        prepared: &Prepared,
        called: CallRan,
    ) -> Result<(AttemptContext, Returned)> {
        let spec = run.spec;
        let CallRan {
            result,
            ended_by,
            progress,
            started_at,
            try_written,
        } = called;
        // A try that ended at a bound (its rung's turns, spend or time, or
        // the plan's budget) is judged by the task's checks on the work it
        // left when they can judge it ([`TryBound::judged_by_checks`],
        // gap-2c9412, bug-3e04a6). The watchdog says when it stopped the call
        // at a bound; the call's end says so otherwise (`call_bound`, in
        // [`Self::judged_bound`]). A stopping run still ends a try unchecked.
        let has_checks = !self.verify_steps(spec, &run.task).is_empty();
        let interrupted_at_bound = match &result {
            Err(error) => self.interrupted_at_bound(
                &spec.plan_id,
                &run.task.id,
                error,
                ended_by.as_ref(),
                has_checks,
                &progress,
                u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX),
            ),
            Ok(_) => None,
        };
        let ((dispatch, failover), bounded) = match (result, interrupted_at_bound) {
            (_, Some((dispatched, bound))) => (dispatched, Some(bound)),
            (Ok(dispatched), None) => (dispatched, None),
            (Err(error), None) => {
                return Err(self
                    .end_failed_call(
                        run,
                        attempt,
                        prepared,
                        error,
                        ended_by.as_ref(),
                        &progress,
                        started_at,
                    )
                    .await);
            }
        };
        let returned = Returned {
            dispatch,
            failover,
            bounded,
            has_checks,
            started_at,
            try_written,
        };
        Ok((attempt, returned))
    }

    /// Account the agent's call and decide whether the try goes on to its
    /// checks. A call that ended without a result, or that its provider ran
    /// unsuccessfully and no bound the task's checks judge explains, ends the
    /// try here; otherwise the call's spend is recorded and the plan budget's
    /// hold settled before the dashboard gets the transcript and the row
    /// closes, and the try goes on with the call's result.
    pub(super) async fn account_call(
        &self,
        run: &mut TryRun<'_>,
        attempt: AttemptContext,
        prepared: &Prepared,
        called: CallRan,
    ) -> Result<(AttemptContext, CallResult)> {
        let spec = run.spec;
        let (mut attempt, returned) = self.call_end(run, attempt, prepared, called).await?;
        let Returned {
            mut dispatch,
            failover,
            bounded,
            has_checks,
            started_at,
            try_written,
        } = returned;
        // A substitute failover moved up the ladder ran under its own rung's
        // bounds (bug-62ae1e).
        let (rung_allowance, max_turns) = match prepared
            .route
            .as_ref()
            .and_then(|route| route.substitute_bounds(&failover))
        {
            Some(bounds) => (bounds.allowance.clone(), bounds.max_turns),
            None => (prepared.rung_allowance.clone(), prepared.max_turns),
        };
        // The attempt's records name the planned model beside the one that
        // ran (bug-35379d).
        attempt.record_failover(failover);
        // A reply roko stopped while it only reasoned says so (gap-f3f950).
        self.publish_reasoning_cuts(&spec.plan_id, &run.task.id, attempt.key.attempt, &dispatch);
        let wall_duration = started_at.elapsed();
        // The model the provider reported serving (bug-31438d). A
        // substitution is priced by the model that served, and fails a
        // `--model` pin once the call is accounted and recorded.
        let pinned_model_substituted = self.check_served_model(spec, &run.task.id, &mut dispatch);

        // Account for every completed provider call, including unsuccessful
        // results: callers may still have incurred the reported cost.
        self.record_dispatch_spend(&spec.plan_id, &run.task.id, &dispatch);
        if let Err(error) = run.settle_reservation(f64::from(dispatch.result.usage.cost_usd)) {
            // The call ran, but the plan budget could not settle its spend,
            // so the attempt ends here: its dashboard row says why and
            // closes, as every other end of an attempt closes it
            // (bug-f03b0d).
            if let Some(row) = &run.row {
                row.say(&format!(
                    "the plan budget could not settle this call: {error}"
                ));
            }
            let end = TryEnd::Settled {
                settlement: Settlement::harness_failure(&error),
                dispatch: Some(&dispatch),
            };
            self.end_failed(run, attempt, end).await;
            return Err(error);
        }
        // The plan's budget alerts this call's spend crossed (backlog 2116).
        self.announce_budget_alerts(&spec.plan_id);

        // ── TUI streaming output ─────────────────────────────────────────
        //
        // Forward provider dispatch events (text deltas, tool calls, tool
        // outputs) to the TUI bridge so the dashboard shows what the agent
        // produced, then close the agent's row. This runs for both
        // successful and failed dispatches.
        self.forward_dispatch_events_to_tui(
            spec,
            &run.task,
            &dispatch,
            run.ctx,
            attempt.key.attempt,
        );
        run.close_row();

        if let Some(error) = pinned_model_substituted {
            let end = TryEnd::Call {
                settlement: Settlement::provider_failure_of(
                    &FailedCall::of_message(error.to_string()),
                    first_token_seen(&dispatch),
                ),
                dispatch: &dispatch,
                wall_duration,
                dispatch_plan: &prepared.dispatch_plan,
                bound: None,
            };
            self.end_failed(run, attempt, end).await;
            return Err(error);
        }

        // An unsuccessful call is classified once, here (find-b8bbec): the
        // bound it ended at, its verdict, its next try's note and its error
        // all read the one class.
        let failed = (!dispatch.result.success).then(|| FailedCall::of_result(&dispatch));
        let (bounded, call_bound) = self.judged_bound(
            run,
            prepared,
            &dispatch,
            failed.as_ref(),
            bounded,
            has_checks,
            rung_allowance.as_ref(),
            max_turns,
        );
        if let Some(failed) = failed
            && bounded.is_none()
        {
            return Err(self
                .end_unsuccessful_call(
                    run,
                    attempt,
                    prepared,
                    dispatch,
                    failed,
                    call_bound,
                    max_turns,
                    wall_duration,
                )
                .await);
        }
        let call = CallResult {
            dispatch,
            bounded,
            wall_duration,
            try_written,
        };
        Ok((attempt, call))
    }

    /// The bound the task's checks judge the try at (`bounded`, the one the
    /// watchdog stopped the call at, if any) and, for an unsuccessful call
    /// (`failed`) the watchdog did not stop at one, the bound the call ended
    /// at: the plan's budget, the rung's spend or time, or the rung's turns
    /// (`rung_allowance` and `max_turns`, the ones the call ran under).
    #[allow(clippy::too_many_arguments)]
    fn judged_bound(
        &self,
        run: &TryRun<'_>,
        prepared: &Prepared,
        dispatch: &AgentResultDispatch,
        failed: Option<&FailedCall>,
        mut bounded: Option<TryBound>,
        has_checks: bool,
        rung_allowance: Option<&RungAllowance>,
        max_turns: u32,
    ) -> (Option<TryBound>, Option<TryBound>) {
        let spec = run.spec;
        let call_bound = match failed {
            Some(failed) if bounded.is_none() => self.call_bound(
                &spec.plan_id,
                &run.task.id,
                dispatch,
                failed,
                prepared.allowance.as_deref(),
                rung_allowance,
                max_turns,
            ),
            _ => None,
        };
        if let Some(bound) = &call_bound
            && bound.judged_by_checks(has_checks)
        {
            bounded = Some(bound.clone());
        }
        if let Some(stop) = &bounded {
            tracing::info!(
                plan_id = %spec.plan_id,
                task_id = %run.task.id,
                bound = %stop.describe(),
                "the try ended at its bound; the task's checks judge the work it left"
            );
        }
        (bounded, call_bound)
    }

    /// End a try whose call ended without a provider result (the agent
    /// failed, or the watchdog, the conductor, an operator or a bound
    /// stopped it): keep a bound's note for the next try, call it a
    /// cancellation once the run began to stop (bug-28b604), and settle it
    /// at once, with the usage the call streamed when there was some.
    /// Returns the error the try fails with.
    #[allow(clippy::too_many_arguments)]
    async fn end_failed_call(
        &self,
        run: &mut TryRun<'_>,
        mut attempt: AttemptContext,
        prepared: &Prepared,
        error: RokoError,
        ended_by: Option<&watchdog::AttemptInterrupted>,
        progress: &AttemptProgress,
        started_at: Instant,
    ) -> RokoError {
        let spec = run.spec;
        // An agent that runs its own loop and spent its rung's allowance, or
        // a try that ran its rung's time, resumes its work on its next try
        // (gap-3e770b, bug-f0007b).
        if let Some(bound) = ended_by
            .and_then(watchdog::AttemptInterrupted::bound)
            .filter(|bound| bound.budget_reason().is_none())
        {
            self.keep_bounded_stop(&spec.plan_id, &run.task.id, bound);
        }
        // A call that failed once the run began to stop, such as an agent
        // that exited on the run's own SIGTERM, is a cancellation
        // (bug-28b604).
        let error = match error {
            RokoError::Cancelled(_) => error,
            error => self
                .stopped_call(&spec.plan_id, &run.task.id, &error.to_string())
                .unwrap_or(error),
        };
        // A call the stall watchdog, the conductor, a stopping plan run or
        // the plan budget cancelled is accounted like any failed call, with
        // the usage it streamed (bug-aa2044, bug-2b1ddc, gap-ca1c92).
        if let Some(interrupted) = progress.interrupted_call() {
            let wall_duration = started_at.elapsed();
            let (dispatch, failover) = interrupted.into_dispatch(
                &error.to_string(),
                u64::try_from(wall_duration.as_millis()).unwrap_or(u64::MAX),
                self.pricing_snapshot().as_deref(),
            );
            let cost_usd = f64::from(dispatch.result.usage.cost_usd);
            self.record_dispatch_spend(&spec.plan_id, &run.task.id, &dispatch);
            if let Err(budget_error) = run.settle_reservation(cost_usd) {
                tracing::warn!(
                    plan_id = %spec.plan_id,
                    task_id = %run.task.id,
                    %budget_error,
                    "could not settle a cancelled call's spend"
                );
            }
            attempt.record_failover(failover);
            let end = TryEnd::Call {
                settlement: watchdog::failed_call_settlement(ended_by, &error, Some(progress)),
                dispatch: &dispatch,
                wall_duration,
                dispatch_plan: &prepared.dispatch_plan,
                bound: None,
            };
            self.end_failed(run, attempt, end).await;
            return error;
        }
        // No provider result reached the sinks that predate S01, so they
        // still see nothing; the attempt's verdict is recorded.
        let end = TryEnd::Settled {
            settlement: watchdog::failed_call_settlement(ended_by, &error, Some(progress)),
            dispatch: None,
        };
        self.end_failed(run, attempt, end).await;
        error
    }

    /// End a try whose provider call returned unsuccessfully, as `failed`
    /// says, and that no bound the task's checks judge explains: settle it
    /// at once (a successful call settles after its checks), then leave the
    /// next try what the failure's class says (a raised turn cap, more time,
    /// a shorter reply) and return the error it fails with, which says
    /// whether the engine retries it.
    #[allow(clippy::too_many_arguments)]
    async fn end_unsuccessful_call(
        &self,
        run: &mut TryRun<'_>,
        attempt: AttemptContext,
        prepared: &Prepared,
        dispatch: AgentResultDispatch,
        failed: FailedCall,
        call_bound: Option<TryBound>,
        max_turns: u32,
        wall_duration: std::time::Duration,
    ) -> RokoError {
        let spec = run.spec;
        // An agent that exited on its run's SIGTERM was cancelled, not a
        // failed provider (bug-28b604).
        let stopped = self.stopped_call(&spec.plan_id, &run.task.id, &failed.message);
        // A bound the task's checks do not judge: its plan budget stopped
        // an agent before a model call the budget could not pay for
        // (bug-4fabd0), or the agent stopped itself at the spend limit the
        // attempt gave it (gap-e14344), and the task has no checks. The
        // harness stopped it, and no retry can pay for that call either.
        // (A rung's bound is always judged, a turn bound included.)
        let unjudged = call_bound.filter(|bound| !matches!(bound, TryBound::Turns(_)));
        // A failed provider call is settled now; a successful one is
        // settled after its verify steps so learning sees the verified
        // outcome.
        let settlement = match (&stopped, &unjudged) {
            (Some(cancelled), _) => Settlement::provider_call_error(cancelled),
            (None, Some(bound)) => Settlement::bounded(bound),
            (None, None) => Settlement::provider_failure_of(&failed, first_token_seen(&dispatch)),
        };
        let end = TryEnd::Call {
            settlement,
            dispatch: &dispatch,
            wall_duration,
            dispatch_plan: &prepared.dispatch_plan,
            bound: None,
        };
        self.end_failed(run, attempt, end).await;
        if let Some(cancelled) = stopped {
            return cancelled;
        }
        let task_id = &run.task.id;
        if let Some(bound) = unjudged {
            if let Some(reason) = bound.budget_reason() {
                tracing::warn!(
                    plan_id = %spec.plan_id,
                    %task_id,
                    %reason,
                    "the plan budget stopped the attempt before a model call; its work stays \
                     in its checkout"
                );
            } else {
                tracing::info!(
                    plan_id = %spec.plan_id,
                    %task_id,
                    bound = %bound.describe(),
                    "the try used up its rung's allowance; it failed on the rung, and its \
                     work stays in its checkout"
                );
                self.keep_bounded_stop(&spec.plan_id, task_id, &bound);
            }
            return bound.error(&dispatch.target.provider_id);
        }

        // A billing refusal is logged so operators see the root cause. The
        // in-memory health registry has already been updated by the
        // dispatch layer (`dispatch::provider`), which marks the provider as
        // Open-circuit with a 24-hour cooldown, so the next retry will route
        // to a different provider through the cascade router.
        if failed.failure == CallFailure::Billing {
            tracing::warn!(
                plan_id = %spec.plan_id,
                %task_id,
                provider = %dispatch.target.provider_id,
                "provider {} returned billing error: {}. \
                 Marking as unavailable for this run.",
                dispatch.target.provider_id,
                failed.message
            );
        }
        // The next try resumes as the class says: a raised turn cap, more
        // time, or a note to write less per turn (bug-f6b99f).
        self.keep_resume_notes(
            &spec.plan_id,
            task_id,
            failed.failure.resume_notes(max_turns, prepared.timeout_ms),
        );
        failed.error(dispatch.target.provider_id, max_turns)
    }

    /// Judge the work the try left by the task's checks, and settle its
    /// attempt with their verdict after them, so learners see the verified
    /// outcome; a try they fail ends here, its checkout kept for review.
    /// Returns the settled attempt and the verdict of a try they passed.
    pub(super) async fn verify_try(
        &self,
        run: &mut TryRun<'_>,
        mut attempt: AttemptContext,
        prepared: &Prepared,
        call: &CallResult,
    ) -> Result<(SettledAttempt, TaskGateVerdict)> {
        let spec = run.spec;
        // ── Verify steps (gate execution) ──────────────────────────────
        //
        // Authored [[task.verify]] steps gate the task in the effective
        // workdir (worktree if isolated). A failure fails this attempt so the
        // Graph engine can retry or abort; it is never force-accepted.
        let attempt_key = attempt.key.attempt_key();
        // The checks of a try the plan's budget stopped call no model
        // (bug-3e04a6).
        let budget_bound = call
            .bounded
            .as_ref()
            .and_then(TryBound::budget_reason)
            .map(str::to_string);
        let helper_calls = if budget_bound.is_some() {
            HelperCalls::local_only()
        } else {
            HelperCalls::default()
        };
        attempt.verify_started();
        let report = helper_calls
            .scope(self.settle_task_verification(
                spec,
                &run.task,
                &call.dispatch,
                &run.checkout.workdir,
                run.attempt_number,
                &attempt_key,
                attempt.harness_params(),
                &call.try_written,
            ))
            .await;
        attempt.verify_ended();
        attempt.record_verify_steps(report.steps);
        attempt.record_scope_findings(report.scope_findings);
        attempt.record_verify_depth(report.verify_depth);
        let verification = report.result;
        // A red try that states a blocker outside its task's files
        // (bug-3b3bb6): another task's file hands the failure back to that
        // task's files and checks, on the same rung; a file no task of the
        // plan changes stops the task for the person.
        let blocked_try = if verification.is_err() {
            self.note_blocked_try(spec, &run.task, &call.dispatch)
        } else {
            blocked::BlockedTry::None
        };
        // The helper model calls verification made count toward this
        // attempt, the background ones included (bug-62e3f4).
        attempt.record_helper_calls(
            self.settle_helper_calls(spec, &run.task, &attempt_key, &helper_calls)
                .await,
        );

        // ── Learning/feedback pipeline ───────────────────────────────────
        //
        // Settled after the gate so episodes, routing, playbooks, affect, and
        // experiments learn from the verified outcome rather than from the
        // provider dispatch result. A try the plan's budget stopped whose
        // checks fail stays the harness's stop (bug-3e04a6).
        let budget_stopped = budget_bound.filter(|_| verification.is_err());
        let settlement = match &budget_stopped {
            Some(reason) => Settlement::budget_exhausted(reason),
            None => Settlement::verified(&verification),
        };
        let end = TryEnd::Call {
            settlement,
            dispatch: &call.dispatch,
            wall_duration: call.wall_duration,
            dispatch_plan: &prepared.dispatch_plan,
            bound: call.bounded.as_ref(),
        };
        let settled = self.finish(run, attempt, end).await;

        let verdict = match verification {
            Ok(verdict) => verdict,
            Err(error) => {
                // A try that ended at a bound and failed its checks resumes
                // its work on its next try (gap-2c9412, bug-3e04a6).
                if let Some(stop) = &call.bounded {
                    self.keep_bounded_stop(&spec.plan_id, &run.task.id, stop);
                }
                self.retain_failed_checkout(run).await;
                // A rejection is never retried: the person has to act.
                if let blocked::BlockedTry::Stop { reason, .. } = blocked_try {
                    return Err(RokoError::Rejected(reason));
                }
                // Nor is a try the plan's budget stopped: no retry can pay
                // for its next call either (bug-3e04a6).
                if let Some(reason) = budget_stopped {
                    return Err(RokoError::gateway("budget", false, reason));
                }
                return Err(error);
            }
        };
        Ok((settled, verdict))
    }

    /// Land a try its checks passed: hand its worktree on to the task's gate
    /// or accept it onto its plan branch, copy a scratch try's result back,
    /// and stamp the output with the attempt and its verdict.
    pub(super) async fn land(
        &self,
        run: &mut TryRun<'_>,
        settled: &SettledAttempt,
        verdict: TaskGateVerdict,
        call: CallResult,
    ) -> Result<Vec<Signal>> {
        let spec = run.spec;
        // ── Worktree isolation: hand on, or accept on success ───────────
        //
        // When a later cell of the task judges this checkout (the rich
        // topology's `plan.gate`), it must outlive the dispatch: the lease
        // travels on the output, and that cell accepts or keeps it.
        // Otherwise the attempt is accepted onto its plan branch now, as its
        // settled verdict allows (gap-3b5361).
        let mut handed_on = None;
        let mut accepted = None;
        if let Some((provider, lease)) = self
            .workspace_provider
            .as_ref()
            .zip(run.checkout.lease.as_ref())
        {
            if spec.keep_workspace {
                tracing::info!(
                    plan_id = %spec.plan_id,
                    task_id = %run.task.id,
                    worktree = %lease.path.display(),
                    "handing the attempt's worktree on to the task's gate"
                );
                handed_on = Some(lease.clone());
            } else {
                let merging = Instant::now();
                let merged = self
                    .accept_attempt(
                        spec,
                        &run.task,
                        settled,
                        verdict,
                        provider.as_ref(),
                        lease,
                        run.ctx,
                    )
                    .await;
                self.publish_attempt_merged(spec, &run.task, settled, &merged, elapsed_ms(merging));
                accepted = merged?;
            }
        }
        // A scratch_dir attempt's result is copied back into the workspace,
        // unless another writer changed its files since the copy (9136).
        if let Some(scratch) = run.checkout.scratch.as_mut() {
            self.accept_scratch(spec, &run.task, settled, verdict, scratch)?;
        }

        let CallResult {
            dispatch, bounded, ..
        } = call;
        let mut output = dispatch.result.output;
        if let Some(stop) = &bounded {
            // The agent's own last words are its stop at the bound.
            output = Signal::builder(Kind::AgentOutput)
                .body(Body::text(format!(
                    "provider `{}` stopped task `{}` at {}; the task's checks passed on the \
                     work it left",
                    dispatch.target.provider_id,
                    spec.title,
                    stop.describe()
                )))
                .build();
        } else if output.body.as_text().is_err() {
            output = Signal::builder(Kind::AgentOutput)
                .body(Body::text(format!(
                    "provider `{}` completed task `{}`",
                    dispatch.target.provider_id, spec.title
                )))
                .build();
        }
        let mut outputs = vec![output];
        // The output names the exact attempt and checkout that produced it,
        // so the task's later cells act on them (bug-50caf2).
        let key = settled.key();
        TaskAttempt {
            plan_id: spec.plan_id.clone(),
            task_id: run.task.id.clone(),
            run_id: Some(key.run_id),
            attempt_key: Some(settled.attempt_key().to_string()),
            attempt: key.attempt,
            workspace: run.checkout.lease.as_ref().map(|lease| lease.path.clone()),
            lease: handed_on,
            accepted,
        }
        .stamp(&mut outputs);
        verdict.stamp(&mut outputs);
        Ok(outputs)
    }

    /// End the try `run`, whose attempt opened, as `end` says: close its
    /// dashboard row if it is still open, settle the attempt (once: settling
    /// consumes it), and tell the learners, the call with its settlement
    /// (`emit_feedback`) or the settlement alone (`publish_settlement`).
    /// Every end of an opened try comes through here.
    pub(super) async fn finish(
        &self,
        run: &mut TryRun<'_>,
        mut attempt: AttemptContext,
        end: TryEnd<'_>,
    ) -> SettledAttempt {
        run.close_row();
        match end {
            TryEnd::Call {
                settlement,
                dispatch,
                wall_duration,
                dispatch_plan,
                bound,
            } => {
                if let Some(stop) = bound {
                    attempt.ended_at_bound(stop.kind());
                }
                let mut settled =
                    attempt.settle(settlement, &dispatch_plan.model.slug, Some(dispatch));
                settled.bound = bound.map(TryBound::describe);
                self.emit_feedback(
                    run.spec,
                    &run.task,
                    &settled,
                    dispatch,
                    wall_duration,
                    dispatch_plan,
                    run.routing_ctx.take(),
                )
                .await;
                settled
            }
            TryEnd::Settled {
                settlement,
                dispatch,
            } => {
                let settled = attempt.settle(settlement, &run.model_requested, dispatch);
                self.publish_settlement(run.spec, &run.task, &settled).await;
                settled
            }
        }
    }

    /// End the failed try `run` as `end` says ([`Self::finish`]) and keep its
    /// worktree for review ([`Self::retain_failed_checkout`]).
    pub(super) async fn end_failed(
        &self,
        run: &mut TryRun<'_>,
        attempt: AttemptContext,
        end: TryEnd<'_>,
    ) {
        self.finish(run, attempt, end).await;
        self.retain_failed_checkout(run).await;
    }

    /// Keep the worktree of the failed try `run` for review
    /// ([`Self::keep_checkout`]).
    async fn retain_failed_checkout(&self, run: &TryRun<'_>) {
        self.keep_checkout(&run.spec.plan_id, &run.task.id, run.checkout.lease.as_ref())
            .await;
    }

    /// Release `lease`, the worktree a try of `plan_id`'s task `task_id`
    /// ended in, kept: its release with `RetainForFailure` protects it from
    /// idle reclamation, and the task's next try, or a resumed run's,
    /// continues in it. Without per-task worktrees there is none.
    pub(super) async fn keep_checkout(
        &self,
        plan_id: &str,
        task_id: &str,
        lease: Option<&roko_graph::workspace::WorkspaceLease>,
    ) {
        let Some((provider, lease)) = self.workspace_provider.as_ref().zip(lease) else {
            return;
        };
        if let Err(error) = provider
            .release(
                lease,
                roko_graph::workspace::WorkspaceReleasePolicy::RetainForFailure,
            )
            .await
        {
            tracing::warn!(
                %plan_id,
                %task_id,
                worktree = %lease.path.display(),
                %error,
                "could not mark the try's worktree kept"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command as StdCommand;

    use roko_core::TaskDomain;
    use roko_core::config::GateRungConfig;
    use roko_core::config::schema::{GatePackConfig, RungKind};
    use roko_graph::workspace::{
        ExecutionWorkspaceProvider, WorkspaceAcceptRequest, WorkspaceAcceptance,
        WorkspaceAttemptId, WorkspaceError, WorkspaceLease, WorkspaceLeaseState,
        WorkspaceReconcileResult, WorkspaceReleasePolicy,
    };
    use tempfile::tempdir;

    use super::*;
    use crate::graph_execution::WorktreeExecutionWorkspaceProvider;
    use crate::graph_task_dispatch::tests::{
        VERIFY_PROVIDER, make_spec, make_test_dispatcher_with, no_auto_fix,
    };
    use crate::orchestrator::worktree::{WorktreeConfig, WorktreeManager};

    fn git(dir: &Path, args: &[&str]) {
        let output = StdCommand::new("git")
            .current_dir(dir)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// A worktree provider that records the policy of each release.
    struct RecordsReleases {
        inner: WorktreeExecutionWorkspaceProvider,
        releases: parking_lot::Mutex<Vec<WorkspaceReleasePolicy>>,
    }

    #[async_trait::async_trait]
    impl ExecutionWorkspaceProvider for RecordsReleases {
        async fn acquire(
            &self,
            attempt_id: &WorkspaceAttemptId,
        ) -> std::result::Result<WorkspaceLease, WorkspaceError> {
            self.inner.acquire(attempt_id).await
        }

        async fn reconcile(
            &self,
            lease: &WorkspaceLease,
        ) -> std::result::Result<WorkspaceReconcileResult, WorkspaceError> {
            self.inner.reconcile(lease).await
        }

        async fn reset_for_retry(
            &self,
            previous: &WorkspaceLease,
            next_attempt_id: &WorkspaceAttemptId,
        ) -> std::result::Result<WorkspaceLease, WorkspaceError> {
            self.inner.reset_for_retry(previous, next_attempt_id).await
        }

        async fn release(
            &self,
            lease: &WorkspaceLease,
            policy: WorkspaceReleasePolicy,
        ) -> std::result::Result<WorkspaceLeaseState, WorkspaceError> {
            self.releases.lock().push(policy);
            self.inner.release(lease, policy).await
        }

        async fn accept(
            &self,
            lease: &WorkspaceLease,
            request: &WorkspaceAcceptRequest,
        ) -> std::result::Result<WorkspaceAcceptance, WorkspaceError> {
            self.inner.accept(lease, request).await
        }
    }

    /// TASK-04 (refactor round 2026-12-09): a try that fails after its
    /// worktree is acquired keeps the worktree for review, however it fails.
    /// A try refused before its agent ran, here for a rung of a kind not
    /// built yet (9120), failed without releasing its worktree with
    /// `RetainForFailure`, unlike a failed call or check, so idle reclamation
    /// could take the work its earlier tries left there.
    #[tokio::test]
    async fn a_try_refused_before_its_agent_runs_keeps_its_worktree() {
        let repo = tempdir().expect("repo");
        git(repo.path(), &["init", "-b", "main"]);
        for (key, value) in [
            ("user.email", "operator@example.test"),
            ("user.name", "Operator"),
            ("commit.gpgsign", "false"),
        ] {
            git(repo.path(), &["config", key, value]);
        }
        std::fs::write(repo.path().join("README.md"), "base\n").expect("write README");
        git(repo.path(), &["add", "README.md"]);
        git(repo.path(), &["commit", "-m", "base"]);
        let worktrees = tempdir().expect("worktrees");
        let provider = Arc::new(RecordsReleases {
            inner: WorktreeExecutionWorkspaceProvider::new(WorktreeManager::new(WorktreeConfig {
                repo_root: repo.path().to_path_buf(),
                base_branch: "HEAD".to_string(),
                worktrees_root: worktrees.path().to_path_buf(),
                max_live: None,
                idle_ttl: std::time::Duration::from_secs(3600),
            })),
            releases: parking_lot::Mutex::new(Vec::new()),
        });
        let receipt = GateRungConfig {
            name: "posted".to_string(),
            kind: RungKind::Receipt,
            timeout_secs: 10,
            ..GateRungConfig::default()
        };
        let workspaces = Arc::clone(&provider);
        let (dispatcher, mut task) = make_test_dispatcher_with(
            &repo,
            VERIFY_PROVIDER,
            |config| {
                no_auto_fix(config);
                let pack = GatePackConfig {
                    rungs: vec![receipt],
                };
                config.gates.packs.insert("ops".to_string(), pack);
            },
            GraphFeedbackContext::default(),
            |dispatcher| dispatcher.with_workspace_provider(workspaces),
        )
        .await;
        task.verify.clear();
        task.domain = TaskDomain::from_label("ops");

        let error = dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &CellContext::new())
            .await
            .expect_err("a required receipt rung fails closed");

        assert!(matches!(error, RokoError::Rejected(_)), "{error}");
        assert_eq!(
            *provider.releases.lock(),
            [WorkspaceReleasePolicy::RetainForFailure],
            "the refused try's worktree is kept for review"
        );
    }

    /// A worktree provider whose acquire says it started (`entered`) and
    /// waits for `release` before it makes the worktree, as a slow checkout
    /// does.
    struct HeldAcquires {
        inner: RecordsReleases,
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }

    #[async_trait::async_trait]
    impl ExecutionWorkspaceProvider for HeldAcquires {
        async fn acquire(
            &self,
            attempt_id: &WorkspaceAttemptId,
        ) -> std::result::Result<WorkspaceLease, WorkspaceError> {
            self.entered.notify_one();
            self.release.notified().await;
            self.inner.acquire(attempt_id).await
        }

        async fn reconcile(
            &self,
            lease: &WorkspaceLease,
        ) -> std::result::Result<WorkspaceReconcileResult, WorkspaceError> {
            self.inner.reconcile(lease).await
        }

        async fn reset_for_retry(
            &self,
            previous: &WorkspaceLease,
            next_attempt_id: &WorkspaceAttemptId,
        ) -> std::result::Result<WorkspaceLease, WorkspaceError> {
            self.inner.reset_for_retry(previous, next_attempt_id).await
        }

        async fn release(
            &self,
            lease: &WorkspaceLease,
            policy: WorkspaceReleasePolicy,
        ) -> std::result::Result<WorkspaceLeaseState, WorkspaceError> {
            self.inner.release(lease, policy).await
        }

        async fn accept(
            &self,
            lease: &WorkspaceLease,
            request: &WorkspaceAcceptRequest,
        ) -> std::result::Result<WorkspaceAcceptance, WorkspaceError> {
            self.inner.accept(lease, request).await
        }
    }

    /// spec-3cb55d: a try still preparing when its plan run begins to stop,
    /// here waiting for its worktree, launches no provider. It fails with a
    /// cancellation and opens no attempt, and its worktree is released and
    /// kept, for a resume to continue in. It used to go on and launch its
    /// agent after the stop's one SIGTERM sweep.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_try_stopped_while_preparing_launches_no_provider() {
        let repo = tempdir().expect("repo");
        git(repo.path(), &["init", "-b", "main"]);
        for (key, value) in [
            ("user.email", "operator@example.test"),
            ("user.name", "Operator"),
            ("commit.gpgsign", "false"),
        ] {
            git(repo.path(), &["config", key, value]);
        }
        std::fs::write(repo.path().join("README.md"), "base\n").expect("write README");
        git(repo.path(), &["add", "README.md"]);
        git(repo.path(), &["commit", "-m", "base"]);
        let worktrees = tempdir().expect("worktrees");
        let provider = Arc::new(HeldAcquires {
            inner: RecordsReleases {
                inner: WorktreeExecutionWorkspaceProvider::new(WorktreeManager::new(
                    WorktreeConfig {
                        repo_root: repo.path().to_path_buf(),
                        base_branch: "HEAD".to_string(),
                        worktrees_root: worktrees.path().to_path_buf(),
                        max_live: None,
                        idle_ttl: std::time::Duration::from_secs(3600),
                    },
                )),
                releases: parking_lot::Mutex::new(Vec::new()),
            },
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        let calls = repo.path().join("provider-calls");
        let script = format!(
            "#!/bin/sh\necho call >> '{}'\n{}",
            calls.display(),
            VERIFY_PROVIDER.trim_start_matches("#!/bin/sh\n")
        );
        let runs = repo.path().join(".roko/runs");
        let feedback = GraphFeedbackContext {
            runs_dir: Some(runs.clone()),
            ..GraphFeedbackContext::default()
        };
        let workspaces = Arc::clone(&provider);
        let (dispatcher, task) =
            make_test_dispatcher_with(&repo, &script, no_auto_fix, feedback, |dispatcher| {
                dispatcher.with_workspace_provider(workspaces)
            })
            .await;
        let spec = make_spec(&task);
        let ctx = CellContext::new().with_run_id("stopped-run".to_string());

        let stopping = async {
            provider.entered.notified().await;
            dispatcher.begin_stop();
            provider.release.notify_one();
        };
        let (dispatched, ()) = tokio::join!(dispatcher.dispatch(&spec, Vec::new(), &ctx), stopping);

        let error = dispatched.expect_err("a stopped run launches no agent");
        assert!(matches!(error, RokoError::Cancelled(_)), "{error}");
        assert!(!calls.exists(), "the provider ran after the stop");
        assert_eq!(
            *provider.inner.releases.lock(),
            [WorkspaceReleasePolicy::RetainForFailure],
            "the stopped try's worktree is released and kept"
        );
        drop(dispatcher);
        let attempts = runs.join("stopped-run").join("attempts.jsonl");
        assert_eq!(
            std::fs::read_to_string(&attempts).unwrap_or_default(),
            "",
            "no attempt opened"
        );
    }
}
