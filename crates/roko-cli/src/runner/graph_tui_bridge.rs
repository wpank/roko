//! Bridge between the graph engine execution path and the TUI dashboard.
//!
//! The graph engine emits `ObservableEvent` telemetry into the Lens runtime
//! via `TelemetryEventSink`, but does not produce the `DashboardEvent`
//! variants that the TUI consumes. This module maps graph execution
//! lifecycle transitions to `DashboardEvent` publications so the TUI can
//! observe Graph engine plan runs the same way regardless of flags.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use roko_core::dashboard_snapshot::{
    TASK_OUTCOME_ACCEPTED_WITH_FAILURES, TASK_OUTCOME_ALREADY_SATISFIED, TASK_OUTCOME_CANCELLED,
    TASK_OUTCOME_PASSED, TASK_OUTCOME_PASSED_WITH_PREEXISTING_FAILURES, TASK_OUTCOME_UNVERIFIED,
};
use roko_core::{LensScope, ObservableEvent, Signal, TelemetryEventSink};
use roko_graph::cells::task_executor::TaskGateVerdict;
use roko_graph::engine::{GraphOutput, NodeStatus};

use crate::state_hub::StateHubSender;

use super::eta::{Estimate, EtaTask, PlanEta, REFRESH, TaskDurations};
use super::tui_bridge::TuiBridge;

/// Per-plan ETA tracking state shared across polling cycles.
#[derive(Debug)]
struct EtaTracker {
    /// When the plan started executing (used to compute elapsed time).
    started_at: Instant,
    /// Total number of tasks in the plan.
    total: usize,
    /// Number of tasks completed so far (success + failure + skip).
    done: usize,
    /// The plan's tasks, once the runner gave them (gap-c1045f); without them
    /// the estimate stays proportional.
    plan: Option<PlanEta>,
}

impl EtaTracker {
    /// Proportional remaining minutes (at least 1), once at least one task
    /// is done and at least one remains.
    fn eta_minutes(&self) -> Option<u32> {
        let remaining = self.total.saturating_sub(self.done);
        if self.done == 0 || remaining == 0 {
            return None;
        }
        let elapsed_secs = self.started_at.elapsed().as_secs_f64();
        let per_task_secs = elapsed_secs / self.done as f64;
        let eta_minutes = (per_task_secs * remaining as f64 / 60.0).ceil() as u32;
        // Clamp to 1 minute minimum so the display is always useful.
        Some(eta_minutes.max(1))
    }

    /// The plan's time left at `now`: from its tasks and `history` when the
    /// runner gave them (gap-c1045f), else proportional.
    fn estimate(&self, history: &EtaHistory, now: Instant) -> Option<RunEta> {
        match &self.plan {
            Some(plan) => plan
                .estimate(&history.durations, history.slots, now)
                .map(RunEta::Ranged),
            None => self.eta_minutes().map(RunEta::Proportional),
        }
    }
}

/// A plan's time left, as the bridge publishes it.
#[derive(Debug, Clone, PartialEq)]
enum RunEta {
    /// Elapsed / done × remaining minutes, for a plan whose tasks the bridge
    /// does not know.
    Proportional(u32),
    /// From the plan's tasks and how long past tasks took (gap-c1045f).
    Ranged(Estimate),
}

impl RunEta {
    /// Its median seconds, which orders the plans.
    fn median_secs(&self) -> f64 {
        match self {
            Self::Proportional(minutes) => f64::from(*minutes) * 60.0,
            Self::Ranged(estimate) => estimate.p50_secs,
        }
    }
}

/// What the plans' estimates learn from, and when the last one went out
/// (gap-c1045f).
#[derive(Debug, Default)]
struct EtaHistory {
    /// How long past tasks took, this run's included as they pass.
    durations: TaskDurations,
    /// Tasks the run can work on at once.
    slots: usize,
    /// When the bridge last published an estimate.
    published_at: Option<Instant>,
}

/// The run's remaining time: the longest estimate among running plans.
fn largest_eta(
    trackers: &HashMap<String, EtaTracker>,
    history: &EtaHistory,
    now: Instant,
) -> Option<RunEta> {
    trackers
        .values()
        .filter_map(|tracker| tracker.estimate(history, now))
        .max_by(|a, b| a.median_secs().total_cmp(&b.median_secs()))
}

/// `secs` in whole minutes, at least one.
fn whole_minutes(secs: f64) -> u32 {
    ((secs / 60.0).ceil() as u32).max(1)
}

/// Bridges passive observable telemetry into the runner's shared StateHub.
pub struct StateHubTelemetrySink(StateHubSender);

impl StateHubTelemetrySink {
    /// Create a telemetry sink backed by a StateHub sender.
    pub fn new(sender: StateHubSender) -> Self {
        Self(sender)
    }
}

#[async_trait::async_trait]
impl TelemetryEventSink for StateHubTelemetrySink {
    async fn emit(
        &self,
        event: &ObservableEvent,
        ancestry: &[LensScope],
    ) -> roko_core::Result<Vec<Signal>> {
        let errors = self.0.emit_observable(event, ancestry);
        if errors.is_empty() {
            Ok(Vec::new())
        } else {
            Err(roko_core::RokoError::invalid(errors.join("; ")))
        }
    }
}

/// Adapter that maps graph engine lifecycle transitions to `DashboardEvent`
/// publications through the existing [`TuiBridge`].
///
/// Callers construct an instance before starting a graph plan and call its
/// methods at well-defined lifecycle points. ETA tracking is kept per plan
/// behind an internal mutex, so the adapter stays `Sync` and several plans
/// can run at once.
pub struct GraphTuiBridge {
    tui: TuiBridge,
    /// ETA tracking per running plan. Locked before `eta_history`.
    eta: Arc<Mutex<HashMap<String, EtaTracker>>>,
    /// What the estimates learn from (gap-c1045f).
    eta_history: Arc<Mutex<EtaHistory>>,
}

impl GraphTuiBridge {
    /// Create a new bridge wrapping the shared `TuiBridge`.
    pub fn new(tui: TuiBridge) -> Self {
        Self {
            tui,
            eta: Arc::new(Mutex::new(HashMap::new())),
            eta_history: Arc::new(Mutex::new(EtaHistory::default())),
        }
    }

    /// Give the plans' time-left estimates how long past tasks took and the
    /// run's agent slots (gap-c1045f).
    pub fn use_eta_history(&self, durations: TaskDurations, slots: usize) {
        if let Ok(mut history) = self.eta_history.lock() {
            history.durations = durations;
            history.slots = slots;
        }
    }

    /// The tasks of `plan_id`, each with what it waits for, the rung it starts
    /// on and its tier (gap-c1045f). From then on the plan's estimate is the
    /// longest path through its unfinished tasks, published as tasks start and
    /// finish and, through [`Self::refresh_eta`], every minute while they run.
    /// Call it after [`Self::plan_started`].
    pub fn plan_tasks(&self, plan_id: &str, tasks: Vec<EtaTask>) {
        if let Ok(mut guard) = self.eta.lock()
            && let Some(tracker) = guard.get_mut(plan_id)
        {
            tracker.plan = Some(PlanEta::new(tasks));
        }
    }

    /// Publish the run's time left again once [`REFRESH`] has passed since the
    /// last estimate, while a task of a plan with known tasks runs
    /// (gap-c1045f). The status poll calls it on every tick.
    pub fn refresh_eta(&self) {
        let Ok(guard) = self.eta.lock() else {
            return;
        };
        let due = self.eta_history.lock().ok().is_some_and(|history| {
            history
                .published_at
                .is_none_or(|at| at.elapsed() >= REFRESH)
        });
        if !due {
            return;
        }
        let running = guard
            .iter()
            .find(|(_, tracker)| tracker.plan.as_ref().is_some_and(PlanEta::running))
            .map(|(plan_id, _)| plan_id.clone());
        let Some(plan_id) = running else {
            return;
        };
        let eta = self.largest_eta(&guard);
        drop(guard);
        self.publish_eta(&plan_id, eta);
    }

    /// The run's time left over `trackers`, now.
    fn largest_eta(&self, trackers: &HashMap<String, EtaTracker>) -> Option<RunEta> {
        let history = self.eta_history.lock().ok()?;
        largest_eta(trackers, &history, Instant::now())
    }

    /// Publish `eta`, the run's time left, under `plan_id`: a range with its
    /// time and basis for a plan with known tasks, the proportional minutes
    /// otherwise, and `None` to clear it.
    fn publish_eta(&self, plan_id: &str, eta: Option<RunEta>) {
        match eta {
            Some(RunEta::Ranged(estimate)) => self.tui.critical_path_eta_range(
                plan_id,
                whole_minutes(estimate.p50_secs),
                whole_minutes(estimate.p90_secs),
                chrono::Utc::now().timestamp_millis().max(0) as u64,
                estimate.basis,
            ),
            Some(RunEta::Proportional(minutes)) => {
                self.tui.critical_path_eta(plan_id, Some(minutes));
            }
            None => self.tui.critical_path_eta(plan_id, None),
        }
        if let Ok(mut history) = self.eta_history.lock() {
            history.published_at = Some(Instant::now());
        }
    }

    // ── Plan-level events ────────────────────────────────────────────

    /// Emit `PlanStarted` before a graph plan begins execution.
    ///
    /// Also initialises the ETA tracker with the plan's task count and start
    /// time so subsequent `node_completed` calls can compute a proportional
    /// remaining-time estimate.
    pub fn plan_started(&self, plan_id: &str, task_count: usize) {
        self.tui.plan_started(plan_id, task_count);
        if let Ok(mut guard) = self.eta.lock() {
            guard.insert(
                plan_id.to_string(),
                EtaTracker {
                    started_at: Instant::now(),
                    total: task_count,
                    done: 0,
                    plan: None,
                },
            );
        }
    }

    /// Emit `PlanCompleted` after a graph plan finishes, ended with
    /// `outcome` ([`super::tui_bridge::TuiBridge::plan_completed`]).
    pub fn plan_completed(&self, plan_id: &str, outcome: &str) {
        self.tui.plan_completed(plan_id, outcome);
        // Drop the plan's tracker so stale estimates don't linger, and show
        // what the plans still running need (none once the last finishes).
        let remaining = self.eta.lock().ok().and_then(|mut guard| {
            guard.remove(plan_id);
            self.largest_eta(&guard)
        });
        self.publish_eta(plan_id, remaining);
    }

    // ── Node-level events (pre-execution) ────────────────────────────

    /// Emit `TaskStarted` when a graph node begins executing. A plan whose
    /// tasks the bridge knows estimates its time left again (gap-c1045f).
    pub fn node_started(&self, plan_id: &str, node_id: &str, title: &str) {
        self.tui
            .task_started(plan_id, node_id, title, "graph-executing");
        let Ok(mut guard) = self.eta.lock() else {
            return;
        };
        let Some(plan) = guard
            .get_mut(plan_id)
            .and_then(|tracker| tracker.plan.as_mut())
        else {
            return;
        };
        plan.started(node_id, Instant::now());
        let eta = self.largest_eta(&guard);
        drop(guard);
        self.publish_eta(plan_id, eta);
    }

    // ── Node-level events (post-execution) ───────────────────────────

    /// Emit `TaskCompleted` after a graph node finishes (success or failure).
    /// Without a gate verdict, a completed node is reported as unverified.
    ///
    /// Also updates the ETA estimate and publishes a `CriticalPathEtaUpdated`
    /// event so the TUI progress card shows a live remaining-time estimate.
    pub fn node_completed(&self, plan_id: &str, node_id: &str, status: NodeStatus) {
        self.node_completed_with_verdict(plan_id, node_id, status, None);
    }

    /// Emit `TaskCompleted` with an outcome that honours the node's gate
    /// verdict: only a `passed` verdict is reported as a pass.
    pub fn node_completed_with_verdict(
        &self,
        plan_id: &str,
        node_id: &str,
        status: NodeStatus,
        verdict: Option<TaskGateVerdict>,
    ) {
        self.tui
            .task_completed(plan_id, node_id, node_outcome(status, verdict));

        // Update ETA tracking. A plan whose tasks the bridge knows always
        // publishes, and a task that passed teaches the history what a task of
        // its rung and tier takes (gap-c1045f). A proportional plan publishes
        // only when there is a non-trivial estimate: at least one task done
        // and at least one remaining; the TUI progress card's proportional
        // fallback handles the zero-done case, so we skip publishing a None
        // here to keep event volume low. With several plans running, the
        // run's estimate is the longest one.
        let Ok(mut guard) = self.eta.lock() else {
            return;
        };
        let Some(tracker) = guard.get_mut(plan_id) else {
            return;
        };
        tracker.done = tracker.done.saturating_add(1);
        let publish = match tracker.plan.as_mut() {
            Some(plan) => {
                let outcome = node_outcome(status, verdict);
                let passed = outcome == TASK_OUTCOME_PASSED
                    || outcome == TASK_OUTCOME_PASSED_WITH_PREEXISTING_FAILURES;
                let ran = plan.finished(node_id, Instant::now());
                if let Some((rung, tier, secs)) = ran.filter(|_| passed)
                    && let Ok(mut history) = self.eta_history.lock()
                {
                    history.durations.add(rung.as_deref(), tier, secs);
                }
                true
            }
            None => tracker.eta_minutes().is_some(),
        };
        if publish {
            let eta = self.largest_eta(&guard);
            drop(guard);
            self.publish_eta(plan_id, eta);
        }
    }

    // ── Batch post-execution summary ─────────────────────────────────

    /// Emit events from a completed `GraphOutput` for all nodes.
    ///
    /// This is the primary integration point: called once after
    /// `engine.execute()` returns, it retroactively publishes the
    /// per-node events that the TUI needs to render the plan tree and
    /// task progress.
    pub fn emit_graph_output(&self, plan_id: &str, output: &GraphOutput) {
        // Emit per-node results.
        for result in &output.node_results {
            self.node_completed_with_verdict(
                plan_id,
                &result.node_id,
                result.status,
                output.gate_verdicts.get(&result.node_id).copied(),
            );
        }
    }

    // ── Status snapshot polling ──────────────────────────────────────

    /// Poll a live `FlowHandle` and emit events for any nodes whose status
    /// has changed since the last poll.
    ///
    /// Each completed node is reported with its gate verdict, looked up in
    /// the map `gate_verdicts` returns (bug-7e1b6b). It is called once, and
    /// only when some node finished since the last poll.
    ///
    /// Returns the new status map for the next polling cycle.
    ///
    /// Completions are always published before starts so that, when a
    /// predecessor completes and a successor starts in the same 100 ms tick,
    /// `task_completed` always precedes `task_started` in the event stream.
    /// This preserves the causal order visible to the portal's run view.
    pub fn poll_status_changes(
        &self,
        plan_id: &str,
        previous: &HashMap<String, NodeStatus>,
        current: &HashMap<String, NodeStatus>,
        node_titles: &HashMap<String, String>,
        gate_verdicts: impl FnOnce() -> BTreeMap<String, TaskGateVerdict>,
    ) -> Vec<(String, NodeStatus)> {
        // Collect transitions into two buckets so we can emit in the right
        // order regardless of HashMap iteration order.
        let mut completions: Vec<(&String, NodeStatus)> = Vec::new();
        let mut starts: Vec<(&String, NodeStatus)> = Vec::new();

        for (node_id, &new_status) in current {
            let old_status = previous.get(node_id).copied();
            if old_status.map_or(false, |old| old == new_status) {
                continue;
            }
            match new_status {
                NodeStatus::Running => starts.push((node_id, new_status)),
                NodeStatus::Complete
                | NodeStatus::Failed
                | NodeStatus::Skipped
                | NodeStatus::ConditionSkipped => completions.push((node_id, new_status)),
                NodeStatus::Pending => {}
            }
        }

        let verdicts = if completions.is_empty() {
            BTreeMap::new()
        } else {
            gate_verdicts()
        };
        let mut changes = Vec::new();
        // Emit completions first: in a serial DAG a node completing in this
        // tick is always the cause of any successor starting in the same tick.
        for (node_id, new_status) in completions {
            let verdict = verdicts.get(node_id).copied();
            self.node_completed_with_verdict(plan_id, node_id, new_status, verdict);
            changes.push((node_id.clone(), new_status));
        }
        for (node_id, new_status) in starts {
            let title = node_titles
                .get(node_id)
                .map(String::as_str)
                .unwrap_or(node_id);
            self.node_started(plan_id, node_id, title);
            changes.push((node_id.clone(), new_status));
        }
        changes
    }

    /// Report a task that a stop cut off, as `cancelled` rather than failed
    /// (bug-1d09e8).
    pub fn task_cancelled(&self, plan_id: &str, task_id: &str) {
        self.tui
            .task_completed(plan_id, task_id, TASK_OUTCOME_CANCELLED);
    }

    /// Report a task that will not run (gap-f59fe9): blocked by the failed
    /// task `blocked_by`, or not started for `reason`.
    pub fn task_blocked(
        &self,
        plan_id: &str,
        task_id: &str,
        title: &str,
        blocked_by: Option<&str>,
        reason: &str,
    ) {
        self.tui
            .task_blocked(plan_id, task_id, title, blocked_by, reason);
    }

    /// Emit an event log entry for graph engine diagnostics.
    pub fn log_event(&self, event_type: &str, message: &str) {
        self.tui.status(event_type, message);
    }

    /// Emit an error event.
    pub fn error(&self, message: &str) {
        self.tui.error(message);
    }

    /// Publish an event that has no helper here, such as the loop auditor's
    /// `LoopHealth` and `LoopTransition` (5126).
    pub fn publish_event(&self, event: roko_core::DashboardEvent) {
        self.tui.publish_event(event);
    }

    /// The bridge this one publishes through, for a publisher that outlives
    /// a borrow of it, such as a delivery's check events (gap-6b6ec1).
    #[must_use]
    pub fn tui(&self) -> &TuiBridge {
        &self.tui
    }
}

/// Dashboard outcome for a finished node: a completed one's is its verdict's
/// ([`completed_outcome`]).
fn node_outcome(status: NodeStatus, verdict: Option<TaskGateVerdict>) -> &'static str {
    match status {
        NodeStatus::Complete => completed_outcome(verdict),
        NodeStatus::Failed => "failed",
        NodeStatus::Skipped => "skipped",
        NodeStatus::ConditionSkipped => "condition-skipped",
        NodeStatus::Pending | NodeStatus::Running => "unknown",
    }
}

/// The outcome roko reports for a task that completed with gate `verdict`.
///
/// Only a `passed` verdict is reported as passed. One whose verify steps
/// passed apart from tests that failed on the plan run's start commit too
/// says so (gap-161be1). One whose work was already there, so its verify
/// steps passed on a tree its attempt left unchanged, is `already_satisfied`
/// (gap-9eb1e1). A forced accept is accepted-with-failures, and a task that
/// completed without a verify step judging it is unverified (bug-7e1b6b).
/// `roko status`, `roko plan status` and `roko diagnose` read a verdict the
/// run recorded as this outcome, so its tasks count alike live and from its
/// checkpoint (bug-d7afee).
pub(crate) const fn completed_outcome(verdict: Option<TaskGateVerdict>) -> &'static str {
    match verdict {
        Some(TaskGateVerdict::Passed) => TASK_OUTCOME_PASSED,
        Some(TaskGateVerdict::PassedWithPreexistingFailures) => {
            TASK_OUTCOME_PASSED_WITH_PREEXISTING_FAILURES
        }
        Some(TaskGateVerdict::AlreadySatisfied) => TASK_OUTCOME_ALREADY_SATISFIED,
        Some(TaskGateVerdict::ForcedAccept) => TASK_OUTCOME_ACCEPTED_WITH_FAILURES,
        Some(TaskGateVerdict::Unverified) | None => TASK_OUTCOME_UNVERIFIED,
    }
}

/// Collect node ID to title mappings from plan tasks for status polling.
///
/// Used by the graph execution path to build the title lookup table
/// that `poll_status_changes` needs.
pub fn build_node_title_map(
    tasks: &[(String, roko_graph::convert::PlanTaskInfo)],
) -> HashMap<String, String> {
    tasks
        .iter()
        .map(|(id, info)| (id.clone(), info.title.clone()))
        .collect()
}

/// Emit the full lifecycle events for a synchronous graph plan execution.
///
/// This is a convenience wrapper that emits `PlanStarted`, per-node
/// status from the output, and `PlanCompleted` in one call. Used by
/// `cmd_plan_run_engine` after `engine.execute()` returns.
pub fn emit_plan_lifecycle(
    bridge: &GraphTuiBridge,
    plan_id: &str,
    _task_count: usize,
    output: &GraphOutput,
    execution_succeeded: bool,
) {
    // PlanStarted was already emitted before execute(); emit results.
    bridge.emit_graph_output(plan_id, output);
    bridge.plan_completed(
        plan_id,
        if execution_succeeded {
            "succeeded"
        } else {
            "failed"
        },
    );
}

/// Compute a `NodeStatus`-keyed summary from graph output for efficiency
/// event reporting.
pub fn status_summary(output: &GraphOutput) -> StatusSummary {
    let mut complete = 0usize;
    let mut failed = 0usize;
    let mut skipped = 0usize;
    let mut total_duration_ms = 0u64;

    for result in &output.node_results {
        match result.status {
            NodeStatus::Complete => complete += 1,
            NodeStatus::Failed => failed += 1,
            NodeStatus::Skipped | NodeStatus::ConditionSkipped => skipped += 1,
            NodeStatus::Pending | NodeStatus::Running => {}
        }
        total_duration_ms += result.duration.as_millis() as u64;
    }

    StatusSummary {
        total: output.node_results.len(),
        complete,
        failed,
        skipped,
        total_duration_ms,
    }
}

/// Aggregate status counts from a graph execution.
#[derive(Debug, Clone, Copy)]
pub struct StatusSummary {
    pub total: usize,
    pub complete: usize,
    pub failed: usize,
    pub skipped: usize,
    pub total_duration_ms: u64,
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use roko_graph::engine::{NodeResult, NodeTiming};

    use super::*;
    use crate::state_hub::StateHub;

    fn make_bridge() -> (StateHub, GraphTuiBridge) {
        let hub = StateHub::default_capacity();
        let tui = TuiBridge::new(hub.sender());
        let bridge = GraphTuiBridge::new(tui);
        (hub, bridge)
    }

    fn make_node_result(node_id: &str, status: NodeStatus, duration_ms: u64) -> NodeResult {
        NodeResult {
            node_id: node_id.to_string(),
            cell_type: "task-executor".to_string(),
            status,
            duration: Duration::from_millis(duration_ms),
            error: None,
            output_count: 1,
            is_stub: false,
            blocked_by: None,
            timing: NodeTiming::default(),
        }
    }

    #[test]
    fn eta_follows_the_plans_still_running() {
        let (hub, bridge) = make_bridge();
        let mut sub = hub.subscribe_events_from(0);
        let etas = |sub: &mut crate::state_hub::StateHubSubscription| {
            let mut etas = Vec::new();
            while let Ok(envelope) = sub.live.try_recv() {
                if let roko_core::DashboardEvent::CriticalPathEtaUpdated {
                    plan_id,
                    eta_minutes,
                    ..
                } = envelope.payload
                {
                    etas.push((plan_id, eta_minutes));
                }
            }
            etas
        };

        bridge.plan_started("plan-a", 2);
        bridge.plan_started("plan-b", 3);
        bridge.node_completed("plan-b", "T1", NodeStatus::Complete);
        assert_eq!(etas(&mut sub), [("plan-b".to_string(), Some(1))]);

        // plan-b still has work left, so finishing plan-a keeps an estimate.
        bridge.plan_completed("plan-a", "succeeded");
        assert_eq!(etas(&mut sub), [("plan-a".to_string(), Some(1))]);

        bridge.plan_completed("plan-b", "succeeded");
        assert_eq!(etas(&mut sub), [("plan-b".to_string(), None)]);
    }

    /// gap-c1045f: a plan whose tasks the bridge knows publishes a range, with
    /// when it was computed and what it rests on, when a task starts and when
    /// one finishes; a refresh right after an estimate waits its minute.
    #[test]
    fn a_plan_with_known_tasks_publishes_a_range() {
        use roko_core::task::TaskTier;

        let (hub, bridge) = make_bridge();
        let mut sub = hub.subscribe_events_from(0);
        // No past task: each task is a guess of ten minutes.
        bridge.use_eta_history(TaskDurations::new(Vec::new(), 600.0), 2);
        bridge.plan_started("plan", 2);
        let task = |id: &str, depends_on: &[&str]| EtaTask {
            id: id.to_string(),
            depends_on: depends_on.iter().map(|dep| (*dep).to_string()).collect(),
            rung: Some("mid".to_string()),
            tier: TaskTier::Focused,
        };
        bridge.plan_tasks("plan", vec![task("T1", &[]), task("T2", &["T1"])]);
        bridge.node_started("plan", "T1", "first");
        bridge.refresh_eta();
        bridge.node_completed_with_verdict(
            "plan",
            "T1",
            NodeStatus::Complete,
            Some(TaskGateVerdict::Passed),
        );

        let mut etas = Vec::new();
        while let Ok(envelope) = sub.live.try_recv() {
            if let roko_core::DashboardEvent::CriticalPathEtaUpdated {
                eta_minutes,
                eta_p90_minutes,
                computed_at_ms,
                basis,
                ..
            } = envelope.payload
            {
                let p90 = eta_p90_minutes.expect("a range");
                assert!(p90 > eta_minutes.expect("a median"), "{p90}");
                assert!(computed_at_ms.is_some_and(|ms| ms > 0));
                let basis = basis.expect("a basis");
                etas.push((eta_minutes, basis.source, basis.tasks));
            }
        }
        assert_eq!(
            etas,
            [
                (Some(20), "guess".to_string(), 0),
                (Some(10), "guess".to_string(), 0),
            ],
            "T1 and T2 in a row, then T2; the refresh waited"
        );
    }

    #[test]
    fn plan_lifecycle_emits_all_events() {
        let (hub, bridge) = make_bridge();
        let mut sub = hub.subscribe_events_from(0);

        bridge.plan_started("test-plan", 3);

        let output = GraphOutput {
            graph_name: "test-plan".to_string(),
            success: true,
            node_results: vec![
                make_node_result("T01", NodeStatus::Complete, 100),
                make_node_result("T02", NodeStatus::Complete, 200),
                make_node_result("T03", NodeStatus::Skipped, 0),
            ],
            total_duration: Duration::from_millis(300),
            gate_verdicts: Default::default(),
        };

        emit_plan_lifecycle(&bridge, "test-plan", 3, &output, true);

        // Collect all events.
        let mut events = Vec::new();
        while let Ok(envelope) = sub.live.try_recv() {
            events.push(envelope.payload);
        }

        // PlanStarted + 3×TaskCompleted + 2×CriticalPathEtaUpdated (T01+T02 have
        // remaining tasks; T03 is the last so no ETA) + PlanCompleted +
        // CriticalPathEtaUpdated(None) from plan_completed = 8.
        assert_eq!(events.len(), 8, "expected 8 events, got {}", events.len());
    }

    #[test]
    fn forced_accept_verdict_is_not_reported_as_passed() {
        let (hub, bridge) = make_bridge();
        let mut sub = hub.subscribe_events_from(0);
        let output = GraphOutput {
            graph_name: "test-plan".to_string(),
            success: true,
            node_results: vec![
                make_node_result("T01", NodeStatus::Complete, 100),
                make_node_result("T02", NodeStatus::Complete, 100),
            ],
            total_duration: Duration::from_millis(200),
            gate_verdicts: [
                ("T01".to_string(), TaskGateVerdict::Passed),
                ("T02".to_string(), TaskGateVerdict::ForcedAccept),
            ]
            .into_iter()
            .collect(),
        };

        bridge.emit_graph_output("test-plan", &output);

        let mut outcomes = HashMap::new();
        while let Ok(envelope) = sub.live.try_recv() {
            if let roko_core::DashboardEvent::TaskCompleted {
                task_id, outcome, ..
            } = envelope.payload
            {
                outcomes.insert(task_id, outcome);
            }
        }
        assert_eq!(outcomes.get("T01").map(String::as_str), Some("passed"));
        assert_eq!(
            outcomes.get("T02").map(String::as_str),
            Some(TASK_OUTCOME_ACCEPTED_WITH_FAILURES)
        );
        // bug-7e1b6b: a task no verify step judged is unverified, not passed.
        for verdict in [Some(TaskGateVerdict::Unverified), None] {
            assert_eq!(
                node_outcome(NodeStatus::Complete, verdict),
                TASK_OUTCOME_UNVERIFIED
            );
        }
    }

    /// gap-161be1: a task that passed only over tests that failed before the
    /// run says so, and still counts as passed.
    #[test]
    fn passed_with_preexisting_failures_is_its_own_outcome() {
        let outcome = node_outcome(
            NodeStatus::Complete,
            Some(TaskGateVerdict::PassedWithPreexistingFailures),
        );
        assert_eq!(outcome, "passed_with_preexisting_failures");
        assert_eq!(
            roko_core::dashboard_snapshot::classify_task_outcome(outcome),
            roko_core::dashboard_snapshot::TaskOutcomeClass::Passed
        );
    }

    /// gap-9eb1e1: a task whose work was already there is its own outcome.
    #[test]
    fn already_satisfied_verdict_is_not_reported_as_passed() {
        assert_eq!(
            node_outcome(
                NodeStatus::Complete,
                Some(TaskGateVerdict::AlreadySatisfied),
            ),
            "already_satisfied"
        );
    }

    #[test]
    fn status_summary_counts_correctly() {
        let output = GraphOutput {
            graph_name: "test".to_string(),
            success: false,
            node_results: vec![
                make_node_result("T01", NodeStatus::Complete, 100),
                make_node_result("T02", NodeStatus::Failed, 50),
                make_node_result("T03", NodeStatus::Skipped, 0),
                make_node_result("T04", NodeStatus::ConditionSkipped, 0),
                make_node_result("T05", NodeStatus::Complete, 200),
            ],
            total_duration: Duration::from_millis(350),
            gate_verdicts: Default::default(),
        };

        let summary = status_summary(&output);
        assert_eq!(summary.total, 5);
        assert_eq!(summary.complete, 2);
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.skipped, 2);
        assert_eq!(summary.total_duration_ms, 350);
    }

    #[test]
    fn poll_detects_status_transitions() {
        let (hub, bridge) = make_bridge();
        let mut sub = hub.subscribe_events_from(0);

        let previous: HashMap<String, NodeStatus> = [
            ("T01".to_string(), NodeStatus::Pending),
            ("T02".to_string(), NodeStatus::Running),
        ]
        .into_iter()
        .collect();

        let current: HashMap<String, NodeStatus> = [
            ("T01".to_string(), NodeStatus::Running),
            ("T02".to_string(), NodeStatus::Complete),
        ]
        .into_iter()
        .collect();

        let titles: HashMap<String, String> = [
            ("T01".to_string(), "First task".to_string()),
            ("T02".to_string(), "Second task".to_string()),
        ]
        .into_iter()
        .collect();

        let changes =
            bridge.poll_status_changes("plan-1", &previous, &current, &titles, BTreeMap::new);
        assert_eq!(changes.len(), 2);

        let mut events = Vec::new();
        while let Ok(envelope) = sub.live.try_recv() {
            events.push(envelope.payload);
        }
        // T01: Pending→Running = TaskStarted, T02: Running→Complete = TaskCompleted.
        assert_eq!(events.len(), 2);
    }

    /// bug-7e1b6b: each task that finishes is reported with the outcome its
    /// gate verdict earns, so only a verified pass counts as passed.
    #[test]
    fn poll_reports_each_completion_with_its_gate_verdict() {
        let (hub, bridge) = make_bridge();
        let mut sub = hub.subscribe_events_from(0);
        let running: HashMap<String, NodeStatus> = ["T1", "T2", "T3", "T4"]
            .into_iter()
            .map(|id| (id.to_string(), NodeStatus::Running))
            .collect();
        let finished: HashMap<String, NodeStatus> = [
            ("T1", NodeStatus::Complete),
            ("T2", NodeStatus::Complete),
            ("T3", NodeStatus::Failed),
            ("T4", NodeStatus::Skipped),
        ]
        .into_iter()
        .map(|(id, status)| (id.to_string(), status))
        .collect();
        let verdicts = || BTreeMap::from([("T1".to_string(), TaskGateVerdict::Passed)]);

        // Nothing finished yet: the verdicts are not read.
        bridge.poll_status_changes("plan-1", &running, &running, &HashMap::new(), || {
            panic!("no node finished")
        });
        bridge.poll_status_changes("plan-1", &running, &finished, &HashMap::new(), verdicts);

        let mut outcomes = BTreeMap::new();
        while let Ok(envelope) = sub.live.try_recv() {
            if let roko_core::DashboardEvent::TaskCompleted {
                task_id, outcome, ..
            } = envelope.payload
            {
                outcomes.insert(task_id, outcome);
            }
        }
        let outcomes: Vec<_> = outcomes
            .iter()
            .map(|(id, o)| (id.as_str(), o.as_str()))
            .collect();
        assert_eq!(
            outcomes,
            [
                ("T1", "passed"),
                ("T2", TASK_OUTCOME_UNVERIFIED),
                ("T3", "failed"),
                ("T4", "skipped"),
            ]
        );
    }

    /// bug-151964: a task replayed from a checkpoint goes from unseen straight
    /// to `Complete`, so the stream carries its `TaskCompleted` without a
    /// `TaskStarted`. The snapshot still lists it and counts it done.
    #[test]
    fn replayed_task_counts_as_done() {
        let (hub, bridge) = make_bridge();
        let mut sub = hub.subscribe_events_from(0);
        bridge.plan_started("plan-1", 2);

        // T1 is replayed; T2 runs.
        let running = HashMap::from([("T2".to_string(), NodeStatus::Running)]);
        let finished = HashMap::from([
            ("T1".to_string(), NodeStatus::Complete),
            ("T2".to_string(), NodeStatus::Complete),
        ]);
        bridge.poll_status_changes(
            "plan-1",
            &HashMap::new(),
            &running,
            &HashMap::new(),
            BTreeMap::new,
        );
        bridge.poll_status_changes("plan-1", &running, &finished, &HashMap::new(), || {
            BTreeMap::from([
                ("T1".to_string(), TaskGateVerdict::Passed),
                ("T2".to_string(), TaskGateVerdict::Passed),
            ])
        });

        let mut snapshot = roko_core::dashboard_snapshot::DashboardSnapshot::default();
        let mut started = Vec::new();
        while let Ok(envelope) = sub.live.try_recv() {
            if let roko_core::DashboardEvent::TaskStarted { task_id, .. } = &envelope.payload {
                started.push(task_id.clone());
            }
            snapshot.apply(&envelope.payload);
        }
        assert_eq!(started, ["T2"], "the replayed task never starts");
        assert!(snapshot.tasks.contains_key("plan-1/T1"), "{snapshot:?}");
        assert!(snapshot.tasks.contains_key("plan-1/T2"), "{snapshot:?}");
        assert_eq!(snapshot.plans["plan-1"].tasks_done, 2);
    }

    #[test]
    fn build_node_title_map_collects_titles() {
        let tasks = vec![(
            "T01".to_string(),
            roko_graph::convert::PlanTaskInfo {
                title: "First".to_string(),
                description: None,
                role: None,
                tier: "focused".to_string(),
                model_hint: None,
                files: Vec::new(),
                depends_on: Vec::new(),
                depends_on_plan: Vec::new(),
                timeout_secs: 60,
                max_retries: 0,
                domain: None,
                sequence: 0,
                full_config_json: serde_json::Value::Null,
            },
        )];

        let map = build_node_title_map(&tasks);
        assert_eq!(map.get("T01").map(String::as_str), Some("First"));
    }
}
