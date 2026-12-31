//! The close of a plan run: what [`super::plan_runner`] does once the
//! plan-set driver has settled every plan ([`close_run`]).
//!
//! [`close_run`] calls the steps below in a fixed order, which matters: the
//! batch is discarded or promoted before the summary names where the work
//! went; learning is saved and the run's metrics row appended before the TUI
//! is stopped, so a host still sees the run's last events; the TUI restores
//! the terminal before anything is printed. Each step takes what it reads as
//! arguments, so it can be read, and changed, without the run's set-up.
//!
//! - [`close_batch`]: the run's batch branch, removed when the run left no
//!   work (bug-58329f, [`discard_unused_batch`], which a run that fails
//!   before its close calls too), promoted with `--promote` (spec-f830c4),
//!   and the command that takes it (gap-4ec59f).
//! - [`save_run_learning`]: the router, the knowledge batch, the section
//!   bandit, the self-model and M1, saved or proposed to their guards.
//! - [`persist_run_metrics`]: the run's row in `.roko/learn/run-metrics.jsonl`
//!   and the cost trend a host shows (gap-de0e96).
//! - [`rung_report`]: how each rung of the ladder did (gap-3217a0).
//! - [`RunReport`]: the run's `--json` document or its summary (gap-2c87f0).
//!
//! What the run spent is [`run_spent_usd`] wherever the close reports it (the
//! summary, `--json` and the run-metrics row), as for `roko run`'s report:
//! SPENT by the one rule of design system §4.8, the figure the TUI, the
//! portal and serve's run summary read off the same hub (find-43f45b).

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::Path;
use std::time::Instant;

use roko_fs::RokoLayout;
use roko_learn::cascade_router::CascadeRouter;
use roko_learn::model_call_feedback::ModelCallJournal;

use super::batch::{BatchIntegration, Promotion};
use super::plan_runner::{
    PlanRunInterrupt, RUN_COST_TREND_RUNS, TaskVerdictCounts, UnverifiedWork,
    checkout_written_note, plan_metrics, run_cost_trend, shown_path,
};
use super::plan_runner::{PlanSetRun, RunExit, RunServices, RunSetup, outcome_tally};
use super::plan_set::{PlanOutcome, PlanSetScheduler};
use crate::exit_codes::{EXIT_FAILURE, EXIT_SUCCESS};
use crate::graph_task_dispatch::{GraphTaskDispatcher, SectionOutcomes};
use crate::runner::graph_tui_bridge::GraphTuiBridge;
use crate::runner::plan_loader::Plan;
use crate::state_hub::StateHub;

/// What [`close_batch`] did with the run's batch branch.
pub(super) struct BatchClose {
    /// The run left no work, so its batch branch was removed.
    pub discarded: bool,
    /// The `--promote` of the batch, when it was asked for and attempted.
    pub promotion: Option<Promotion>,
    /// The command that takes the batch's work, unless a promotion did.
    pub merge_command: Option<String>,
}

/// Close the run's batch branch `batch`: a run that delivered nothing and
/// accepted nothing leaves no batch branch behind (bug-58329f); with
/// `--promote` (`promote`), a run whose plans were all delivered promotes its
/// batch into the target branch and tags it (spec-f830c4), and a promotion
/// that fails fails the run (`all_succeeded`). The run never changes the
/// operator's checkout, so its summary says how to take the batch's work,
/// unless a promotion did (gap-4ec59f).
pub(super) async fn close_batch(
    batch: Option<&BatchIntegration>,
    plans: &[Plan],
    graph_task_dispatcher: &GraphTaskDispatcher,
    promote: Option<&str>,
    all_succeeded: &mut bool,
    graph_tui_bridge: &GraphTuiBridge,
) -> BatchClose {
    let batch_discarded =
        discard_unused_batch(batch, plans, graph_task_dispatcher, graph_tui_bridge).await;

    // The run summary reports the promotion (gap-415c54).
    let mut promotion = None;
    if let (Some(batch), Some(target)) = (batch, promote) {
        if *all_succeeded {
            match batch.promote(target).await {
                Ok(promoted) if promoted.moved => {
                    tracing::info!(
                        batch = batch.branch(),
                        target,
                        commit = %promoted.commit,
                        tag = %promoted.tag,
                        "run promoted"
                    );
                    promotion = Some(promoted);
                }
                Ok(promoted) => {
                    tracing::warn!(
                        batch = batch.branch(),
                        target,
                        tag = %promoted.tag,
                        summary = %promoted.summary,
                        "run not promoted: its target is checked out"
                    );
                    graph_tui_bridge.log_event("graph.run_promotion_parked", &promoted.summary);
                    promotion = Some(promoted);
                }
                Err(error) => {
                    *all_succeeded = false;
                    tracing::error!(batch = batch.branch(), target, %error, "run promotion failed");
                    graph_tui_bridge.error(&format!(
                        "promoting {} into {target} failed: {error}",
                        batch.branch()
                    ));
                }
            }
        } else {
            tracing::warn!(
                batch = batch.branch(),
                target,
                "not every plan was delivered, so the run was not promoted"
            );
        }
    }

    let merge_command = match (batch, promotion.as_ref()) {
        (Some(batch), None) => batch.merge_command().await,
        _ => None,
    };
    BatchClose {
        discarded: batch_discarded,
        promotion,
        merge_command,
    }
}

/// Remove the run's batch branch `batch` when the run made it and left no
/// work there: it accepted nothing onto a plan branch and delivered nothing
/// (bug-58329f). A run that ends, or fails before its close (bug-f6d1a3), so
/// leaves no branch of its own behind; a batch an earlier run made, or one
/// that holds work, stays. Returns whether it was removed.
pub(super) async fn discard_unused_batch(
    batch: Option<&BatchIntegration>,
    plans: &[Plan],
    graph_task_dispatcher: &GraphTaskDispatcher,
    graph_tui_bridge: &GraphTuiBridge,
) -> bool {
    let Some(batch) = batch else {
        return false;
    };
    if !(run_accepted_nothing(batch, plans, graph_task_dispatcher).await
        && batch.discard_if_unused().await)
    {
        return false;
    }
    tracing::info!(
        batch = batch.branch(),
        "the run left no work; removed its batch branch"
    );
    graph_tui_bridge.log_event(
        "graph.batch_discarded",
        &format!(
            "the run left no work, so its batch branch {} was removed",
            batch.branch()
        ),
    );
    true
}

/// Whether no plan of the run accepted anything onto its plan branch in its
/// run (bug-58329f), so that the run left no work for `batch` to hold.
async fn run_accepted_nothing(
    batch: &BatchIntegration,
    plans: &[Plan],
    dispatcher: &GraphTaskDispatcher,
) -> bool {
    for plan in plans {
        let Some(run_id) = dispatcher.plan_run_id(&plan.id) else {
            continue;
        };
        if super::batch::PlanWork::read(batch.repo(), &plan.id, &run_id)
            .await
            .is_some()
        {
            return false;
        }
    }
    true
}

/// What a run learned, which [`save_run_learning`] saves or proposes.
pub(super) struct RunLearned<'a> {
    pub workdir: &'a Path,
    pub roko_config: &'a roko_core::config::schema::RokoConfig,
    /// The run's knowledge batch, when its knowledge waits for the guard.
    pub knowledge_batch: Option<&'a str>,
    /// The run's router and the journal it saves through.
    pub router: Option<(&'a CascadeRouter, &'a ModelCallJournal)>,
    pub section_outcomes: Option<&'a SectionOutcomes>,
    pub self_model: Option<&'a crate::graph_task_dispatch::self_model::SelfModelRuntime>,
    pub homeostasis: Option<&'a crate::runtime_feedback::HomeostasisSink>,
    pub graph_layout: &'a RokoLayout,
    pub state_hub: &'a StateHub,
}

/// Save or propose what the run learned (UX34; P21, 8138), whatever the
/// run's outcome: the router, the knowledge batch, the section bandit, the
/// self-model and M1. `plans` and the scheduler's outcomes of
/// `plan_execution_order` say which plans were delivered, and `stopped_by`
/// what stopped the run: the knowledge batch commits only when every plan was
/// delivered and nothing stopped the run (bug-2ad4fa).
pub(super) fn save_run_learning(
    learned: &RunLearned<'_>,
    plans: &[Plan],
    graph_task_dispatcher: &GraphTaskDispatcher,
    plan_execution_order: &[String],
    scheduler: &PlanSetScheduler,
    stopped_by: Option<PlanRunInterrupt>,
) {
    let RunLearned {
        workdir,
        roko_config,
        knowledge_batch,
        router,
        section_outcomes,
        self_model,
        homeostasis,
        graph_layout,
        state_hub,
    } = *learned;
    // Save learned routing state (confidence stats, LinUCB weights, Pareto
    // frontier) so that force_backend override outcomes and all other
    // routing observations survive across runs. Saving through the run's
    // journal truncates it once the snapshot holds its observations, so a
    // later load does not replay them again (bug-dfb28f). If the save fails,
    // the journal keeps them for that load. `[learning] guarded_commit`
    // proposes the router's merge and the run's knowledge batch to their
    // guards, whatever the run's outcome; the batch commits only when every
    // plan was delivered and nothing stopped the run (bug-2ad4fa). `off`
    // saves the router unchecked. A frozen run saves and proposes nothing.
    let plan_run_ids: Vec<String> = plans
        .iter()
        .filter_map(|plan| graph_task_dispatcher.plan_run_id(&plan.id))
        .collect();
    let delivery = super::learning_commit::run_delivery(
        plan_execution_order
            .iter()
            .map(|plan_id| (plan_id.as_str(), scheduler.outcome(plan_id))),
        stopped_by,
    );
    super::learning_commit::commit_run_learning(&super::learning_commit::RunLearning {
        workdir,
        config: roko_config,
        batch: knowledge_batch,
        router,
        run_ids: &plan_run_ids,
        notices: Some(state_hub),
        delivery,
    });

    // ── Persist the section bandit (S02 L9) ─────────────────────────
    //
    // Fold what the run's settled attempts taught the section bandit into
    // its file, under the file's lock, so a concurrent run's outcomes
    // survive. The attempts of failed and cancelled plans count too; a
    // frozen run has no outcomes to fold.
    if let Some(outcomes) = section_outcomes {
        let path = workdir.join(roko_learn::section_effect::SECTION_BANDIT_PATH);
        if let Err(err) = outcomes.save(&path) {
            tracing::warn!(
                path = %path.display(),
                error = %err,
                "failed to persist the section bandit (non-fatal)"
            );
        }
    }

    // ── Persist the self-model (S04, 6129) ──────────────────────────
    //
    // Save what the run's settled verdicts taught the self-model, atomically,
    // and add the run's settled forecasts to the calibration window kept
    // beside it, so the next run, a resumed one included, loads both: no
    // single run settles the gate's W outcomes (gap-b38ed2). Then export the
    // gate's report on the window, the `ev.m3.*` values S06 and the
    // dashboard read (`learn/self-model/calibration.json`, S04 §4.7). A
    // frozen run loaded no self-model, so it saves and exports nothing.
    if !roko_config.learning.frozen
        && let Some(runtime) = self_model
    {
        if let Err(err) = runtime.save() {
            tracing::warn!(error = %err, "failed to persist the self-model state (non-fatal)");
        }
        if let Err(err) = runtime.write_calibration(graph_layout.root()) {
            tracing::warn!(
                error = %err,
                "failed to export the self-model's calibration (non-fatal)"
            );
        }
    }

    // ── M1, the ultrastable controller (S06, 8122) ───────────────────
    //
    // The chains still open resolve as they stand, and the controller's state
    // is saved for the next run.
    if let Some(sink) = homeostasis {
        sink.finish();
    }
}

/// What a run did, by plan, as the plan-set driver settled it: what
/// [`persist_run_metrics`] and [`RunReport`] read.
pub(super) struct PlanSetResults<'a> {
    /// Each plan that settled, and whether it succeeded.
    pub plan_outcomes: &'a BTreeMap<String, bool>,
    /// How the tasks of each plan that ran settled.
    pub plan_task_verdicts: &'a BTreeMap<String, TaskVerdictCounts>,
}

/// Append the run's row to `.roko/learn/run-metrics.jsonl` (backlog #169)
/// and publish the recent runs' cost per verified task (gap-de0e96). Each
/// task counts under its own verdict (bug-7eb27e), not its plan's. The write
/// is one appended line, made before the run returns: a write spawned onto
/// the runtime could be dropped when the process exits. The row of a single
/// plan's run carries its checkpoint run; a run of several carries `run_id`,
/// the run's own (bug-8bc0c6).
pub(super) fn persist_run_metrics(
    results: &PlanSetResults<'_>,
    plans: &[Plan],
    graph_task_dispatcher: &GraphTaskDispatcher,
    run_id: &str,
    run_start: Instant,
    total_tasks: usize,
    total_cost_usd: f64,
    graph_learn_dir: &Path,
    graph_tui_bridge: &GraphTuiBridge,
) {
    let PlanSetResults {
        plan_outcomes,
        plan_task_verdicts,
    } = *results;
    let duration_ms = run_start.elapsed().as_millis() as u64;
    let per_plan: Vec<roko_learn::run_metrics::PlanMetrics> = plan_outcomes
        .iter()
        .map(|(id, succeeded)| {
            let plan_tasks = plans
                .iter()
                .find(|p| &p.id == id)
                .map_or(0, |p| p.tasks.tasks.len());
            // A plan that never started (blocked, or cancelled before it
            // started) ran none of its tasks.
            let tasks = plan_task_verdicts
                .get(id)
                .copied()
                .unwrap_or(TaskVerdictCounts::not_run(plan_tasks));
            roko_learn::run_metrics::PlanMetrics {
                run_id: graph_task_dispatcher.plan_run_id(id),
                ..plan_metrics(id, *succeeded, tasks)
            }
        })
        .collect();
    // One run id, not two (S01 §4.2): a single plan's metrics carry its
    // checkpoint run, as its attempt keys do; a set's, the run's own.
    let run_id = match per_plan.as_slice() {
        [plan] => plan.run_id.clone(),
        _ => None,
    }
    .unwrap_or_else(|| run_id.to_string());
    let tasks_completed: usize = per_plan.iter().map(|p| p.tasks_completed).sum();
    let tasks_already_satisfied: usize = per_plan.iter().map(|p| p.tasks_already_satisfied).sum();
    let tasks_failed: usize = per_plan.iter().map(|p| p.tasks_failed).sum();
    let tasks_unverified: usize = per_plan.iter().map(|p| p.tasks_unverified).sum();
    let tasks_skipped: usize = per_plan.iter().map(|p| p.tasks_skipped).sum();
    let any_budget_exhausted = plans
        .iter()
        .any(|p| graph_task_dispatcher.plan_budget_snapshot(&p.id).exhausted);
    let (agg_tokens_in, agg_tokens_out, agg_dispatch_count) =
        graph_task_dispatcher.run_aggregate_stats();
    let record = roko_learn::run_metrics::RunMetricsRecord {
        run_id,
        timestamp: chrono::Utc::now().to_rfc3339(),
        duration_ms,
        total_tasks,
        tasks_completed,
        tasks_already_satisfied,
        tasks_failed,
        tasks_unverified,
        tasks_skipped,
        total_cost_usd,
        total_tokens_in: agg_tokens_in,
        total_tokens_out: agg_tokens_out,
        total_agent_calls: agg_dispatch_count as usize,
        budget_exhausted: any_budget_exhausted,
        plans: per_plan,
    };
    let metrics_path = graph_learn_dir.join("run-metrics.jsonl");
    if let Err(err) = roko_learn::run_metrics::append_run_metrics(&metrics_path, &record) {
        tracing::warn!(error = %err, "failed to persist run metrics (non-fatal)");
    }
    // The recent runs' cost per verified task, this one last, for a host's
    // trend (gap-de0e96).
    match roko_learn::run_metrics::read_recent(&metrics_path, RUN_COST_TREND_RUNS) {
        Ok(runs) if !runs.is_empty() => graph_tui_bridge
            .tui()
            .efficiency_trend_updated(run_cost_trend(&runs)),
        Ok(_) => {}
        Err(err) => tracing::warn!(error = %err, "the run cost trend was not published"),
    }
}

/// How each rung of the ladder did in the run, from its plans' own records
/// (gap-3217a0); a rung's refused calls count on it (gap-5cfa9c).
pub(super) fn rung_report(
    graph_layout: &RokoLayout,
    plans: &[Plan],
    graph_task_dispatcher: &GraphTaskDispatcher,
) -> roko_learn::telemetry::rung_stats::RungReport {
    let runs_dir = graph_layout.runs_dir();
    let mut run_ids: Vec<String> = plans
        .iter()
        .filter_map(|plan| graph_task_dispatcher.plan_run_id(&plan.id))
        .collect();
    run_ids.sort();
    run_ids.dedup();
    let records: Vec<roko_learn::telemetry::report::RunRecords> = run_ids
        .iter()
        .filter_map(|run_id| {
            roko_learn::telemetry::report::RunRecords::load(&runs_dir.join(run_id)).ok()
        })
        .collect();
    roko_learn::telemetry::rung_stats::RungReport::of_with_costs(
        &records,
        &graph_layout.learn_dir().join("costs.jsonl"),
    )
}

/// SPENT (design system §4.8) of the run of `plan_ids`, as `snapshot`, the
/// run's hub, counts it: each plan's [`PlanDisplayState::spent_usd`] (its
/// settled tries and side calls, a refused call or a helper's included, each
/// running try's calls so far, and on a resume what earlier processes of the
/// run spent), summed. It is [`DashboardSnapshot::run_spent_usd`] for the
/// run's own plans, so a hub that serve shares with other runs counts this
/// one alone. The sum is rounded to the micro-dollar, the unit the run's
/// budget and checkpoint keep money in: a call's cost reaches the hub through
/// an `f32`, and $0.001 must not read as $0.0010000000474974513.
///
/// [`PlanDisplayState::spent_usd`]: roko_core::dashboard_snapshot::PlanDisplayState::spent_usd
/// [`DashboardSnapshot::run_spent_usd`]: roko_core::dashboard_snapshot::DashboardSnapshot::run_spent_usd
pub(crate) fn run_spent_usd<'a>(
    snapshot: &roko_core::dashboard_snapshot::DashboardSnapshot,
    plan_ids: impl IntoIterator<Item = &'a str>,
) -> f64 {
    let spent: f64 = plan_ids
        .into_iter()
        .filter_map(|plan_id| snapshot.plans.get(plan_id))
        .map(roko_core::dashboard_snapshot::PlanDisplayState::spent_usd)
        .sum();
    (spent * 1_000_000.0).round() / 1_000_000.0
}

/// Why a stopped run stopped, as the run's summary says it (gap-2c87f0).
const fn stop_sentence(reason: PlanRunInterrupt) -> &'static str {
    match reason {
        PlanRunInterrupt::Interrupt => "you pressed Ctrl-C",
        PlanRunInterrupt::Terminate => "it was asked to stop (SIGTERM)",
        PlanRunInterrupt::Hangup => "its terminal closed",
        PlanRunInterrupt::Deadline => "the FAST deadline passed",
        PlanRunInterrupt::Conductor => "a watcher stopped it",
        PlanRunInterrupt::Cancel => "someone stopped it",
        PlanRunInterrupt::TuiClosed => "you closed the dashboard",
        PlanRunInterrupt::TimeLimit => "it reached its time limit",
        PlanRunInterrupt::Shutdown => "roko serve shut down",
    }
}

/// Everything a run's `--json` document and its summary say: how each plan
/// ended, what the run spent, where its work went and what to do next.
pub(super) struct RunReport<'a> {
    pub workdir: &'a Path,
    pub plans_dir: &'a Path,
    pub plans: &'a [Plan],
    pub plan_execution_order: &'a [String],
    pub results: PlanSetResults<'a>,
    pub plan_unverified_work: &'a BTreeMap<String, UnverifiedWork>,
    pub scheduler: &'a PlanSetScheduler,
    pub graph_task_dispatcher: &'a GraphTaskDispatcher,
    /// The run's own id (bug-c872f6).
    pub run_id: String,
    /// Each plan's checkpoint run.
    pub plan_runs: BTreeMap<String, String>,
    pub all_succeeded: bool,
    /// The run ends unverified: every plan succeeded or ended unverified
    /// (bug-db89d4).
    pub unverified: bool,
    pub stopped_by: Option<PlanRunInterrupt>,
    pub plan_count: usize,
    pub total_tasks: usize,
    pub total_output_count: usize,
    pub total_cost_usd: f64,
    pub plan_budgets: Vec<serde_json::Value>,
    pub max_parallel_plans: usize,
    pub plan_outcome_labels: serde_json::Map<String, serde_json::Value>,
    pub rungs: roko_learn::telemetry::rung_stats::RungReport,
    pub skipped_rungs: &'a [crate::dispatch::rung_probe::SkippedRung],
    pub batch: Option<&'a BatchIntegration>,
    pub batch_close: BatchClose,
    /// What the run view kept of the run's tasks, when it ran.
    pub view: Option<super::run_view::RunModel>,
    pub run_start: Instant,
}

impl RunReport<'_> {
    /// Print the run's `--json` document on stdout.
    pub(super) fn print_json(self) {
        let Self {
            plans,
            plan_unverified_work,
            graph_task_dispatcher,
            run_id,
            plan_runs,
            all_succeeded,
            stopped_by,
            plan_count,
            total_tasks,
            total_output_count,
            total_cost_usd,
            plan_budgets,
            max_parallel_plans,
            plan_outcome_labels,
            rungs,
            skipped_rungs,
            batch,
            batch_close,
            ..
        } = self;
        let BatchClose {
            discarded: batch_discarded,
            promotion,
            merge_command,
        } = batch_close;
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "engine": "graph",
                "dry_run": false,
                "run_id": run_id,
                "plan_runs": plan_runs,
                "succeeded": all_succeeded,
                "plan_count": plan_count,
                "total_tasks": total_tasks,
                "total_outputs": total_output_count,
                "total_agent_calls": graph_task_dispatcher.run_aggregate_stats().2,
                "total_cost_usd": total_cost_usd,
                "plan_budgets": plan_budgets,
                "max_parallel_plans": max_parallel_plans,
                "plan_outcomes": plan_outcome_labels,
                "interrupted_by": stopped_by.map(PlanRunInterrupt::label),
                "rungs": rungs.rows,
                "rungs_skipped": skipped_rungs,
                "misordered": rungs.misordered.as_ref().map(|misorder| &misorder.line),
                // The paths of the person's checkout each task's checks
                // changed, by plan and task (bug-b7d9ad).
                "checkout_written": plans
                    .iter()
                    .map(|plan| (plan.id.clone(), graph_task_dispatcher.checkout_writes(&plan.id)))
                    .filter(|(_, writes)| !writes.is_empty())
                    .collect::<BTreeMap<_, _>>(),
                // Why the gaming screen left each task it flagged
                // unverified, by plan and task (gap-0af587).
                "gaming_flagged": plans
                    .iter()
                    .map(|plan| (plan.id.clone(), graph_task_dispatcher.gaming_flags(&plan.id)))
                    .filter(|(_, flags)| !flags.is_empty())
                    .collect::<BTreeMap<_, _>>(),
                "batch": batch.map(|batch| serde_json::json!({
                    "branch": batch.branch(),
                    "discarded": batch_discarded,
                    // Work no check ran on, which was not delivered
                    // (bug-db89d4).
                    "unverified": plan_unverified_work
                        .iter()
                        .map(|(plan_id, work)| serde_json::json!({
                            "plan_id": plan_id,
                            "branch": work.branch,
                            "commit": work.commit,
                            "base": work.base,
                            "tasks": work.tasks,
                            "review_command": work.review_command(),
                        }))
                        .collect::<Vec<_>>(),
                    "deliveries": batch
                        .receipts()
                        .iter()
                        .map(|receipt| batch.summary_record(receipt))
                        .collect::<Vec<_>>(),
                    "promotion": promotion,
                    "merge_command": merge_command,
                })),
            }))
            .unwrap_or_default()
        );
    }

    /// Print the run's summary on stdout (gap-2c87f0), in the run view's
    /// words: how it ended, its tasks, checks, time and spend, where the work
    /// is, and the one thing to do next, as a command to paste.
    pub(super) async fn print_summary(self) {
        use super::run_view::{Outcome, RunModel, Summary, TaskRow};

        let Self {
            workdir,
            plans_dir,
            plans,
            plan_execution_order,
            results,
            plan_unverified_work,
            scheduler,
            graph_task_dispatcher,
            all_succeeded,
            unverified,
            stopped_by,
            total_tasks,
            total_cost_usd,
            rungs,
            skipped_rungs,
            batch,
            batch_close,
            view,
            run_start,
            ..
        } = self;
        let PlanSetResults {
            plan_outcomes,
            plan_task_verdicts,
        } = results;
        let BatchClose {
            promotion,
            merge_command,
            ..
        } = batch_close;
        let label = |plan_id: &str, task_id: &str| {
            view.as_ref()
                .and_then(|view| {
                    view.tasks
                        .iter()
                        .find(|task| task.plan_id == plan_id && task.id == task_id)
                })
                .map_or_else(|| task_id.to_string(), TaskRow::label)
        };
        let failed_plans: Vec<(&str, &'static str)> = plan_execution_order
            .iter()
            .filter(|plan_id| plan_outcomes.get(*plan_id) == Some(&false))
            .map(|plan_id| {
                (
                    plan_id.as_str(),
                    scheduler
                        .outcome(plan_id)
                        .map_or("not started", PlanOutcome::label),
                )
            })
            .collect();
        let outcome = match stopped_by {
            Some(reason) => Outcome::Stopped(stop_sentence(reason).to_string()),
            None if all_succeeded => Outcome::Done,
            None if unverified => Outcome::NotChecked,
            None => Outcome::Failed,
        };
        let mut notes = Vec::new();
        let mut next = None;
        // Work no check ran on is never delivered: say where it is
        // (bug-db89d4).
        for (plan_id, work) in plan_unverified_work {
            let tasks: Vec<String> = work.tasks.iter().map(|task| label(plan_id, task)).collect();
            notes.push(format!(
                "No check ran on the work of {}, so it was not delivered; it is on {}.",
                tasks.join(", "),
                work.branch
            ));
            next.get_or_insert_with(|| work.review_command());
        }
        // Tasks the gaming screen left unchecked (gap-0af587), and checks that
        // changed the person's checkout, not their own worktree (bug-b7d9ad).
        for plan in plans {
            for (task, why) in graph_task_dispatcher.gaming_flags(&plan.id) {
                notes.push(format!("{} was not checked: {why}", label(&plan.id, &task)));
            }
            let written =
                checkout_written_note(workdir, &graph_task_dispatcher.checkout_writes(&plan.id));
            if !written.is_empty() {
                notes.push(written.trim_start_matches(". ").to_string());
            }
        }
        // A set names the plans that did not pass, and how each ended
        // (spec-f830c4, bug-db89d4).
        if plans.len() > 1 && !failed_plans.is_empty() {
            let named: Vec<String> = failed_plans
                .iter()
                .map(|(plan_id, how)| format!("{plan_id} ({how})"))
                .collect();
            notes.push(format!("Plans that did not pass: {}", named.join(", ")));
        }
        // Rungs the probes skipped, and a ladder whose higher rung did better
        // (gap-20301d, gap-3217a0).
        notes.extend(skipped_rungs.iter().map(|rung| rung.line()));
        if let Some(misorder) = &rungs.misordered {
            notes.push(misorder.line.clone());
        }
        // Where the work went (gap-415c54).
        let mut delivered = None;
        if let Some(batch) = batch {
            let receipts: Vec<_> = batch
                .receipts()
                .into_iter()
                .filter(|receipt| receipt.state.is_success() && receipt.merge_commit.is_some())
                .collect();
            if !receipts.is_empty() {
                let changes = batch
                    .changes()
                    .await
                    .map(|changes| format!(": {changes}"))
                    .unwrap_or_default();
                delivered = Some(format!("The work is on its own branch{changes}."));
            }
            // A plan that did not finish delivered its verified tasks only
            // (bug-74164c).
            for receipt in &receipts {
                let partial = receipt
                    .extensions
                    .get(super::batch::PARTIAL_EXTENSION)
                    .and_then(|partial| partial["tasks"].as_array())
                    .map(|tasks| {
                        tasks
                            .iter()
                            .filter_map(serde_json::Value::as_str)
                            .map(|task| label(&receipt.request.plan_id, task))
                            .collect::<Vec<_>>()
                    });
                if let Some(tasks) = partial {
                    notes.push(format!(
                        "{} did not finish: only the work of {} was delivered.",
                        receipt.request.plan_id,
                        tasks.join(", ")
                    ));
                }
            }
            if let Some(promotion) = &promotion {
                notes.push(promotion.summary.clone());
            }
        }
        if next.is_none() {
            next = match &outcome {
                Outcome::Done | Outcome::NotChecked => merge_command.clone(),
                Outcome::Failed => failed_plans
                    .first()
                    .map(|(plan_id, _)| format!("roko diagnose {plan_id}")),
                Outcome::Stopped(_) => Some(format!(
                    "roko run {} --resume-plan",
                    shown_path(workdir, plans_dir)
                )),
            };
        }
        let reason = match &outcome {
            Outcome::Done => None,
            Outcome::Stopped(cause) => Some(format!("{cause}; what passed is kept")),
            Outcome::NotChecked => Some("some of the work had no check run on it".to_string()),
            Outcome::Failed => view.as_ref().and_then(RunModel::first_failure).or_else(|| {
                failed_plans
                    .first()
                    .map(|(plan_id, how)| format!("{plan_id} {how}"))
            }),
        };
        let tasks = view.as_ref().map_or_else(
            || {
                let passed = plan_task_verdicts
                    .values()
                    .map(|counts| counts.passed + counts.already_satisfied)
                    .sum();
                (passed, total_tasks)
            },
            RunModel::progress,
        );
        let cap_usd = match plans {
            [plan] => {
                graph_task_dispatcher
                    .plan_budget_snapshot(&plan.id)
                    .ceiling_usd
            }
            _ => None,
        };
        let summary = Summary {
            outcome,
            reason,
            tasks,
            checks: view.as_ref().map_or((0, 0), RunModel::checks),
            elapsed: run_start.elapsed(),
            spent_usd: total_cost_usd,
            cap_usd,
            delivered,
            notes,
            next,
        };
        let style = crate::term_style::Style::stdout();
        let mut out = std::io::stdout().lock();
        // A blank line between the run's table and its summary.
        if view.is_some() {
            let _ = writeln!(out);
        }
        for line in super::run_view::summary_lines(&summary, style) {
            let _ = writeln!(out, "{line}");
        }
    }
}

/// What the close of a run reads besides its setup, services and plan set.
pub(super) struct CloseInputs<'a> {
    pub(super) workdir: &'a Path,
    pub(super) plans_dir: &'a Path,
    pub(super) run_id: String,
    pub(super) promote: Option<String>,
    pub(super) quiet: bool,
    pub(super) json: bool,
}

/// Close a run whose plan set the driver settled: say why it stopped, close
/// its batch, save its learning and metrics, stop the TUI, then print its
/// summary or `--json` (see the module docs for why in this order). Returns
/// the run's exit.
pub(super) async fn close_run(
    inputs: CloseInputs<'_>,
    setup: RunSetup,
    services: RunServices,
    plan_set: PlanSetRun,
) -> RunExit {
    let CloseInputs {
        workdir,
        plans_dir,
        run_id,
        promote,
        quiet,
        json,
    } = inputs;
    let RunSetup {
        run_start,
        plans,
        plan_execution_order,
        mut run_view,
        ..
    } = setup;
    let RunServices {
        roko_config,
        max_parallel_plans,
        graph_run_config,
        skipped_rungs,
        graph_layout,
        graph_learn_dir,
        cascade_journal,
        knowledge_batch,
        state_hub,
        section_outcomes,
        self_model,
        homeostasis,
        graph_tui_bridge,
        batch,
        graph_task_dispatcher,
        ..
    } = services;
    let PlanSetRun {
        mut tui_session,
        scheduler,
        mut all_succeeded,
        total_output_count,
        plan_outcomes,
        plan_task_verdicts,
        plan_unverified_work,
        stopped_by,
        plan_count,
        total_tasks,
        ..
    } = plan_set;
    if let Some(reason) = stopped_by {
        all_succeeded = false;
        let unstarted = plan_execution_order
            .iter()
            .filter(|plan_id| !plan_outcomes.contains_key(*plan_id))
            .count();
        tracing::warn!(
            signal = reason.label(),
            unstarted,
            "plan run stopped early; resume with --resume-plan"
        );
        let not_started = if unstarted > 0 {
            format!("; {unstarted} plan(s) not started")
        } else {
            String::new()
        };
        graph_tui_bridge.log_event(
            "graph.run_interrupted",
            &format!("{} stopped the run{not_started}", reason.cause()),
        );
    }

    let batch_close = close_batch(
        batch.as_ref(),
        &plans,
        &graph_task_dispatcher,
        promote.as_deref(),
        &mut all_succeeded,
        &graph_tui_bridge,
    )
    .await;

    let plan_outcome_labels = plan_execution_order
        .iter()
        .map(|plan_id| {
            let label = scheduler
                .outcome(plan_id)
                .map_or("not started", PlanOutcome::label);
            (plan_id.clone(), serde_json::Value::from(label))
        })
        .collect::<serde_json::Map<_, _>>();
    let plan_budgets = plans
        .iter()
        .map(|plan| {
            let budget = graph_task_dispatcher.plan_budget_snapshot(&plan.id);
            serde_json::json!({
                "plan_id": plan.id,
                "spent_usd": budget.spent_usd,
                // Of it, what earlier processes of the run spent (bug-b7f6a8).
                "carried_usd": budget.carried_usd,
                "reserved_usd": budget.reserved_usd,
                "ceiling_usd": budget.ceiling_usd,
                "exhausted": budget.exhausted,
                "dispatch_blocked": budget.dispatch_blocked,
            })
        })
        .collect::<Vec<_>>();
    // SPENT (design system §4.8): what the run's plans spent as its hub
    // counts it, the figure every surface reads (find-43f45b).
    let total_cost_usd = run_spent_usd(
        &state_hub.current_snapshot(),
        plans.iter().map(|plan| plan.id.as_str()),
    );

    if let Some(extension_chain) = graph_run_config.extension_chain.as_ref() {
        let mut chain = extension_chain.lock().await;
        for (name, error) in chain.shutdown_all().await {
            tracing::warn!(extension = %name, %error, "extension shutdown failed");
            all_succeeded = false;
        }
    }

    // ── Run summary for the TUI ────────────────────────────────────
    // The TUI closes on its own once the whole plan set is terminal; it is
    // stopped explicitly below once post-run persistence finishes. The tally
    // names how each plan ended, and is an error only when one failed: an
    // unverified, cancelled or blocked plan did not fail (bug-db89d4).
    if !all_succeeded {
        let outcomes = plan_execution_order
            .iter()
            .map(|plan_id| scheduler.outcome(plan_id))
            .collect::<Vec<_>>();
        let message = format!(
            "Graph Engine: {plan_count} plan(s): {}",
            outcome_tally(&outcomes)
        );
        if outcomes.contains(&Some(PlanOutcome::Failed)) {
            state_hub
                .sender()
                .publish(roko_core::DashboardEvent::Error { message });
        } else {
            graph_tui_bridge.log_event("graph.run_outcome", &message);
        }
    }
    save_run_learning(
        &RunLearned {
            workdir,
            roko_config: &roko_config,
            knowledge_batch: knowledge_batch.as_deref(),
            router: graph_run_config
                .cascade_router
                .as_deref()
                .zip(cascade_journal.as_deref()),
            section_outcomes: section_outcomes.as_deref(),
            self_model: self_model.as_deref(),
            homeostasis: homeostasis.as_deref(),
            graph_layout: &graph_layout,
            state_hub: &state_hub,
        },
        &plans,
        &graph_task_dispatcher,
        &plan_execution_order,
        &scheduler,
        stopped_by,
    );
    persist_run_metrics(
        &PlanSetResults {
            plan_outcomes: &plan_outcomes,
            plan_task_verdicts: &plan_task_verdicts,
        },
        &plans,
        &graph_task_dispatcher,
        &run_id,
        run_start,
        total_tasks,
        total_cost_usd,
        &graph_learn_dir,
        &graph_tui_bridge,
    );

    // Restores the terminal (and stderr) before the summary is printed.
    if let Some(mut tui) = tui_session.take() {
        tui.stop();
    }
    // The view leaves its table as the run ended (gap-2c87f0).
    let view = match run_view.take() {
        Some(view) => view.finish().await,
        None => None,
    };

    let rungs = rung_report(&graph_layout, &plans, &graph_task_dispatcher);

    // Each plan's run, by which its records are kept: the run's own id for a
    // single plan's fresh checkpoint, a resumed checkpoint's recorded run, or
    // one run per plan of a set (bug-c872f6).
    let plan_runs: std::collections::BTreeMap<String, String> = plans
        .iter()
        .filter_map(|plan| {
            graph_task_dispatcher
                .plan_run_id(&plan.id)
                .map(|plan_run| (plan.id.clone(), plan_run))
        })
        .collect();
    // An unverified plan is not a failure: the run ends unverified when every
    // plan succeeded or ended unverified (bug-db89d4).
    let outcomes = plan_execution_order
        .iter()
        .map(|plan_id| scheduler.outcome(plan_id))
        .collect::<Vec<_>>();
    let unverified = stopped_by.is_none()
        && !all_succeeded
        && outcomes.contains(&Some(PlanOutcome::Unverified))
        && outcomes.iter().all(|outcome| {
            matches!(
                outcome,
                Some(PlanOutcome::Succeeded | PlanOutcome::Unverified)
            )
        });
    let report = RunReport {
        workdir,
        plans_dir,
        plans: &plans,
        plan_execution_order: &plan_execution_order,
        results: PlanSetResults {
            plan_outcomes: &plan_outcomes,
            plan_task_verdicts: &plan_task_verdicts,
        },
        plan_unverified_work: &plan_unverified_work,
        scheduler: &scheduler,
        graph_task_dispatcher: &graph_task_dispatcher,
        run_id,
        plan_runs,
        all_succeeded,
        unverified,
        stopped_by,
        plan_count,
        total_tasks,
        total_output_count,
        total_cost_usd,
        plan_budgets,
        max_parallel_plans,
        plan_outcome_labels,
        rungs,
        skipped_rungs: &skipped_rungs,
        batch: batch.as_ref(),
        batch_close,
        view,
        run_start,
    };
    if json {
        report.print_json();
    } else if !quiet {
        report.print_summary().await;
    }

    RunExit {
        code: match stopped_by {
            Some(reason) => reason.exit_code(),
            None if all_succeeded => EXIT_SUCCESS,
            None => EXIT_FAILURE,
        },
        unverified,
    }
}
