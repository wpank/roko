//! `--log-file` JSONL recorder for Graph plan runs.
//!
//! A Graph run publishes its plan-set, lifecycle, agent, and gate events to
//! its StateHub. [`run_recorded`] subscribes to that hub before the run
//! starts and writes one JSON line per event until the run returns:
//!
//! ```text
//! {"type":"run.started","run_id":R,"timestamp_ms":..,"plan_ids":[..],"total_tasks":N,..}
//! {"type":"dashboard.task_started","run_id":R,"seq":N,"ts_millis":..,"event":{"type":"task_started",..}}
//! {"type":"log.lagged","run_id":R,"skipped":N}
//! {"type":"run.completed","run_id":R,"timestamp_ms":..,"outcome":"failed","exit_code":1,..}
//! ```
//!
//! Exactly one `run.started` and one `run.completed` line bracket the events,
//! and every line carries the same `run_id` (`ROKO_EVIDENCE_RUN_ID` when set).
//! That is the contract `scripts/run_evidence.py --require-events` checks for
//! `./dev.sh fast`. `run.started` is written when the recorder opens, before
//! the run publishes anything, and names the plans the run executes
//! ([`RunPlanSet`]). A `log.lagged` line counts events the recorder missed
//! because it fell behind the hub's broadcast buffer.
//!
//! The log holds no agent or gate output text, because evidence bundles keep
//! derived data only. Each text field is replaced by its size and hash:
//! `agent_output` gives `content_bytes`, `content_lines` and `content_sha256`
//! (plus `stream_kind` for a TUI stream record), and streamed gate and task
//! output lines are replaced the same way, as are model text elsewhere (a
//! `retry_feedback`'s diagnosis, a `knowledge_written` lesson) and a
//! `retry_feedback`'s error lines. A `gate_result` also keeps
//! `output_text_excerpt`, the redacted last 240 bytes of its output, which
//! end with how a failed step ended (`✗ timed out after 600000 ms`).
//!
//! Every run, with or without `--log-file`, also records its events in the
//! workspace event log, `.roko/events.jsonl` ([`WorkspaceEventLog`]).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::future::Future;
use std::io::{BufWriter, Write as _};
use std::path::Path;
use std::pin::Pin;
use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow};
use chrono::{DateTime, Utc};
use roko_core::DashboardEvent;
use roko_core::obs::LogScrubber;
use roko_runtime::event_bus::Envelope;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio::sync::oneshot;

use super::plan_runner::{
    GraphPlanRunParams, PlanRunInterrupt, PlanRunInterruptHandle, compute_plan_run_set,
    run_graph_plan_in_run, run_graph_plan_observed,
};
use crate::exit_codes::EXIT_SUCCESS;
use crate::runner::tui_bridge::STREAM_RECORD_PREFIX;
use crate::runner::types::{RunOutcome, RunnerEvent};
use crate::state_hub::StateHub;

// ── Event tap ────────────────────────────────────────────────────────────

/// What an [`EventTap`] receives from its hub.
pub enum Tapped<'a> {
    /// One published event.
    Event(&'a Envelope<DashboardEvent>),
    /// The tap fell behind the hub's broadcast buffer and missed this many
    /// events.
    Lagged(u64),
}

/// Folds every event a hub publishes, from the moment the tap is spawned
/// until [`EventTap::finish`], into a state value.
///
/// The tap reads on a task of its own, so a long run cannot overflow the
/// hub's broadcast buffer between reads. Dropping an unfinished tap stops it.
pub struct EventTap<S> {
    stop: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<S>>,
}

impl<S: Send + 'static> EventTap<S> {
    /// Subscribe to `hub` now and fold its events into `state`.
    pub fn spawn<F>(hub: &StateHub, state: S, mut on_event: F) -> Self
    where
        F: FnMut(&mut S, Tapped<'_>) + Send + 'static,
    {
        let mut events = hub.subscribe_events();
        let (stop, mut stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let mut state = state;
            loop {
                tokio::select! {
                    biased;
                    received = events.recv() => match received {
                        Ok(envelope) => on_event(&mut state, Tapped::Event(&envelope)),
                        Err(RecvError::Lagged(skipped)) => {
                            on_event(&mut state, Tapped::Lagged(skipped));
                        }
                        Err(RecvError::Closed) => return state,
                    },
                    _ = &mut stopped => break,
                }
            }
            // Take whatever was published before the stop request.
            loop {
                match events.try_recv() {
                    Ok(envelope) => on_event(&mut state, Tapped::Event(&envelope)),
                    Err(TryRecvError::Lagged(skipped)) => {
                        on_event(&mut state, Tapped::Lagged(skipped));
                    }
                    Err(TryRecvError::Empty | TryRecvError::Closed) => return state,
                }
            }
        });
        Self {
            stop: Some(stop),
            task: Some(task),
        }
    }

    /// Consume every event published so far, stop, and return the state.
    pub async fn finish(mut self) -> anyhow::Result<S> {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let task = self
            .task
            .take()
            .ok_or_else(|| anyhow!("event tap already finished"))?;
        task.await.context("event tap task failed")
    }
}

impl<S> Drop for EventTap<S> {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

// ── JSONL run log ────────────────────────────────────────────────────────

/// Run `params` with its `--log-file` recorder attached (see the module
/// docs), as the run `run_id` when its caller names it (bug-fa4d25). The
/// inner run gets the recorder's hub and no `log_file`.
///
/// [`run_graph_plan_in_run`] hands every run with a `log_file` to this
/// function.
pub(crate) fn run_recorded(
    mut params: GraphPlanRunParams,
    run_id: Option<String>,
) -> Pin<Box<dyn Future<Output = anyhow::Result<i32>> + Send>> {
    Box::pin(async move {
        let Some(path) = params.output.log_file.take() else {
            return run_graph_plan_in_run(params, run_id).await;
        };
        let path = params.workdir.join(path);
        let hub = params
            .state_hub
            .get_or_insert_with(crate::state_hub::shared_state_hub)
            .clone();
        // The run's stop handle, so `run.completed` can name what stopped it.
        let interrupt = params
            .interrupt
            .get_or_insert_with(PlanRunInterruptHandle::default)
            .clone();
        // The log, `status.json` and the workspace event log name the run
        // alike: as its caller named it, else by a new id.
        let observed_run_id = graph_run_id(run_id.as_deref());
        let plans = RunPlanSet::of_run(&params);
        let log = RunEventLog::open_for_run(
            &path,
            &hub,
            params.resume_plan.is_some(),
            observed_run_id.clone(),
            &plans,
        )
        .with_context(|| format!("open --log-file {}", path.display()))?
        .with_interrupt(interrupt);
        let result = run_graph_plan_observed(params, run_id, observed_run_id).await;
        if let Err(error) = log.finish(&result).await {
            tracing::warn!(
                path = %path.display(),
                error = %format!("{error:#}"),
                "--log-file is incomplete"
            );
        }
        result
    })
}

/// A run's `--log-file` recorder: an [`EventTap`] that writes JSONL.
pub struct RunEventLog {
    tap: EventTap<EventLogWriter>,
    /// The run's stop handle; `run.completed` names the stop it recorded.
    interrupt: Option<PlanRunInterruptHandle>,
}

impl RunEventLog {
    /// Create (or truncate) `path` and start recording `hub`'s events under a
    /// new run id ([`graph_run_id`]), for a run whose plans are not known:
    /// its `run.started` names none.
    pub fn open(path: &Path, hub: &StateHub, resumed: bool) -> std::io::Result<Self> {
        Self::open_for_run(
            path,
            hub,
            resumed,
            graph_run_id(None),
            &RunPlanSet::default(),
        )
    }

    /// [`Self::open`] for the run `run_id`, which executes `plans`: its
    /// `run.started` line is written now, before the run publishes anything.
    pub fn open_for_run(
        path: &Path,
        hub: &StateHub,
        resumed: bool,
        run_id: String,
        plans: &RunPlanSet,
    ) -> std::io::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let out = BufWriter::new(File::create(path)?);
        let mut writer = EventLogWriter {
            out,
            run_id,
            scrubber: output_scrubber(),
            started_at: Utc::now(),
            resumed,
            task_outcomes: BTreeMap::new(),
            agent_calls: 0,
            open_agents: BTreeSet::new(),
            events: 0,
            skipped: 0,
            write_error: None,
        };
        writer.write_start(plans);
        if let Some(error) = writer.write_error.take() {
            return Err(error);
        }
        Ok(Self {
            tap: EventTap::spawn(hub, writer, EventLogWriter::record),
            interrupt: None,
        })
    }

    /// Let `run.completed` name what stopped the run (`SIGTERM`, `deadline`,
    /// ...), as `interrupt` records it (gap-9efe8e): a FAST deadline exits
    /// with SIGTERM's status.
    #[must_use]
    pub fn with_interrupt(mut self, interrupt: PlanRunInterruptHandle) -> Self {
        self.interrupt = Some(interrupt);
        self
    }

    /// Write the events published so far, then the `run.completed` line for
    /// the run's `result`.
    pub async fn finish(self, result: &anyhow::Result<i32>) -> anyhow::Result<()> {
        let stopped_by = self
            .interrupt
            .as_ref()
            .and_then(PlanRunInterruptHandle::requested);
        let mut writer = self.tap.finish().await?;
        writer.write_end(result, stopped_by);
        match writer.write_error.take() {
            Some(error) => Err(error.into()),
            None => Ok(()),
        }
    }
}

/// What a recorded run's `run.started` line says about its plans.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunPlanSet {
    /// The plans' ids, in the order the run executes them.
    pub plan_ids: Vec<String>,
    /// How many tasks the plans hold, all together.
    pub total_tasks: usize,
}

impl RunPlanSet {
    /// The plans a run of `params` executes, worked out before it starts as
    /// the run selects them ([`compute_plan_run_set`]): the set its
    /// `PlanSetLoaded` announces, which comes only after the plan-load spec
    /// gate's events, and never for a run the gate refuses (bug-bd261a).
    /// Empty when the plans cannot be selected: the run then stops on the
    /// same error before it executes anything.
    fn of_run(params: &GraphPlanRunParams) -> Self {
        match compute_plan_run_set(
            &params.workdir,
            &params.plans_dir,
            params.only_plans.as_deref(),
        ) {
            Ok(plans) => Self {
                total_tasks: plans.iter().map(|plan| plan.tasks.tasks.len()).sum(),
                plan_ids: plans.into_iter().map(|plan| plan.id).collect(),
            },
            Err(error) => {
                tracing::debug!(
                    error = %format!("{error:#}"),
                    "the run's plans could not be selected; its run.started names none"
                );
                Self::default()
            }
        }
    }
}

/// The evidence collector's run id (`ROKO_EVIDENCE_RUN_ID`) when a run is
/// recorded under `scripts/run_evidence.py`. The run's `--log-file` lines and
/// its `status.json` carry it, so the collector can tell them from other
/// runs' records.
pub(crate) fn evidence_run_id() -> Option<String> {
    std::env::var("ROKO_EVIDENCE_RUN_ID")
        .ok()
        .filter(|id| !id.trim().is_empty())
}

/// The id a Graph run's records name it by: the evidence collector's
/// ([`evidence_run_id`]), else the caller's `run_id`, else a new
/// `graph-<uuid>`.
pub(crate) fn graph_run_id(run_id: Option<&str>) -> String {
    evidence_run_id()
        .or_else(|| run_id.map(str::to_string))
        .unwrap_or_else(|| format!("graph-{}", uuid::Uuid::new_v4()))
}

// ── Workspace event log ──────────────────────────────────────────────────

/// Records a Graph run's hub events in the workspace event log,
/// `.roko/events.jsonl`, and in the run's derived index,
/// `.roko/events-by-run/<sha256(run id)>.jsonl`, whether or not it has a
/// `--log-file` (bug-230de6). A dashboard in another terminal, serve's gate
/// evidence, the runs route and `roko doctor` read them.
///
/// Each line is the [`DashboardEvent`] as the hub publishes it, the format
/// the TUI replays, with the run's `run_id` added, by which the index is
/// derived and repaired. A hub that writes the workspace log itself (serve's,
/// see [`StateHub::persists_events`]) gets the index only. Plan, task, gate
/// and run lifecycle events are synced and flush the index; the rest are
/// appended without a sync per line. Of those, what a host shows as it
/// happens, agent output above all, flushes the index too (bug-966cf7);
/// heartbeats, efficiency rows and gate or task output lines reach it at the
/// latest with the first row `INDEX_FLUSH_INTERVAL` after its last flush
/// (bug-0b997a).
pub(crate) struct WorkspaceEventLog {
    tap: EventTap<WorkspaceLogWriter>,
}

impl WorkspaceEventLog {
    /// Start recording `hub`'s events for the run `run_id` in `workdir`;
    /// `None` when its `.roko` directories cannot be created.
    pub(crate) fn spawn(hub: &StateHub, workdir: &Path, run_id: String) -> Option<Self> {
        let paths = crate::runner::persist::PersistPaths::from_workdir(workdir)
            .inspect_err(|error| {
                tracing::warn!(error = %format!("{error:#}"), "the run's events are not recorded");
            })
            .ok()?;
        let writer = WorkspaceLogWriter {
            paths,
            serve_plan: serve_plan_id(&run_id),
            run_id,
            plans: None,
            index_only: hub.persists_events(),
            failed: false,
            last_flush: Instant::now(),
        };
        Some(Self {
            tap: EventTap::spawn(hub, writer, WorkspaceLogWriter::record),
        })
    }

    /// Record the events published so far, flush the run's index, and stop.
    pub(crate) async fn finish(self) {
        let flushed = self.tap.finish().await.and_then(|writer| {
            crate::runner::persist::flush_run_index(&writer.paths, &writer.run_id)
        });
        if let Err(error) = flushed {
            tracing::warn!(
                error = %format!("{error:#}"),
                "the run's event log is incomplete"
            );
        }
    }
}

/// How long a run's index may hold rows that are not lifecycle events before
/// the next row flushes them (bug-0b997a). An agent turn writes no lifecycle
/// row, so without it a reader following a live run (the per-run stream, the
/// run's events, a chat host's run card) saw nothing until the turn ended.
const INDEX_FLUSH_INTERVAL: Duration = Duration::from_secs(1);

/// Writer state folded by a [`WorkspaceEventLog`]'s tap.
struct WorkspaceLogWriter {
    paths: crate::runner::persist::PersistPaths,
    run_id: String,
    /// The plans the run executes, from its `PlanSetLoaded`, which a Graph run
    /// publishes before any plan starts; `None` until then.
    plans: Option<BTreeSet<String>>,
    /// The plan `roko serve` names a one-shot run's own events after
    /// (`run-<first 8 of the run id>`).
    serve_plan: String,
    /// The hub writes `.roko/events.jsonl` itself.
    index_only: bool,
    /// A write failed, and was reported.
    failed: bool,
    /// When the run's index was last flushed.
    last_flush: Instant,
}

impl WorkspaceLogWriter {
    fn record(&mut self, tapped: Tapped<'_>) {
        let (event, ts_millis) = match tapped {
            Tapped::Event(envelope) => (&envelope.payload, envelope.ts_millis),
            Tapped::Lagged(skipped) => {
                tracing::warn!(
                    run_id = %self.run_id,
                    skipped,
                    "the run's event log fell behind and missed events"
                );
                return;
            }
        };
        if !crate::state_hub::should_persist(event) {
            return;
        }
        let mut line = serde_json::to_value(event).unwrap_or_default();
        if !self.owns(event, &line) {
            return;
        }
        if let Some(fields) = line.as_object_mut() {
            fields
                .entry("run_id")
                .or_insert_with(|| serde_json::json!(self.run_id));
            // When the hub published it, as `/api/events` reports it, so the run's
            // summary and a replayed timeline can say when things happened
            // (bug-28aae1).
            fields
                .entry("ts_millis")
                .or_insert_with(|| serde_json::json!(ts_millis));
        }
        let lifecycle = is_lifecycle_event(event);
        let flush_index = lifecycle
            || shown_as_it_happens(event)
            || self.last_flush.elapsed() >= INDEX_FLUSH_INTERVAL;
        if flush_index {
            self.last_flush = Instant::now();
        }
        let result = if self.index_only {
            crate::runner::persist::append_run_index_event(
                &self.paths,
                &self.run_id,
                &line,
                flush_index,
            )
        } else {
            let durability = if lifecycle {
                crate::runner::persist::EventDurability::Durable
            } else {
                crate::runner::persist::EventDurability::Relaxed
            };
            crate::runner::persist::append_run_scoped_event(
                &self.paths,
                &self.run_id,
                &line,
                durability,
                flush_index,
            )
        };
        if let Err(error) = result
            && !std::mem::replace(&mut self.failed, true)
        {
            tracing::warn!(
                run_id = %self.run_id,
                error = %format!("{error:#}"),
                "the run's event log could not be written"
            );
        }
    }
}

impl WorkspaceLogWriter {
    /// Whether `event`, serialized as `line`, is this run's (bug-09e21e).
    /// Every run on the hub publishes into it, and serve's own runs and errors
    /// too: an event that names another run, or a plan outside this run's plan
    /// set once that is known, is not this run's, and is neither recorded nor
    /// stamped with its id. An event that names neither a run nor a plan is
    /// taken as the run's own.
    fn owns(&mut self, event: &DashboardEvent, line: &serde_json::Value) -> bool {
        let named = |field: &str| {
            line.get(field)
                .and_then(serde_json::Value::as_str)
                .filter(|id| !id.is_empty())
        };
        if let Some(run_id) = named("run_id") {
            return run_id == self.run_id;
        }
        if let DashboardEvent::PlanSetLoaded { plans } = event
            && self.plans.is_none()
        {
            self.plans = Some(plans.iter().map(|plan| plan.plan_id.clone()).collect());
        }
        let Some(plan_id) = named("plan_id") else {
            return true;
        };
        plan_id == self.run_id
            || plan_id == self.serve_plan
            || self
                .plans
                .as_ref()
                .is_none_or(|plans| plans.contains(plan_id))
    }
}

/// The plan `roko serve` names a one-shot run's own events after: `run-` and
/// the run id's first 8 characters (`roko_serve`'s `run_plan_id`).
fn serve_plan_id(run_id: &str) -> String {
    format!("run-{}", run_id.get(..8).unwrap_or(run_id))
}

/// Whether a [`WorkspaceEventLog`] syncs `event` and flushes the run's index
/// as it is written: the plan, task, gate and run events that explain a run's
/// end state, a blocked task's included (gap-dd4826), the steps of a
/// plan's whole-plan check (gap-6b6ec1) and its delivery's start and end
/// (gap-4f6cbe), so a crash right after one cannot lose it.
fn is_lifecycle_event(event: &DashboardEvent) -> bool {
    matches!(
        event,
        DashboardEvent::PlanSetLoaded { .. }
            | DashboardEvent::PlanStarted { .. }
            | DashboardEvent::PlanCompleted { .. }
            | DashboardEvent::TaskStarted { .. }
            | DashboardEvent::TaskCompleted { .. }
            | DashboardEvent::TaskBlocked { .. }
            | DashboardEvent::GateResult { .. }
            | DashboardEvent::PlanCheckStarted { .. }
            | DashboardEvent::PlanCheckFinished { .. }
            | DashboardEvent::DeliveryStarted { .. }
            | DashboardEvent::DeliveryFinished { .. }
            | DashboardEvent::RunCompleted { .. }
    )
}

/// Whether a [`WorkspaceEventLog`] flushes the run's index as soon as it
/// writes `event`, though without a sync (bug-966cf7): what a host following
/// the run shows as it happens, such as an agent's live tool steps and text,
/// a route decision, a confirm wait, a held effect or a knowledge write. Only
/// the steady traffic waits for [`INDEX_FLUSH_INTERVAL`] (bug-0b997a):
/// heartbeats, efficiency rows, and gate or task output lines.
fn shown_as_it_happens(event: &DashboardEvent) -> bool {
    !matches!(
        event,
        DashboardEvent::AgentHeartbeat { .. }
            | DashboardEvent::PlanCheckHeartbeat { .. }
            | DashboardEvent::EfficiencyEvent { .. }
            | DashboardEvent::GateOutputLine { .. }
            | DashboardEvent::TaskOutputAppended { .. }
    )
}

/// One hub event.
#[derive(Serialize)]
struct EventLine<'a> {
    /// `dashboard.<event type>`.
    #[serde(rename = "type")]
    kind: String,
    run_id: &'a str,
    seq: u64,
    ts_millis: u64,
    event: serde_json::Value,
}

/// Events the recorder missed.
#[derive(Serialize)]
struct LaggedLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    run_id: &'a str,
    skipped: u64,
}

/// The `run.completed` line.
#[derive(Serialize)]
struct RunEndLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    timestamp: String,
    timestamp_ms: u64,
    run_id: &'a str,
    outcome: RunOutcome,
    /// The run's exit status; absent when it ended with an error.
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// What stopped a cancelled run (`SIGINT`, `SIGTERM`, `SIGHUP` or
    /// `deadline`), when its stop request is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    interrupted_by: Option<&'static str>,
    duration_ms: u64,
    /// `TaskCompleted` events by outcome (`passed`, `failed`, ...).
    task_outcomes: &'a BTreeMap<String, usize>,
    /// `AgentSpawned` events that opened an agent's row; failover's rename of
    /// an open row is the same call (bug-ba53d1).
    total_agent_calls: usize,
    events_recorded: u64,
    events_skipped: u64,
}

/// JSONL writer state folded by a [`RunEventLog`]'s tap.
struct EventLogWriter {
    out: BufWriter<File>,
    run_id: String,
    /// Redacts gate output excerpts.
    scrubber: LogScrubber,
    started_at: DateTime<Utc>,
    resumed: bool,
    task_outcomes: BTreeMap<String, usize>,
    agent_calls: usize,
    /// Agents whose row is open: spawned and not yet completed.
    open_agents: BTreeSet<String>,
    events: u64,
    skipped: u64,
    /// First write failure; later lines are dropped.
    write_error: Option<std::io::Error>,
}

impl EventLogWriter {
    fn record(&mut self, tapped: Tapped<'_>) {
        match tapped {
            Tapped::Event(envelope) => {
                let event = &envelope.payload;
                match event {
                    DashboardEvent::TaskCompleted { outcome, .. } => {
                        *self.task_outcomes.entry(outcome.clone()).or_default() += 1;
                    }
                    // Failover spawns an open row again to rename it to the
                    // model that runs (backlog 1128): the same agent call,
                    // where a retry, after its row completed, is a new one.
                    DashboardEvent::AgentSpawned { agent_id, .. } => {
                        if self.open_agents.insert(agent_id.clone()) {
                            self.agent_calls += 1;
                        }
                    }
                    DashboardEvent::AgentCompleted { agent_id, .. } => {
                        self.open_agents.remove(agent_id);
                    }
                    _ => {}
                }
                self.events += 1;
                let event = logged_event(event, &self.scrubber);
                let kind = event
                    .get("type")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unknown");
                let line = EventLine {
                    kind: format!("dashboard.{kind}"),
                    run_id: &self.run_id,
                    seq: envelope.seq,
                    ts_millis: envelope.ts_millis,
                    event,
                };
                write_line(&mut self.out, &mut self.write_error, &line);
            }
            Tapped::Lagged(skipped) => {
                self.skipped += skipped;
                let line = LaggedLine {
                    kind: "log.lagged",
                    run_id: &self.run_id,
                    skipped,
                };
                write_line(&mut self.out, &mut self.write_error, &line);
            }
        }
    }

    /// Write the `run.started` line, which names the run's `plans`: the
    /// log's first line, written as the recorder opens.
    fn write_start(&mut self, plans: &RunPlanSet) {
        let start = RunnerEvent::RunStarted {
            timestamp: self.started_at.to_rfc3339(),
            timestamp_ms: unix_millis(self.started_at),
            run_id: self.run_id.clone(),
            plan_ids: plans.plan_ids.clone(),
            total_tasks: plans.total_tasks,
            resumed: self.resumed,
            resume_session: None,
        };
        write_line(&mut self.out, &mut self.write_error, &start);
    }

    /// Write `run.completed` for the run's `result`; `stopped_by` is the stop
    /// request its run recorded, if any.
    fn write_end(&mut self, result: &anyhow::Result<i32>, stopped_by: Option<PlanRunInterrupt>) {
        let (outcome, exit_code, error) = match result {
            Ok(code) if *code == EXIT_SUCCESS => (RunOutcome::Succeeded, Some(*code), None),
            Ok(code)
                if PlanRunInterrupt::ALL
                    .iter()
                    .any(|interrupt| interrupt.exit_code() == *code) =>
            {
                (RunOutcome::Cancelled, Some(*code), None)
            }
            Ok(code) => (RunOutcome::Failed, Some(*code), None),
            Err(error) => (RunOutcome::Failed, None, Some(format!("{error:#}"))),
        };
        // A run its stop request cancelled names that stop (gap-9efe8e).
        let interrupted_by = stopped_by
            .filter(|_| outcome == RunOutcome::Cancelled)
            .map(PlanRunInterrupt::label);
        let now = Utc::now();
        let end = RunEndLine {
            kind: "run.completed",
            timestamp: now.to_rfc3339(),
            timestamp_ms: unix_millis(now),
            run_id: &self.run_id,
            outcome,
            exit_code,
            error,
            interrupted_by,
            duration_ms: u64::try_from((now - self.started_at).num_milliseconds()).unwrap_or(0),
            task_outcomes: &self.task_outcomes,
            total_agent_calls: self.agent_calls,
            events_recorded: self.events,
            events_skipped: self.skipped,
        };
        write_line(&mut self.out, &mut self.write_error, &end);
    }
}

/// Append `line` as one flushed JSON line; after the first failure, record
/// it in `write_error` and drop later lines.
fn write_line<T: Serialize>(
    out: &mut BufWriter<File>,
    write_error: &mut Option<std::io::Error>,
    line: &T,
) {
    if write_error.is_some() {
        return;
    }
    let result = serde_json::to_writer(&mut *out, line)
        .map_err(std::io::Error::from)
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush());
    if let Err(error) = result {
        *write_error = Some(error);
    }
}

fn unix_millis(at: DateTime<Utc>) -> u64 {
    u64::try_from(at.timestamp_millis()).unwrap_or(0)
}

// ── Output scrubbing ─────────────────────────────────────────────────────

/// How much of a gate's output the log keeps, in bytes: its redacted tail,
/// which holds the closing `✗` line the evidence collector reads timeouts
/// from.
const GATE_OUTPUT_EXCERPT_BYTES: usize = 240;

/// `event` as it is logged: its JSON, with every agent, gate and task output
/// text replaced by derived fields (see the module docs).
fn logged_event(event: &DashboardEvent, scrubber: &LogScrubber) -> serde_json::Value {
    let mut value = serde_json::to_value(event).unwrap_or_default();
    if let Some(fields) = value.as_object_mut() {
        match event {
            DashboardEvent::AgentOutput { content, .. } => {
                replace_with_digest(fields, "content", content);
                if let Some(kind) = stream_record_kind(content) {
                    fields.insert("stream_kind".to_string(), serde_json::json!(kind));
                }
            }
            DashboardEvent::GateResult {
                output_text: Some(text),
                ..
            } => {
                replace_with_digest(fields, "output_text", text);
                fields.insert(
                    "output_text_excerpt".to_string(),
                    serde_json::json!(gate_output_excerpt(text, scrubber)),
                );
            }
            DashboardEvent::GateOutputLine { line, .. } => {
                replace_with_digest(fields, "line", line);
            }
            DashboardEvent::AttemptSettled { settled, .. } => {
                if let Some(detail) = &settled.detail {
                    fields.insert(
                        "detail".to_string(),
                        serde_json::json!(gate_output_excerpt(detail, scrubber)),
                    );
                }
            }
            DashboardEvent::TaskOutputAppended { lines, .. } => {
                replace_with_digest(fields, "lines", &lines.join("\n"));
            }
            // The diagnosis is a helper model's reading of the failure, and
            // the error lines come from the check's output.
            DashboardEvent::RetryFeedback {
                diagnosis, errors, ..
            } => {
                if let Some(diagnosis) = diagnosis {
                    replace_with_digest(fields, "diagnosis", diagnosis);
                }
                replace_with_digest(fields, "errors", &errors.join("\n"));
            }
            // The lesson is the one the attempt's agent stated.
            DashboardEvent::KnowledgeWritten {
                lesson: Some(lesson),
                ..
            } => {
                replace_with_digest(fields, "lesson", lesson);
            }
            _ => {}
        }
    }
    value
}

/// Replace the text field `name` by `<name>_bytes`, `<name>_lines` and
/// `<name>_sha256`.
fn replace_with_digest(
    fields: &mut serde_json::Map<String, serde_json::Value>,
    name: &str,
    text: &str,
) {
    fields.remove(name);
    fields.insert(format!("{name}_bytes"), serde_json::json!(text.len()));
    fields.insert(
        format!("{name}_lines"),
        serde_json::json!(text.lines().count()),
    );
    fields.insert(
        format!("{name}_sha256"),
        serde_json::json!(sha256_hex(text)),
    );
}

fn sha256_hex(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// The `kind` (`text`, `tool_start`, `tool_result`, ...) of a TUI stream
/// record, when `content` is one.
fn stream_record_kind(content: &str) -> Option<String> {
    let record = content.strip_prefix(STREAM_RECORD_PREFIX)?;
    let record: serde_json::Value = serde_json::from_str(record).ok()?;
    record.get("kind")?.as_str().map(str::to_string)
}

/// The redacted last [`GATE_OUTPUT_EXCERPT_BYTES`] of a gate's output,
/// marked with a leading `…` when cut. Redaction runs first, so a cut never
/// leaves part of a secret the scrubber would have matched whole.
fn gate_output_excerpt(text: &str, scrubber: &LogScrubber) -> String {
    let redacted = scrubber.scrub(text.trim_end());
    let mut start = redacted.len().saturating_sub(GATE_OUTPUT_EXCERPT_BYTES);
    while !redacted.is_char_boundary(start) {
        start += 1;
    }
    if start == 0 {
        redacted
    } else {
        format!("…{}", &redacted[start..])
    }
}

/// The scrubber for gate output excerpts: the built-in secret patterns,
/// `<secret name>=<value>` assignments, and the value of every
/// secret-named environment variable, which is what the evidence collector's
/// own redaction covers.
fn output_scrubber() -> LogScrubber {
    let scrubber = LogScrubber::new();
    let _ = scrubber.add_pattern_with_replacement(
        r"(?i)((?:api[_-]?key|password|private[_-]?key|secret|token)\s*[=:]\s*)[^\s,;]+",
        "${1}[REDACTED]",
    );
    for (name, value) in std::env::vars_os() {
        if let (Ok(name), Ok(value)) = (name.into_string(), value.into_string())
            && value.len() >= 8
            && roko_core::child_env::is_secret_env_name(&name)
        {
            let _ = scrubber.add_literal_value(&value, &name);
        }
    }
    scrubber
}

#[cfg(test)]
mod tests {
    use roko_core::dashboard_snapshot::PlanSetEntry;

    use super::*;

    fn read_lines(path: &Path) -> Vec<serde_json::Value> {
        std::fs::read_to_string(path)
            .expect("read log")
            .lines()
            .map(|line| serde_json::from_str(line).expect("valid JSON line"))
            .collect()
    }

    #[tokio::test]
    async fn log_brackets_hub_events_with_one_start_and_one_terminal() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("nested").join("events.jsonl");
        let hub = crate::state_hub::shared_state_hub();
        let plans = RunPlanSet {
            plan_ids: vec!["p1".to_string()],
            total_tasks: 2,
        };
        let log = RunEventLog::open_for_run(&path, &hub, false, graph_run_id(None), &plans)
            .expect("open log");

        let sender = hub.sender();
        sender.publish(DashboardEvent::PlanSetLoaded {
            plans: vec![PlanSetEntry {
                plan_id: "p1".to_string(),
                title: "Plan one".to_string(),
                tasks_total: 2,
                ..PlanSetEntry::default()
            }],
        });
        sender.publish(DashboardEvent::AgentSpawned {
            agent_id: "a1".to_string(),
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            attempt: 1,
            role: "implementer".to_string(),
            model: String::new(),
            provider: String::new(),
        });
        sender.publish(DashboardEvent::TaskCompleted {
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            outcome: "passed".to_string(),
        });
        log.finish(&Ok(1)).await.expect("finish log");

        let lines = read_lines(&path);
        let types: Vec<&str> = lines
            .iter()
            .map(|line| line["type"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            types,
            [
                "run.started",
                "dashboard.plan_set_loaded",
                "dashboard.agent_spawned",
                "dashboard.task_completed",
                "run.completed",
            ]
        );
        let run_id = lines[0]["run_id"].as_str().expect("run_id");
        assert!(lines.iter().all(|line| line["run_id"] == run_id));
        assert_eq!(lines[0]["plan_ids"], serde_json::json!(["p1"]));
        assert_eq!(lines[0]["total_tasks"], 2);
        let end = &lines[4];
        assert_eq!(end["outcome"], "failed");
        assert_eq!(end["exit_code"], 1);
        assert_eq!(end["total_agent_calls"], 1);
        assert_eq!(end["task_outcomes"]["passed"], 1);
        assert!(end["timestamp_ms"].as_u64() >= lines[0]["timestamp_ms"].as_u64());
    }

    /// bug-bd261a: a run's first hub events are the plan-load spec gate's,
    /// and its `PlanSetLoaded` comes only after them. `run.started` names the
    /// run's plans all the same: it is on disk before the run publishes
    /// anything, and written once.
    #[tokio::test]
    async fn run_started_names_the_plans_before_the_spec_gate_events() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("events.jsonl");
        let hub = crate::state_hub::shared_state_hub();
        let plans = RunPlanSet {
            plan_ids: vec!["p2".to_string(), "p1".to_string()],
            total_tasks: 3,
        };
        let log = RunEventLog::open_for_run(&path, &hub, false, "graph-bd261a".to_string(), &plans)
            .expect("open log");
        let opened = read_lines(&path);
        assert_eq!(opened.len(), 1, "{opened:?}");
        assert_eq!(opened[0]["type"], "run.started");

        let sender = hub.sender();
        sender.publish(DashboardEvent::SpecGateStarted {
            plan_ids: plans.plan_ids.clone(),
            tasks_total: 1,
            steps_total: 2,
        });
        sender.publish(DashboardEvent::SpecGateFinished {
            elapsed_ms: 1_500,
            tasks_checked: Some(1),
            steps_run: Some(2),
            cached: Some(0),
            blocked: 0,
        });
        let entry = |plan_id: &str, tasks_total| PlanSetEntry {
            plan_id: plan_id.to_string(),
            tasks_total,
            ..PlanSetEntry::default()
        };
        sender.publish(DashboardEvent::PlanSetLoaded {
            plans: vec![entry("p2", 1), entry("p1", 2)],
        });
        log.finish(&Ok(0)).await.expect("finish log");

        let lines = read_lines(&path);
        let types: Vec<&str> = lines
            .iter()
            .map(|line| line["type"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            types,
            [
                "run.started",
                "dashboard.spec_gate_started",
                "dashboard.spec_gate_finished",
                "dashboard.plan_set_loaded",
                "run.completed",
            ]
        );
        assert_eq!(lines[0], opened[0]);
        assert_eq!(lines[0]["run_id"], "graph-bd261a");
        assert_eq!(lines[0]["plan_ids"], serde_json::json!(["p2", "p1"]));
        assert_eq!(lines[0]["total_tasks"], 3);
    }

    /// One attempt's dashboard row in plan `p1`: `AgentSpawned` naming
    /// `model`, as dispatch and failover publish it.
    fn spawned(model: &str) -> DashboardEvent {
        DashboardEvent::AgentSpawned {
            agent_id: "p1/T1".to_string(),
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            attempt: 0,
            role: "implementer".to_string(),
            model: model.to_string(),
            provider: String::new(),
        }
    }

    fn completed() -> DashboardEvent {
        DashboardEvent::AgentCompleted {
            agent_id: "p1/T1".to_string(),
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            attempt: 0,
        }
    }

    /// The `total_agent_calls` of a run whose hub saw `events`.
    async fn total_agent_calls(events: Vec<DashboardEvent>) -> serde_json::Value {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("events.jsonl");
        let hub = crate::state_hub::shared_state_hub();
        let log = RunEventLog::open(&path, &hub, false).expect("open log");
        let sender = hub.sender();
        for event in events {
            sender.publish(event);
        }
        log.finish(&Ok(0)).await.expect("finish log");
        let lines = read_lines(&path);
        let end = lines.last().expect("run.completed");
        assert_eq!(end["type"], "run.completed");
        end["total_agent_calls"].clone()
    }

    /// bug-ba53d1: failover renames the row its attempt opened to the model
    /// that runs by spawning it again under the same agent id (backlog
    /// 1128). That attempt made one agent call, not two.
    #[tokio::test]
    async fn failed_over_attempt_counts_one_agent_call() {
        let events = vec![
            spawned("claude-sonnet-4-6"),
            spawned("glm-4.7"),
            completed(),
        ];
        assert_eq!(total_agent_calls(events).await, 1);
    }

    /// A retry opens the row again once its attempt completed: each attempt
    /// counts, failed over or not.
    #[tokio::test]
    async fn each_attempt_counts_one_agent_call() {
        let events = vec![
            spawned("claude-sonnet-4-6"),
            spawned("glm-4.7"),
            completed(),
            spawned("claude-sonnet-4-6"),
            completed(),
        ];
        assert_eq!(total_agent_calls(events).await, 2);
    }

    /// bug-230de6: a run's hub events land in `.roko/events.jsonl` as the
    /// dashboard events the TUI replays, stamped with the run's id, and in
    /// the run's derived index. A hub that writes the workspace log itself
    /// gets the index only, so no event is written twice.
    #[tokio::test]
    async fn workspace_event_log_records_replayable_events_and_the_runs_index() {
        let completed = || DashboardEvent::TaskCompleted {
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            outcome: "passed".to_string(),
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let hub = crate::state_hub::shared_state_hub();
        let log = WorkspaceEventLog::spawn(&hub, dir.path(), "graph-test-1".to_string())
            .expect("record the run");
        let sender = hub.sender();
        sender.publish(completed());
        sender.publish(DashboardEvent::GateResult {
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            gate: "verify[0:compile]".to_string(),
            passed: true,
            output_text: Some("$ cargo check".to_string()),
        });
        log.finish().await;

        let events_path = dir.path().join(".roko/events.jsonl");
        let lines = read_lines(&events_path);
        let types: Vec<&str> = lines
            .iter()
            .map(|line| line["type"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(types, ["task_completed", "gate_result"]);
        assert!(lines.iter().all(|line| line["run_id"] == "graph-test-1"));
        let replay = crate::state_hub::shared_state_hub();
        let mut reader = std::io::BufReader::new(File::open(&events_path).expect("open log"));
        assert_eq!(replay.replay_events_from_reader(&mut reader), 2);
        let index =
            roko_fs::run_index::run_index_path(&events_path, "graph-test-1").expect("index path");
        assert_eq!(read_lines(&index), lines);

        let durable_dir = tempfile::tempdir().expect("tempdir");
        let durable_events = durable_dir.path().join(".roko/events.jsonl");
        let durable = crate::state_hub::SharedStateHub::new(
            crate::state_hub::StateHub::with_event_log(64, &durable_events),
        );
        let log =
            WorkspaceEventLog::spawn(&durable, durable_dir.path(), "graph-test-2".to_string())
                .expect("record the run");
        durable.sender().publish(completed());
        log.finish().await;
        assert!(durable.flush_event_log(std::time::Duration::from_secs(5)));
        let lines = read_lines(&durable_events);
        assert_eq!(lines.len(), 1, "the hub wrote it, once");
        assert!(lines[0].get("run_id").is_none());
        let index = roko_fs::run_index::run_index_path(&durable_events, "graph-test-2")
            .expect("index path");
        let indexed = read_lines(&index);
        assert_eq!(indexed.len(), 1);
        assert_eq!(indexed[0]["type"], "task_completed");
        assert_eq!(indexed[0]["run_id"], "graph-test-2");
    }

    /// bug-09e21e: the hub carries every run's events. A run's index takes
    /// its own plans' events and the run-wide ones, never another run's: not
    /// serve's one-shot plan of a run it refused, nor an event naming another
    /// run, so its summary counts only its own tasks.
    #[tokio::test]
    async fn foreign_plan_events_stay_out_of_the_runs_index() {
        let dir = tempfile::tempdir().expect("tempdir");
        let events = dir.path().join(".roko/events.jsonl");
        let hub = crate::state_hub::SharedStateHub::new(
            crate::state_hub::StateHub::with_event_log(64, &events),
        );
        let run_id = "c237c5b3-d2ad-4e63-a47e-bb02fa6ce274";
        let log =
            WorkspaceEventLog::spawn(&hub, dir.path(), run_id.to_string()).expect("record the run");
        let sender = hub.sender();
        let task = |plan: &str, task: &str| DashboardEvent::TaskStarted {
            plan_id: plan.to_string(),
            task_id: task.to_string(),
            title: String::new(),
            phase: "implementing".to_string(),
        };
        let completed = |plan: &str, task: &str, outcome: &str| DashboardEvent::TaskCompleted {
            plan_id: plan.to_string(),
            task_id: task.to_string(),
            outcome: outcome.to_string(),
        };
        sender.publish(DashboardEvent::PlanSetLoaded {
            plans: vec![PlanSetEntry {
                plan_id: run_id.to_string(),
                title: run_id.to_string(),
                ..PlanSetEntry::default()
            }],
        });
        sender.publish(task(run_id, "T1"));
        // Serve's events for a prompt run it started while this one held the
        // workspace: its one-shot plan, its failure, its end.
        let refused = "run-da891352";
        sender.publish(task(refused, "In the tally project, add a --json flag"));
        sender.publish(completed(
            refused,
            "In the tally project, add a --json flag",
            "failed",
        ));
        sender.publish(DashboardEvent::PlanCompleted {
            plan_id: refused.to_string(),
            success: false,
            outcome: None,
        });
        sender.publish(DashboardEvent::RunCompleted {
            run_id: Some("da891352-1709-45bf-bc8c-ac8417494046".to_string()),
            outcome: "failed".to_string(),
            duration_ms: 3,
            cleanup_degraded: false,
            surviving_agent_ids: Vec::new(),
            surviving_agent_pids: Vec::new(),
            reason: None,
        });
        // Serve's heartbeat for this run's own one-shot plan, and a run-wide line.
        sender.publish(DashboardEvent::AgentHeartbeat {
            agent_id: "claude".to_string(),
            plan_id: "run-c237c5b3".to_string(),
            task_id: "T1".to_string(),
            elapsed_ms: 5_000,
        });
        sender.publish(completed(run_id, "T1", "passed"));
        log.finish().await;

        let index = roko_fs::run_index::run_index_path(&events, run_id).expect("index path");
        let rows = read_lines(&index);
        let plans: BTreeSet<&str> = rows
            .iter()
            .filter_map(|row| row["plan_id"].as_str())
            .collect();
        assert_eq!(plans, BTreeSet::from([run_id, "run-c237c5b3"]), "{rows:#?}");
        assert!(rows.iter().all(|row| row["run_id"] == run_id), "{rows:#?}");
        let outcomes: Vec<&str> = rows
            .iter()
            .filter(|row| row["type"] == "task_completed")
            .filter_map(|row| row["outcome"].as_str())
            .collect();
        assert_eq!(outcomes, ["passed"]);
        // The hub still logs every event once; only the index is the run's own.
        assert!(hub.flush_event_log(std::time::Duration::from_secs(5)));
        assert_eq!(read_lines(&events).len(), 8);
    }

    /// bug-28aae1: every row of the run's index carries the time the hub
    /// published its event, so the run's summary has a start and an end.
    #[tokio::test]
    async fn index_rows_carry_the_time_they_were_published() {
        let dir = tempfile::tempdir().expect("tempdir");
        let hub = crate::state_hub::shared_state_hub();
        let before = unix_millis(Utc::now());
        let log = WorkspaceEventLog::spawn(&hub, dir.path(), "graph-test-ts".to_string())
            .expect("record the run");
        hub.sender().publish(DashboardEvent::PlanStarted {
            plan_id: "p1".to_string(),
            tasks_total: 1,
        });
        log.finish().await;
        let after = unix_millis(Utc::now());

        let events_path = dir.path().join(".roko/events.jsonl");
        let index =
            roko_fs::run_index::run_index_path(&events_path, "graph-test-ts").expect("index path");
        let rows = read_lines(&index);
        let started = rows
            .iter()
            .find(|row| row["type"] == "plan_started")
            .expect("plan_started row");
        let at = started["ts_millis"].as_u64().expect("ts_millis");
        assert!(
            (before..=after).contains(&at),
            "{at} not in {before}..={after}"
        );
    }

    /// bug-0b997a: rows that are not lifecycle events reach the run's index
    /// while the run is still recording, at the latest with the first row
    /// INDEX_FLUSH_INTERVAL after the last flush, so a reader following a live
    /// run sees an agent's turn as it happens.
    #[tokio::test]
    async fn agent_rows_reach_the_index_while_the_run_is_live() {
        let dir = tempfile::tempdir().expect("tempdir");
        let hub = crate::state_hub::shared_state_hub();
        let log = WorkspaceEventLog::spawn(&hub, dir.path(), "graph-test-live".to_string())
            .expect("record the run");
        let index = roko_fs::run_index::run_index_path(
            &dir.path().join(".roko/events.jsonl"),
            "graph-test-live",
        )
        .expect("index path");
        let kinds = || {
            std::fs::read_to_string(&index)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .filter_map(|row| row["type"].as_str().map(str::to_string))
                .collect::<Vec<_>>()
        };
        let heartbeat = |elapsed_ms| DashboardEvent::AgentHeartbeat {
            agent_id: "a1".to_string(),
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            elapsed_ms,
        };

        hub.sender().publish(DashboardEvent::AgentSpawned {
            agent_id: "a1".to_string(),
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            attempt: 1,
            role: "implementer".to_string(),
            model: String::new(),
            provider: String::new(),
        });
        tokio::time::sleep(INDEX_FLUSH_INTERVAL + Duration::from_millis(200)).await;
        hub.sender().publish(heartbeat(1_200));

        // No lifecycle row came, and the run has not finished recording.
        let deadline = Instant::now() + Duration::from_secs(5);
        while kinds().len() < 2 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(kinds(), ["agent_spawned", "agent_heartbeat"]);
        log.finish().await;
    }

    /// bug-966cf7: a live agent record, and a loop event such as a route
    /// decision, is in the run's index once it has been recorded, without a
    /// later row to flush it; heartbeats and efficiency rows still wait for
    /// the flush interval.
    #[tokio::test]
    async fn live_records_flush_at_once() {
        /// The types of the rows in the run's index once it has `count`, or
        /// after 5 s.
        async fn rows(index: &Path, count: usize) -> Vec<String> {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let kinds = std::fs::read_to_string(index)
                    .unwrap_or_default()
                    .lines()
                    .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                    .filter_map(|row| row["type"].as_str().map(str::to_string))
                    .collect::<Vec<_>>();
                if kinds.len() >= count || Instant::now() >= deadline {
                    return kinds;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let hub = crate::state_hub::shared_state_hub();
        let log = WorkspaceEventLog::spawn(&hub, dir.path(), "graph-test-prompt".to_string())
            .expect("record the run");
        let index = roko_fs::run_index::run_index_path(
            &dir.path().join(".roko/events.jsonl"),
            "graph-test-prompt",
        )
        .expect("index path");

        hub.sender().publish(DashboardEvent::TaskStarted {
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            title: "do it".to_string(),
            phase: "graph-executing".to_string(),
        });
        assert_eq!(rows(&index, 1).await, ["task_started"]);
        // Nothing is published after each of these, so only its own flush
        // can put it in the index.
        let record = serde_json::json!({
            "kind": "tool_start",
            "agent_id": "p1/T1",
            "plan_id": "p1",
            "task_id": "T1",
            "attempt": 1,
            "live": true,
            "payload": {"tool": "read_file"},
        });
        hub.sender().publish(DashboardEvent::AgentOutput {
            agent_id: "p1/T1".to_string(),
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            attempt: 1,
            content: format!("{STREAM_RECORD_PREFIX}{record}"),
        });
        assert_eq!(rows(&index, 2).await, ["task_started", "agent_output"]);
        hub.sender().publish(DashboardEvent::RouteDecided {
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            attempt: 2,
            model: "glm-model".to_string(),
            provider: "openai-mock".to_string(),
            stage: "retry".to_string(),
            reason: "task hint".to_string(),
            source: "task_hint".to_string(),
            candidates: Vec::new(),
            ladder: Box::new(roko_core::dashboard_snapshot::RouteLadder {
                ladder_reason: "pinned".to_string(),
                ..Default::default()
            }),
        });
        assert_eq!(
            rows(&index, 3).await,
            ["task_started", "agent_output", "route_decided"]
        );
        log.finish().await;

        let heartbeat = DashboardEvent::AgentHeartbeat {
            agent_id: "p1/T1".to_string(),
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            elapsed_ms: 5_000,
        };
        let efficiency = DashboardEvent::EfficiencyEvent {
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            attempt: None,
            metric: "cost_usd".to_string(),
            value: 0.01,
        };
        assert!(!shown_as_it_happens(&heartbeat));
        assert!(!shown_as_it_happens(&efficiency));
    }

    /// gap-dd4826: a blocked task is synced as it is written, like the
    /// other task lifecycle events; agent traffic is appended relaxed.
    #[test]
    fn workspace_event_log_syncs_a_blocked_task() {
        let blocked = DashboardEvent::TaskBlocked {
            plan_id: "p1".to_string(),
            task_id: "T2".to_string(),
            title: String::new(),
            blocked_by: Some("T1".to_string()),
            reason: String::new(),
        };
        assert!(is_lifecycle_event(&blocked));
        let spawned = DashboardEvent::AgentSpawned {
            agent_id: "a1".to_string(),
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            attempt: 1,
            role: "implementer".to_string(),
            model: String::new(),
            provider: String::new(),
        };
        assert!(!is_lifecycle_event(&spawned));
    }

    #[tokio::test]
    async fn run_error_still_writes_start_and_terminal() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("events.jsonl");
        let hub = crate::state_hub::shared_state_hub();
        let log = RunEventLog::open(&path, &hub, true).expect("open log");
        log.finish(&Err(anyhow!("plan set has a cycle")))
            .await
            .expect("finish log");

        let lines = read_lines(&path);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["type"], "run.started");
        assert_eq!(lines[0]["resumed"], true);
        assert_eq!(lines[1]["type"], "run.completed");
        assert_eq!(lines[1]["outcome"], "failed");
        assert!(lines[1].get("exit_code").is_none());
        assert_eq!(lines[1]["error"], "plan set has a cycle");
    }

    #[tokio::test]
    async fn interrupted_run_is_cancelled() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("events.jsonl");
        let hub = crate::state_hub::shared_state_hub();
        let log = RunEventLog::open(&path, &hub, false).expect("open log");
        log.finish(&Ok(PlanRunInterrupt::Terminate.exit_code()))
            .await
            .expect("finish log");

        let lines = read_lines(&path);
        assert_eq!(lines[1]["outcome"], "cancelled");
        assert_eq!(lines[1]["exit_code"], 143);

        // bug-4641e3: a run a hangup stopped is cancelled too.
        let path = dir.path().join("hangup.jsonl");
        let log = RunEventLog::open(&path, &hub, false).expect("open log");
        log.finish(&Ok(PlanRunInterrupt::Hangup.exit_code()))
            .await
            .expect("finish log");
        let lines = read_lines(&path);
        assert_eq!(lines[1]["outcome"], "cancelled");
        assert_eq!(lines[1]["exit_code"], 129);
    }

    /// gap-9efe8e: `run.completed` names what stopped the run, so a FAST
    /// deadline is told apart from SIGTERM, whose exit status it shares; a
    /// run that was not stopped names nothing.
    #[tokio::test]
    async fn run_completed_names_the_stop_that_ended_the_run() {
        let dir = tempfile::tempdir().expect("tempdir");
        let hub = crate::state_hub::shared_state_hub();
        let interrupt = PlanRunInterruptHandle::default();
        let path = dir.path().join("deadline.jsonl");
        let log = RunEventLog::open(&path, &hub, false)
            .expect("open log")
            .with_interrupt(interrupt.clone());
        assert!(interrupt.request(PlanRunInterrupt::Deadline));
        log.finish(&Ok(PlanRunInterrupt::Deadline.exit_code()))
            .await
            .expect("finish log");
        let lines = read_lines(&path);
        assert_eq!(lines[1]["outcome"], "cancelled");
        assert_eq!(lines[1]["exit_code"], 143);
        assert_eq!(lines[1]["interrupted_by"], "deadline");

        let path = dir.path().join("passed.jsonl");
        let log = RunEventLog::open(&path, &hub, false)
            .expect("open log")
            .with_interrupt(PlanRunInterruptHandle::default());
        log.finish(&Ok(EXIT_SUCCESS)).await.expect("finish log");
        let lines = read_lines(&path);
        assert_eq!(lines[1]["outcome"], "succeeded");
        assert!(lines[1].get("interrupted_by").is_none(), "{}", lines[1]);
    }

    /// The `event` objects of the log's `dashboard.<kind>` lines.
    fn logged_events<'a>(lines: &'a [serde_json::Value], kind: &str) -> Vec<&'a serde_json::Value> {
        let line_type = format!("dashboard.{kind}");
        lines
            .iter()
            .filter(|line| line["type"] == line_type)
            .map(|line| &line["event"])
            .collect()
    }

    #[tokio::test]
    async fn log_file_never_copies_agent_output_text() {
        const CANARY: &str = "canary-4c4eea: text only the agent printed";
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("events.jsonl");
        let hub = crate::state_hub::shared_state_hub();
        let log = RunEventLog::open(&path, &hub, false).expect("open log");

        let sender = hub.sender();
        sender.publish(DashboardEvent::AgentOutput {
            agent_id: "a1".to_string(),
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            attempt: 2,
            content: CANARY.to_string(),
        });
        let record = serde_json::json!({
            "kind": "tool_result",
            "payload": {"tool_id": "call-1", "output": CANARY},
        });
        let record = format!("{STREAM_RECORD_PREFIX}{record}");
        sender.publish(DashboardEvent::AgentOutput {
            agent_id: "a1".to_string(),
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            attempt: 2,
            content: record.clone(),
        });
        sender.publish(DashboardEvent::TaskOutputAppended {
            task_id: "T1".to_string(),
            lines: vec![CANARY.to_string(), CANARY.to_string()],
        });
        sender.publish(DashboardEvent::GateOutputLine {
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            attempt: 2,
            gate: "verify[0]".to_string(),
            line: CANARY.to_string(),
            stream: "stdout".to_string(),
        });
        log.finish(&Ok(0)).await.expect("finish log");

        let raw = std::fs::read_to_string(&path).expect("read log");
        assert!(
            !raw.contains("canary-4c4eea"),
            "the log copied output text:\n{raw}"
        );
        let lines = read_lines(&path);

        let outputs = logged_events(&lines, "agent_output");
        assert_eq!(outputs.len(), 2);
        let plain = outputs[0];
        assert!(plain.get("content").is_none());
        assert_eq!(plain["content_sha256"], sha256_hex(CANARY));
        assert_eq!(plain["content_bytes"], CANARY.len());
        assert_eq!(plain["content_lines"], 1);
        assert_eq!(plain["agent_id"], "a1");
        assert_eq!(plain["plan_id"], "p1");
        assert_eq!(plain["task_id"], "T1");
        assert_eq!(plain["attempt"], 2);
        assert!(plain.get("stream_kind").is_none());
        let streamed = outputs[1];
        assert!(streamed.get("content").is_none());
        assert_eq!(streamed["content_sha256"], sha256_hex(&record));
        assert_eq!(streamed["stream_kind"], "tool_result");

        let [appended] = logged_events(&lines, "task_output_appended")[..] else {
            panic!("one task_output_appended line");
        };
        assert!(appended.get("lines").is_none());
        assert_eq!(appended["lines_lines"], 2);
        assert_eq!(
            appended["lines_sha256"],
            sha256_hex(&format!("{CANARY}\n{CANARY}"))
        );
        let [gate_line] = logged_events(&lines, "gate_output_line")[..] else {
            panic!("one gate_output_line line");
        };
        assert!(gate_line.get("line").is_none());
        assert_eq!(gate_line["line_sha256"], sha256_hex(CANARY));
        assert_eq!(gate_line["gate"], "verify[0]");
    }

    /// bug-cf7c5b: a retry's diagnosis is a helper model's text and its error
    /// lines are the check's output, and a verified attempt's lesson is what
    /// its agent stated, so the log keeps their size and hash.
    #[tokio::test]
    async fn log_file_never_copies_a_diagnosis_error_lines_or_a_lesson() {
        const MODEL: &str = "canary-cf7c5b: text only a model wrote";
        const OUTPUT: &str = "canary-cf7c5b: a line only the check printed";
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("events.jsonl");
        let hub = crate::state_hub::shared_state_hub();
        let log = RunEventLog::open(&path, &hub, false).expect("open log");

        let sender = hub.sender();
        let step = "verify[0:test] (`cargo test`): exit code: 101".to_string();
        sender.publish(DashboardEvent::RetryFeedback {
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            attempt: 1,
            next_attempt: 2,
            check: "verify".to_string(),
            failing_steps: vec![step.clone()],
            diagnosis: Some(MODEL.to_string()),
            errors: vec![OUTPUT.to_string(), OUTPUT.to_string()],
        });
        sender.publish(DashboardEvent::RetryFeedback {
            plan_id: "p1".to_string(),
            task_id: "T2".to_string(),
            attempt: 1,
            next_attempt: 2,
            check: "pre_verify:no_changes".to_string(),
            failing_steps: Vec::new(),
            diagnosis: None,
            errors: Vec::new(),
        });
        sender.publish(DashboardEvent::KnowledgeWritten {
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            admission: "light_admitted".to_string(),
            entry_id: Some("k1".to_string()),
            reinforced: 1,
            promoted: 0,
            lesson: Some(MODEL.to_string()),
        });
        log.finish(&Ok(0)).await.expect("finish log");

        let raw = std::fs::read_to_string(&path).expect("read log");
        assert!(
            !raw.contains("canary-cf7c5b"),
            "the log copied model or check output:\n{raw}"
        );
        let lines = read_lines(&path);

        let [failed, screened] = logged_events(&lines, "retry_feedback")[..] else {
            panic!("two retry_feedback lines");
        };
        assert!(failed.get("diagnosis").is_none());
        assert_eq!(failed["diagnosis_sha256"], sha256_hex(MODEL));
        assert_eq!(failed["diagnosis_bytes"], MODEL.len());
        assert!(failed.get("errors").is_none());
        assert_eq!(failed["errors_lines"], 2);
        assert_eq!(
            failed["errors_sha256"],
            sha256_hex(&format!("{OUTPUT}\n{OUTPUT}"))
        );
        assert_eq!(failed["failing_steps"], serde_json::json!([step]));
        assert_eq!(failed["check"], "verify");
        assert_eq!(failed["next_attempt"], 2);
        assert!(screened.get("diagnosis").is_none());
        assert!(screened.get("diagnosis_sha256").is_none());
        assert_eq!(screened["errors_lines"], 0);

        let [written] = logged_events(&lines, "knowledge_written")[..] else {
            panic!("one knowledge_written line");
        };
        assert!(written.get("lesson").is_none());
        assert_eq!(written["lesson_sha256"], sha256_hex(MODEL));
        assert_eq!(written["admission"], "light_admitted");
        assert_eq!(written["entry_id"], "k1");
    }

    #[tokio::test]
    async fn gate_output_is_logged_as_a_redacted_tail() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("events.jsonl");
        let hub = crate::state_hub::shared_state_hub();
        let log = RunEventLog::open(&path, &hub, false).expect("open log");

        let early: String = (1..=50).map(|n| format!("early output {n}\n")).collect();
        let output = format!(
            "$ ./check.sh\n{early}export OPENAI_API_KEY=sk-proj-abcdefghijklmnopqrstuvwxyz0123\n\
             password=hunter2hunter2\n✗ timed out after 600000 ms"
        );
        let sender = hub.sender();
        sender.publish(DashboardEvent::GateResult {
            plan_id: "p1".to_string(),
            task_id: "T1".to_string(),
            gate: "verify[0:test]".to_string(),
            passed: false,
            output_text: Some(output.clone()),
        });
        sender.publish(DashboardEvent::GateResult {
            plan_id: "p1".to_string(),
            task_id: "T2".to_string(),
            gate: "verify[0]".to_string(),
            passed: true,
            output_text: None,
        });
        log.finish(&Ok(1)).await.expect("finish log");

        let lines = read_lines(&path);
        let [failed, passed] = logged_events(&lines, "gate_result")[..] else {
            panic!("two gate_result lines");
        };
        assert!(failed.get("output_text").is_none());
        assert_eq!(failed["output_text_sha256"], sha256_hex(&output));
        assert_eq!(failed["output_text_bytes"], output.len());
        assert_eq!(failed["output_text_lines"], output.lines().count());
        let excerpt = failed["output_text_excerpt"].as_str().expect("excerpt");
        let tail = excerpt.strip_prefix('…').expect("leading …");
        assert_eq!(tail.len(), GATE_OUTPUT_EXCERPT_BYTES);
        assert!(tail.ends_with("timed out after 600000 ms"), "{excerpt}");
        assert!(!excerpt.contains("early output 1\n"), "{excerpt}");
        for secret in ["sk-proj-", "hunter2"] {
            assert!(!excerpt.contains(secret), "{secret} in {excerpt}");
        }
        assert!(excerpt.contains("[REDACTED"), "{excerpt}");
        assert!(passed["output_text"].is_null());
        assert!(passed.get("output_text_excerpt").is_none());

        let short = gate_output_excerpt("$ true\nok\n", &output_scrubber());
        assert_eq!(short, "$ true\nok");
    }
}
