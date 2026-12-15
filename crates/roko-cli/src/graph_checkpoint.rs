//! Durable checkpoints for CLI plan execution through the Graph Engine.
//!
//! The Graph Engine records successful Activity outputs as JSONL.  This module
//! adds the small amount of run metadata needed to resume those recordings
//! safely: a schema version, a stable fingerprint of the converted graph, and
//! the run ID that scopes every record.
//!
//! # Graph fingerprints
//!
//! Checkpoints record [`plan_graph_fingerprint`], computed from the plan's
//! authored `tasks.toml`, so a roko upgrade that only adds task fields keeps
//! in-flight checkpoints resumable. Releases before it recorded
//! [`legacy_graph_execution_fingerprint`]; resume still accepts that value and
//! rewrites the checkpoint with the authored fingerprint.
//!
//! # Schema versions
//!
//! - **v2**: original manifest with plan/graph/run identity, Activity log, and
//!   cost ledger references.
//! - **v3**: adds a namespaced extension map and an idempotent receipt
//!   ledger. A v2 manifest is migrated in-memory to v3 with empty
//!   extensions/receipts and its existing cost ledger preserved.
//! - **v4**: the manifest is the checkpoint's commit point and names a
//!   generation (gap-dc1d16; see [`GraphCheckpointManifest`]). A v2 or v3
//!   manifest resumes as generation 0.
//! - **v5** (this release): the committed generation is the plan's only cost
//!   store. It holds the raised ceiling too, and no cost ledger
//!   (`costs.json`) is written beside the manifest. A v2 or v3 manifest takes
//!   its cost from its ledger, which it needs; a v4 manifest takes spend,
//!   reservation and holds from its generation and the raised ceiling from its
//!   ledger when that is still there. Each is written as v5 on the next
//!   checkpoint write. Versions other than 2 to 5 fail closed: a binary that
//!   reads up to v4 refuses to resume a v5 checkpoint rather than resume it
//!   without its cost.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use roko_fs::RokoLayout;
use roko_graph::cells::task_executor::{TaskAttempt, TaskExecutionSpec, TaskGateVerdict};
use roko_graph::convert::{PlanTaskInfo, plan_to_graph};
use roko_graph::replay::{
    LoggedRecord, RecordEntry, activity_records, complete_records_len, set_aside_activities_after,
};
use roko_graph::{
    ActivityRecorder, ActivityReplayer, AuthoredPlan, EXT_SAFETY_PROVENANCE, Graph,
    legacy_graph_execution_fingerprint, plan_graph_fingerprint,
};
use roko_learn::costs_db::CostRecord;
use roko_learn::efficiency::ExecutedRow;
use roko_learn::telemetry::report::RunRecords;
use roko_learn::telemetry::{
    AttemptCost, AttemptFailureClass, AttemptOpenRecord, AttemptOutcome, AttemptVerdictRecord,
    CostSource, TelemetryWriter, TelemetryWriterConfig,
};
use roko_serve::runtime::{names_run, short_run_id};
use serde::{Deserialize, Serialize};

use crate::graph_execution::delivery::{
    DELIVERY_BUILD_TREES_EXTENSION, DELIVERY_CHECKS_EXTENSION, DeliveryBuildTrees, DeliveryCheck,
};
use crate::graph_execution::plan_verify::PlanVerifyRecord;
use crate::graph_task_dispatch::micro_usd_to_usd;
use crate::runner::plan_loader::Plan;
use crate::safety_provenance::{GraphProvenanceSink, SafetyProvenanceSummary};
use crate::task_accept;
use crate::task_parser::{TaskDef, TasksFile};

/// Current host checkpoint schema version. V2 and v3 manifests resume as
/// generation 0, and v4 with its ledger's raised ceiling (see the module
/// docs); other versions fail closed.
const CHECKPOINT_SCHEMA_VERSION: u32 = 5;

/// Schema version of a manifest from before generations, once a v2 manifest
/// is migrated in memory.
const PRE_GENERATION_SCHEMA_VERSION: u32 = 3;

/// The last schema version whose checkpoints kept a cost ledger beside the
/// manifest; at v4 the raised ceiling was kept there alone.
const LEDGER_SCHEMA_VERSION: u32 = 4;

/// Minimum schema version we can migrate from. Anything below this fails closed.
const MIN_SUPPORTED_SCHEMA_VERSION: u32 = 2;

/// Schema version of the cost ledger files checkpoints before v5 wrote.
const COST_LEDGER_SCHEMA_VERSION: u32 = 1;
/// Known extension namespace for workspace/attempt state (#249).
pub const WORKSPACE_ATTEMPT_EXTENSION: &str = "roko.workspace.attempt@1";

/// Known extension namespace for structured gate verdicts (#250).
pub const GATE_VERDICT_EXTENSION: &str = "roko.gate.verdict@1";

/// Known extension namespace for completion delivery state (#254).
pub const DELIVERY_EXTENSION: &str = roko_graph::delivery::DELIVERY_EXTENSION_KEY;

/// Known extension namespace for the tasks the last run did not complete.
pub const TASK_OUTCOME_EXTENSION: &str = "roko.task.outcome@1";

/// Known extension namespace for what stopped the last run before its tasks
/// settled (gap-fab2cc): `{"by": "SIGINT" | "SIGTERM" | "SIGHUP" |
/// "deadline" | "conductor" | "cancel" | "tui-closed" | "time-limit"}`.
/// Absent when nothing stopped it.
pub const STOP_EXTENSION: &str = "roko.run.stop@1";

/// Known extension namespace for the plan's delivery into its run's batch
/// branch (spec-f830c4).
pub const BATCH_EXTENSION: &str = "roko.batch@1";

/// Known extension namespace for the plan's whole-plan check (`[meta]
/// verify`, gap-60233f) when it ran in the shared working tree.
pub const PLAN_VERIFY_EXTENSION: &str = "roko.plan.verify@1";

/// Known extension namespace for the hand-backs of the plan's failed
/// whole-plan check to its tasks in the last run (find-5bcba7): a list of
/// [`crate::graph_execution::plan_handback::Handback`]s.
pub const PLAN_HANDBACKS_EXTENSION: &str = "roko.plan.handbacks@1";

/// Namespace of [`EXT_SAFETY_PROVENANCE`] (gap-ff95f5). This build reads
/// version 1 only, and fails closed on any other.
const SAFETY_PROVENANCE_NAMESPACE: &str = "roko.safety-provenance";

/// Known extension namespace for the tasks whose latest attempt a stop cut
/// off, as the last resume found them (gap-36f3fb).
pub const INTERRUPTED_ATTEMPT_EXTENSION: &str = "roko.attempt.interrupted@1";

/// Lifecycle state persisted beside a Graph Activity recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphCheckpointStatus {
    /// The process may have stopped before every node reached a terminal state.
    Running,
    /// Every graph node completed and every task passed its verify steps.
    Succeeded,
    /// Every graph node completed and no task failed, but some tasks ran no
    /// verify step, so the plan did not succeed.
    Unverified,
    /// At least one graph node failed.
    Failed,
    /// An operator cancelled the plan before every node finished.
    Cancelled,
    /// A stop request (a signal, a closed operator TUI, the FAST deadline,
    /// the run's time limit or the conductor) stopped the run before every
    /// node finished; recorded Activities remain resumable.
    /// [`STOP_EXTENSION`] names the request.
    Interrupted,
}

impl GraphCheckpointStatus {
    /// Serialized name, e.g. `interrupted`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Unverified => "unverified",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    /// Whether a run that stands here stopped part way: it failed, was
    /// cancelled or interrupted, or stopped while running without saying.
    #[must_use]
    pub const fn stopped_part_way(self) -> bool {
        matches!(
            self,
            Self::Running | Self::Failed | Self::Cancelled | Self::Interrupted
        )
    }
}

// ---------------------------------------------------------------------------
// Extension map
// ---------------------------------------------------------------------------

/// A namespaced, versioned extension stored in the checkpoint manifest.
///
/// Feature packets (#252-#255) register their own concrete extension schemas
/// without editing the `GraphCheckpointManifest` struct. The extension map key
/// is exactly `<namespace>@<schema_version>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointExtension {
    /// Dotted namespace, e.g. `roko.workspace.attempt`.
    pub namespace: String,
    /// Schema version of this extension's value.
    pub schema_version: u32,
    /// Whether this extension is required for a valid restore. Unknown
    /// required extensions fail restore; unknown optional extensions
    /// round-trip byte-for-value.
    pub required: bool,
    /// Deterministic fingerprint of the extension value, used to detect
    /// re-registration drift.
    pub fingerprint: String,
    /// Opaque JSON payload owned by the registering feature.
    pub value: serde_json::Value,
}

// ---------------------------------------------------------------------------
// Receipt ledger
// ---------------------------------------------------------------------------

/// Ordered lifecycle states for an idempotent receipt.
///
/// State transitions only move forward: `Prepared -> Committed -> Settled`.
/// Repeating the current transition is a no-op success. Reverse or skipped
/// transitions fail closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptState {
    /// The receipt has been created but the external side-effect has not
    /// been confirmed.
    Prepared = 0,
    /// The external side-effect has been confirmed. Provider dispatch
    /// reuses the committed evidence rather than re-calling.
    Committed = 1,
    /// The receipt has been fully settled and requires no further work.
    Settled = 2,
}

impl std::fmt::Display for ReceiptState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Prepared => write!(f, "prepared"),
            Self::Committed => write!(f, "committed"),
            Self::Settled => write!(f, "settled"),
        }
    }
}

/// A single entry in the checkpoint's receipt ledger.
///
/// The `idempotency_key` is the ledger map key. Provider dispatch checks
/// this before calling externally: `Committed` reuses evidence, `Prepared`
/// invokes the owner's reconcile path, and `Settled` performs no work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptLedgerEntry {
    /// Stable key for deduplication across restarts.
    pub idempotency_key: String,
    /// Subsystem or feature that owns this receipt.
    pub owner: String,
    /// Correlation ID linking this receipt to its originating request.
    pub correlation_id: String,
    /// Current lifecycle state.
    pub state: ReceiptState,
    /// Optional reference to external evidence (commit OID, URL, etc.).
    #[serde(default)]
    pub evidence_ref: Option<String>,
    /// Unix milliseconds of the last state transition.
    pub updated_at_ms: u128,
    /// Last error message if a transition failed.
    #[serde(default)]
    pub last_error: Option<String>,
}

// ---------------------------------------------------------------------------
// Gate verdicts
// ---------------------------------------------------------------------------

/// Graph cell type that executes plan tasks.
const TASK_EXECUTOR_CELL_TYPE: &str = "task-executor";

/// A recorded Activity refused for replay on resume; its node re-runs. The
/// log keeps the record (gap-dc1d16).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvalidatedActivity {
    /// Graph node whose record was refused.
    pub node_id: String,
    /// Tick of the refused record.
    pub tick: u64,
    /// Why the record could not be trusted as a completed node.
    pub reason: String,
}

/// Value stored under [`GATE_VERDICT_EXTENSION`].
///
/// The authoritative verdict travels on each recorded output signal (see
/// [`TaskGateVerdict`]); this is the manifest-level summary, refreshed on
/// resume and on every terminal checkpoint write.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateVerdictSummary {
    /// Verdict recorded for each task node, keyed by node id.
    #[serde(default)]
    pub verdicts: BTreeMap<String, TaskGateVerdict>,
    /// Records the last resume refused because they lacked a passing
    /// verdict, and whose nodes had no other record to replay.
    #[serde(default)]
    pub invalidated_on_resume: Vec<InvalidatedActivity>,
}

/// Value stored under [`TASK_OUTCOME_EXTENSION`]: how the last run left the
/// tasks it did not complete. A resume runs every one of them again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskOutcomeSummary {
    /// Tasks that failed.
    #[serde(default)]
    pub failed: BTreeSet<String>,
    /// Tasks skipped because a task they depend on failed, each with the
    /// failed task that blocked it.
    #[serde(default)]
    pub blocked_by: BTreeMap<String, String>,
    /// Tasks that never started for another reason, such as a spent plan
    /// budget or a fail-fast stop, each with that reason.
    #[serde(default)]
    pub not_started: BTreeMap<String, String>,
    /// Tasks a stop cut off while they ran: the run was cancelled, or the
    /// operator stopped them (bug-1d09e8). Not failed.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub cancelled: BTreeSet<String>,
}

/// Value stored under [`INTERRUPTED_ATTEMPT_EXTENSION`]: the tasks whose
/// latest attempt a stop cut off, read on resume from the run's attempt log
/// (`.roko/runs/<run_id>/attempts.jsonl`). Anything such an attempt wrote is
/// still in the task's checkout, and no Activity records it; the task runs
/// again on top of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterruptedAttempts {
    /// One entry per task, in task id order.
    #[serde(default)]
    pub attempts: Vec<InterruptedAttempt>,
}

/// A task's latest attempt, which a stop cut off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterruptedAttempt {
    /// The task the attempt ran.
    pub task_id: String,
    /// The attempt's S01 key, `{chain_key}:{attempt}`.
    pub attempt_key: String,
    /// When the attempt started (Unix ms), when its open line says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<i64>,
    /// The run cancelled the attempt. Otherwise it never settled: the
    /// process stopped while it ran.
    #[serde(default)]
    pub cancelled: bool,
    /// What its finished model calls cost, in millionths of one USD, as the
    /// resume settled its hold on the plan budget (bug-b7f6a8), less the
    /// calls `refused_micro_usd` holds; `None` when the ledger did not
    /// record it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spent_micro_usd: Option<u64>,
    /// What the model call it had in flight was charged at, an estimate, in
    /// millionths of one USD; `None` with no call in flight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_micro_usd: Option<u64>,
    /// What the calls of its dispatches that failover settled as refused
    /// cost, in millionths of one USD (bug-8bcd98): on the plan's books
    /// before the stop, so the resume charged them nothing. `None` when it
    /// had none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused_micro_usd: Option<u64>,
}

/// Task nodes whose recorded outputs must carry a passing gate verdict before
/// they may be replayed: every task with authored verify steps. A task whose
/// definition cannot be decoded is treated as verify-bearing (fail closed).
fn verdict_required_nodes(graph: &Graph) -> std::collections::HashSet<String> {
    graph
        .inner
        .node_weights()
        .filter(|node| node.cell_type == TASK_EXECUTOR_CELL_TYPE)
        .filter(|node| {
            let spec = TaskExecutionSpec::from_config(&node.config);
            !spec.task_def_json.is_empty()
                && serde_json::from_str::<crate::task_parser::TaskDef>(&spec.task_def_json)
                    .map_or(true, |task| !task.verify.is_empty())
        })
        .map(|node| node.id.clone())
        .collect()
}

/// Why a recorded Activity output must not be replayed, or `None` when it may be.
fn replay_refusal(signals: &[roko_core::Signal], verify_required: bool) -> Option<String> {
    match TaskGateVerdict::from_signals(signals) {
        Some(verdict) if !verdict.is_replayable() => {
            Some(format!("recorded gate verdict is `{}`", verdict.as_str()))
        }
        // Its verify steps passed, on a tree that already held its work, or
        // failed only on tests that failed before its run.
        Some(
            TaskGateVerdict::Passed
            | TaskGateVerdict::PassedWithPreexistingFailures
            | TaskGateVerdict::AlreadySatisfied,
        ) => None,
        Some(verdict) if verify_required => Some(format!(
            "verify steps are authored but the recorded gate verdict is `{}`",
            verdict.as_str()
        )),
        None if verify_required => {
            Some("verify steps are authored but no gate verdict was recorded".to_string())
        }
        _ => None,
    }
}

/// Refuse, by line number, the recorded Activities that must not be
/// replayed: forced accepts and verify-bearing task outputs without a passing
/// verdict (for example records written before verdicts existed, when a
/// failed verify could be force-accepted). Their nodes re-execute instead of
/// resuming as successes. The log keeps every record, and a record whose line
/// is in `refused`, which an earlier resume refused, stays refused
/// (gap-dc1d16).
///
/// Returns every refused line, and the refused records whose node has no
/// other record to replay: the ones this resume runs again.
fn invalidate_unverified_activities(
    records: &[LoggedRecord],
    graph: &Graph,
    refused: &BTreeSet<u64>,
) -> (BTreeSet<u64>, Vec<InvalidatedActivity>) {
    let required = verdict_required_nodes(graph);
    let mut refused = refused.clone();
    let mut invalidated = Vec::new();
    for record in records {
        let entry = &record.entry;
        let reason = match replay_refusal(&entry.signals, required.contains(&entry.node_id)) {
            Some(reason) => reason,
            None if refused.contains(&record.line) => "an earlier resume refused it".to_string(),
            None => continue,
        };
        refused.insert(record.line);
        invalidated.push(InvalidatedActivity {
            node_id: entry.node_id.clone(),
            tick: entry.tick,
            reason,
        });
    }
    // A refused record whose node ran again and left a record to replay is
    // superseded: this resume does not run that node again.
    let replayable: BTreeSet<(&str, u64)> = records
        .iter()
        .filter(|record| !refused.contains(&record.line))
        .map(|record| (record.entry.node_id.as_str(), record.entry.tick))
        .collect();
    invalidated
        .retain(|activity| !replayable.contains(&(activity.node_id.as_str(), activity.tick)));
    (refused, invalidated)
}

/// The records of the Activity log at `path` that count for run `run_id` of
/// plan `plan_id`: those in the prefix `committed` names, less the ones a
/// resume refused, read with the parser a resume replays with (gap-dc1d16).
/// Without a committed generation, as before generations, the prefix is the
/// log's complete records. A missing log has none.
fn counted_records(
    path: &Path,
    plan_id: &str,
    run_id: &str,
    committed: Option<&CommittedGeneration>,
) -> std::io::Result<Vec<RecordEntry>> {
    let mut log = match std::fs::read(path) {
        Ok(log) => log,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let committed_len = committed.map_or_else(
        || complete_records_len(&log),
        |generation| generation.activity_bytes,
    );
    log.truncate(usize::try_from(committed_len).unwrap_or(usize::MAX));
    let mut counted = Vec::new();
    for record in activity_records(&log, plan_id, run_id) {
        let record = record?;
        if committed.is_none_or(|generation| !generation.refused_records.contains(&record.line)) {
            counted.push(record.entry);
        }
    }
    Ok(counted)
}

/// The latest gate verdict recorded for each node in `records`.
fn recorded_gate_verdicts(records: &[RecordEntry]) -> BTreeMap<String, TaskGateVerdict> {
    records
        .iter()
        .filter_map(|entry| {
            TaskGateVerdict::from_signals(&entry.signals)
                .map(|verdict| (entry.node_id.clone(), verdict))
        })
        .collect()
}

/// The nodes whose output `records` hold.
fn recorded_nodes(records: &[RecordEntry]) -> BTreeSet<String> {
    records.iter().map(|entry| entry.node_id.clone()).collect()
}

/// The tasks of plan `plan_id` whose latest attempt in the run's attempt log
/// (`records`) a stop cut off: it never settled, or the run cancelled it. A
/// task in `recorded`, whose output the Activity log holds, is left out: its
/// attempt finished, even if the process stopped before its verdict line was
/// written.
fn interrupted_attempts(
    records: &RunRecords,
    plan_id: &str,
    recorded: &BTreeSet<String>,
) -> Vec<InterruptedAttempt> {
    let outcomes: BTreeMap<&str, AttemptOutcome> = records
        .verdicts
        .iter()
        .map(|verdict| {
            (
                verdict.record.identity.attempt_key.as_str(),
                verdict.record.outcome,
            )
        })
        .collect();
    let mut latest: BTreeMap<&str, &AttemptOpenRecord> = BTreeMap::new();
    for open in records.opens.iter().map(|open| &open.record) {
        let identity = &open.identity;
        if identity.plan_id != plan_id {
            continue;
        }
        let newer = latest
            .get(identity.task_id.as_str())
            .is_none_or(|seen| seen.identity.attempt < identity.attempt);
        if newer {
            latest.insert(identity.task_id.as_str(), open);
        }
    }
    latest
        .into_values()
        .filter(|open| {
            let node = open.identity.node_id.as_deref();
            !recorded.contains(node.unwrap_or(&open.identity.task_id))
        })
        .filter_map(|open| {
            let cancelled = match outcomes.get(open.identity.attempt_key.as_str()) {
                None => false,
                Some(AttemptOutcome::Cancelled) => true,
                Some(_) => return None,
            };
            Some(InterruptedAttempt {
                task_id: open.identity.task_id.clone(),
                attempt_key: open.identity.attempt_key.clone(),
                started_at_ms: open.attempt_started_at,
                cancelled,
                spent_micro_usd: None,
                estimated_micro_usd: None,
                refused_micro_usd: None,
            })
        })
        .collect()
}

/// Settle each attempt of `attempts` that a stopped process left without a
/// verdict (bug-b7f6a8): an `abandoned` verdict in the run's attempt log at
/// `run_dir`, blamed on the harness, with what the resume charged it when
/// the ledger recorded that. Its open line in `records` names the attempt,
/// and its latest route decision its model. The writer skips a verdict the
/// log already holds, so a resume that stops before its first commit and
/// runs again writes each one once. Best-effort: a failure is logged, and
/// the attempt stays abandoned without a verdict.
///
/// Returns the `learn/costs.jsonl` lines of the attempts whose cost is
/// known, for the resume to append once it has committed (so a resume that
/// stops first writes none, rather than one twice).
fn settle_abandoned_attempts(
    run_dir: &Path,
    records: &RunRecords,
    attempts: &[InterruptedAttempt],
) -> Vec<String> {
    let dead: Vec<&InterruptedAttempt> = attempts
        .iter()
        .filter(|attempt| !attempt.cancelled)
        .collect();
    if dead.is_empty() {
        return Vec::new();
    }
    let writer = match TelemetryWriter::spawn(run_dir, TelemetryWriterConfig::default()) {
        Ok(writer) => writer,
        Err(error) => {
            tracing::warn!(
                run_dir = %run_dir.display(),
                %error,
                "resume: the run's attempt log cannot be written; its interrupted attempts stay \
                 without a verdict"
            );
            return Vec::new();
        }
    };
    let mut cost_lines = Vec::new();
    for attempt in dead {
        let Some(open) = records
            .opens
            .iter()
            .map(|open| &open.record)
            .find(|open| open.identity.attempt_key == attempt.attempt_key)
        else {
            continue;
        };
        let outcome = AttemptOutcome::Abandoned;
        let mut verdict = AttemptVerdictRecord::settle(open.identity.clone(), outcome, false);
        verdict.task_spec_hash.clone_from(&open.task_spec_hash);
        verdict.failure_class = Some(AttemptFailureClass {
            basis: Some("process_stopped".to_string()),
            ..AttemptFailureClass::new(outcome)
        });
        verdict.timing.attempt_started_at = open.attempt_started_at;
        verdict.timing.settled_at = Some(i64::try_from(unix_ms()).unwrap_or(i64::MAX));
        if let Some(route) = records.decisions.iter().rev().find(|decision| {
            decision.record.attempt_key.as_deref() == Some(attempt.attempt_key.as_str())
        }) {
            verdict.executed.provider = Some(route.record.selected_provider.clone());
            verdict.executed.model_requested = Some(route.record.selected_model.clone());
            verdict.executed.model_dispatched = Some(route.record.selected_model.clone());
        }
        verdict.cost = abandoned_cost(attempt);
        if let Some(line) = abandoned_cost_line(open, &verdict) {
            cost_lines.push(line);
        }
        writer.submit(verdict);
    }
    let stats = writer.close();
    if stats.dropped > 0 || stats.write_errors > 0 {
        tracing::warn!(
            run_dir = %run_dir.display(),
            dropped = stats.dropped,
            write_errors = stats.write_errors,
            "resume: some interrupted attempts got no `abandoned` verdict"
        );
    }
    cost_lines
}

/// The `learn/costs.jsonl` row of an attempt a resume settled `abandoned`
/// (bug-b7f6a8), in the shape the dispatcher writes a settled attempt's
/// (`graph_task_dispatch::feedback`'s `SettledCostRow`), so the daily ceiling
/// and the cost totals count what the dead attempt spent.
#[derive(Serialize)]
struct AbandonedCostRow<'a> {
    attempt_key: &'a str,
    outcome: AttemptOutcome,
    learning_label: Option<u8>,
    #[serde(flatten)]
    row: ExecutedRow<CostRecord>,
}

/// The [`AbandonedCostRow`] line of `verdict`, an `abandoned` verdict of the
/// attempt `open` opened; `None` when its cost is unknown, since a $0 row
/// would read as a free attempt.
fn abandoned_cost_line(open: &AttemptOpenRecord, verdict: &AttemptVerdictRecord) -> Option<String> {
    let cost_usd = verdict.cost.billed_usd?;
    let duration_ms = verdict
        .timing
        .settled_at
        .zip(open.attempt_started_at)
        .map_or(0, |(settled, started)| {
            u64::try_from(settled - started).unwrap_or(0)
        });
    let record = CostRecord {
        timestamp: chrono::Utc::now().to_rfc3339(),
        model: verdict
            .executed
            .model_dispatched
            .clone()
            .unwrap_or_default(),
        provider: verdict.executed.provider.clone().unwrap_or_default(),
        role: open.role.clone().unwrap_or_default(),
        plan_id: open.identity.plan_id.clone(),
        task_id: open.identity.task_id.clone(),
        complexity_band: open.tier.clone().unwrap_or_default(),
        input_tokens: 0,
        output_tokens: 0,
        cached_tokens: 0,
        cost_usd,
        duration_ms,
        success: false,
        session_id: String::new(),
        cost_source: verdict.cost.source,
        priced: Some(true),
        api_equiv_usd: None,
        price_snapshot_id: None,
    };
    let row = AbandonedCostRow {
        attempt_key: &verdict.identity.attempt_key,
        outcome: verdict.outcome,
        learning_label: verdict.learning_label,
        row: ExecutedRow::new(record, &verdict.executed),
    };
    serde_json::to_string(&row)
        .map_err(|error| {
            tracing::warn!(%error, "resume: an abandoned attempt's cost row did not serialize");
        })
        .ok()
}

/// What an `abandoned` attempt is charged (bug-b7f6a8): its finished calls,
/// plus the call it had in flight at its estimate, with the calls failover
/// settled as refused beside them, as a live attempt's verdict carries them
/// (bug-8bcd98). Unknown when the ledger did not record its hold.
fn abandoned_cost(attempt: &InterruptedAttempt) -> AttemptCost {
    let Some(spent) = attempt.spent_micro_usd else {
        return AttemptCost::default();
    };
    let estimated = attempt.estimated_micro_usd;
    let billed = spent.saturating_add(estimated.unwrap_or(0));
    AttemptCost {
        billed_usd: Some(micro_usd_to_usd(billed)),
        source: if estimated.is_some() {
            CostSource::Estimated
        } else {
            CostSource::ProviderUsage
        },
        estimated_usd: estimated.map(micro_usd_to_usd),
        refused_usd: attempt.refused_micro_usd.map(micro_usd_to_usd),
        ..AttemptCost::default()
    }
}

/// Build the [`GATE_VERDICT_EXTENSION`] entry for `summary`.
fn gate_verdict_extension(summary: &GateVerdictSummary) -> Result<CheckpointExtension> {
    let value = serde_json::to_value(summary).context("serialize gate verdict summary")?;
    host_extension(GATE_VERDICT_EXTENSION, value)
}

/// Build the optional, host-owned extension entry for `key`
/// (`<namespace>@<schema_version>`) holding `value`.
fn host_extension(key: &str, value: serde_json::Value) -> Result<CheckpointExtension> {
    let (namespace, version) = key
        .split_once('@')
        .with_context(|| format!("extension key `{key}` has no schema version"))?;
    let bytes =
        serde_json::to_vec(&value).with_context(|| format!("serialize extension `{key}`"))?;
    Ok(CheckpointExtension {
        namespace: namespace.to_string(),
        schema_version: version
            .parse()
            .with_context(|| format!("extension `{key}` schema version"))?,
        required: false,
        fingerprint: blake3::hash(&bytes).to_hex().to_string(),
        value,
    })
}

// ---------------------------------------------------------------------------
// Graph identity
// ---------------------------------------------------------------------------

/// How a checkpoint's recorded graph fingerprint relates to the plan being run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FingerprintMatch {
    /// The checkpoint records the plan's current fingerprint.
    New,
    /// The checkpoint records the Graph fingerprint an older roko computed;
    /// resuming it rewrites the checkpoint with the current one.
    Legacy,
    /// The checkpoint records neither: the plan changed after it was written.
    #[serde(rename = "none")]
    Mismatch,
}

impl FingerprintMatch {
    /// Label shown by `plan run --dry-run`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Legacy => "legacy",
            Self::Mismatch => "none",
        }
    }
}

/// The fingerprints a checkpoint of one converted plan graph may record.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GraphIdentity {
    /// Recorded by new and migrated checkpoints: the authored plan fingerprint
    /// when the plan's `tasks.toml` still describes the graph, otherwise the
    /// legacy Graph fingerprint.
    current: String,
    /// The Graph fingerprint recorded before authored plan fingerprints.
    legacy: String,
}

impl GraphIdentity {
    fn of(workdir: &Path, graph: &Graph) -> Result<Self> {
        let legacy = legacy_graph_execution_fingerprint(graph).context("fingerprint Graph")?;
        let current = match authored_plan(workdir, graph) {
            Some(authored) => {
                plan_graph_fingerprint(graph, &authored).context("fingerprint authored plan")?
            }
            None => legacy.clone(),
        };
        Ok(Self { current, legacy })
    }

    fn matching(&self, recorded: &str) -> FingerprintMatch {
        if recorded == self.current {
            FingerprintMatch::New
        } else if recorded == self.legacy {
            FingerprintMatch::Legacy
        } else {
            FingerprintMatch::Mismatch
        }
    }
}

/// The authored definition of the plan `graph` was converted from, read from
/// the `tasks.toml` in its task nodes' plan directory.
///
/// `None` when the graph has no plan task nodes or the file cannot be read, and
/// when the file no longer holds exactly the tasks the graph runs (it was
/// edited after the plan was loaded), so the identity never describes tasks
/// other than the ones executing.
fn authored_plan(workdir: &Path, graph: &Graph) -> Option<AuthoredPlan> {
    let specs: Vec<TaskExecutionSpec> = graph
        .inner
        .node_weights()
        .filter(|node| node.cell_type == TASK_EXECUTOR_CELL_TYPE)
        .map(|node| TaskExecutionSpec::from_config(&node.config))
        .collect();
    let plan_dir = Path::new(&specs.first()?.plan_dir);
    if plan_dir.as_os_str().is_empty() {
        return None;
    }
    let path = [plan_dir.to_path_buf(), workdir.join(plan_dir)]
        .into_iter()
        .map(|dir| dir.join("tasks.toml"))
        .find(|path| path.is_file())?;
    let content = std::fs::read_to_string(&path).ok()?;
    let authored = authored_plan_running(&content, &specs);
    if authored.is_none() {
        tracing::warn!(
            tasks_toml = %path.display(),
            "tasks.toml no longer matches the tasks this run converted; \
             its checkpoint keeps the legacy Graph fingerprint"
        );
    }
    authored
}

/// The authored plan in `content`, when its tasks are exactly those `specs` run.
///
/// A run's tasks carry the verify steps [`task_accept`] generated for their `[task.accept]` tests
/// in front of their own; the file does not. Those steps are set aside for the comparison, and
/// the sha256 each one pinned is recorded on its `[task.accept]` entry. The identity then changes
/// when a test is re-pinned with other content, but not with the store's place on disk.
fn authored_plan_running(content: &str, specs: &[TaskExecutionSpec]) -> Option<AuthoredPlan> {
    let mut authored = AuthoredPlan::from_tasks_toml(content).ok()?;
    let loaded = TasksFile::parse_str(content)
        .ok()?
        .tasks
        .iter()
        .map(|task| Some((task.id.clone(), serde_json::to_value(task).ok()?)))
        .collect::<Option<BTreeMap<_, _>>>()?;
    let mut pinned = BTreeMap::new();
    let running = specs
        .iter()
        .map(|spec| {
            let mut task: serde_json::Value = serde_json::from_str(&spec.task_def_json).ok()?;
            let id = task.get("id")?.as_str()?.to_string();
            let hashes = set_aside_pinned_steps(&mut task)?;
            if !hashes.is_empty() {
                pinned.insert(id.clone(), hashes);
            }
            Some((id, task))
        })
        .collect::<Option<BTreeMap<_, _>>>()?;
    if running != loaded || !authored.tasks.keys().eq(loaded.keys()) {
        return None;
    }
    for (id, hashes) in &pinned {
        record_pinned_hashes(authored.tasks.get_mut(id)?, hashes)?;
    }
    Some(authored)
}

/// Remove the generated acceptance steps from a converted task's `verify`, and return the sha256
/// each one pinned, in order. `None` when a step's hash cannot be read.
fn set_aside_pinned_steps(task: &mut serde_json::Value) -> Option<Vec<String>> {
    let Some(steps) = task
        .get_mut("verify")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return Some(Vec::new());
    };
    let mut hashes = Vec::new();
    let mut readable = true;
    steps.retain(|step| {
        let command = step
            .get("command")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        if !task_accept::is_pinned_command(command) {
            return true;
        }
        match task_accept::pinned_sha256(command) {
            Some(hash) => hashes.push(hash.to_string()),
            None => readable = false,
        }
        false
    });
    readable.then_some(hashes)
}

/// Record `hashes` on an authored task's `[task.accept]` entries, one per entry in order. The
/// entries deny unknown fields, so no authored entry has a `sha256` of its own.
fn record_pinned_hashes(task: &mut serde_json::Value, hashes: &[String]) -> Option<()> {
    let entries = task.pointer_mut("/accept/files")?.as_array_mut()?;
    if entries.len() != hashes.len() {
        return None;
    }
    for (entry, hash) in entries.iter_mut().zip(hashes) {
        entry.as_object_mut()?.insert(
            "sha256".to_string(),
            serde_json::Value::String(hash.clone()),
        );
    }
    Some(())
}

// ---------------------------------------------------------------------------
// Manifest
// ---------------------------------------------------------------------------

/// What one generation of a Graph checkpoint commits (gap-dc1d16).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommittedGeneration {
    /// Length in bytes of the committed prefix of the Activity log.
    pub activity_bytes: u64,
    /// BLAKE3 of that prefix, in hex.
    pub activity_blake3: String,
    /// Actual provider spend, in millionths of one USD.
    pub spent_micro_usd: u64,
    /// Spend reserved for provider calls in flight, in millionths of one USD.
    pub reserved_micro_usd: u64,
    /// Line numbers, from 0, of the committed records a resume refused for
    /// replay. The log keeps them, and every reader of it skips them.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub refused_records: BTreeSet<u64>,
    /// The attempts in flight when this generation was committed, and what
    /// each had spent (bug-b7f6a8): `reserved_micro_usd` is what they hold.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holds: Vec<CommittedHold>,
    /// The plan ceiling the operator raised during the run (`roko plan
    /// budget raise`, backlog 2118), in millionths of one USD, which a resume
    /// keeps; `None` when it was never raised. Before schema v5 the cost
    /// ledger held it instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raised_ceiling_micro_usd: Option<u64>,
}

/// What a resume settled of the holds a stopped process left in flight
/// (bug-b7f6a8).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SettledHolds {
    /// The plan's committed spend before the settlement, in millionths of one
    /// USD: what the run spent before the restart, the dead attempts left
    /// out.
    pub spent_before_micro_usd: u64,
    /// The reservation the settlement released.
    pub released_micro_usd: u64,
    /// What the dead attempts were charged: their finished calls the plan's
    /// books did not hold yet, and each call in flight at its estimate.
    pub charged_micro_usd: u64,
    /// The ledger recorded no holds, as one written before they were kept:
    /// the dead attempts' spend is unknown, and nothing was charged.
    pub spend_unknown: bool,
    /// The holds, as the last generation committed them.
    pub holds: Vec<CommittedHold>,
}

/// An attempt's hold on its plan's budget, as a commit recorded it
/// (bug-b7f6a8): what its finished model calls cost, and the call it had
/// admitted and not yet recorded. The plan budget commits its holds with each
/// call an attempt admits or records, so a resume after a crash settles what
/// the dead attempts spent instead of finding only an unresolved reservation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommittedHold {
    /// The attempt, once it opened (`{chain_key}:{attempt}`); `None` for a
    /// hold taken before its attempt opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_key: Option<String>,
    /// What its finished model calls cost, in millionths of one USD.
    #[serde(default)]
    pub spent_micro_usd: u64,
    /// Of `spent_micro_usd`, what the plan's books held already: the calls of
    /// the dispatches failover settled as refused (bug-8bcd98), which a
    /// settlement does not charge again.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub booked_micro_usd: u64,
    /// It had admitted a model call and not recorded it: the call was in
    /// flight.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_flight: bool,
    /// What that call was expected to cost, in millionths of one USD: the
    /// attempt's last call, else the plan's costliest so far; 0 when nothing
    /// had a price yet.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub in_flight_micro_usd: u64,
    /// One of its calls had no price, so what it spent is unknown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unpriced: bool,
}

const fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// What settling `holds` charges, in millionths of one USD: each hold's
/// finished calls the plan's books do not hold yet, and its call in flight at
/// its estimate (bug-b7f6a8).
fn hold_charge(holds: &[CommittedHold]) -> u64 {
    holds.iter().fold(0_u64, |total, hold| {
        total
            .saturating_add(hold.unbooked_micro_usd())
            .saturating_add(hold.in_flight_micro_usd)
    })
}

impl CommittedHold {
    /// What its finished calls cost that the plan's books do not hold yet, in
    /// millionths of one USD: its spend, less the calls of the dispatches
    /// failover settled as refused.
    #[must_use]
    pub const fn unbooked_micro_usd(&self) -> u64 {
        self.spent_micro_usd.saturating_sub(self.booked_micro_usd)
    }
}

/// Versioned metadata that makes an Activity JSONL file safe to resume.
///
/// The manifest is the checkpoint's only commit point (gap-dc1d16). Each
/// write names the next generation: under [`Self::committed`], the length and
/// BLAKE3 of the Activity log's committed prefix and the plan's cost at that
/// moment, which the manifest alone holds (schema v5). A durable change to
/// the log appends and syncs its Activity record first and writes the
/// manifest last, so a crash between the two leaves the record uncommitted.
/// A resume uses exactly the generation the manifest names: it sets aside the
/// log's bytes past the committed prefix, and fails closed when committed
/// bytes changed. It never rewrites committed bytes: it refuses a record by
/// its line number ([`CommittedGeneration::refused_records`]) instead.
///
/// Schema version 3 added `extensions` and `receipts` to the v2 fields,
/// version 4 the generation, and version 5 made the generation the only cost
/// store. A v2 manifest on disk is migrated in-memory to v3 with empty
/// extension/receipt maps, and a v3 manifest resumes as generation 0: its log
/// up to the last complete record, and the cost its ledger holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphCheckpointManifest {
    /// On-disk schema version.
    pub schema_version: u32,
    /// Plan/graph identifier.
    pub plan_id: String,
    /// BLAKE3 of the execution-relevant converted graph definition.
    pub graph_fingerprint: String,
    /// Run ID stored in every Activity record.
    pub run_id: String,
    /// Activity log filename, relative to this manifest.
    pub activity_log: String,
    /// The cost ledger filename, relative to this manifest, of a checkpoint
    /// written before schema v5; empty from v5, whose committed generation
    /// holds the cost.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cost_ledger: String,
    /// Last known run state.
    pub status: GraphCheckpointStatus,
    /// Last manifest update as Unix milliseconds.
    pub updated_at_ms: u128,
    /// The generation this manifest commits; 0 before generations (schema
    /// v2 or v3).
    #[serde(default)]
    pub generation: u64,
    /// What the generation commits; `None` only before generations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed: Option<CommittedGeneration>,
    /// Namespaced extension map. Keys are `<namespace>@<schema_version>`.
    #[serde(default)]
    pub extensions: BTreeMap<String, CheckpointExtension>,
    /// Idempotent receipt ledger. Keys are stable idempotency keys.
    #[serde(default)]
    pub receipts: BTreeMap<String, ReceiptLedgerEntry>,
}

/// Resolved files for one plan's Graph checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphCheckpointPaths {
    /// Versioned JSON manifest.
    pub manifest: PathBuf,
    /// Append-only Activity output log.
    pub activities: PathBuf,
    /// The cost ledger a checkpoint written before schema v5 kept beside the
    /// manifest: read for those alone, and set aside or put back with the
    /// checkpoint's other files. A v5 checkpoint writes none.
    pub costs: PathBuf,
}

impl GraphCheckpointPaths {
    /// Gate feedback pending for the plan's next task attempts, kept beside
    /// the manifest: `retry-feedback.json` in a checkpoint directory,
    /// `<stem>.retry-feedback.json` beside a checkpoint file.
    #[must_use]
    pub fn retry_feedback(&self) -> PathBuf {
        let in_directory = self
            .activities
            .file_name()
            .is_some_and(|name| name == "activities.jsonl");
        let stem = self.manifest.file_stem().and_then(|stem| stem.to_str());
        let file_name = match stem {
            Some(stem) if !in_directory => format!("{stem}.retry-feedback.json"),
            _ => "retry-feedback.json".to_string(),
        };
        self.manifest.with_file_name(file_name)
    }
}

/// A cost ledger file (`costs.json`) as checkpoints before schema v5 wrote
/// it beside the manifest, bound to the checkpoint by plan, graph and run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct GraphCostLedgerState {
    schema_version: u32,
    plan_id: String,
    graph_fingerprint: String,
    run_id: String,
    spent_micro_usd: u64,
    reserved_micro_usd: u64,
    /// The plan ceiling the operator raised during the run (`roko plan
    /// budget raise`, backlog 2118), which a resume keeps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    raised_ceiling_micro_usd: Option<u64>,
    /// The attempts in flight, as [`CommittedGeneration::holds`] commits
    /// them (bug-b7f6a8).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    holds: Vec<CommittedHold>,
}

/// Read the cost ledger at `path` that `manifest`'s checkpoint, written
/// before schema v5, kept beside it, and check that it belongs to it.
fn read_cost_ledger(
    path: &Path,
    manifest: &GraphCheckpointManifest,
    graph: &GraphIdentity,
) -> Result<GraphCostLedgerState> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("read Graph cost ledger {}", path.display()))?;
    let state: GraphCostLedgerState = serde_json::from_slice(&bytes)
        .with_context(|| format!("parse Graph cost ledger {}", path.display()))?;
    validate_cost_ledger_state(&state, manifest, graph)
        .with_context(|| format!("validate Graph cost ledger {}", path.display()))?;
    Ok(state)
}

/// A plan's actual provider cost as its checkpoint commits it: what the run
/// started from, and the checkpoint's commit point, through which every
/// change of it is committed as the next generation (gap-dc1d16). The
/// manifest's committed generation is its only store (schema v5): a crash
/// leaves exactly the cost of the last generation, with nothing to reconcile.
#[derive(Debug, Clone)]
pub struct GraphCostLedgerCheckpoint {
    /// Actual spend, in millionths of one USD.
    spent_micro_usd: u64,
    /// Spend reserved for provider calls in flight.
    reserved_micro_usd: u64,
    /// The plan ceiling the operator raised to during the run (backlog
    /// 2118), committed with every change of the cost.
    raised_ceiling_micro_usd: Option<u64>,
    /// The attempts in flight and what each had spent (bug-b7f6a8).
    holds: Vec<CommittedHold>,
    /// The checkpoint's commit point: each persist commits a generation.
    commits: Option<Arc<CheckpointCommits>>,
}

impl GraphCostLedgerCheckpoint {
    /// Restored actual spend in millionths of one USD.
    #[must_use]
    pub const fn spent_micro_usd(&self) -> u64 {
        self.spent_micro_usd
    }

    /// The plan ceiling the operator raised during the run, in millionths of
    /// one USD (backlog 2118).
    #[must_use]
    pub const fn raised_ceiling_micro_usd(&self) -> Option<u64> {
        self.raised_ceiling_micro_usd
    }

    /// Keep `ceiling_micro_usd`, the plan ceiling the operator raised to,
    /// with the latest spend, so a resume keeps it (backlog 2118). A raise
    /// that cannot be committed is not kept.
    pub(crate) fn persist_raised_ceiling(
        &mut self,
        ceiling_micro_usd: u64,
        spent_micro_usd: u64,
        reserved_micro_usd: u64,
        holds: Vec<CommittedHold>,
    ) -> Result<()> {
        let previous = self.raised_ceiling_micro_usd.replace(ceiling_micro_usd);
        let persisted = self.persist(spent_micro_usd, reserved_micro_usd, holds);
        if persisted.is_err() {
            self.raised_ceiling_micro_usd = previous;
        }
        persisted
    }

    /// Commit the latest actual spend, with the attempts in flight and what
    /// each has spent (bug-b7f6a8) and the raised ceiling, as the
    /// checkpoint's next generation (gap-dc1d16).
    pub(crate) fn persist(
        &self,
        spent_micro_usd: u64,
        reserved_micro_usd: u64,
        holds: Vec<CommittedHold>,
    ) -> Result<()> {
        match &self.commits {
            Some(commits) => commits.commit_cost(CommittedCost {
                spent_micro_usd,
                reserved_micro_usd,
                raised_ceiling_micro_usd: self.raised_ceiling_micro_usd,
                holds,
            }),
            None => Ok(()),
        }
    }

    /// Settle the holds of the attempts a stopped process left in flight
    /// (bug-b7f6a8). A resume calls this once it holds the runner lock, so
    /// no other process runs the plan: what each dead attempt's finished
    /// calls cost, less those the plan's books hold already (a dispatch
    /// failover settled as refused), and the call it had in flight at the
    /// estimate it was admitted at, become spent, and nothing stays
    /// reserved. A checkpoint that recorded no holds (one written before
    /// holds were kept) has its reservation released with its spend unknown.
    /// The settled cost is committed with the resume's first generation.
    /// `None` when nothing was held.
    fn settle_dead_holds(&mut self) -> Option<SettledHolds> {
        if self.reserved_micro_usd == 0 && self.holds.is_empty() {
            return None;
        }
        let holds = std::mem::take(&mut self.holds);
        let charged = hold_charge(&holds);
        let settled = SettledHolds {
            spent_before_micro_usd: self.spent_micro_usd,
            released_micro_usd: self.reserved_micro_usd,
            charged_micro_usd: charged,
            spend_unknown: holds.is_empty(),
            holds,
        };
        self.spent_micro_usd = self.spent_micro_usd.saturating_add(charged);
        self.reserved_micro_usd = 0;
        Some(settled)
    }

    /// What the plan has spent with the holds the checkpoint records settled
    /// as [`Self::settle_dead_holds`] settles them, in millionths of one USD:
    /// the spend a resume carries (bug-b7f6a8).
    fn settled_spend_micro_usd(&self) -> u64 {
        self.spent_micro_usd
            .saturating_add(hold_charge(&self.holds))
    }

    /// The cost a resume of `manifest`'s checkpoint takes: what its
    /// generation committed. A v4 checkpoint kept the raised ceiling in its
    /// cost ledger alone, so it comes from there while the ledger is there
    /// and belongs to the checkpoint; else the run caps at its configured
    /// ceiling. A checkpoint from before generations (v2, v3) takes its whole
    /// cost from its ledger, which must be there and belong to it.
    fn load(
        paths: &GraphCheckpointPaths,
        manifest: &GraphCheckpointManifest,
        graph: &GraphIdentity,
    ) -> Result<GraphCostLedgerCheckpoint> {
        let Some(committed) = &manifest.committed else {
            let ledger = read_cost_ledger(&paths.costs, manifest, graph)?;
            return Ok(Self {
                spent_micro_usd: ledger.spent_micro_usd,
                reserved_micro_usd: ledger.reserved_micro_usd,
                raised_ceiling_micro_usd: ledger.raised_ceiling_micro_usd,
                holds: ledger.holds,
                commits: None,
            });
        };
        let raised_ceiling_micro_usd = if manifest.schema_version <= LEDGER_SCHEMA_VERSION {
            read_cost_ledger(&paths.costs, manifest, graph)
                .ok()
                .and_then(|ledger| ledger.raised_ceiling_micro_usd)
        } else {
            committed.raised_ceiling_micro_usd
        };
        Ok(Self {
            spent_micro_usd: committed.spent_micro_usd,
            reserved_micro_usd: committed.reserved_micro_usd,
            raised_ceiling_micro_usd,
            holds: committed.holds.clone(),
            commits: None,
        })
    }
}

/// The plan's cost as one commit records it ([`CheckpointCommits::commit_cost`]).
struct CommittedCost {
    spent_micro_usd: u64,
    reserved_micro_usd: u64,
    raised_ceiling_micro_usd: Option<u64>,
    holds: Vec<CommittedHold>,
}

/// The commit point of one Graph checkpoint (gap-dc1d16), shared by the
/// run's Activity recorder, its plan budget's cost ledger and its own
/// manifest writes.
///
/// Each commit writes the manifest last, naming the next generation: after
/// the recorder appended and synced a record, when the plan's cost changed,
/// or when the run changes the manifest itself.
#[derive(Debug)]
struct CheckpointCommits {
    /// The manifest file.
    path: PathBuf,
    state: parking_lot::Mutex<CommitState>,
}

#[derive(Debug)]
struct CommitState {
    /// The manifest as last committed.
    manifest: GraphCheckpointManifest,
    /// What the next commit commits.
    committed: CommittedGeneration,
    /// BLAKE3 state of the Activity log's committed prefix.
    activity_hash: blake3::Hasher,
}

/// The commit points of this process's open checkpoints, by manifest path:
/// the plans it is running. A forced exit marks each that still reads
/// `running` interrupted through its commit point, so a commit that lands
/// later keeps that status ([`mark_open_checkpoints_interrupted`]). It is
/// the process's one list of its running plans' checkpoints.
static OPEN_COMMITS: std::sync::Mutex<BTreeMap<PathBuf, Weak<CheckpointCommits>>> =
    std::sync::Mutex::new(BTreeMap::new());

fn open_commits() -> std::sync::MutexGuard<'static, BTreeMap<PathBuf, Weak<CheckpointCommits>>> {
    OPEN_COMMITS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl CheckpointCommits {
    /// Open the commit point of the checkpoint whose manifest is `path`, as
    /// last committed in `manifest`, with `committed` and `activity_hash` for
    /// the Activity log's committed prefix.
    fn open(
        path: PathBuf,
        manifest: GraphCheckpointManifest,
        committed: CommittedGeneration,
        activity_hash: blake3::Hasher,
    ) -> Arc<Self> {
        let commits = Arc::new(Self {
            path: path.clone(),
            state: parking_lot::Mutex::new(CommitState {
                manifest,
                committed,
                activity_hash,
            }),
        });
        let mut open = open_commits();
        open.retain(|_, weak| weak.strong_count() > 0);
        open.insert(path, Arc::downgrade(&commits));
        commits
    }

    /// What the last commit committed.
    fn committed(&self) -> CommittedGeneration {
        self.state.lock().committed.clone()
    }

    /// Commit `manifest`, the run's own copy, as the next generation, and
    /// bring the copy's generation fields up to date.
    fn commit_manifest(&self, manifest: &mut GraphCheckpointManifest) -> Result<()> {
        let mut guard = self.state.lock();
        let state = &mut *guard;
        let generation = state.manifest.generation;
        state.manifest.clone_from(manifest);
        state.manifest.generation = generation;
        let written = self.write(state);
        manifest.clone_from(&state.manifest);
        written
    }

    /// Commit a record the Activity recorder appended and synced.
    fn commit_record(&self, record: &[u8]) -> Result<()> {
        let mut guard = self.state.lock();
        let state = &mut *guard;
        state.activity_hash.update(record);
        state.committed.activity_bytes += record.len() as u64;
        state.committed.activity_blake3 = state.activity_hash.finalize().to_hex().to_string();
        self.write(state)
    }

    /// Commit the plan's cost: its spend, reservation, holds and raised
    /// ceiling.
    fn commit_cost(&self, cost: CommittedCost) -> Result<()> {
        let mut guard = self.state.lock();
        let state = &mut *guard;
        state.committed.spent_micro_usd = cost.spent_micro_usd;
        state.committed.reserved_micro_usd = cost.reserved_micro_usd;
        state.committed.raised_ceiling_micro_usd = cost.raised_ceiling_micro_usd;
        state.committed.holds = cost.holds;
        self.write(state)
    }

    /// Mark the checkpoint `interrupted` by the stop request `by` if it still
    /// reads `running`, as the next generation. Returns whether it was
    /// marked.
    fn mark_interrupted(&self, by: &str) -> Result<bool> {
        let mut guard = self.state.lock();
        let state = &mut *guard;
        if state.manifest.status != GraphCheckpointStatus::Running {
            return Ok(false);
        }
        state.manifest.status = GraphCheckpointStatus::Interrupted;
        set_stop_cause(&mut state.manifest, Some(by))?;
        self.write(state)?;
        Ok(true)
    }

    /// Write the manifest as the next generation, which holds the plan's
    /// cost: it names no cost ledger from now on (schema v5).
    fn write(&self, state: &mut CommitState) -> Result<()> {
        let manifest = &mut state.manifest;
        manifest.schema_version = CHECKPOINT_SCHEMA_VERSION;
        manifest.cost_ledger.clear();
        manifest.generation += 1;
        manifest.committed = Some(state.committed.clone());
        manifest.updated_at_ms = unix_ms();
        write_manifest_atomic(&self.path, manifest)
    }
}

/// A recorder commit hook that commits each record at `commits`.
fn commit_hook(
    commits: &Arc<CheckpointCommits>,
) -> impl Fn(&[u8]) -> std::io::Result<()> + Send + Sync + 'static {
    let commits = Arc::clone(commits);
    move |record: &[u8]| {
        commits
            .commit_record(record)
            .map_err(|error| std::io::Error::other(format!("{error:#}")))
    }
}

/// Recorder/replayer pair prepared for one Graph execution.
pub struct PreparedGraphCheckpoint {
    paths: GraphCheckpointPaths,
    manifest: GraphCheckpointManifest,
    /// The checkpoint's commit point, shared with the recorder and the cost
    /// ledger (gap-dc1d16).
    commits: Arc<CheckpointCommits>,
    recorder: Option<ActivityRecorder>,
    replayer: Option<ActivityReplayer>,
    replayed_entries: usize,
    cost_ledger: Option<GraphCostLedgerCheckpoint>,
    invalidated_on_resume: Vec<InvalidatedActivity>,
    /// The run's safety provenance sink, whose summary every manifest write
    /// stores (gap-ff95f5).
    safety_provenance: Option<Arc<GraphProvenanceSink>>,
    /// The checkpoint this run set aside to start the plan over (bug-cbdb6b).
    set_aside: Option<SetAsideCheckpoint>,
    /// What this resume settled of the holds a stopped process left in
    /// flight (bug-b7f6a8).
    settled_holds: Option<SettledHolds>,
    /// The `learn/costs.jsonl` lines of the attempts this resume settled
    /// `abandoned`, appended once its first generation is committed.
    abandoned_cost_lines: Vec<String>,
}

impl std::fmt::Debug for PreparedGraphCheckpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedGraphCheckpoint")
            .field("paths", &self.paths)
            .field("replayed_entries", &self.replayed_entries)
            .finish_non_exhaustive()
    }
}

impl PreparedGraphCheckpoint {
    /// Run ID shared by telemetry, the manifest, and JSONL records.
    #[must_use]
    pub fn run_id(&self) -> &str {
        &self.manifest.run_id
    }

    /// Number of previously completed Activities available for replay.
    #[must_use]
    pub const fn replayed_entries(&self) -> usize {
        self.replayed_entries
    }

    /// Resolved checkpoint paths.
    #[must_use]
    pub const fn paths(&self) -> &GraphCheckpointPaths {
        &self.paths
    }

    /// The checkpoint of an earlier run that this run set aside to start the
    /// plan over, which the run's events name (bug-cbdb6b).
    #[must_use]
    pub const fn set_aside(&self) -> Option<&SetAsideCheckpoint> {
        self.set_aside.as_ref()
    }

    /// What this resume settled of the holds a stopped process left in
    /// flight (bug-b7f6a8); `None` when nothing was held.
    #[must_use]
    pub const fn settled_holds(&self) -> Option<&SettledHolds> {
        self.settled_holds.as_ref()
    }

    /// The plan's spend this run took over from its earlier processes, in
    /// millionths of one USD: what it spent before the restart, the dead
    /// attempts' settled spend included (bug-b7f6a8). 0 for a fresh run.
    #[must_use]
    pub fn restored_spend_micro_usd(&self) -> u64 {
        self.cost_ledger
            .as_ref()
            .map_or(0, GraphCostLedgerCheckpoint::spent_micro_usd)
    }

    /// This checkpoint, saying it set `set_aside` aside.
    fn setting_aside(mut self, set_aside: Option<SetAsideCheckpoint>) -> Self {
        self.set_aside = set_aside;
        self
    }

    /// Move the prepared recorder into a Graph Engine.
    pub fn take_recorder(&mut self) -> ActivityRecorder {
        self.recorder
            .take()
            .expect("Graph checkpoint recorder may only be taken once")
    }

    /// Move the optional replayer into a Graph Engine.
    pub fn take_replayer(&mut self) -> Option<ActivityReplayer> {
        self.replayer.take()
    }

    /// Move the restored durable cost ledger into the task dispatcher.
    pub fn take_cost_ledger(&mut self) -> GraphCostLedgerCheckpoint {
        self.cost_ledger
            .take()
            .expect("Graph cost ledger may only be taken once")
    }

    /// Persist the terminal state after Graph execution.
    pub fn finish(&mut self, succeeded: bool) -> Result<()> {
        self.finish_with_status(if succeeded {
            GraphCheckpointStatus::Succeeded
        } else {
            GraphCheckpointStatus::Failed
        })
    }

    /// Persist an explicit terminal state, e.g. `Interrupted` after a signal.
    pub fn finish_with_status(&mut self, status: GraphCheckpointStatus) -> Result<()> {
        self.manifest.status = status;
        // Best-effort: a verdict summary failure must not block the terminal write.
        if let Err(error) = self.refresh_gate_verdicts() {
            tracing::warn!(%error, "gate verdict checkpoint summary refresh failed");
        }
        if let Err(error) = self.refresh_safety_provenance() {
            tracing::warn!(%error, "safety provenance checkpoint summary refresh failed");
        }
        self.commit_manifest()
    }

    /// Commit the manifest as the checkpoint's next generation (gap-dc1d16).
    fn commit_manifest(&mut self) -> Result<()> {
        self.commits.commit_manifest(&mut self.manifest)
    }

    /// The Activity log's records that count, as of the last commit: the
    /// committed ones, less those a resume refused.
    fn counted_records(&self) -> Result<Vec<RecordEntry>> {
        let committed = self.commits.committed();
        counted_records(
            &self.paths.activities,
            &self.manifest.plan_id,
            &self.manifest.run_id,
            Some(&committed),
        )
        .with_context(|| {
            format!(
                "read Graph Activity checkpoint {}",
                self.paths.activities.display()
            )
        })
    }

    /// Last persisted lifecycle state.
    #[must_use]
    pub const fn status(&self) -> GraphCheckpointStatus {
        self.manifest.status
    }

    /// Records refused for replay by this resume; their nodes re-run.
    #[must_use]
    pub fn invalidated_activities(&self) -> &[InvalidatedActivity] {
        &self.invalidated_on_resume
    }

    /// Record how this run left the tasks it did not complete, replacing the
    /// previous run's record. The next terminal write persists it.
    pub fn record_task_outcomes(&mut self, summary: &TaskOutcomeSummary) -> Result<()> {
        if summary == &TaskOutcomeSummary::default() {
            self.manifest.extensions.remove(TASK_OUTCOME_EXTENSION);
            return Ok(());
        }
        let value = serde_json::to_value(summary).context("serialize task outcomes")?;
        self.manifest.extensions.insert(
            TASK_OUTCOME_EXTENSION.to_string(),
            host_extension(TASK_OUTCOME_EXTENSION, value)?,
        );
        Ok(())
    }

    /// Record what stopped this run (`by`, e.g. `deadline`) under
    /// [`STOP_EXTENSION`], or that nothing did, replacing the previous run's
    /// record (gap-fab2cc). The next terminal write persists it.
    pub fn record_stop_cause(&mut self, by: Option<&str>) -> Result<()> {
        set_stop_cause(&mut self.manifest, by)
    }

    /// Record how the plan was delivered into its run's batch branch
    /// (spec-f830c4): `batch` under [`BATCH_EXTENSION`], and the whole
    /// `receipt` under [`DELIVERY_EXTENSION`] so a resume can continue that
    /// delivery. The next terminal write persists them.
    pub fn record_batch_delivery(
        &mut self,
        batch: serde_json::Value,
        receipt: &roko_graph::delivery::CompletionDeliveryReceiptV1,
    ) -> Result<()> {
        let mut delivery = roko_graph::delivery::delivery_extension_value(receipt);
        delivery["receipt"] =
            serde_json::to_value(receipt).context("serialize delivery receipt")?;
        for (key, value) in [(DELIVERY_EXTENSION, delivery), (BATCH_EXTENSION, batch)] {
            self.manifest
                .extensions
                .insert(key.to_string(), host_extension(key, value)?);
        }
        Ok(())
    }

    /// Record what the plan's run left on its plan branch, `work`, under
    /// [`BATCH_EXTENSION`] (bug-db89d4): beside this run's delivery record
    /// when it has one, else in `record`, which names the run's batch. The
    /// next terminal write persists it.
    pub fn record_batch_work(
        &mut self,
        record: serde_json::Value,
        work: serde_json::Value,
    ) -> Result<()> {
        let mut value = self
            .manifest
            .extensions
            .get(BATCH_EXTENSION)
            .map(|extension| extension.value.clone())
            .filter(|recorded| recorded["run_id"] == record["run_id"])
            .unwrap_or(record);
        value["work"] = work;
        self.manifest.extensions.insert(
            BATCH_EXTENSION.to_string(),
            host_extension(BATCH_EXTENSION, value)?,
        );
        Ok(())
    }

    /// Record the plan's whole-plan check in the shared working tree
    /// (gap-60233f) under [`PLAN_VERIFY_EXTENSION`]. The next terminal write
    /// persists it.
    pub fn record_plan_verify(&mut self, record: &PlanVerifyRecord) -> Result<()> {
        let value = serde_json::to_value(record).context("serialize the plan check record")?;
        self.manifest.extensions.insert(
            PLAN_VERIFY_EXTENSION.to_string(),
            host_extension(PLAN_VERIFY_EXTENSION, value)?,
        );
        Ok(())
    }

    /// Record the hand-backs of the plan's failed whole-plan check to its
    /// tasks in this run (find-5bcba7) under [`PLAN_HANDBACKS_EXTENSION`],
    /// replacing an earlier run's; an empty list removes them. The next
    /// terminal write persists it.
    pub fn record_plan_handbacks(&mut self, value: serde_json::Value) -> Result<()> {
        if value.as_array().is_some_and(Vec::is_empty) {
            self.manifest.extensions.remove(PLAN_HANDBACKS_EXTENSION);
            return Ok(());
        }
        self.manifest.extensions.insert(
            PLAN_HANDBACKS_EXTENSION.to_string(),
            host_extension(PLAN_HANDBACKS_EXTENSION, value)?,
        );
        Ok(())
    }

    /// The delivery receipt an earlier process of this checkpoint recorded
    /// with [`Self::record_batch_delivery`], if any.
    #[must_use]
    pub fn recorded_delivery(&self) -> Option<roko_graph::delivery::CompletionDeliveryReceiptV1> {
        let receipt = self
            .manifest
            .extensions
            .get(DELIVERY_EXTENSION)?
            .value
            .get("receipt")?;
        serde_json::from_value(receipt.clone()).ok()
    }

    /// Decode the persisted [`GATE_VERDICT_EXTENSION`] summary, if any.
    #[must_use]
    pub fn gate_verdicts(&self) -> Option<GateVerdictSummary> {
        self.manifest
            .extensions
            .get(GATE_VERDICT_EXTENSION)
            .and_then(|extension| serde_json::from_value(extension.value.clone()).ok())
    }

    /// The gate verdict of each task output recorded so far, replayed outputs
    /// included. The engine records a node's output before it reports the
    /// node complete, so a completed task's verdict is already here. A record
    /// a resume refused does not count.
    #[must_use]
    pub fn recorded_gate_verdicts(&self) -> BTreeMap<String, TaskGateVerdict> {
        match self.counted_records() {
            Ok(records) => recorded_gate_verdicts(&records),
            Err(error) => {
                tracing::warn!(
                    error = %format!("{error:#}"),
                    "recorded gate verdicts unreadable"
                );
                BTreeMap::new()
            }
        }
    }

    /// Rebuild the gate-verdict extension from the durable Activity log.
    ///
    /// The host-owned summary is replaced wholesale, so this bypasses the
    /// write-once fingerprint guard of [`Self::register_extension`].
    fn refresh_gate_verdicts(&mut self) -> Result<()> {
        let records = self.counted_records()?;
        let summary = GateVerdictSummary {
            verdicts: recorded_gate_verdicts(&records),
            invalidated_on_resume: self.invalidated_on_resume.clone(),
        };
        if summary == GateVerdictSummary::default() {
            // Nothing verified or invalidated: keep the manifest free of an
            // empty summary (and drop a stale one).
            self.manifest.extensions.remove(GATE_VERDICT_EXTENSION);
            return Ok(());
        }
        let extension = gate_verdict_extension(&summary)?;
        self.manifest
            .extensions
            .insert(GATE_VERDICT_EXTENSION.to_string(), extension);
        Ok(())
    }

    /// Record under [`INTERRUPTED_ATTEMPT_EXTENSION`] the tasks whose latest
    /// attempt of this run a stop cut off, read from the run's attempt log in
    /// `workdir`, replacing the previous resume's record (gap-36f3fb).
    fn record_interrupted_attempts(&mut self, workdir: &Path) -> Result<()> {
        let layout = RokoLayout::for_project(workdir);
        let run_dir = layout.run_dir(&self.manifest.run_id);
        let recorded = recorded_nodes(&self.counted_records()?);
        let records = match RunRecords::load(&run_dir) {
            Ok(records) => records,
            Err(error) => {
                tracing::warn!(
                    run_dir = %run_dir.display(),
                    %error,
                    "resume: the run's attempt log is unreadable; interrupted attempts go \
                     unrecorded"
                );
                RunRecords::default()
            }
        };
        let mut attempts = interrupted_attempts(&records, &self.manifest.plan_id, &recorded);
        // What each dead attempt spent, as its settled hold says (bug-b7f6a8).
        if let Some(settled) = &self.settled_holds {
            for attempt in &mut attempts {
                let hold = settled
                    .holds
                    .iter()
                    .find(|hold| hold.attempt_key.as_deref() == Some(attempt.attempt_key.as_str()));
                if let Some(hold) = hold {
                    attempt.spent_micro_usd = Some(hold.unbooked_micro_usd());
                    attempt.estimated_micro_usd =
                        hold.in_flight.then_some(hold.in_flight_micro_usd);
                    attempt.refused_micro_usd =
                        (hold.booked_micro_usd > 0).then_some(hold.booked_micro_usd);
                }
            }
        }
        if attempts.is_empty() {
            self.manifest
                .extensions
                .remove(INTERRUPTED_ATTEMPT_EXTENSION);
            return Ok(());
        }
        for attempt in &attempts {
            tracing::warn!(
                task_id = %attempt.task_id,
                attempt_key = %attempt.attempt_key,
                cancelled = attempt.cancelled,
                spent_micro_usd = attempt.spent_micro_usd,
                estimated_micro_usd = attempt.estimated_micro_usd,
                "resume: the task's last attempt stopped before it settled; anything it wrote \
                 is still in the task's checkout, and the task runs again on top of it"
            );
        }
        self.abandoned_cost_lines = settle_abandoned_attempts(&run_dir, &records, &attempts);
        let value = serde_json::to_value(InterruptedAttempts { attempts })
            .context("serialize interrupted attempts")?;
        self.manifest.extensions.insert(
            INTERRUPTED_ATTEMPT_EXTENSION.to_string(),
            host_extension(INTERRUPTED_ATTEMPT_EXTENSION, value)?,
        );
        Ok(())
    }

    /// Append the `learn/costs.jsonl` rows of the attempts this resume
    /// settled `abandoned` (bug-b7f6a8). Best-effort: a failure is logged.
    fn append_abandoned_cost_lines(&mut self, workdir: &Path) {
        let lines = std::mem::take(&mut self.abandoned_cost_lines);
        if lines.is_empty() {
            return;
        }
        let path = RokoLayout::for_project(workdir)
            .learn_dir()
            .join("costs.jsonl");
        for line in lines {
            if let Err(error) = roko_core::io::append_jsonl_line(&path, &line) {
                tracing::warn!(
                    path = %path.display(),
                    %error,
                    "resume: an abandoned attempt's cost row was not written"
                );
            }
        }
    }

    // ---- Extension registration ----

    /// Register a namespaced extension in the checkpoint manifest.
    ///
    /// The extension map key is `<namespace>@<schema_version>`. Duplicate
    /// registration with the same fingerprint is a no-op success. Duplicate
    /// registration with a different fingerprint fails closed.
    ///
    /// # Errors
    ///
    /// Returns an error if an extension with the same key but a different
    /// fingerprint is already registered.
    pub fn register_extension(&mut self, ext: CheckpointExtension) -> Result<()> {
        let key = format!("{}@{}", ext.namespace, ext.schema_version);
        if let Some(existing) = self.manifest.extensions.get(&key) {
            if existing.fingerprint != ext.fingerprint {
                bail!(
                    "extension '{key}' already registered with fingerprint '{}', \
                     cannot re-register with different fingerprint '{}'",
                    existing.fingerprint,
                    ext.fingerprint
                );
            }
            // Same fingerprint: idempotent success.
            return Ok(());
        }
        self.manifest.extensions.insert(key, ext);
        Ok(())
    }

    /// Look up a registered extension by its full key (`namespace@version`).
    #[must_use]
    pub fn extension(&self, key: &str) -> Option<&CheckpointExtension> {
        self.manifest.extensions.get(key)
    }

    /// Return a read-only view of all registered extensions.
    #[must_use]
    pub fn extensions(&self) -> &BTreeMap<String, CheckpointExtension> {
        &self.manifest.extensions
    }

    // ---- Receipt ledger ----

    /// Prepare a new receipt in the ledger.
    ///
    /// If a receipt with this idempotency key already exists and is in the
    /// same state, this is a no-op success. If it exists in a later state,
    /// the existing receipt is returned (forward-only transitions).
    ///
    /// # Errors
    ///
    /// Returns an error only if the ledger invariants are violated (which
    /// should not happen in normal operation).
    pub fn prepare_receipt(
        &mut self,
        idempotency_key: String,
        owner: String,
        correlation_id: String,
    ) -> Result<&ReceiptLedgerEntry> {
        let now = unix_ms();
        if self.manifest.receipts.contains_key(&idempotency_key) {
            // Already at or past Prepared: idempotent success.
            return Ok(self.manifest.receipts.get(&idempotency_key).unwrap());
        }
        let entry = ReceiptLedgerEntry {
            idempotency_key: idempotency_key.clone(),
            owner,
            correlation_id,
            state: ReceiptState::Prepared,
            evidence_ref: None,
            updated_at_ms: now,
            last_error: None,
        };
        self.manifest
            .receipts
            .insert(idempotency_key.clone(), entry);
        Ok(self.manifest.receipts.get(&idempotency_key).unwrap())
    }

    /// Transition a receipt from `Prepared` to `Committed`.
    ///
    /// Repeating `commit_receipt` on an already-`Committed` or `Settled`
    /// receipt is a no-op success. Calling it on a nonexistent receipt or
    /// attempting a reverse transition fails closed.
    ///
    /// # Errors
    ///
    /// Returns an error if the receipt does not exist or a reverse transition
    /// is attempted.
    pub fn commit_receipt(
        &mut self,
        idempotency_key: &str,
        evidence_ref: Option<String>,
    ) -> Result<&ReceiptLedgerEntry> {
        let entry = self
            .manifest
            .receipts
            .get_mut(idempotency_key)
            .ok_or_else(|| anyhow::anyhow!("receipt '{idempotency_key}' not found in ledger"))?;

        match entry.state {
            ReceiptState::Prepared => {
                entry.state = ReceiptState::Committed;
                entry.evidence_ref = evidence_ref;
                entry.updated_at_ms = unix_ms();
                entry.last_error = None;
            }
            ReceiptState::Committed | ReceiptState::Settled => {
                // Already at or past Committed: idempotent success.
            }
        }

        Ok(self
            .manifest
            .receipts
            .get(idempotency_key)
            .expect("entry exists"))
    }

    /// Transition a receipt from `Committed` to `Settled`.
    ///
    /// Repeating `settle_receipt` on an already-`Settled` receipt is a no-op.
    /// Calling it on a `Prepared` receipt (skipping `Committed`) fails closed.
    ///
    /// # Errors
    ///
    /// Returns an error if the receipt does not exist, is still `Prepared`
    /// (skipped transition), or the idempotency key is unknown.
    pub fn settle_receipt(&mut self, idempotency_key: &str) -> Result<&ReceiptLedgerEntry> {
        let entry = self
            .manifest
            .receipts
            .get_mut(idempotency_key)
            .ok_or_else(|| anyhow::anyhow!("receipt '{idempotency_key}' not found in ledger"))?;

        match entry.state {
            ReceiptState::Prepared => {
                bail!(
                    "cannot settle receipt '{idempotency_key}': still in Prepared state \
                     (must commit first)"
                );
            }
            ReceiptState::Committed => {
                entry.state = ReceiptState::Settled;
                entry.updated_at_ms = unix_ms();
                entry.last_error = None;
            }
            ReceiptState::Settled => {
                // Already settled: idempotent success.
            }
        }

        Ok(self
            .manifest
            .receipts
            .get(idempotency_key)
            .expect("entry exists"))
    }

    /// Look up a receipt by its idempotency key.
    #[must_use]
    pub fn receipt(&self, idempotency_key: &str) -> Option<&ReceiptLedgerEntry> {
        self.manifest.receipts.get(idempotency_key)
    }

    /// Return a read-only view of all receipts in the ledger.
    #[must_use]
    pub fn receipts(&self) -> &BTreeMap<String, ReceiptLedgerEntry> {
        &self.manifest.receipts
    }

    /// Record an error on a receipt without changing its state.
    ///
    /// This is used by the reconciliation owner when a `Prepared` receipt's
    /// external call fails: the error is stored, and the receipt remains
    /// `Prepared` for retry.
    pub fn record_receipt_error(
        &mut self,
        idempotency_key: &str,
        error: impl Into<String>,
    ) -> Result<()> {
        let entry = self
            .manifest
            .receipts
            .get_mut(idempotency_key)
            .ok_or_else(|| anyhow::anyhow!("receipt '{idempotency_key}' not found in ledger"))?;
        entry.last_error = Some(error.into());
        entry.updated_at_ms = unix_ms();
        Ok(())
    }

    /// Persist the current manifest (with extensions and receipts) atomically.
    ///
    /// Call this after registering extensions or transitioning receipts to
    /// make the change durable before the next external call.
    pub fn persist_manifest(&mut self) -> Result<()> {
        self.refresh_safety_provenance()?;
        self.commit_manifest()
    }

    /// Keep the run's safety provenance (gap-ff95f5): every later manifest
    /// write stores `sink`'s summary under [`EXT_SAFETY_PROVENANCE`].
    pub fn attach_safety_provenance(&mut self, sink: Arc<GraphProvenanceSink>) {
        self.safety_provenance = Some(sink);
    }

    /// The run's safety provenance as the checkpoint stored it under
    /// [`EXT_SAFETY_PROVENANCE`]; `None` when it stored none, as for a fresh
    /// run or a checkpoint from before gap-ff95f5.
    ///
    /// # Errors
    ///
    /// Fails closed on a version of the extension this build cannot read, or
    /// a value it cannot decode.
    pub fn stored_safety_provenance(&self) -> Result<Option<SafetyProvenanceSummary>> {
        let unknown = self.manifest.extensions.iter().find(|(key, extension)| {
            extension.namespace == SAFETY_PROVENANCE_NAMESPACE
                && (key.as_str() != EXT_SAFETY_PROVENANCE || extension.schema_version != 1)
        });
        if let Some((key, _)) = unknown {
            bail!("safety provenance: this build cannot read the checkpoint's `{key}`");
        }
        let Some(extension) = self.manifest.extensions.get(EXT_SAFETY_PROVENANCE) else {
            return Ok(None);
        };
        serde_json::from_value(extension.value.clone())
            .map(Some)
            .context("safety provenance: decode the checkpoint's summary")
    }

    /// Open the run's safety provenance sink, attach it, and store its
    /// summary (gap-ff95f5). A run whose checkpoint stored no provenance
    /// starts fresh, whatever history the workspace's logs hold. A resumed
    /// run's sink comes back from what the checkpoint stored, its own records
    /// checked against the witness and custody logs, so call this before any
    /// task runs; see [`GraphProvenanceSink::resume`].
    ///
    /// # Errors
    ///
    /// Fails closed when the stored provenance or the run's records do not
    /// check out.
    pub fn open_safety_provenance(&mut self, workdir: &Path) -> Result<Arc<GraphProvenanceSink>> {
        let sink = match self.stored_safety_provenance()? {
            Some(stored) => GraphProvenanceSink::resume(workdir, &self.manifest.run_id, &stored)?,
            None => GraphProvenanceSink::start(workdir)?,
        };
        let sink = Arc::new(sink);
        self.attach_safety_provenance(Arc::clone(&sink));
        self.persist_manifest()?;
        Ok(sink)
    }

    /// Rebuild the [`EXT_SAFETY_PROVENANCE`] extension from the attached
    /// sink, replacing what an earlier write stored. Without a sink the
    /// extension stays as it is.
    fn refresh_safety_provenance(&mut self) -> Result<()> {
        let Some(sink) = &self.safety_provenance else {
            return Ok(());
        };
        let value = serde_json::to_value(sink.summary()).context("serialize safety provenance")?;
        self.manifest.extensions.insert(
            EXT_SAFETY_PROVENANCE.to_string(),
            host_extension(EXT_SAFETY_PROVENANCE, value)?,
        );
        Ok(())
    }
}

/// Prepare a fresh or resumed checkpoint for one converted plan graph.
///
/// `requested_path` behaves as a checkpoint directory unless it has a `.json`
/// extension.  A file path is only unambiguous for a single-plan invocation.
/// The CLI's historical bare `--resume-plan` default is mapped to the canonical
/// Graph checkpoint root instead of overwriting Runner v2's executor snapshot.
pub fn prepare_graph_checkpoint(
    workdir: &Path,
    requested_path: Option<&Path>,
    plan_id: &str,
    plan_count: usize,
    graph: &Graph,
    fresh: bool,
    force_resume: bool,
) -> Result<PreparedGraphCheckpoint> {
    prepare_graph_checkpoint_for_run(
        workdir,
        requested_path,
        plan_id,
        plan_count,
        graph,
        fresh,
        force_resume,
        None,
    )
}

/// [`prepare_graph_checkpoint`] for a caller whose run already has an id: a
/// fresh checkpoint is named `run_id` instead of a minted
/// `graph-<plan>-<uuid>`, so the run keeps one id and one directory under
/// `.roko/runs` (`roko run` passes its own, bug-ccc7c4). A resumed
/// checkpoint keeps the run it recorded.
pub fn prepare_graph_checkpoint_for_run(
    workdir: &Path,
    requested_path: Option<&Path>,
    plan_id: &str,
    plan_count: usize,
    graph: &Graph,
    fresh: bool,
    force_resume: bool,
    run_id: Option<&str>,
) -> Result<PreparedGraphCheckpoint> {
    let paths = resolve_checkpoint_paths(workdir, requested_path, plan_id, plan_count)?;
    let identity = GraphIdentity::of(workdir, graph)?;

    // What the run sets aside to start over, read before its files move, so
    // the run can say whose progress it was (bug-cbdb6b).
    let mut set_aside = None;
    if fresh {
        let preview = preview_graph_checkpoint(
            workdir,
            requested_path,
            plan_id,
            plan_count,
            graph,
            false,
            true,
        );
        set_aside = set_aside_checkpoint(&paths, preview.ok().as_ref())?;
    }

    if !fresh && paths.manifest.exists() {
        let mut manifest = read_manifest(&paths.manifest)?;
        match checkpoint_match(&manifest, plan_id, &identity, &paths) {
            Err(reason) => {
                if !force_resume {
                    bail!(
                        "cannot resume Graph checkpoint {}: {reason}; use --fresh to archive it or --force-resume to start a new run",
                        paths.manifest.display()
                    );
                }
                set_aside = set_aside_checkpoint(&paths, None)?;
            }
            Ok(matched) => {
                if missing_checkpoint_files(&paths, &manifest) && !force_resume {
                    bail!(
                        "Graph checkpoint {} references missing Activity log or cost ledger ({}, {}); use --fresh or --force-resume",
                        paths.manifest.display(),
                        paths.activities.display(),
                        paths.costs.display(),
                    );
                }
                if missing_checkpoint_files(&paths, &manifest) {
                    let set_aside = set_aside_checkpoint(&paths, None)?;
                    return create_fresh_checkpoint(paths, plan_id, identity.current, run_id)
                        .map(|prepared| prepared.setting_aside(set_aside));
                }
                let cost_ledger =
                    match GraphCostLedgerCheckpoint::load(&paths, &manifest, &identity) {
                        Ok(cost_ledger) => cost_ledger,
                        Err(_) if force_resume => {
                            let set_aside = set_aside_checkpoint(&paths, None)?;
                            return create_fresh_checkpoint(
                                paths,
                                plan_id,
                                identity.current,
                                run_id,
                            )
                            .map(|prepared| prepared.setting_aside(set_aside));
                        }
                        Err(error) => return Err(error),
                    };
                // Everything a resume takes from the checkpoint is read and
                // checked before any of its files changes.
                let selected = select_generation(&paths, &manifest, &cost_ledger, graph)?;
                if matched == FingerprintMatch::Legacy {
                    tracing::info!(
                        plan_id,
                        manifest = %paths.manifest.display(),
                        "resuming a Graph checkpoint recorded with the legacy graph fingerprint; \
                         recording the authored plan fingerprint"
                    );
                    manifest.graph_fingerprint.clone_from(&identity.current);
                } else {
                    tracing::debug!(
                        plan_id,
                        fingerprint_match = matched.as_str(),
                        "resuming Graph checkpoint"
                    );
                }
                return resume_checkpoint(workdir, paths, manifest, cost_ledger, selected);
            }
        }
    } else if !fresh && (paths.activities.exists() || paths.costs.exists()) {
        if !force_resume {
            bail!(
                "found Graph Activity log or cost ledger without its manifest ({}, {}); use --fresh or --force-resume",
                paths.activities.display(),
                paths.costs.display(),
            );
        }
        set_aside = set_aside_checkpoint(&paths, None)?;
    }

    create_fresh_checkpoint(paths, plan_id, identity.current, run_id)
        .map(|prepared| prepared.setting_aside(set_aside))
}

/// Whether a resume of `manifest`'s checkpoint is missing a file it needs:
/// its Activity log, or the cost ledger of a checkpoint from before
/// generations, which holds its cost. From v4 on the committed generation
/// holds the cost (a v4 ledger only adds the raised ceiling).
fn missing_checkpoint_files(
    paths: &GraphCheckpointPaths,
    manifest: &GraphCheckpointManifest,
) -> bool {
    !paths.activities.is_file() || (manifest.committed.is_none() && !paths.costs.is_file())
}

/// The generation a resume of a checkpoint selects, read without changing a
/// file (gap-dc1d16; see [`select_generation`]).
struct SelectedGeneration {
    /// What the generation committed, with this resume's refusals and the
    /// cost the resume starts from. A manifest from before generations is
    /// generation 0: its log up to the last complete record, and the cost
    /// its ledger holds.
    committed: CommittedGeneration,
    /// The generation's records to replay.
    replayer: ActivityReplayer,
    /// Refused records whose nodes this resume runs again.
    invalidated: Vec<InvalidatedActivity>,
    /// BLAKE3 state of the committed prefix, which the run's commits extend.
    activity_hash: blake3::Hasher,
}

/// Select the generation `manifest` names for a resume of `graph`, with
/// `ledger`, the cost [`GraphCostLedgerCheckpoint::load`] took, as the cost it
/// starts from: the resume's first generation commits it, so the raised
/// ceiling an older checkpoint kept in its ledger is in the manifest from
/// then on. Fails closed when the Activity log lost or changed committed
/// bytes, or a committed line is not a record of the run.
fn select_generation(
    paths: &GraphCheckpointPaths,
    manifest: &GraphCheckpointManifest,
    ledger: &GraphCostLedgerCheckpoint,
    graph: &Graph,
) -> Result<SelectedGeneration> {
    let log = std::fs::read(&paths.activities).with_context(|| {
        format!(
            "read Graph Activity checkpoint {}",
            paths.activities.display()
        )
    })?;
    let mut committed = manifest
        .committed
        .clone()
        .unwrap_or_else(|| CommittedGeneration {
            activity_bytes: complete_records_len(&log),
            ..CommittedGeneration::default()
        });
    committed.spent_micro_usd = ledger.spent_micro_usd;
    committed.reserved_micro_usd = ledger.reserved_micro_usd;
    committed.raised_ceiling_micro_usd = ledger.raised_ceiling_micro_usd;
    committed.holds.clone_from(&ledger.holds);
    let prefix = usize::try_from(committed.activity_bytes)
        .ok()
        .and_then(|len| log.get(..len))
        .with_context(|| {
            format!(
                "Graph Activity checkpoint {} holds {} bytes, fewer than the {} its generation {} committed",
                paths.activities.display(),
                log.len(),
                committed.activity_bytes,
                manifest.generation
            )
        })?;
    let mut activity_hash = blake3::Hasher::new();
    activity_hash.update(prefix);
    let digest = activity_hash.finalize().to_hex().to_string();
    if manifest.committed.is_some() && digest != committed.activity_blake3 {
        bail!(
            "the committed records of Graph Activity checkpoint {} changed after generation {} committed them; use --fresh to archive it",
            paths.activities.display(),
            manifest.generation
        );
    }
    committed.activity_blake3 = digest;
    let load = || {
        format!(
            "load Graph Activity checkpoint {}",
            paths.activities.display()
        )
    };
    let records = activity_records(prefix, &manifest.plan_id, &manifest.run_id)
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(load)?;
    let (refused, invalidated) =
        invalidate_unverified_activities(&records, graph, &committed.refused_records);
    committed.refused_records = refused;
    let replayer =
        ActivityReplayer::from_records(records, &committed.refused_records).with_context(load)?;
    Ok(SelectedGeneration {
        committed,
        replayer,
        invalidated,
        activity_hash,
    })
}

/// Reopen a validated checkpoint for another run of the same plan graph, at
/// the generation `selected` names (gap-dc1d16).
fn resume_checkpoint(
    workdir: &Path,
    paths: GraphCheckpointPaths,
    manifest: GraphCheckpointManifest,
    mut cost_ledger: GraphCostLedgerCheckpoint,
    selected: SelectedGeneration,
) -> Result<PreparedGraphCheckpoint> {
    let SelectedGeneration {
        mut committed,
        replayer,
        invalidated,
        activity_hash,
    } = selected;
    // Bytes past the committed prefix were never committed, such as a record
    // a crash tore or one whose commit did not land: set them aside rather
    // than fail on them or replay them, so the log ends in its last committed
    // record and those nodes run again.
    let uncommitted = set_aside_activities_after(&paths.activities, committed.activity_bytes)
        .with_context(|| {
            format!(
                "set aside the uncommitted end of {}",
                paths.activities.display()
            )
        })?;
    if let Some(aside) = uncommitted {
        tracing::warn!(
            activities = %paths.activities.display(),
            set_aside = %aside.display(),
            generation = manifest.generation,
            "resume: the Activity log holds records the checkpoint never committed; \
             set them aside, and their nodes run again"
        );
    }
    // The attempts a stopped process left in flight hold part of the budget
    // still: settle what they spent before anything runs (bug-b7f6a8). This
    // process holds the runner lock, so that process is gone.
    let settled_holds = cost_ledger.settle_dead_holds();
    if let Some(settled) = &settled_holds {
        committed.spent_micro_usd = cost_ledger.spent_micro_usd;
        committed.reserved_micro_usd = 0;
        committed.holds.clear();
        if settled.spend_unknown {
            tracing::warn!(
                released_micro_usd = settled.released_micro_usd,
                "resume: roko stopped while a task was in flight, and the checkpoint did not \
                 record what the task had spent; released its reservation, and its spend stays \
                 unknown"
            );
        } else {
            tracing::warn!(
                attempts = settled.holds.len(),
                charged_micro_usd = settled.charged_micro_usd,
                released_micro_usd = settled.released_micro_usd,
                spent_micro_usd = committed.spent_micro_usd,
                "resume: roko stopped while tasks were in flight; their spend counts against the \
                 plan's ceiling, the calls cut off at an estimate"
            );
        }
    }
    for activity in &invalidated {
        tracing::warn!(
            node_id = %activity.node_id,
            tick = activity.tick,
            reason = %activity.reason,
            "resume: recorded task output is not verified; the node will re-run"
        );
    }
    let commits = CheckpointCommits::open(
        paths.manifest.clone(),
        manifest.clone(),
        committed,
        activity_hash,
    );
    cost_ledger.commits = Some(Arc::clone(&commits));
    let recorder = ActivityRecorder::create(&manifest.run_id, &paths.activities)
        .with_context(|| {
            format!(
                "open Graph Activity checkpoint {}",
                paths.activities.display()
            )
        })?
        .with_commit_hook(commit_hook(&commits));
    let replayed_entries = replayer.entry_count();
    let mut prepared = PreparedGraphCheckpoint {
        paths,
        manifest,
        commits,
        recorder: Some(recorder),
        replayer: Some(replayer),
        replayed_entries,
        cost_ledger: Some(cost_ledger),
        invalidated_on_resume: invalidated,
        safety_provenance: None,
        set_aside: None,
        settled_holds,
        abandoned_cost_lines: Vec::new(),
    };
    prepared.manifest.status = GraphCheckpointStatus::Running;
    prepared.refresh_gate_verdicts()?;
    prepared.record_interrupted_attempts(workdir)?;
    prepared.commit_manifest()?;
    prepared.append_abandoned_cost_lines(workdir);
    Ok(prepared)
}

fn create_fresh_checkpoint(
    paths: GraphCheckpointPaths,
    plan_id: &str,
    fingerprint: String,
    run_id: Option<&str>,
) -> Result<PreparedGraphCheckpoint> {
    let parent = paths
        .manifest
        .parent()
        .context("Graph checkpoint manifest has no parent directory")?;
    std::fs::create_dir_all(parent)
        .with_context(|| format!("create Graph checkpoint directory {}", parent.display()))?;
    let run_id = run_id.map_or_else(
        || format!("graph-{plan_id}-{}", uuid::Uuid::new_v4()),
        str::to_string,
    );
    let activity_log = paths
        .activities
        .file_name()
        .and_then(|name| name.to_str())
        .context("Graph Activity checkpoint filename is not valid UTF-8")?
        .to_string();
    let manifest = GraphCheckpointManifest {
        schema_version: CHECKPOINT_SCHEMA_VERSION,
        plan_id: plan_id.to_string(),
        graph_fingerprint: fingerprint,
        run_id: run_id.clone(),
        activity_log,
        cost_ledger: String::new(),
        status: GraphCheckpointStatus::Running,
        updated_at_ms: unix_ms(),
        generation: 0,
        committed: None,
        extensions: BTreeMap::new(),
        receipts: BTreeMap::new(),
    };
    let committed = CommittedGeneration {
        activity_blake3: blake3::hash(b"").to_hex().to_string(),
        ..CommittedGeneration::default()
    };
    let commits = CheckpointCommits::open(
        paths.manifest.clone(),
        manifest.clone(),
        committed,
        blake3::Hasher::new(),
    );
    let recorder = ActivityRecorder::create_fresh(&run_id, &paths.activities)
        .with_context(|| format!("create Graph Activity log {}", paths.activities.display()))?
        .with_commit_hook(commit_hook(&commits));
    let cost_ledger = GraphCostLedgerCheckpoint {
        spent_micro_usd: 0,
        reserved_micro_usd: 0,
        raised_ceiling_micro_usd: None,
        holds: Vec::new(),
        commits: Some(Arc::clone(&commits)),
    };
    let mut prepared = PreparedGraphCheckpoint {
        paths,
        manifest,
        commits,
        recorder: Some(recorder),
        replayer: None,
        replayed_entries: 0,
        cost_ledger: Some(cost_ledger),
        invalidated_on_resume: Vec::new(),
        safety_provenance: None,
        set_aside: None,
        settled_holds: None,
        abandoned_cost_lines: Vec::new(),
    };
    prepared.commit_manifest()?;
    Ok(prepared)
}

fn resolve_checkpoint_paths(
    workdir: &Path,
    requested_path: Option<&Path>,
    plan_id: &str,
    plan_count: usize,
) -> Result<GraphCheckpointPaths> {
    let canonical_graph_root = workdir.join(".roko/state/graph");
    let requested = requested_path.map(|path| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            workdir.join(path)
        }
    });
    let base = requested.unwrap_or(canonical_graph_root);

    let is_manifest = base
        .extension()
        .is_some_and(|extension| extension == "json")
        && !base.is_dir();
    if is_manifest {
        if plan_count != 1 {
            bail!(
                "a Graph checkpoint file can only resume one plan; pass a directory when running {plan_count} plans"
            );
        }
        let stem = base
            .file_stem()
            .and_then(|stem| stem.to_str())
            .context("Graph checkpoint filename is not valid UTF-8")?;
        let activities = base.with_file_name(format!("{stem}.activities.jsonl"));
        let costs = base.with_file_name(format!("{stem}.costs.json"));
        return Ok(GraphCheckpointPaths {
            manifest: base,
            activities,
            costs,
        });
    }

    let plan_dir = base.join(safe_plan_component(plan_id));
    Ok(GraphCheckpointPaths {
        manifest: plan_dir.join("checkpoint.json"),
        activities: plan_dir.join("activities.jsonl"),
        costs: plan_dir.join("costs.json"),
    })
}

/// Read a checkpoint manifest, migrating a v2 manifest to v3 in memory.
///
/// A manifest from before generations commits none, whatever generation
/// fields its file holds: a resume stamps it as generation 0 from the files.
/// A v4 or v5 manifest that names no committed generation fails closed.
fn read_manifest(path: &Path) -> Result<GraphCheckpointManifest> {
    let bytes =
        std::fs::read(path).with_context(|| format!("read Graph checkpoint {}", path.display()))?;
    let mut manifest: GraphCheckpointManifest = serde_json::from_slice(&bytes)
        .with_context(|| format!("parse Graph checkpoint {}", path.display()))?;
    // In-memory v2 -> v3 migration: add empty extensions/receipts, bump
    // version. The upgraded manifest is written on the next atomic commit.
    if manifest.schema_version == 2 {
        migrate_v2_to_v3(&mut manifest);
    }
    match manifest.schema_version {
        PRE_GENERATION_SCHEMA_VERSION => {
            manifest.generation = 0;
            manifest.committed = None;
        }
        version @ (LEDGER_SCHEMA_VERSION | CHECKPOINT_SCHEMA_VERSION)
            if manifest.committed.is_none() =>
        {
            bail!(
                "Graph checkpoint {} has schema version {version} but names no committed generation",
                path.display()
            )
        }
        _ => {}
    }
    Ok(manifest)
}

/// Which of the graph's fingerprints `manifest` recorded, or why it cannot
/// resume this plan.
fn checkpoint_match(
    manifest: &GraphCheckpointManifest,
    plan_id: &str,
    graph: &GraphIdentity,
    paths: &GraphCheckpointPaths,
) -> Result<FingerprintMatch, String> {
    // Accept v2 and v3, which resume as generation 0, v4 and v5.
    if manifest.schema_version < MIN_SUPPORTED_SCHEMA_VERSION
        || manifest.schema_version > CHECKPOINT_SCHEMA_VERSION
    {
        return Err(format!(
            "schema version {} is unsupported (expected {MIN_SUPPORTED_SCHEMA_VERSION}..={CHECKPOINT_SCHEMA_VERSION})",
            manifest.schema_version
        ));
    }
    if manifest.plan_id != plan_id {
        return Err(format!(
            "manifest is for plan '{}' rather than '{plan_id}'",
            manifest.plan_id
        ));
    }
    let matched = graph.matching(&manifest.graph_fingerprint);
    if matched == FingerprintMatch::Mismatch {
        return Err("the converted plan graph has changed".to_string());
    }
    if paths.activities.file_name().and_then(|name| name.to_str())
        != Some(manifest.activity_log.as_str())
    {
        return Err("manifest references a different Activity log".to_string());
    }
    // A checkpoint from before v5 names its cost ledger; a v5 one has none.
    if !manifest.cost_ledger.is_empty()
        && paths.costs.file_name().and_then(|name| name.to_str())
            != Some(manifest.cost_ledger.as_str())
    {
        return Err("manifest references a different cost ledger".to_string());
    }
    Ok(matched)
}

/// Migrate a v2 manifest to v3 in-memory by adding empty extension and receipt
/// maps while preserving all existing fields including the cost ledger.
fn migrate_v2_to_v3(manifest: &mut GraphCheckpointManifest) {
    debug_assert_eq!(manifest.schema_version, 2);
    manifest.schema_version = PRE_GENERATION_SCHEMA_VERSION;
    // extensions and receipts default to empty BTreeMap via serde(default),
    // so a v2 deserialized manifest already has them empty. We just bump the
    // version to signal the next atomic write should use v3 format.
}

fn validate_cost_ledger_state(
    state: &GraphCostLedgerState,
    manifest: &GraphCheckpointManifest,
    graph: &GraphIdentity,
) -> Result<()> {
    if state.schema_version != COST_LEDGER_SCHEMA_VERSION {
        bail!(
            "cost ledger schema version {} is unsupported (expected {COST_LEDGER_SCHEMA_VERSION})",
            state.schema_version
        );
    }
    if state.plan_id != manifest.plan_id {
        bail!(
            "cost ledger is for plan '{}' rather than '{}'",
            state.plan_id,
            manifest.plan_id
        );
    }
    // Older roko rebound the ledger to the authored fingerprint before it
    // rewrote the manifest, so either of the graph's fingerprints identifies
    // it.
    if graph.matching(&state.graph_fingerprint) == FingerprintMatch::Mismatch {
        bail!("cost ledger graph fingerprint does not match the plan graph");
    }
    if state.run_id != manifest.run_id {
        bail!("cost ledger run ID does not match the checkpoint manifest");
    }
    // A reservation left when roko stopped while a task was in flight (a
    // crash or a restart) is no reason to refuse: the resume settles it
    // (`GraphCostLedgerCheckpoint::settle_dead_holds`, bug-b7f6a8).
    Ok(())
}

/// Set `paths`' files aside under a `.bak.<unix ms>` suffix. Returns the
/// name the manifest went to, or the first file's when there was no
/// manifest, and `None` when there was nothing to set aside.
fn archive_checkpoint_files(paths: &GraphCheckpointPaths) -> Result<Option<PathBuf>> {
    let files = [&paths.manifest, &paths.activities, &paths.costs];
    // Never over an earlier set-aside checkpoint, even within the same ms.
    let mut timestamp = unix_ms();
    while files
        .iter()
        .any(|path| set_aside_name(path, timestamp).exists())
    {
        timestamp += 1;
    }
    let mut first = None;
    for path in files {
        if path.exists() {
            let backup = set_aside_name(path, timestamp);
            std::fs::rename(path, &backup).with_context(|| {
                format!(
                    "archive Graph checkpoint {} to {}",
                    path.display(),
                    backup.display()
                )
            })?;
            first.get_or_insert(backup);
        }
    }
    Ok(first)
}

/// The name checkpoint file `path` is set aside under at `timestamp`:
/// `checkpoint.json` goes to `checkpoint.json.bak.<timestamp>`.
fn set_aside_name(path: &Path, timestamp: u128) -> PathBuf {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("state");
    path.with_extension(format!("{extension}.bak.{timestamp}"))
}

/// A plan's checkpoint that a run set aside to start the plan over
/// (bug-cbdb6b): the run it recorded and how that run stood, the tasks it
/// passed and the ones it left when it could have resumed, and the name its
/// manifest went to. `roko resume <run>`, or a chat host's `plan_run` with
/// `from_run`, puts it back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SetAsideCheckpoint {
    /// The run the manifest recorded, when it could be read.
    pub run_id: Option<String>,
    /// How that run stood.
    pub status: Option<GraphCheckpointStatus>,
    /// The tasks a resume would have replayed.
    pub passed_tasks: Vec<String>,
    /// The tasks a resume would have run.
    pub tasks_left: Vec<String>,
    /// Where the manifest went (`checkpoint.json.bak.<unix ms>`).
    pub manifest: PathBuf,
}

impl SetAsideCheckpoint {
    /// Whose progress went aside, where, and how to bring it back, with
    /// paths relative to `workdir`.
    #[must_use]
    pub fn describe(&self, workdir: &Path) -> String {
        let manifest = self
            .manifest
            .strip_prefix(workdir)
            .unwrap_or(&self.manifest)
            .display();
        let Some(run_id) = &self.run_id else {
            return format!("set aside an unreadable checkpoint as {manifest}");
        };
        let short = short_run_id(run_id);
        let mut facts: Vec<String> = self
            .status
            .map(|status| status.as_str().to_string())
            .into_iter()
            .collect();
        if !self.passed_tasks.is_empty() {
            facts.push(format!("passed {}", self.passed_tasks.join(", ")));
        }
        if !self.tasks_left.is_empty() {
            facts.push(format!("left {}", self.tasks_left.join(", ")));
        }
        let facts = if facts.is_empty() {
            String::new()
        } else {
            format!(" ({})", facts.join("; "))
        };
        format!("set aside run {short}{facts} as {manifest}; `roko resume {short}` puts it back")
    }
}

/// The run a checkpoint manifest records and how it stands, read from any
/// schema version without migrating it.
#[derive(Deserialize)]
struct ManifestRun {
    plan_id: String,
    run_id: String,
    status: GraphCheckpointStatus,
}

/// The run the manifest at `path` records, or `None` when it cannot be read.
fn manifest_run(path: &Path) -> Option<ManifestRun> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Set the checkpoint at `paths` aside ([`archive_checkpoint_files`]) and
/// say what it was: the run its manifest recorded and, from `preview` when it
/// could have resumed, the tasks it passed and left (bug-cbdb6b).
fn set_aside_checkpoint(
    paths: &GraphCheckpointPaths,
    preview: Option<&ResumePreview>,
) -> Result<Option<SetAsideCheckpoint>> {
    let recorded = manifest_run(&paths.manifest);
    let Some(manifest) = archive_checkpoint_files(paths)? else {
        return Ok(None);
    };
    let resumable = preview.filter(|preview| preview.action == ResumeAction::Resume);
    let set_aside = SetAsideCheckpoint {
        run_id: recorded.as_ref().map(|recorded| recorded.run_id.clone()),
        status: recorded.map(|recorded| recorded.status),
        passed_tasks: resumable.map_or_else(Vec::new, |preview| preview.restored_tasks.clone()),
        tasks_left: resumable.map_or_else(Vec::new, |preview| preview.tasks_to_run.clone()),
        manifest,
    };
    tracing::info!(
        run_id = set_aside.run_id.as_deref().unwrap_or("unknown"),
        manifest = %set_aside.manifest.display(),
        "set aside a Graph checkpoint to start the plan over"
    );
    Ok(Some(set_aside))
}

/// What [`restore_set_aside_checkpoint`] did (bug-cbdb6b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredRun {
    /// What a resume does with the plan's checkpoint, the run's again.
    pub restored: ResumePreview,
    /// The checkpoint set aside in its place, if the plan had another one.
    pub set_aside: Option<SetAsideCheckpoint>,
}

/// Put back the checkpoint of run `run_id` (its id, or at least its first 8
/// characters) that a run starting `plan` over set aside, so that the next
/// resume continues it (bug-cbdb6b). The plan's current checkpoint, another
/// run's, is set aside in its place. Nothing moves when the current
/// checkpoint is the run's already. The caller holds the runner lock.
///
/// # Errors
///
/// When no set-aside checkpoint of the plan records the run, or more than
/// one run matches; when the run accepted work onto its plan branch and the
/// branch has moved on to another run's, so a resume could not build on it;
/// when the checkpoint no longer fits the plan (it stays set aside); or when
/// its files cannot be moved.
pub fn restore_set_aside_checkpoint(
    workdir: &Path,
    plan: &Plan,
    run_id: &str,
) -> Result<RestoredRun> {
    let run_id = run_id.trim();
    if run_id.len() < 8 {
        bail!("name the run by its id or at least its first 8 characters, not '{run_id}'");
    }
    let paths = resolve_checkpoint_paths(workdir, None, &plan.id, 1)?;
    let options = ResumeOptions {
        force_resume: true,
        ..ResumeOptions::default()
    };
    let current = preview_plan_resume(workdir, plan, 1, &options)?;
    if current
        .run_id
        .as_deref()
        .is_some_and(|current| names_run(current, run_id))
    {
        return Ok(RestoredRun {
            restored: current,
            set_aside: None,
        });
    }
    // Oldest first, so the last match is the newest.
    let set_aside = set_aside_checkpoints(&paths, &plan.id);
    let matching: Vec<&(u128, ManifestRun)> = set_aside
        .iter()
        .filter(|(_, recorded)| names_run(&recorded.run_id, run_id))
        .collect();
    let runs: BTreeSet<&str> = matching
        .iter()
        .map(|(_, recorded)| recorded.run_id.as_str())
        .collect();
    if runs.len() > 1 {
        bail!(
            "'{run_id}' names more than one run of plan '{}': {}",
            plan.id,
            runs.into_iter().collect::<Vec<_>>().join(", ")
        );
    }
    let Some((stamp, recorded)) = matching.last() else {
        let known: Vec<String> = set_aside
            .iter()
            .map(|(_, recorded)| {
                format!(
                    "{} ({})",
                    short_run_id(&recorded.run_id),
                    recorded.status.as_str()
                )
            })
            .collect();
        let known = if known.is_empty() {
            "it has none".to_string()
        } else {
            format!("it has {}", known.join(", "))
        };
        bail!(
            "plan '{}' has no set-aside checkpoint of run {run_id}; {known}",
            plan.id
        );
    };
    refuse_lost_plan_branch(
        workdir,
        &set_aside_name(&paths.activities, *stamp),
        recorded,
    )?;

    let replaced = set_aside_checkpoint(&paths, Some(&current))?;
    put_back_checkpoint(&paths, *stamp)?;
    let restored = preview_plan_resume(workdir, plan, 1, &options)?;
    if restored.action != ResumeAction::Resume {
        // Undo the swap: the run's checkpoint goes aside again, and the one
        // it replaced comes back.
        archive_checkpoint_files(&paths)?;
        if let Some(stamp) = replaced
            .as_ref()
            .and_then(|replaced| set_aside_stamp(&replaced.manifest))
        {
            put_back_checkpoint(&paths, stamp)?;
        }
        bail!(
            "run {}'s checkpoint no longer fits plan '{}'{}, so it stays set aside",
            short_run_id(&recorded.run_id),
            plan.id,
            restored
                .reason
                .as_deref()
                .map(|reason| {
                    let reason = reason
                        .strip_prefix("--force-resume archives it, ")
                        .unwrap_or(reason);
                    format!(" ({reason})")
                })
                .unwrap_or_default()
        );
    }
    Ok(RestoredRun {
        restored,
        set_aside: replaced,
    })
}

/// The plan whose Graph checkpoint in `workdir`, current or set aside,
/// records run `run_id` (its id, or at least its first 8 characters), for
/// `roko resume <run>` (bug-cbdb6b). `None` when no plan's does, or when
/// the prefix names runs of more than one plan.
#[must_use]
pub fn plan_of_run(workdir: &Path, run_id: &str) -> Option<String> {
    let run_id = run_id.trim();
    if run_id.len() < 8 {
        return None;
    }
    let root = workdir.join(".roko/state/graph");
    let plans: BTreeSet<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|plan| std::fs::read_dir(plan.path()).ok())
        .flatten()
        .flatten()
        .filter_map(|file| {
            let path = file.path();
            let name = path.file_name()?.to_str()?;
            (name == "checkpoint.json" || name.starts_with("checkpoint.json.bak.")).then_some(())?;
            manifest_run(&path)
        })
        .filter(|recorded| names_run(&recorded.run_id, run_id))
        .map(|recorded| recorded.plan_id)
        .collect();
    let mut plans = plans.into_iter();
    match (plans.next(), plans.next()) {
        (Some(plan), None) => Some(plan),
        _ => None,
    }
}

/// The checkpoints of plan `plan_id` set aside beside `paths`' manifest, with
/// the time each was set aside, oldest first.
fn set_aside_checkpoints(paths: &GraphCheckpointPaths, plan_id: &str) -> Vec<(u128, ManifestRun)> {
    let Some(directory) = paths.manifest.parent() else {
        return Vec::new();
    };
    let mut found: Vec<(u128, ManifestRun)> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let stamp = set_aside_stamp(&path)?;
            (set_aside_name(&paths.manifest, stamp) == path).then_some(())?;
            let recorded = manifest_run(&path)?;
            (recorded.plan_id == plan_id).then_some((stamp, recorded))
        })
        .collect();
    found.sort_by_key(|(stamp, _)| *stamp);
    found
}

/// When a set-aside checkpoint file `path` was set aside: the `<unix ms>`
/// of its `.bak.<unix ms>` suffix.
fn set_aside_stamp(path: &Path) -> Option<u128> {
    let name = path.file_name()?.to_str()?;
    let (_, stamp) = name.rsplit_once(".bak.")?;
    stamp.parse().ok()
}

/// Move the checkpoint files `paths` set aside at `stamp` back to their names.
fn put_back_checkpoint(paths: &GraphCheckpointPaths, stamp: u128) -> Result<()> {
    for path in [&paths.manifest, &paths.activities, &paths.costs] {
        let backup = set_aside_name(path, stamp);
        if !backup.exists() {
            continue;
        }
        if path.exists() {
            bail!(
                "cannot put back {}: {} is in the way",
                backup.display(),
                path.display()
            );
        }
        std::fs::rename(&backup, path).with_context(|| {
            format!(
                "put back Graph checkpoint {} as {}",
                backup.display(),
                path.display()
            )
        })?;
    }
    Ok(())
}

/// Refuse to put back the checkpoint of `recorded`'s run when the run
/// accepted work onto its plan branch (its set-aside Activity log at
/// `activities` names the commits) and the branch's tip is now another
/// run's: a resume continues a plan branch only from its own run's tip, so
/// it would replay the passed tasks without the changes they made.
fn refuse_lost_plan_branch(
    workdir: &Path,
    activities: &Path,
    recorded: &ManifestRun,
) -> Result<()> {
    let log = std::fs::read(activities).unwrap_or_default();
    let branch = activity_records(&log, &recorded.plan_id, &recorded.run_id)
        .filter_map(std::result::Result::ok)
        .filter_map(|record| TaskAttempt::from_signals(&record.entry.signals).ok())
        .find_map(|attempt| attempt.accepted.map(|accepted| accepted.plan_branch));
    let Some(branch) = branch else {
        return Ok(());
    };
    let tip = std::process::Command::new("git")
        .arg("-C")
        .arg(workdir)
        .args(["cat-file", "commit", &format!("refs/heads/{branch}")])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned());
    let tip_run = tip.as_deref().and_then(|body| {
        body.lines()
            .rev()
            .find_map(|line| line.strip_prefix("Roko-Run: "))
            .map(str::trim)
    });
    if tip_run == Some(recorded.run_id.as_str()) {
        return Ok(());
    }
    let now = tip_run.map_or_else(
        || "is gone".to_string(),
        |run| format!("now holds run {}'s work", short_run_id(run)),
    );
    bail!(
        "run {} accepted its passed tasks' work onto {branch}, which {now}, so a resume could \
         not build on it; start the plan over instead",
        short_run_id(&recorded.run_id)
    )
}

fn write_manifest_atomic(path: &Path, manifest: &GraphCheckpointManifest) -> Result<()> {
    let parent = path
        .parent()
        .context("Graph checkpoint manifest has no parent directory")?;
    std::fs::create_dir_all(parent)
        .with_context(|| format!("create Graph checkpoint directory {}", parent.display()))?;
    let temporary = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4()));
    let bytes = serde_json::to_vec_pretty(manifest).context("serialize Graph checkpoint")?;
    std::fs::write(&temporary, bytes)
        .with_context(|| format!("write Graph checkpoint {}", temporary.display()))?;
    std::fs::rename(&temporary, path)
        .with_context(|| format!("commit Graph checkpoint {}", path.display()))
}

/// The batch recorded in plan `plan_id`'s checkpoint under
/// [`BATCH_EXTENSION`] (spec-f830c4), if any: its run, when the record names
/// it, and its branch. The branch no longer names the run (gap-b67fdd).
#[must_use]
pub fn recorded_batch_run(workdir: &Path, plan_id: &str) -> Option<(Option<String>, String)> {
    let manifest = workdir
        .join(".roko/state/graph")
        .join(safe_plan_component(plan_id))
        .join("checkpoint.json");
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(manifest).ok()?).ok()?;
    let record = &manifest["extensions"][BATCH_EXTENSION]["value"];
    let branch = record["branch"].as_str()?.to_string();
    Some((record["run_id"].as_str().map(ToOwned::to_owned), branch))
}

/// Run `run_id`'s batch branch, as the checkpoint of one of its plans in
/// `workdir` recorded it (gap-b67fdd: the name no longer says the run), or
/// `None` when none names the run.
#[must_use]
pub fn recorded_run_batch_branch(workdir: &Path, run_id: &str) -> Option<String> {
    let entries = std::fs::read_dir(workdir.join(".roko/state/graph")).ok()?;
    entries.flatten().find_map(|entry| {
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(entry.path().join("checkpoint.json")).ok()?)
                .ok()?;
        let record = &manifest["extensions"][BATCH_EXTENSION]["value"];
        if record["run_id"].as_str() != Some(run_id) {
            return None;
        }
        record["branch"].as_str().map(ToOwned::to_owned)
    })
}

/// A plan's delivery into its run's batch branch, as its checkpoint recorded
/// it (see [`recorded_batch_delivery`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedBatchDelivery {
    /// The run's batch branch: `roko/work/<slug>`, or `roko/batch/<run-id>`
    /// before gap-b67fdd.
    pub branch: String,
    /// The batch commit that delivered the plan's work.
    pub merge_commit: String,
    /// The whole-plan checks its delivery ran (backlog 3111).
    pub checks: Vec<DeliveryCheck>,
    /// The log holding everything those checks wrote, when it was written.
    pub check_log: Option<String>,
    /// What those checks started from, such as a cold check, when the
    /// receipt says (bug-2f70cd).
    pub build_trees: Option<DeliveryBuildTrees>,
    /// Whether it delivered only the verified tasks of a plan that did not
    /// finish (bug-74164c).
    pub partial: bool,
}

/// Where plan `plan_id`'s work went: the batch branch and commit its
/// checkpoint recorded under [`BATCH_EXTENSION`] when the plan was delivered
/// (gap-4ec59f). `None` when it was not.
#[must_use]
pub fn recorded_batch_delivery(workdir: &Path, plan_id: &str) -> Option<RecordedBatchDelivery> {
    let manifest = workdir
        .join(".roko/state/graph")
        .join(safe_plan_component(plan_id))
        .join("checkpoint.json");
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(manifest).ok()?).ok()?;
    let batch = &manifest["extensions"][BATCH_EXTENSION]["value"];
    if batch["state"].as_str() != Some("delivered") {
        return None;
    }
    let receipt = &manifest["extensions"][DELIVERY_EXTENSION]["value"]["receipt"];
    let checks = &receipt["extensions"][DELIVERY_CHECKS_EXTENSION];
    Some(RecordedBatchDelivery {
        branch: batch["branch"].as_str()?.to_string(),
        merge_commit: batch["merge_commit"].as_str()?.to_string(),
        checks: serde_json::from_value(checks.clone()).unwrap_or_default(),
        check_log: receipt["regression_evidence_ref"]
            .as_str()
            .map(str::to_string),
        build_trees: serde_json::from_value(
            receipt["extensions"][DELIVERY_BUILD_TREES_EXTENSION].clone(),
        )
        .ok(),
        partial: batch["partial"].as_bool().unwrap_or(false),
    })
}

/// Where a delivery of plan `plan_id` writes the full output of its
/// whole-plan check: `delivery-check.log` beside the plan's checkpoint
/// (backlog 3111).
#[must_use]
pub fn delivery_check_log(workdir: &Path, plan_id: &str) -> PathBuf {
    workdir
        .join(".roko/state/graph")
        .join(safe_plan_component(plan_id))
        .join("delivery-check.log")
}

/// Why plan `plan_id`'s whole-plan check failed, as its checkpoint recorded
/// it: the failed `[meta] verify` step in the shared working tree, or the
/// failed delivery into the run's batch branch, whose regression check runs
/// those steps. `None` when it passed or never ran.
#[must_use]
pub fn recorded_plan_check_failure(workdir: &Path, plan_id: &str) -> Option<String> {
    /// The parts of a plan's delivery record ([`BATCH_EXTENSION`]) a failed
    /// check is told from.
    #[derive(Deserialize)]
    struct DeliveryOutcome {
        state: Option<String>,
        branch: Option<String>,
        error: Option<String>,
    }

    let extensions = canonical_extensions(workdir, plan_id)?;
    let verify: Option<PlanVerifyRecord> = extension_value(&extensions, PLAN_VERIFY_EXTENSION);
    if let Some(failure) = verify.and_then(|record| record.failure) {
        return Some(format!("`{}` failed: {}", failure.command, failure.output));
    }
    let batch: DeliveryOutcome = extension_value(&extensions, BATCH_EXTENSION)?;
    match batch.state.as_deref() {
        Some("delivered") | None => None,
        Some(state) => Some(format!(
            "delivery into {} ended {state}: {}",
            batch.branch.as_deref().unwrap_or("the batch branch"),
            batch.error.as_deref().unwrap_or("no reason recorded")
        )),
    }
}

/// Last status recorded in `plan_id`'s canonical checkpoint under
/// `.roko/state/graph/`, or `None` when it has no readable checkpoint.
#[must_use]
pub fn canonical_checkpoint_status(workdir: &Path, plan_id: &str) -> Option<GraphCheckpointStatus> {
    #[derive(Deserialize)]
    struct StatusOnly {
        status: GraphCheckpointStatus,
    }

    let manifest = workdir
        .join(".roko/state/graph")
        .join(safe_plan_component(plan_id))
        .join("checkpoint.json");
    let bytes = std::fs::read(manifest).ok()?;
    serde_json::from_slice::<StatusOnly>(&bytes)
        .ok()
        .map(|manifest| manifest.status)
}

/// The status `plan_id`'s canonical checkpoint records, as it stands now: a
/// `running` checkpoint whose run has stopped, because its process died,
/// reads [`GraphCheckpointStatus::Interrupted`], as `roko serve` and `roko
/// plan list` say it (bug-693bb3, bug-df0e79). `None` when it has no
/// readable checkpoint.
#[must_use]
pub fn canonical_checkpoint_status_now(
    workdir: &Path,
    plan_id: &str,
) -> Option<GraphCheckpointStatus> {
    #[derive(Deserialize)]
    struct StatusAndRun {
        status: GraphCheckpointStatus,
        #[serde(default)]
        run_id: String,
    }

    let manifest = workdir
        .join(".roko/state/graph")
        .join(safe_plan_component(plan_id))
        .join("checkpoint.json");
    let recorded: StatusAndRun = serde_json::from_slice(&std::fs::read(manifest).ok()?).ok()?;
    Some(match recorded.status {
        GraphCheckpointStatus::Running
            if running_checkpoint_has_stopped(workdir, &recorded.run_id) =>
        {
            GraphCheckpointStatus::Interrupted
        }
        status => status,
    })
}

/// Task outcomes recorded by the last run in `plan_id`'s canonical
/// checkpoint under `.roko/state/graph/`, or `None` when there are none.
#[must_use]
pub fn canonical_task_outcomes(workdir: &Path, plan_id: &str) -> Option<TaskOutcomeSummary> {
    extension_value(
        &canonical_extensions(workdir, plan_id)?,
        TASK_OUTCOME_EXTENSION,
    )
}

/// The extensions `plan_id`'s canonical checkpoint under `.roko/state/graph/`
/// records, or `None` when it has no readable manifest.
fn canonical_extensions(
    workdir: &Path,
    plan_id: &str,
) -> Option<BTreeMap<String, CheckpointExtension>> {
    #[derive(Deserialize)]
    struct ExtensionsOnly {
        #[serde(default)]
        extensions: BTreeMap<String, CheckpointExtension>,
    }

    let manifest = workdir
        .join(".roko/state/graph")
        .join(safe_plan_component(plan_id))
        .join("checkpoint.json");
    let bytes = std::fs::read(manifest).ok()?;
    serde_json::from_slice::<ExtensionsOnly>(&bytes)
        .ok()
        .map(|manifest| manifest.extensions)
}

/// The value of extension `key` in `extensions`, as `T`; `None` when it is
/// absent or does not read as `T`.
fn extension_value<T: serde::de::DeserializeOwned>(
    extensions: &BTreeMap<String, CheckpointExtension>,
    key: &str,
) -> Option<T> {
    serde_json::from_value(extensions.get(key)?.value.clone()).ok()
}

/// Every canonical checkpoint under `.roko/state/graph/`: the plan id its
/// manifest records, with the manifest's path. Unreadable manifests are left
/// out. `roko backlog audit` finds checkpoints whose plan is gone with this.
#[must_use]
pub fn canonical_checkpoint_plans(workdir: &Path) -> Vec<(String, PathBuf)> {
    #[derive(Deserialize)]
    struct PlanIdOnly {
        plan_id: String,
    }

    let Ok(entries) = std::fs::read_dir(workdir.join(".roko/state/graph")) else {
        return Vec::new();
    };
    let mut plans: Vec<(String, PathBuf)> = entries
        .flatten()
        .map(|entry| entry.path().join("checkpoint.json"))
        .filter_map(|manifest| {
            let bytes = std::fs::read(&manifest).ok()?;
            let plan = serde_json::from_slice::<PlanIdOnly>(&bytes).ok()?;
            Some((plan.plan_id, manifest))
        })
        .collect();
    plans.sort();
    plans
}

/// The run one checkpoint manifest under `.roko/state/graph/` names, as
/// [`recorded_checkpoint_runs`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedCheckpointRun {
    /// The plan's directory under `.roko/state/graph/`.
    pub plan_dir: String,
    /// The run the manifest names.
    pub run_id: String,
    /// The status the manifest records.
    pub status: GraphCheckpointStatus,
    /// Whether this is the plan's current checkpoint rather than one a later
    /// run archived when it replaced it.
    pub current: bool,
}

/// The run of every checkpoint manifest under `.roko/state/graph/`: each
/// plan's current one, and the ones archived when a later run replaced them.
/// Unreadable manifests are left out. `roko doctor disk --fix` finds with
/// this which plan an attempt checkout's run belonged to (gap-f67a72).
#[must_use]
pub fn recorded_checkpoint_runs(workdir: &Path) -> Vec<RecordedCheckpointRun> {
    #[derive(Deserialize)]
    struct RunOnly {
        run_id: String,
        status: GraphCheckpointStatus,
    }

    let mut runs = Vec::new();
    let plans = std::fs::read_dir(workdir.join(".roko/state/graph"));
    for plan in plans.into_iter().flatten().flatten() {
        let plan_dir = plan.file_name().to_string_lossy().into_owned();
        let manifests = std::fs::read_dir(plan.path());
        for manifest in manifests.into_iter().flatten().flatten() {
            let name = manifest.file_name().to_string_lossy().into_owned();
            let current = name == "checkpoint.json";
            if !current && !name.starts_with("checkpoint.json.bak.") {
                continue;
            }
            let Ok(bytes) = std::fs::read(manifest.path()) else {
                continue;
            };
            let Ok(recorded) = serde_json::from_slice::<RunOnly>(&bytes) else {
                continue;
            };
            runs.push(RecordedCheckpointRun {
                plan_dir: plan_dir.clone(),
                run_id: recorded.run_id,
                status: recorded.status,
                current,
            });
        }
    }
    runs
}

// ---------------------------------------------------------------------------
// Inspection
// ---------------------------------------------------------------------------

/// A plan's canonical Graph checkpoint as last written, read without
/// validating or changing it. `roko diagnose` reports from this.
#[derive(Debug, Clone)]
pub struct CheckpointInspection {
    /// Files of the checkpoint.
    pub paths: GraphCheckpointPaths,
    /// The manifest; a v2 manifest is migrated in memory.
    pub manifest: GraphCheckpointManifest,
    /// Actual provider spend, in millionths of one USD, as the checkpoint
    /// committed it (the cost ledger's own before generations). `None` when
    /// a checkpoint from before generations has no readable ledger.
    pub spent_micro_usd: Option<u64>,
    /// Spend reserved for attempts that never settled. A resume settles it
    /// as the attempts a stopped process left (bug-b7f6a8).
    pub reserved_micro_usd: Option<u64>,
    /// What the attempts in flight had spent, in millionths of one USD, as
    /// the same commit records their holds: each one's finished calls, less
    /// those `spent_micro_usd` holds already (bug-80c642). The two together
    /// count each call once, whether or not its attempt has settled.
    pub held_micro_usd: Option<u64>,
    /// Task nodes whose output this run recorded in its Activity log, each
    /// with the gate verdict of its latest record. A record a resume refused
    /// does not count.
    pub recorded: BTreeMap<String, Option<TaskGateVerdict>>,
    /// Records the last resume refused because they lacked a passing verdict.
    pub invalidated_on_resume: Vec<InvalidatedActivity>,
    /// When the newest checkpoint this one replaced was archived, as Unix
    /// milliseconds: records older than this belong to earlier runs of the
    /// plan. `None` when no earlier checkpoint was archived.
    pub replaced_at_ms: Option<u128>,
}

impl CheckpointInspection {
    /// How many tasks the checkpoint committed a passing output for: a pass,
    /// a pass over failures that were already there, or a task whose work
    /// was already done (bug-693bb3). A crashed run's manifest has no
    /// verdict summary yet, so this reads the committed records.
    #[must_use]
    pub fn passed_tasks(&self) -> usize {
        self.recorded
            .values()
            .filter(|verdict| {
                matches!(
                    verdict,
                    Some(
                        TaskGateVerdict::Passed
                            | TaskGateVerdict::PassedWithPreexistingFailures
                            | TaskGateVerdict::AlreadySatisfied
                    )
                )
            })
            .count()
    }
}

/// Whether run `run_id`, which a plan's checkpoint still records as
/// `running`, has stopped (bug-693bb3): its run manifest is closed or names
/// a process that is certainly gone, as `roko serve` tells it when it
/// settles runs ([`roko_serve::interrupted_runs::run_has_stopped`]); without
/// a run manifest, no process holds the workspace's runner lock. It only
/// reads.
#[must_use]
pub fn running_checkpoint_has_stopped(workdir: &Path, run_id: &str) -> bool {
    roko_serve::interrupted_runs::run_has_stopped(workdir, run_id).unwrap_or_else(|| {
        crate::workspace_lock::runner_lock_holder(&workdir.join(".roko")).is_none()
    })
}

/// Read `plan_id`'s canonical checkpoint under `.roko/state/graph/` for
/// inspection, or `None` when it has no manifest.
///
/// # Errors
///
/// Returns an error when the manifest exists but cannot be read or parsed.
pub fn inspect_canonical_checkpoint(
    workdir: &Path,
    plan_id: &str,
) -> Result<Option<CheckpointInspection>> {
    let paths = resolve_checkpoint_paths(workdir, None, plan_id, 1)?;
    if !paths.manifest.is_file() {
        return Ok(None);
    }
    let manifest = read_manifest(&paths.manifest)?;
    // The cost a resume takes: what the generation committed, or the ledger's
    // own before generations, with what the holds of the same commit spent
    // (bug-80c642).
    let held = |holds: &[CommittedHold]| {
        holds
            .iter()
            .map(CommittedHold::unbooked_micro_usd)
            .fold(0_u64, u64::saturating_add)
    };
    let cost = match &manifest.committed {
        Some(committed) => Some((
            committed.spent_micro_usd,
            committed.reserved_micro_usd,
            held(&committed.holds),
        )),
        None => std::fs::read(&paths.costs)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<GraphCostLedgerState>(&bytes).ok())
            .map(|ledger| {
                (
                    ledger.spent_micro_usd,
                    ledger.reserved_micro_usd,
                    held(&ledger.holds),
                )
            }),
    };
    let recorded = match counted_records(
        &paths.activities,
        &manifest.plan_id,
        &manifest.run_id,
        manifest.committed.as_ref(),
    ) {
        Ok(records) => recorded_outputs(&records),
        Err(error) => {
            tracing::warn!(
                activities = %paths.activities.display(),
                %error,
                "the Activity log does not read; no task output counts as recorded"
            );
            BTreeMap::new()
        }
    };
    let invalidated_on_resume = manifest
        .extensions
        .get(GATE_VERDICT_EXTENSION)
        .and_then(|extension| {
            serde_json::from_value::<GateVerdictSummary>(extension.value.clone()).ok()
        })
        .map(|summary| summary.invalidated_on_resume)
        .unwrap_or_default();
    Ok(Some(CheckpointInspection {
        recorded,
        replaced_at_ms: latest_archive_ms(&paths),
        spent_micro_usd: cost.map(|(spent, _, _)| spent),
        reserved_micro_usd: cost.map(|(_, reserved, _)| reserved),
        held_micro_usd: cost.map(|(_, _, held)| held),
        invalidated_on_resume,
        manifest,
        paths,
    }))
}

/// Node ids `records` hold, each with the gate verdict of its latest record.
fn recorded_outputs(records: &[RecordEntry]) -> BTreeMap<String, Option<TaskGateVerdict>> {
    records
        .iter()
        .map(|entry| {
            let verdict = TaskGateVerdict::from_signals(&entry.signals);
            (entry.node_id.clone(), verdict)
        })
        .collect()
}

/// Newest timestamp [`archive_checkpoint_files`] gave any of `paths`' files.
fn latest_archive_ms(paths: &GraphCheckpointPaths) -> Option<u128> {
    let prefixes: Vec<String> = [&paths.manifest, &paths.activities, &paths.costs]
        .into_iter()
        .filter_map(|path| {
            path.file_name()?
                .to_str()
                .map(|name| format!("{name}.bak."))
        })
        .collect();
    std::fs::read_dir(paths.manifest.parent()?)
        .ok()?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|name| {
            prefixes
                .iter()
                .find_map(|prefix| name.strip_prefix(prefix.as_str())?.parse::<u128>().ok())
        })
        .max()
}

/// Mark each checkpoint this process has open (the plans it is running)
/// `interrupted` by the stop request `by` if it still reads `running`, as a
/// plan run forced out before it could write its own terminal status does on
/// its way out (bug-4641e3), so the checkpoints do not look alive afterwards.
/// Each is marked through its commit point, so a commit that lands later
/// keeps the status (gap-dc1d16); a checkpoint its run already finalized
/// keeps its own. The marks are written on a thread of their own, so a stuck
/// disk cannot hold a forced exit past `timeout`. Returns how many were
/// marked in time.
pub fn mark_open_checkpoints_interrupted(by: &'static str, timeout: Duration) -> usize {
    mark_open_checkpoints_interrupted_where(by, timeout, |_| true)
}

/// [`mark_open_checkpoints_interrupted`] for the open checkpoints whose
/// manifest path `marks` takes.
pub(crate) fn mark_open_checkpoints_interrupted_where(
    by: &'static str,
    timeout: Duration,
    marks: impl Fn(&Path) -> bool,
) -> usize {
    let open: Vec<Arc<CheckpointCommits>> = open_commits()
        .iter()
        .filter(|(manifest, _)| marks(manifest))
        .filter_map(|(_, commits)| commits.upgrade())
        .collect();
    if open.is_empty() {
        return 0;
    }
    let (marked_tx, marked_rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("roko-plan-run-exit-checkpoints".to_string())
        .spawn(move || {
            for commits in open {
                match commits.mark_interrupted(by) {
                    Ok(marked) => {
                        let _ = marked_tx.send(marked);
                    }
                    Err(error) => tracing::warn!(
                        manifest = %commits.path.display(),
                        error = %format!("{error:#}"),
                        "could not mark a running plan's checkpoint interrupted"
                    ),
                }
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "could not mark the running plans' checkpoints interrupted");
        return 0;
    }
    let deadline = Instant::now() + timeout;
    std::iter::from_fn(|| {
        marked_rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok()
    })
    .filter(|marked| *marked)
    .count()
}

/// Set `manifest`'s [`STOP_EXTENSION`] to `by`, or remove it.
fn set_stop_cause(manifest: &mut GraphCheckpointManifest, by: Option<&str>) -> Result<()> {
    match by {
        Some(by) => {
            let value = serde_json::json!({ "by": by });
            manifest.extensions.insert(
                STOP_EXTENSION.to_string(),
                host_extension(STOP_EXTENSION, value)?,
            );
        }
        None => {
            manifest.extensions.remove(STOP_EXTENSION);
        }
    }
    Ok(())
}

/// What stopped the last run recorded in `plan_id`'s canonical checkpoint
/// under `.roko/state/graph/`, as [`STOP_EXTENSION`] holds it; `None` when
/// nothing did or the checkpoint cannot be read.
#[must_use]
pub fn canonical_stop_cause(workdir: &Path, plan_id: &str) -> Option<String> {
    let manifest = workdir
        .join(".roko/state/graph")
        .join(safe_plan_component(plan_id))
        .join("checkpoint.json");
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(manifest).ok()?).ok()?;
    manifest["extensions"][STOP_EXTENSION]["value"]["by"]
        .as_str()
        .map(ToOwned::to_owned)
}

/// Start `plan`'s canonical checkpoint the way a default `plan run` does.
#[cfg(test)]
pub(crate) fn start_plan_checkpoint(
    workdir: &Path,
    plan: &Plan,
) -> Result<PreparedGraphCheckpoint> {
    let graph = convert_plan(plan, &plan_task_infos(plan, |task| task.max_retries))?;
    prepare_graph_checkpoint(workdir, None, &plan.id, 1, &graph, false, false)
}

// ---------------------------------------------------------------------------
// Resume preview
// ---------------------------------------------------------------------------

/// `plan run` options that decide what happens to a plan's Graph checkpoint.
#[derive(Debug, Clone, Copy, Default)]
pub struct ResumeOptions<'a> {
    /// `--resume-plan`: checkpoint root directory, or one plan's manifest.
    pub resume_plan: Option<&'a Path>,
    /// `--fresh`: archive existing checkpoints and run every task.
    pub fresh: bool,
    /// `--force-resume`: archive an unusable checkpoint instead of stopping.
    pub force_resume: bool,
    /// `--max-tasks`: concurrency override; 0 keeps `[meta] max_parallel`.
    /// It caps the run without changing its checkpoint identity
    /// (gap-7147bb), so the preview converts the plan without it.
    pub max_tasks: usize,
    /// `--max-retries`: per-task retry override.
    pub max_retries: Option<u32>,
    /// `--rich-topology`: convert through the production topology.
    pub rich_topology: bool,
}

/// What a plan run does with a plan's Graph checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResumeAction {
    /// No checkpoint exists: every task runs.
    Start,
    /// The checkpoint resumes: restored tasks replay their recorded outputs.
    Resume,
    /// The checkpoint is archived and every task runs.
    Archive,
    /// The checkpoint cannot be used and the run stops with an error.
    Refuse,
}

/// What `plan run` would do with one plan's Graph checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResumePreview {
    /// Checkpoint manifest the run would use.
    pub manifest: PathBuf,
    /// Run recorded in the manifest.
    pub run_id: Option<String>,
    /// Status recorded in the manifest.
    pub status: Option<GraphCheckpointStatus>,
    /// How the recorded fingerprint relates to the plan.
    pub fingerprint_match: Option<FingerprintMatch>,
    /// What the run would do with the checkpoint.
    pub action: ResumeAction,
    /// Why the checkpoint would be migrated, archived, or refused.
    pub reason: Option<String>,
    /// Tasks whose recorded outputs would be replayed instead of run.
    pub restored_tasks: Vec<String>,
    /// Tasks that would run.
    pub tasks_to_run: Vec<String>,
    /// Why the checkpoint cannot resume, without the flags that would change
    /// what a run does with it (bug-b7f6a8); `None` when it resumes.
    pub cause: Option<String>,
    /// Tasks the checkpoint's committed records hold outputs for: the ones a
    /// resume replays, or, when it cannot resume, the ones a run that starts
    /// over runs again (bug-b7f6a8). Empty when its records cannot be read.
    pub recorded_tasks: Vec<String>,
    /// What the checkpoint's run spent, in millionths of one USD, with the
    /// attempts a stopped process left at what a resume settles them at
    /// (bug-b7f6a8): what a resume carries into the plan's budget. `None`
    /// when it cannot resume, such as a checkpoint from before generations
    /// whose cost ledger cannot be read.
    pub spent_micro_usd: Option<u64>,
}

impl ResumePreview {
    /// Lines describing the preview for `plan run --dry-run`.
    #[must_use]
    pub fn describe(&self, workdir: &Path) -> Vec<String> {
        let manifest = self
            .manifest
            .strip_prefix(workdir)
            .unwrap_or(&self.manifest)
            .display();
        let facts: Vec<String> = self
            .fingerprint_match
            .map(|matched| format!("fingerprint match: {}", matched.as_str()))
            .into_iter()
            .chain(
                self.status
                    .map(|status| format!("status: {}", status.as_str())),
            )
            .collect();
        let facts = if facts.is_empty() {
            String::new()
        } else {
            format!(" ({})", facts.join(", "))
        };
        let reason = self
            .reason
            .as_deref()
            .map(|reason| format!(": {reason}"))
            .unwrap_or_default();
        let mut lines = vec![match self.action {
            ResumeAction::Start => "checkpoint: none, every task runs".to_string(),
            ResumeAction::Resume => format!("checkpoint: resumable{facts} {manifest}{reason}"),
            ResumeAction::Archive => {
                format!("checkpoint: archived{facts}, every task runs{reason}")
            }
            ResumeAction::Refuse => {
                format!("checkpoint: not resumable{facts}, the run stops{reason}")
            }
        }];
        if self.action == ResumeAction::Resume {
            let list = |tasks: &[String]| {
                if tasks.is_empty() {
                    "-".to_string()
                } else {
                    tasks.join(", ")
                }
            };
            lines.push(format!("  restored: {}", list(&self.restored_tasks)));
            lines.push(format!("  run:      {}", list(&self.tasks_to_run)));
        }
        lines
    }

    /// The checkpoint cannot resume: `--force-resume` archives it, otherwise
    /// the run stops.
    fn unusable(mut self, force_resume: bool, reason: impl std::fmt::Display) -> Self {
        self.cause = Some(reason.to_string());
        (self.action, self.reason) = if force_resume {
            (
                ResumeAction::Archive,
                Some(format!("--force-resume archives it, {reason}")),
            )
        } else {
            (
                ResumeAction::Refuse,
                Some(format!("{reason}; use --fresh or --force-resume")),
            )
        };
        self
    }

    /// The run stops even with `--force-resume`.
    fn refused(mut self, reason: impl std::fmt::Display) -> Self {
        self.cause = Some(reason.to_string());
        self.action = ResumeAction::Refuse;
        self.reason = Some(format!("{reason}; use --fresh"));
        self
    }

    /// This preview, with the tasks the committed records of `manifest`'s
    /// checkpoint at `paths` hold outputs for, read without matching them to
    /// the plan's graph: what a run that starts over runs again
    /// (bug-b7f6a8).
    fn recording(
        mut self,
        paths: &GraphCheckpointPaths,
        manifest: &GraphCheckpointManifest,
    ) -> Self {
        if let Some(replayer) = committed_replayer(paths, manifest) {
            self.recorded_tasks = self
                .tasks_to_run
                .iter()
                .filter(|task| replayer.lookup(task, 0).is_some())
                .cloned()
                .collect();
        }
        self
    }
}

/// The records `manifest`'s generation committed to the Activity log at
/// `paths`, less the ones it refused, without checking them against a graph;
/// `None` when they cannot be read.
fn committed_replayer(
    paths: &GraphCheckpointPaths,
    manifest: &GraphCheckpointManifest,
) -> Option<ActivityReplayer> {
    let log = std::fs::read(&paths.activities).ok()?;
    let committed = manifest.committed.as_ref();
    let len = committed.map_or_else(
        || complete_records_len(&log),
        |committed| committed.activity_bytes,
    );
    let prefix = log.get(..usize::try_from(len).ok()?)?;
    let records = activity_records(prefix, &manifest.plan_id, &manifest.run_id)
        .collect::<std::io::Result<Vec<_>>>()
        .ok()?;
    let refused = committed
        .map(|committed| committed.refused_records.clone())
        .unwrap_or_default();
    ActivityReplayer::from_records(records, &refused).ok()
}

/// Report what `plan run` would do with `plan`'s Graph checkpoint, without
/// changing any file.
///
/// # Errors
///
/// Returns an error when the plan cannot be converted to a Graph or its
/// checkpoint location cannot be resolved.
pub fn preview_plan_resume(
    workdir: &Path,
    plan: &Plan,
    plan_count: usize,
    options: &ResumeOptions<'_>,
) -> Result<ResumePreview> {
    if options.rich_topology {
        bail!("the checkpoint preview does not support --rich-topology");
    }
    // A run's retry budgets come from its dispatcher's gate thresholds. They
    // live in the node configs, which the plan fingerprint leaves out.
    let tasks = plan_task_infos(plan, |t| options.max_retries.unwrap_or(t.max_retries));
    let graph = convert_plan(plan, &tasks)?;
    let mut preview = preview_graph_checkpoint(
        workdir,
        options.resume_plan,
        &plan.id,
        plan_count,
        &graph,
        options.fresh,
        options.force_resume,
    )?;
    let position: BTreeMap<&str, usize> = plan
        .tasks
        .tasks
        .iter()
        .enumerate()
        .map(|(index, task)| (task.id.as_str(), index))
        .collect();
    for tasks in [
        &mut preview.restored_tasks,
        &mut preview.tasks_to_run,
        &mut preview.recorded_tasks,
    ] {
        tasks.sort_by_key(|task| position.get(task.as_str()).copied());
    }
    Ok(preview)
}

/// `plan`'s tasks as the Graph converters take them, each with the retry
/// budget `max_retries` gives it. `run_one_plan` and the resume preview both
/// build their graphs from this list, so the preview fingerprints the graph a
/// run executes (gap-be7368).
pub(crate) fn plan_task_infos(
    plan: &Plan,
    mut max_retries: impl FnMut(&TaskDef) -> u32,
) -> Vec<(String, PlanTaskInfo)> {
    plan.tasks
        .tasks
        .iter()
        .map(|task| {
            let info = PlanTaskInfo {
                title: task.title.clone(),
                description: task.description.clone(),
                role: task.role.clone(),
                tier: task.tier.clone(),
                model_hint: task.model_hint.clone(),
                files: task.files.clone(),
                depends_on: task.depends_on.clone(),
                depends_on_plan: task.depends_on_plan.clone(),
                timeout_secs: task.timeout_secs,
                max_retries: max_retries(task),
                domain: task.domain.as_ref().map(|domain| format!("{domain:?}")),
                sequence: task.sequence,
                full_config_json: serde_json::to_value(task).unwrap_or_default(),
            };
            (task.id.clone(), info)
        })
        .collect()
}

/// The concurrency `plan` converts at: its own `max_parallel`, and 1 when it
/// omits it, as before that meant "as wide as the DAG allows" (gap-272448).
/// The checkpoint identity hashes the converted concurrency, so a run applies
/// `--max-tasks` and the DAG width only after taking it (gap-7147bb).
pub(crate) fn converted_max_parallel(plan: &Plan) -> u32 {
    plan.tasks.meta.max_parallel.unwrap_or(1)
}

/// Convert `plan`'s `tasks` ([`plan_task_infos`]) with the default topology,
/// at [`converted_max_parallel`]: the graph `run_one_plan` runs, and the one
/// the resume preview fingerprints.
pub(crate) fn convert_plan(plan: &Plan, tasks: &[(String, PlanTaskInfo)]) -> Result<Graph> {
    plan_to_graph(
        &plan.id,
        &plan.dir.display().to_string(),
        tasks,
        converted_max_parallel(plan),
    )
    .with_context(|| format!("convert plan '{}' to a Graph", plan.id))
}

/// Read-only counterpart of [`prepare_graph_checkpoint`]: what it would do
/// with `plan_id`'s checkpoint for `graph`.
fn preview_graph_checkpoint(
    workdir: &Path,
    requested_path: Option<&Path>,
    plan_id: &str,
    plan_count: usize,
    graph: &Graph,
    fresh: bool,
    force_resume: bool,
) -> Result<ResumePreview> {
    let paths = resolve_checkpoint_paths(workdir, requested_path, plan_id, plan_count)?;
    let identity = GraphIdentity::of(workdir, graph)?;
    let mut task_nodes: Vec<String> = graph
        .inner
        .node_weights()
        .filter(|node| node.cell_type == TASK_EXECUTOR_CELL_TYPE)
        .map(|node| node.id.clone())
        .collect();
    task_nodes.sort();
    let mut preview = ResumePreview {
        manifest: paths.manifest.clone(),
        run_id: None,
        status: None,
        fingerprint_match: None,
        action: ResumeAction::Start,
        reason: None,
        restored_tasks: Vec::new(),
        tasks_to_run: task_nodes.clone(),
        cause: None,
        recorded_tasks: Vec::new(),
        spent_micro_usd: None,
    };

    let manifest = if paths.manifest.exists() {
        match read_manifest(&paths.manifest) {
            Ok(manifest) => {
                preview.run_id = Some(manifest.run_id.clone());
                preview.status = Some(manifest.status);
                preview.fingerprint_match = Some(identity.matching(&manifest.graph_fingerprint));
                Some(manifest)
            }
            Err(error) if !fresh => return Ok(preview.refused(format!("{error:#}"))),
            Err(_) => None,
        }
    } else {
        None
    };
    if fresh {
        if paths.manifest.exists() || paths.activities.exists() || paths.costs.exists() {
            preview.action = ResumeAction::Archive;
            preview.reason = Some("--fresh archives it".to_string());
        }
        return Ok(preview);
    }
    let Some(manifest) = manifest else {
        if paths.activities.exists() || paths.costs.exists() {
            return Ok(preview.unusable(
                force_resume,
                "found an Activity log or cost ledger without its manifest",
            ));
        }
        return Ok(preview);
    };
    let matched = match checkpoint_match(&manifest, plan_id, &identity, &paths) {
        Ok(matched) => matched,
        Err(reason) => {
            return Ok(preview
                .unusable(force_resume, reason)
                .recording(&paths, &manifest));
        }
    };
    if missing_checkpoint_files(&paths, &manifest) {
        return Ok(preview
            .unusable(
                force_resume,
                "the manifest references a missing Activity log or cost ledger",
            )
            .recording(&paths, &manifest));
    }
    let ledger = match GraphCostLedgerCheckpoint::load(&paths, &manifest, &identity) {
        Ok(ledger) => ledger,
        Err(error) => {
            return Ok(preview
                .unusable(force_resume, format!("{error:#}"))
                .recording(&paths, &manifest));
        }
    };
    preview.spent_micro_usd = Some(ledger.settled_spend_micro_usd());
    // A resume selects the generation the manifest names, so only its
    // committed records count here, less the ones the resume refuses. Records
    // it cannot select are not trusted to name passed tasks either.
    let selected = match select_generation(&paths, &manifest, &ledger, graph) {
        Ok(selected) => selected,
        Err(error) => return Ok(preview.refused(format!("{error:#}"))),
    };
    let (restored, to_run): (Vec<String>, Vec<String>) = task_nodes
        .into_iter()
        .partition(|node| selected.replayer.lookup(node, 0).is_some());
    preview.action = ResumeAction::Resume;
    preview.recorded_tasks.clone_from(&restored);
    preview.restored_tasks = restored;
    preview.tasks_to_run = to_run;
    if matched == FingerprintMatch::Legacy {
        preview.reason =
            Some("resuming rewrites it with the authored plan fingerprint".to_string());
    }
    Ok(preview)
}

fn safe_plan_component(plan_id: &str) -> String {
    let safe: String = plan_id
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect();
    if safe.is_empty() || safe == "." || safe == ".." {
        "plan".to_string()
    } else {
        safe
    }
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

#[cfg(test)]
mod tests {
    use super::*;
    use roko_graph::{GraphMetadata, Node};
    use tempfile::tempdir;

    fn graph(name: &str, config_value: i64) -> Graph {
        let mut graph = Graph::new(GraphMetadata {
            name: name.to_string(),
            ..GraphMetadata::default()
        });
        graph
            .add_node(Node {
                id: "task-1".to_string(),
                cell_type: "task-executor".to_string(),
                config: toml::Value::Table(toml::map::Map::from_iter([(
                    "value".to_string(),
                    toml::Value::Integer(config_value),
                )])),
                inputs: Vec::new(),
                outputs: Vec::new(),
                execution_class: roko_graph::ExecutionClass::Activity,
                exclusive: Vec::new(),
            })
            .expect("node");
        graph
    }

    /// A task node whose task definition declares one authored verify step.
    fn verify_graph(name: &str) -> Graph {
        let task_def = serde_json::json!({
            "id": "task-1",
            "title": "Implement the trait",
            "verify": [{ "phase": "structural", "command": "grep -q Trait src/lib.rs" }],
        });
        let mut graph = Graph::new(GraphMetadata {
            name: name.to_string(),
            ..GraphMetadata::default()
        });
        graph
            .add_node(Node {
                id: "task-1".to_string(),
                cell_type: "task-executor".to_string(),
                config: toml::Value::Table(toml::map::Map::from_iter([(
                    "task_def_json".to_string(),
                    toml::Value::String(task_def.to_string()),
                )])),
                inputs: Vec::new(),
                outputs: Vec::new(),
                execution_class: roko_graph::ExecutionClass::Activity,
                exclusive: Vec::new(),
            })
            .expect("node");
        graph
    }

    fn verdict_output(text: &str, verdict: Option<TaskGateVerdict>) -> Vec<roko_core::Signal> {
        let mut signals = vec![
            roko_core::Signal::builder(roko_core::Kind::AgentOutput)
                .body(roko_core::Body::text(text))
                .build(),
        ];
        if let Some(verdict) = verdict {
            verdict.stamp(&mut signals);
        }
        signals
    }

    #[test]
    fn only_verify_bearing_task_nodes_require_a_verdict() {
        assert!(verdict_required_nodes(&verify_graph("p")).contains("task-1"));
        assert!(verdict_required_nodes(&graph("p", 1)).is_empty());
    }

    #[test]
    fn resume_reruns_unverified_or_forced_task_records() {
        for verdict in [None, Some(TaskGateVerdict::ForcedAccept)] {
            let dir = tempdir().expect("tempdir");
            let graph = verify_graph("p");
            let mut fresh =
                prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                    .expect("fresh checkpoint");
            fresh
                .take_recorder()
                .record(
                    "p",
                    "task-1",
                    0,
                    verdict_output("BLOCK: not applied", verdict),
                )
                .expect("record");
            fresh.finish(false).expect("finish");

            let mut resumed =
                prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                    .expect("resume checkpoint");
            assert_eq!(resumed.replayed_entries(), 0, "verdict {verdict:?}");
            assert_eq!(resumed.invalidated_activities().len(), 1);
            let replayer = resumed.take_replayer().expect("replayer");
            assert!(replayer.lookup("task-1", 0).is_none());
            let summary = resumed.gate_verdicts().expect("gate verdict extension");
            assert_eq!(summary.invalidated_on_resume[0].node_id, "task-1");

            // The re-run appends a verified record; the next resume replays it
            // without tripping the duplicate-record guard.
            resumed
                .take_recorder()
                .record(
                    "p",
                    "task-1",
                    0,
                    verdict_output("implemented", Some(TaskGateVerdict::Passed)),
                )
                .expect("record re-run");
            resumed.finish(true).expect("finish");
            let again = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("second resume");
            assert_eq!(again.replayed_entries(), 1);
            assert!(again.invalidated_activities().is_empty());
        }
    }

    #[test]
    fn finish_populates_gate_verdict_extension_from_recorded_outputs() {
        let dir = tempdir().expect("tempdir");
        let graph = verify_graph("p");
        let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        fresh
            .take_recorder()
            .record(
                "p",
                "task-1",
                0,
                verdict_output("done", Some(TaskGateVerdict::Passed)),
            )
            .expect("record");
        fresh.finish(true).expect("finish");

        let summary = fresh.gate_verdicts().expect("gate verdict extension");
        assert_eq!(
            summary.verdicts.get("task-1"),
            Some(&TaskGateVerdict::Passed)
        );
        let extension = fresh
            .extension(GATE_VERDICT_EXTENSION)
            .expect("registered under the canonical key");
        assert_eq!(
            format!("{}@{}", extension.namespace, extension.schema_version),
            GATE_VERDICT_EXTENSION
        );

        let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume checkpoint");
        assert_eq!(resumed.replayed_entries(), 1);
    }

    #[test]
    fn fingerprint_changes_with_execution_config() {
        let dir = tempdir().expect("tempdir");
        let first = GraphIdentity::of(dir.path(), &graph("p", 1)).expect("identity");
        // Without a plan file the identity is the legacy Graph fingerprint.
        assert_eq!(first.current, first.legacy);
        assert_ne!(
            first,
            GraphIdentity::of(dir.path(), &graph("p", 2)).expect("identity")
        );
    }

    const PLAN_TOML: &str = r#"
[meta]
plan = "p"

[[task]]
id = "T1"
title = "First"

[[task]]
id = "T2"
title = "Second"
depends_on = ["T1"]
"#;

    /// Write `content` as plan `p`'s tasks.toml under `workdir` and load it.
    fn write_plan(workdir: &Path, content: &str) -> Plan {
        let dir = workdir.join("plans").join("p");
        std::fs::create_dir_all(&dir).expect("plan dir");
        std::fs::write(dir.join("tasks.toml"), content).expect("write tasks.toml");
        Plan {
            id: "p".to_string(),
            dir,
            tasks: TasksFile::parse_str(content).expect("parse tasks.toml"),
        }
    }

    fn plan_graph(plan: &Plan, options: &ResumeOptions<'_>) -> Graph {
        let tasks = plan_task_infos(plan, |t| options.max_retries.unwrap_or(t.max_retries));
        convert_plan(plan, &tasks).expect("convert plan")
    }

    /// Start a run of plan `p`, record T1's output, and stop it as failed.
    fn record_first_task(workdir: &Path, graph: &Graph) -> GraphCheckpointPaths {
        let mut checkpoint = prepare_graph_checkpoint(workdir, None, "p", 1, graph, false, false)
            .expect("fresh checkpoint");
        checkpoint
            .take_recorder()
            .record("p", "T1", 0, Vec::new())
            .expect("record");
        checkpoint.finish(false).expect("finish");
        checkpoint.paths().clone()
    }

    fn recorded_fingerprint(path: &Path) -> String {
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).expect("read")).expect("parse");
        value["graph_fingerprint"]
            .as_str()
            .expect("graph_fingerprint")
            .to_string()
    }

    fn rewrite_fingerprint(path: &Path, fingerprint: &str) {
        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).expect("read")).expect("parse");
        value["graph_fingerprint"] = serde_json::Value::String(fingerprint.to_string());
        std::fs::write(path, serde_json::to_vec_pretty(&value).expect("serialize")).expect("write");
    }

    /// Rewrite `paths`' checkpoint as roko wrote it at `schema_version`
    /// (2, 3 or 4), before the manifest was the only cost store: the manifest
    /// names its cost ledger, and the ledger holds what the committed
    /// generation holds, the raised ceiling with it, which at v4 the ledger
    /// alone kept. Before v4 the manifest names no generation.
    fn write_as_schema(paths: &GraphCheckpointPaths, schema_version: u32) {
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&paths.manifest).expect("read")).expect("parse");
        let mut committed = manifest["committed"].clone();
        let ledger = serde_json::json!({
            "schema_version": COST_LEDGER_SCHEMA_VERSION,
            "plan_id": manifest["plan_id"],
            "graph_fingerprint": manifest["graph_fingerprint"],
            "run_id": manifest["run_id"],
            "spent_micro_usd": committed["spent_micro_usd"],
            "reserved_micro_usd": committed["reserved_micro_usd"],
            "raised_ceiling_micro_usd": committed["raised_ceiling_micro_usd"],
            "holds": committed.get("holds").cloned().unwrap_or_else(|| serde_json::json!([])),
        });
        std::fs::write(&paths.costs, ledger.to_string()).expect("write the cost ledger");
        let ledger_name = paths.costs.file_name().and_then(|name| name.to_str());
        manifest["schema_version"] = serde_json::json!(schema_version);
        manifest["cost_ledger"] = serde_json::json!(ledger_name.expect("ledger name"));
        let fields = manifest.as_object_mut().expect("manifest object");
        if schema_version < LEDGER_SCHEMA_VERSION {
            fields.remove("generation");
            fields.remove("committed");
        } else if let Some(committed) = committed.as_object_mut() {
            committed.remove("raised_ceiling_micro_usd");
            fields.insert("committed".to_string(), serde_json::json!(committed));
        }
        std::fs::write(&paths.manifest, manifest.to_string()).expect("write the manifest");
    }

    #[test]
    fn plan_checkpoint_records_the_authored_fingerprint() {
        let dir = tempdir().expect("tempdir");
        let plan = write_plan(dir.path(), PLAN_TOML);
        let graph = plan_graph(&plan, &ResumeOptions::default());
        let identity = GraphIdentity::of(dir.path(), &graph).expect("identity");
        let authored = AuthoredPlan::from_tasks_toml(PLAN_TOML).expect("authored plan");
        assert_eq!(
            identity.current,
            plan_graph_fingerprint(&graph, &authored).expect("fingerprint")
        );
        assert_ne!(identity.current, identity.legacy);

        let paths = record_first_task(dir.path(), &graph);
        assert_eq!(recorded_fingerprint(&paths.manifest), identity.current);
        // The manifest holds the cost: no ledger beside it (schema v5).
        assert!(!paths.costs.exists(), "a v5 checkpoint wrote a cost ledger");
    }

    #[test]
    fn node_config_changes_outside_the_plan_file_keep_the_checkpoint_resumable() {
        // `--max-retries` rewrites every node config, and with it the legacy
        // fingerprint, without changing what the plan's tasks are.
        let dir = tempdir().expect("tempdir");
        let plan = write_plan(dir.path(), PLAN_TOML);
        let original = plan_graph(&plan, &ResumeOptions::default());
        record_first_task(dir.path(), &original);
        let overridden = plan_graph(
            &plan,
            &ResumeOptions {
                max_retries: Some(7),
                ..ResumeOptions::default()
            },
        );
        assert_ne!(
            legacy_graph_execution_fingerprint(&original).expect("fingerprint"),
            legacy_graph_execution_fingerprint(&overridden).expect("fingerprint")
        );

        let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &overridden, false, false)
            .expect("resume with overridden node configs");
        assert_eq!(resumed.replayed_entries(), 1);
    }

    #[test]
    fn legacy_fingerprint_checkpoint_resumes_and_is_rewritten() {
        let dir = tempdir().expect("tempdir");
        let plan = write_plan(dir.path(), PLAN_TOML);
        let graph = plan_graph(&plan, &ResumeOptions::default());
        let identity = GraphIdentity::of(dir.path(), &graph).expect("identity");
        let paths = record_first_task(dir.path(), &graph);
        // An older roko recorded the legacy Graph fingerprint, in its
        // manifest and its cost ledger.
        write_as_schema(&paths, LEDGER_SCHEMA_VERSION);
        rewrite_fingerprint(&paths.manifest, &identity.legacy);
        rewrite_fingerprint(&paths.costs, &identity.legacy);
        let preview = preview_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("preview");
        assert_eq!(preview.fingerprint_match, Some(FingerprintMatch::Legacy));
        assert_eq!(preview.action, ResumeAction::Resume);

        let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume legacy checkpoint");
        assert_eq!(resumed.replayed_entries(), 1);
        assert_eq!(recorded_fingerprint(&paths.manifest), identity.current);
        let manifest = read_manifest(&paths.manifest).expect("manifest");
        assert_eq!(manifest.schema_version, CHECKPOINT_SCHEMA_VERSION);
        assert_eq!(
            manifest.cost_ledger, "",
            "a v5 manifest names no cost ledger"
        );
        drop(resumed);
        let preview = preview_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("preview");
        assert_eq!(preview.fingerprint_match, Some(FingerprintMatch::New));
    }

    #[test]
    fn migration_interrupted_between_ledger_and_manifest_stays_resumable() {
        let dir = tempdir().expect("tempdir");
        let plan = write_plan(dir.path(), PLAN_TOML);
        let graph = plan_graph(&plan, &ResumeOptions::default());
        let identity = GraphIdentity::of(dir.path(), &graph).expect("identity");
        let paths = record_first_task(dir.path(), &graph);
        // An older roko rebound the ledger; the manifest still holds the
        // legacy value.
        write_as_schema(&paths, LEDGER_SCHEMA_VERSION);
        rewrite_fingerprint(&paths.manifest, &identity.legacy);

        let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume half-migrated checkpoint");
        assert_eq!(resumed.replayed_entries(), 1);
        assert_eq!(recorded_fingerprint(&paths.manifest), identity.current);
    }

    #[test]
    fn tasks_toml_edited_after_loading_keeps_the_legacy_identity() {
        let dir = tempdir().expect("tempdir");
        let plan = write_plan(dir.path(), PLAN_TOML);
        let graph = plan_graph(&plan, &ResumeOptions::default());
        std::fs::write(
            plan.dir.join("tasks.toml"),
            PLAN_TOML.replace("Second", "Edited"),
        )
        .expect("edit tasks.toml");

        let identity = GraphIdentity::of(dir.path(), &graph).expect("identity");
        assert_eq!(identity.current, identity.legacy);
    }

    const ACCEPT_PLAN_TOML: &str = r#"
[meta]
plan = "p"

[[task]]
id = "T1"
title = "First"

[task.accept]
files = [
    { src = "accept/t1.test.txt", dest = "src/t1.test.txt", runner = "cat {dest}", count = 1 },
]

[[task.verify]]
phase = "compile"
command = "true"

[[task]]
id = "T2"
title = "Second"
depends_on = ["T1"]
"#;

    /// Write plan `p` with the pinned acceptance test `test` and pin it in the store at `store`.
    fn pinned_accept_plan(workdir: &Path, store: &Path, test: &str) -> Plan {
        let mut plan = write_plan(workdir, ACCEPT_PLAN_TOML);
        std::fs::create_dir_all(plan.dir.join("accept")).expect("accept dir");
        std::fs::write(plan.dir.join("accept").join("t1.test.txt"), test).expect("accept test");
        task_accept::pin_plans_in(
            &task_accept::AcceptStore::at(store),
            std::slice::from_mut(&mut plan),
            workdir,
        )
        .expect("pin acceptance tests");
        plan
    }

    /// bug-b0fd73: a run's tasks carry the steps pinning their `[task.accept]` tests, which the
    /// file does not. An unchanged accept plan still matches its tasks.toml, its identity covers
    /// the pinned hash but not the store's place, and an edited tasks.toml still mismatches.
    #[test]
    fn an_accept_plan_matches_its_own_tasks_toml() {
        let dir = tempdir().expect("tempdir");
        let test = "test result: ok. 1 passed\n";
        let plan = pinned_accept_plan(dir.path(), &dir.path().join("store-a"), test);
        assert!(task_accept::is_pinned_step(&plan.tasks.tasks[0].verify[0]));
        let graph = plan_graph(&plan, &ResumeOptions::default());
        let identity = GraphIdentity::of(dir.path(), &graph).expect("identity");
        assert_ne!(identity.current, identity.legacy, "matches its tasks.toml");

        let elsewhere = pinned_accept_plan(dir.path(), &dir.path().join("store-b"), test);
        let elsewhere_graph = plan_graph(&elsewhere, &ResumeOptions::default());
        let elsewhere = GraphIdentity::of(dir.path(), &elsewhere_graph).expect("identity");
        assert_eq!(
            elsewhere.current, identity.current,
            "the store's place is not identity"
        );
        assert_ne!(elsewhere.legacy, identity.legacy);

        let changed = pinned_accept_plan(
            dir.path(),
            &dir.path().join("store-c"),
            "test result: ok. 2 passed\n",
        );
        let changed_graph = plan_graph(&changed, &ResumeOptions::default());
        let changed = GraphIdentity::of(dir.path(), &changed_graph).expect("identity");
        assert_ne!(
            changed.current, identity.current,
            "the pinned hash is identity"
        );

        std::fs::write(
            plan.dir.join("tasks.toml"),
            ACCEPT_PLAN_TOML.replace("Second", "Edited"),
        )
        .expect("edit tasks.toml");
        let edited = GraphIdentity::of(dir.path(), &graph).expect("identity");
        assert_eq!(
            edited.current, edited.legacy,
            "an edited tasks.toml mismatches"
        );
    }

    #[test]
    fn inspection_reads_this_runs_records_and_the_newest_archive() {
        let dir = tempdir().expect("tempdir");
        assert!(
            inspect_canonical_checkpoint(dir.path(), "p")
                .expect("inspect")
                .is_none()
        );

        let plan = write_plan(dir.path(), PLAN_TOML);
        let paths = record_first_task(dir.path(), &plan_graph(&plan, &ResumeOptions::default()));
        // A record another run left in the log, and two archived runs.
        ActivityRecorder::create("graph-p-earlier", &paths.activities)
            .expect("recorder")
            .record("p", "T2", 0, Vec::new())
            .expect("record");
        let checkpoint_dir = paths.manifest.parent().expect("checkpoint dir");
        std::fs::write(checkpoint_dir.join("checkpoint.json.bak.100"), "{}").expect("archive");
        std::fs::write(checkpoint_dir.join("activities.jsonl.bak.200"), "").expect("archive");

        let inspection = inspect_canonical_checkpoint(dir.path(), "p")
            .expect("inspect")
            .expect("checkpoint");
        assert_eq!(inspection.manifest.status, GraphCheckpointStatus::Failed);
        assert_eq!(inspection.recorded.keys().collect::<Vec<_>>(), ["T1"]);
        assert_eq!(inspection.replaced_at_ms, Some(200));
        assert_eq!(
            (inspection.spent_micro_usd, inspection.reserved_micro_usd),
            (Some(0), Some(0))
        );
    }

    #[test]
    fn preview_reports_restored_and_pending_tasks_without_changing_files() {
        let dir = tempdir().expect("tempdir");
        let plan = write_plan(dir.path(), PLAN_TOML);
        let options = ResumeOptions::default();
        let preview = preview_plan_resume(dir.path(), &plan, 1, &options).expect("preview");
        assert_eq!(preview.action, ResumeAction::Start);
        assert_eq!(preview.tasks_to_run, ["T1", "T2"]);

        let paths = record_first_task(dir.path(), &plan_graph(&plan, &options));
        let files = || {
            [&paths.manifest, &paths.activities]
                .map(|path| std::fs::read(path).expect("read checkpoint file"))
        };
        let before = files();
        let preview = preview_plan_resume(dir.path(), &plan, 1, &options).expect("preview");
        assert_eq!(preview.action, ResumeAction::Resume);
        assert_eq!(preview.fingerprint_match, Some(FingerprintMatch::New));
        assert_eq!(preview.status, Some(GraphCheckpointStatus::Failed));
        assert_eq!(preview.restored_tasks, ["T1"]);
        assert_eq!(preview.tasks_to_run, ["T2"]);
        assert_eq!(preview.recorded_tasks, ["T1"]);
        assert_eq!((preview.cause, preview.spent_micro_usd), (None, Some(0)));
        assert_eq!(files(), before);

        let fresh = ResumeOptions {
            fresh: true,
            ..options
        };
        let preview = preview_plan_resume(dir.path(), &plan, 1, &fresh).expect("preview");
        assert_eq!(preview.action, ResumeAction::Archive);
        assert_eq!(preview.tasks_to_run, ["T1", "T2"]);
    }

    /// Run `run_id` of plan `p`: T1 passes, its attempt accepted onto plan
    /// branch `roko/plan/p` when `accepted`, and the run stops failed with
    /// T2 left. Starts over (`fresh`) when the plan has a checkpoint.
    fn failed_run(
        workdir: &Path,
        graph: &Graph,
        run_id: &str,
        accepted: bool,
    ) -> PreparedGraphCheckpoint {
        let fresh = workdir.join(".roko/state/graph/p/checkpoint.json").exists();
        let mut checkpoint = prepare_graph_checkpoint_for_run(
            workdir,
            None,
            "p",
            1,
            graph,
            fresh,
            false,
            Some(run_id),
        )
        .expect("checkpoint");
        let mut signals = vec![
            roko_core::Signal::builder(roko_core::Kind::AgentOutput)
                .body(roko_core::Body::text("T1 done"))
                .build(),
        ];
        TaskAttempt {
            plan_id: "p".to_string(),
            task_id: "T1".to_string(),
            run_id: Some(run_id.to_string()),
            attempt: 1,
            accepted: accepted.then(|| roko_graph::workspace::WorkspaceAcceptance {
                attempt_commit: "a".repeat(40),
                plan_branch: "roko/plan/p".to_string(),
                accepted_commit: "a".repeat(40),
            }),
            ..TaskAttempt::default()
        }
        .stamp(&mut signals);
        checkpoint
            .take_recorder()
            .record("p", "T1", 0, signals)
            .expect("record");
        checkpoint.finish(false).expect("finish");
        checkpoint
    }

    const RUN_A: &str = "aaaaaaaa-1111-4111-8111-111111111111";
    const RUN_B: &str = "bbbbbbbb-2222-4222-8222-222222222222";

    /// bug-cbdb6b: a run that starts the plan over says whose progress it set
    /// aside and where, `roko resume <run>` finds the plan by the run's id,
    /// and putting the run's checkpoint back sets the newer one aside in its
    /// place and resumes where the run stopped.
    #[test]
    fn a_run_that_starts_over_says_what_it_set_aside_and_the_run_comes_back_by_id() {
        let dir = tempdir().expect("tempdir");
        let plan = write_plan(dir.path(), PLAN_TOML);
        let graph = plan_graph(&plan, &ResumeOptions::default());
        let first = failed_run(dir.path(), &graph, RUN_A, false);
        assert_eq!(first.set_aside(), None, "nothing to set aside");
        drop(first);

        let set_aside = failed_run(dir.path(), &graph, RUN_B, false)
            .set_aside()
            .cloned()
            .expect("run A set aside");
        assert_eq!(set_aside.run_id.as_deref(), Some(RUN_A));
        assert_eq!(set_aside.status, Some(GraphCheckpointStatus::Failed));
        assert_eq!(set_aside.passed_tasks, ["T1"]);
        assert_eq!(set_aside.tasks_left, ["T2"]);
        let stamp = set_aside_stamp(&set_aside.manifest).expect("a .bak stamp");
        assert_eq!(
            set_aside.manifest,
            dir.path()
                .join(format!(".roko/state/graph/p/checkpoint.json.bak.{stamp}"))
        );
        assert_eq!(
            set_aside.describe(dir.path()),
            format!(
                "set aside run aaaaaaaa (failed; passed T1; left T2) as \
                 .roko/state/graph/p/checkpoint.json.bak.{stamp}; `roko resume aaaaaaaa` puts \
                 it back"
            )
        );

        assert_eq!(plan_of_run(dir.path(), "aaaaaaaa").as_deref(), Some("p"));
        assert_eq!(plan_of_run(dir.path(), RUN_B).as_deref(), Some("p"));
        assert_eq!(plan_of_run(dir.path(), "aaaa"), None, "too short");
        assert_eq!(plan_of_run(dir.path(), "cccccccc"), None);

        let error =
            restore_set_aside_checkpoint(dir.path(), &plan, "cccccccc").expect_err("no such run");
        assert_eq!(
            error.to_string(),
            "plan 'p' has no set-aside checkpoint of run cccccccc; it has aaaaaaaa (failed)"
        );

        let restored =
            restore_set_aside_checkpoint(dir.path(), &plan, "aaaaaaaa").expect("restore");
        assert_eq!(restored.restored.run_id.as_deref(), Some(RUN_A));
        assert_eq!(restored.restored.action, ResumeAction::Resume);
        assert_eq!(restored.restored.restored_tasks, ["T1"]);
        assert_eq!(restored.restored.tasks_to_run, ["T2"]);
        let replaced = restored.set_aside.expect("run B set aside");
        assert_eq!(replaced.run_id.as_deref(), Some(RUN_B));
        assert_eq!(replaced.passed_tasks, ["T1"]);

        // The plan's checkpoint is run A's again, and a resume continues it.
        let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume");
        assert_eq!(resumed.run_id(), RUN_A);
        assert_eq!(resumed.replayed_entries(), 1);
        assert_eq!(resumed.set_aside(), None);
        drop(resumed);

        // Run B comes back the same way; asking for the current run moves nothing.
        let again = restore_set_aside_checkpoint(dir.path(), &plan, RUN_B).expect("restore B");
        assert_eq!(again.restored.run_id.as_deref(), Some(RUN_B));
        assert_eq!(
            again
                .set_aside
                .and_then(|set_aside| set_aside.run_id)
                .as_deref(),
            Some(RUN_A)
        );
        let current = restore_set_aside_checkpoint(dir.path(), &plan, RUN_B).expect("current");
        assert_eq!(current.set_aside, None);
    }

    /// bug-cbdb6b: a run whose passed tasks were accepted onto the plan
    /// branch comes back only while the branch's tip is still its own: once
    /// another run's work replaced it, a resume would replay T1 without its
    /// changes, so the checkpoint stays set aside and nothing moves.
    #[test]
    fn a_run_whose_plan_branch_moved_on_stays_set_aside() {
        let dir = tempdir().expect("tempdir");
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .args(args)
                .status()
                .expect("git");
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        let commit_for = |run: &str| {
            git(&[
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                &format!("roko: p/T1\n\nRoko-Run: {run}"),
            ]);
            git(&["branch", "-f", "roko/plan/p"]);
        };
        let plan = write_plan(dir.path(), PLAN_TOML);
        let graph = plan_graph(&plan, &ResumeOptions::default());
        failed_run(dir.path(), &graph, RUN_A, true);
        failed_run(dir.path(), &graph, RUN_B, true);
        let current = || {
            manifest_run(&dir.path().join(".roko/state/graph/p/checkpoint.json"))
                .expect("a checkpoint")
                .run_id
        };

        commit_for(RUN_B);
        let error = restore_set_aside_checkpoint(dir.path(), &plan, "aaaaaaaa")
            .expect_err("the plan branch holds run B's work");
        assert_eq!(
            error.to_string(),
            "run aaaaaaaa accepted its passed tasks' work onto roko/plan/p, which now holds run \
             bbbbbbbb's work, so a resume could not build on it; start the plan over instead"
        );
        assert_eq!(current(), RUN_B, "nothing moved");

        commit_for(RUN_A);
        let restored =
            restore_set_aside_checkpoint(dir.path(), &plan, "aaaaaaaa").expect("restore");
        assert_eq!(restored.restored.run_id.as_deref(), Some(RUN_A));
        assert_eq!(current(), RUN_A);
    }

    /// bug-cbdb6b: a set-aside checkpoint of an edited plan no longer fits
    /// it: putting it back is refused, it stays set aside, and the plan's
    /// current checkpoint stays where it was.
    #[test]
    fn a_set_aside_run_that_no_longer_fits_the_plan_stays_set_aside() {
        let dir = tempdir().expect("tempdir");
        let plan = write_plan(dir.path(), PLAN_TOML);
        let graph = plan_graph(&plan, &ResumeOptions::default());
        failed_run(dir.path(), &graph, RUN_A, false);
        let edited = write_plan(dir.path(), &PLAN_TOML.replace("Second", "Edited"));
        let edited_graph = plan_graph(&edited, &ResumeOptions::default());
        failed_run(dir.path(), &edited_graph, RUN_B, false);

        let error = restore_set_aside_checkpoint(dir.path(), &edited, RUN_A)
            .expect_err("run A's checkpoint is of the plan before the edit");
        assert_eq!(
            error.to_string(),
            "run aaaaaaaa's checkpoint no longer fits plan 'p' (the converted plan graph has \
             changed), so it stays set aside"
        );
        let current = manifest_run(&dir.path().join(".roko/state/graph/p/checkpoint.json"))
            .expect("a checkpoint");
        assert_eq!(current.run_id, RUN_B);
        let paths = resolve_checkpoint_paths(dir.path(), None, "p", 1).expect("paths");
        let set_aside: Vec<String> = set_aside_checkpoints(&paths, "p")
            .into_iter()
            .map(|(_, recorded)| recorded.run_id)
            .collect();
        assert_eq!(set_aside, [RUN_A]);
    }

    /// bug-693bb3: a run with no run manifest has stopped only while no
    /// process holds the workspace's runner lock. A run takes that lock
    /// before it touches its checkpoint, so one that is starting, its
    /// checkpoint already `running` and its manifest not yet written, runs.
    #[test]
    fn a_run_without_a_manifest_runs_while_the_runner_lock_is_held() {
        let dir = tempdir().expect("tempdir");
        assert!(running_checkpoint_has_stopped(dir.path(), "starting"));
        let lock = crate::workspace_lock::acquire_runner_lock(&dir.path().join(".roko"))
            .expect("the runner lock");
        assert!(!running_checkpoint_has_stopped(dir.path(), "starting"));
        drop(lock);
        assert!(running_checkpoint_has_stopped(dir.path(), "starting"));
    }

    /// bug-693bb3: a checkpoint counts each task it committed a pass for
    /// once, though a resume ran it again and recorded it a second time, and
    /// a forced accept is not a pass.
    #[test]
    fn passed_tasks_count_a_task_once_across_a_resume() {
        let dir = tempdir().expect("tempdir");
        let plan = write_plan(dir.path(), PLAN_TOML);
        let graph = plan_graph(&plan, &ResumeOptions::default());
        let output = |verdict| verdict_output("done", Some(verdict));
        let mut first = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        first
            .take_recorder()
            .record("p", "T1", 0, output(TaskGateVerdict::Passed))
            .expect("record T1");
        first.finish(false).expect("finish");
        drop(first);

        let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume");
        let mut recorder = resumed.take_recorder();
        recorder
            .record("p", "T1", 0, output(TaskGateVerdict::Passed))
            .expect("record T1 again");
        recorder
            .record("p", "T2", 0, output(TaskGateVerdict::ForcedAccept))
            .expect("record T2");
        drop(recorder);
        let inspection = inspect_canonical_checkpoint(dir.path(), "p")
            .expect("inspect")
            .expect("a checkpoint");
        assert_eq!(inspection.passed_tasks(), 1);
    }

    #[test]
    fn preview_refuses_an_edited_plan_unless_forced() {
        let dir = tempdir().expect("tempdir");
        let plan = write_plan(dir.path(), PLAN_TOML);
        record_first_task(dir.path(), &plan_graph(&plan, &ResumeOptions::default()));
        let edited = write_plan(dir.path(), &PLAN_TOML.replace("Second", "Edited"));

        let preview = preview_plan_resume(dir.path(), &edited, 1, &ResumeOptions::default())
            .expect("preview");
        assert_eq!(preview.fingerprint_match, Some(FingerprintMatch::Mismatch));
        assert_eq!(preview.action, ResumeAction::Refuse);
        assert!(
            preview
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("graph has changed"))
        );
        // It says why without the flags, and names the task its run passed,
        // which a run that starts over runs again (bug-b7f6a8).
        assert_eq!(
            preview.cause.as_deref(),
            Some("the converted plan graph has changed")
        );
        assert_eq!(preview.recorded_tasks, ["T1"]);
        assert!(preview.restored_tasks.is_empty());
        let forced = ResumeOptions {
            force_resume: true,
            ..ResumeOptions::default()
        };
        let preview = preview_plan_resume(dir.path(), &edited, 1, &forced).expect("preview");
        assert_eq!(preview.action, ResumeAction::Archive);
        assert_eq!(preview.tasks_to_run, ["T1", "T2"]);

        let error = prepare_graph_checkpoint(
            dir.path(),
            None,
            "p",
            1,
            &plan_graph(&edited, &ResumeOptions::default()),
            false,
            false,
        )
        .expect_err("an edited plan must not resume");
        assert!(error.to_string().contains("graph has changed"));
    }

    /// gap-7147bb: `--max-tasks` caps a run's concurrency without changing
    /// its checkpoint identity, so a run started with one value resumes with
    /// another, or with none.
    #[test]
    fn resume_accepts_a_different_max_tasks() {
        let dir = tempdir().expect("tempdir");
        let plan = write_plan(dir.path(), PLAN_TOML);
        let with = |max_tasks| ResumeOptions {
            max_tasks,
            ..ResumeOptions::default()
        };
        record_first_task(dir.path(), &plan_graph(&plan, &with(2)));

        for max_tasks in [0, 5] {
            let preview =
                preview_plan_resume(dir.path(), &plan, 1, &with(max_tasks)).expect("preview");
            assert_eq!(preview.fingerprint_match, Some(FingerprintMatch::New));
            assert_eq!(
                preview.action,
                ResumeAction::Resume,
                "--max-tasks {max_tasks}"
            );
            assert_eq!(preview.restored_tasks, ["T1"]);
        }
        let resumed = prepare_graph_checkpoint(
            dir.path(),
            None,
            "p",
            1,
            &plan_graph(&plan, &with(5)),
            false,
            false,
        )
        .expect("resume with another --max-tasks");
        assert_eq!(resumed.replayed_entries(), 1);
    }

    /// gap-be7368: a run and the resume preview convert a plan with one
    /// mapping ([`plan_task_infos`], [`convert_plan`]). Only their retry
    /// budgets differ, and those are not part of the plan's identity.
    #[test]
    fn retry_budgets_leave_the_preview_identity_unchanged() {
        let dir = tempdir().expect("tempdir");
        let plan = write_plan(dir.path(), PLAN_TOML);
        let identity = |budget: u32| {
            let graph =
                convert_plan(&plan, &plan_task_infos(&plan, |_| budget)).expect("convert plan");
            GraphIdentity::of(dir.path(), &graph)
                .expect("identity")
                .current
        };
        assert_eq!(identity(0), identity(4));
    }

    #[test]
    fn fresh_checkpoint_then_resume_roundtrips_run_identity() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        let run_id = fresh.run_id().to_string();
        fresh
            .take_recorder()
            .record("p", "task-1", 0, Vec::new())
            .expect("record");
        fresh.finish(false).expect("finish");

        let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume checkpoint");
        assert_eq!(resumed.run_id(), run_id);
        assert_eq!(resumed.replayed_entries(), 1);
    }

    #[test]
    fn actual_provider_cost_roundtrips_across_resume() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        let ledger = fresh.take_cost_ledger();
        ledger
            .persist(375_000, 0, Vec::new())
            .expect("persist cost");
        fresh.finish(false).expect("finish");

        let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume checkpoint");

        assert_eq!(resumed.take_cost_ledger().spent_micro_usd(), 375_000);
    }

    /// backlog 2118: the plan ceiling the operator raised during a run is
    /// committed with the spend, and a resume restores it.
    #[test]
    fn raised_plan_ceiling_roundtrips_across_resume() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        let mut ledger = fresh.take_cost_ledger();
        assert_eq!(ledger.raised_ceiling_micro_usd(), None);
        ledger
            .persist_raised_ceiling(200_000, 150_000, 0, Vec::new())
            .expect("persist the raise");
        ledger
            .persist(175_000, 0, Vec::new())
            .expect("persist cost");
        fresh.finish(false).expect("finish");

        let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume checkpoint");
        let ledger = resumed.take_cost_ledger();
        assert_eq!(ledger.spent_micro_usd(), 175_000);
        assert_eq!(ledger.raised_ceiling_micro_usd(), Some(200_000));
    }

    /// A checkpoint from before generations (v3) holds its cost in its
    /// ledger alone: a ledger that does not parse fails the resume closed.
    #[test]
    fn corrupt_cost_ledger_is_rejected_without_force() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        let paths = checkpoint.paths().clone();
        drop(checkpoint);
        write_as_schema(&paths, PRE_GENERATION_SCHEMA_VERSION);
        std::fs::write(&paths.costs, b"not-json").expect("corrupt cost ledger");

        let error = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .err()
            .expect("corrupt cost ledger must fail closed");

        assert!(error.to_string().contains("parse Graph cost ledger"));
    }

    /// A v3 checkpoint's ledger must belong to it: one for another run fails
    /// the resume closed.
    #[test]
    fn mismatched_cost_ledger_identity_is_rejected_without_force() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        let paths = checkpoint.paths().clone();
        drop(checkpoint);
        write_as_schema(&paths, PRE_GENERATION_SCHEMA_VERSION);
        let costs = paths.costs;
        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&costs).expect("read cost ledger"))
                .expect("parse cost ledger");
        value["run_id"] = serde_json::Value::String("wrong-run".to_string());
        std::fs::write(
            &costs,
            serde_json::to_vec_pretty(&value).expect("serialize mismatch"),
        )
        .expect("write mismatched ledger");

        let error = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .err()
            .expect("mismatched cost ledger must fail closed");

        assert!(error.to_string().contains("validate Graph cost ledger"));
    }

    /// find-b6a2af: the committed generation is a v5 checkpoint's only cost
    /// store. It writes no cost ledger, and a `costs.json` beside it, gone or
    /// garbled, changes nothing: the resume keeps the spend, the holds of the
    /// attempt left in flight and the raised ceiling. A missing ledger used
    /// to refuse the resume, and `--force-resume` then started over.
    #[test]
    fn a_v5_checkpoint_resumes_without_its_cost_ledger() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        let paths = fresh.paths().clone();
        let mut ledger = fresh.take_cost_ledger();
        ledger
            .persist_raised_ceiling(200_000, 150_000, 0, Vec::new())
            .expect("persist the raise");
        let hold = CommittedHold {
            attempt_key: Some("task-1:1".to_string()),
            spent_micro_usd: 20_000,
            ..CommittedHold::default()
        };
        ledger
            .persist(175_000, 50_000, vec![hold.clone()])
            .expect("persist the hold");
        // The process stops with the attempt in flight.
        drop(fresh);
        assert!(!paths.costs.exists(), "a v5 checkpoint wrote a cost ledger");
        std::fs::write(&paths.costs, b"not-json").expect("a garbled stray ledger");

        let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("a v5 checkpoint resumes whatever costs.json holds");

        let settled = resumed
            .settled_holds()
            .expect("the hold is settled")
            .clone();
        assert_eq!(settled.holds, [hold]);
        assert_eq!(settled.spent_before_micro_usd, 175_000);
        let ledger = resumed.take_cost_ledger();
        assert_eq!(ledger.spent_micro_usd(), 195_000);
        assert_eq!(ledger.raised_ceiling_micro_usd(), Some(200_000));
        let committed = read_manifest(&paths.manifest)
            .expect("manifest")
            .committed
            .expect("committed");
        assert_eq!(committed.raised_ceiling_micro_usd, Some(200_000));
        assert_eq!(committed.spent_micro_usd, 195_000);
    }

    /// find-b6a2af: a v4 checkpoint, written by an older roko, kept the
    /// raised ceiling in its cost ledger alone. Its resume keeps it, and
    /// commits it in the manifest, so the next resume keeps it without the
    /// ledger; a v4 checkpoint whose ledger is gone resumes too, at its
    /// committed spend and its configured ceiling.
    #[test]
    fn a_v4_checkpoint_keeps_the_raised_ceiling_its_ledger_held() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        let paths = fresh.paths().clone();
        fresh
            .take_cost_ledger()
            .persist_raised_ceiling(200_000, 150_000, 0, Vec::new())
            .expect("persist the raise");
        fresh.finish(false).expect("finish");
        write_as_schema(&paths, LEDGER_SCHEMA_VERSION);
        let v4 = read_manifest(&paths.manifest).expect("v4 manifest");
        assert_eq!(v4.schema_version, LEDGER_SCHEMA_VERSION);
        assert_eq!(
            v4.committed.expect("committed").raised_ceiling_micro_usd,
            None
        );

        let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume a v4 checkpoint");
        let ledger = resumed.take_cost_ledger();
        assert_eq!(ledger.spent_micro_usd(), 150_000);
        assert_eq!(ledger.raised_ceiling_micro_usd(), Some(200_000));
        resumed.finish(false).expect("finish");
        let v5 = read_manifest(&paths.manifest).expect("v5 manifest");
        assert_eq!(v5.schema_version, CHECKPOINT_SCHEMA_VERSION);
        assert_eq!(v5.cost_ledger, "");
        assert_eq!(
            v5.committed.expect("committed").raised_ceiling_micro_usd,
            Some(200_000)
        );
        std::fs::remove_file(&paths.costs).expect("remove the v4 ledger");
        let mut again = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume without the ledger");
        assert_eq!(
            again.take_cost_ledger().raised_ceiling_micro_usd(),
            Some(200_000)
        );
        again.finish(false).expect("finish");

        // A v4 checkpoint whose ledger is gone keeps what its generation
        // committed.
        write_as_schema(&paths, LEDGER_SCHEMA_VERSION);
        std::fs::remove_file(&paths.costs).expect("remove the v4 ledger");
        let mut bare = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("a v4 checkpoint without its ledger resumes");
        let ledger = bare.take_cost_ledger();
        assert_eq!(ledger.spent_micro_usd(), 150_000);
        assert_eq!(ledger.raised_ceiling_micro_usd(), None);
    }

    /// bug-b7f6a8: a ledger written before holds were kept names no attempt
    /// for its reservation. A resume releases it, keeps the spend, and says
    /// the dead attempt's spend is unknown, instead of refusing.
    #[test]
    fn a_reservation_without_holds_is_released_on_resume() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");
        checkpoint
            .take_cost_ledger()
            .persist(100_000, 250_000, Vec::new())
            .expect("persist unresolved reservation");
        drop(checkpoint);

        let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("a reservation left by a stopped process resumes");

        let settled = resumed
            .settled_holds()
            .expect("the reservation is settled")
            .clone();
        assert!(settled.spend_unknown);
        assert_eq!(settled.released_micro_usd, 250_000);
        assert_eq!(settled.charged_micro_usd, 0);
        assert_eq!(resumed.take_cost_ledger().spent_micro_usd(), 100_000);
        let committed = read_manifest(&resumed.paths().manifest)
            .expect("manifest")
            .committed
            .expect("committed");
        assert_eq!(
            (committed.spent_micro_usd, committed.reserved_micro_usd),
            (100_000, 0)
        );
    }

    /// bug-b7f6a8: a process that stops while an attempt is in flight leaves
    /// the attempt's hold committed: what its finished calls cost and the
    /// call it had in flight. A resume charges both, the call at its
    /// estimate, releases the reservation, and settles the attempt
    /// `abandoned` in the run's records; a second resume charges nothing more.
    #[test]
    fn resume_settles_a_dead_attempts_budget_hold() {
        use roko_learn::telemetry::{
            AttemptIdentity, AttemptKey, AttemptTally, TelemetryWriter, TelemetryWriterConfig,
        };

        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");
        let run_id = checkpoint.run_id().to_string();
        let identity = AttemptIdentity::new(&AttemptKey::new(run_id.as_str(), "p", "task-1", 1));
        let run_dir = RokoLayout::for_project(dir.path()).run_dir(&run_id);
        let writer = TelemetryWriter::spawn(&run_dir, TelemetryWriterConfig::default())
            .expect("spawn writer");
        assert!(writer.submit(AttemptOpenRecord::new(identity.clone(), 1_000)));
        assert_eq!(writer.close().written, 1);
        // The attempt finished two calls ($0.08) and had a third in flight,
        // expected at $0.041, under a $0.25 hold; the plan had spent $0.10.
        let hold = CommittedHold {
            attempt_key: Some(identity.attempt_key.clone()),
            spent_micro_usd: 80_000,
            booked_micro_usd: 0,
            in_flight: true,
            in_flight_micro_usd: 41_000,
            unpriced: false,
        };
        checkpoint
            .take_cost_ledger()
            .persist(100_000, 250_000, vec![hold.clone()])
            .expect("persist the hold");
        // The process stops: nothing settles the hold.
        drop(checkpoint);
        // A preview says what a resume carries, and settles nothing.
        let preview = preview_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("preview");
        assert_eq!(preview.action, ResumeAction::Resume);
        assert_eq!(preview.spent_micro_usd, Some(221_000));

        let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("an attempt left in flight resumes");

        let settled = resumed
            .settled_holds()
            .expect("the hold is settled")
            .clone();
        assert!(!settled.spend_unknown);
        assert_eq!(settled.spent_before_micro_usd, 100_000);
        assert_eq!(settled.released_micro_usd, 250_000);
        assert_eq!(settled.charged_micro_usd, 121_000);
        assert_eq!(settled.holds, [hold]);
        let committed = read_manifest(&resumed.paths().manifest)
            .expect("manifest")
            .committed
            .expect("committed");
        assert_eq!(
            (committed.spent_micro_usd, committed.reserved_micro_usd),
            (221_000, 0)
        );
        assert!(committed.holds.is_empty());
        let recorded: InterruptedAttempts = serde_json::from_value(
            resumed
                .extension(INTERRUPTED_ATTEMPT_EXTENSION)
                .expect("the interrupted attempt is recorded")
                .value
                .clone(),
        )
        .expect("attempts");
        let [attempt] = recorded.attempts.as_slice() else {
            panic!("one interrupted attempt: {recorded:?}");
        };
        assert_eq!(
            (attempt.spent_micro_usd, attempt.estimated_micro_usd),
            (Some(80_000), Some(41_000))
        );
        assert_eq!(resumed.take_cost_ledger().spent_micro_usd(), 221_000);
        // The attempt is settled `abandoned`, charged its spend and the
        // estimate, and still counts as abandoned.
        let records = RunRecords::load(&run_dir).expect("records");
        let [verdict] = records.verdicts.as_slice() else {
            panic!("one verdict: {:?}", records.verdicts);
        };
        let verdict = &verdict.record;
        assert_eq!(verdict.outcome, AttemptOutcome::Abandoned);
        assert_eq!(verdict.identity.attempt_key, identity.attempt_key);
        let usd = |value: Option<f64>| value.map(|usd| (usd * 1_000_000.0).round() as u64);
        assert_eq!(usd(verdict.cost.billed_usd), Some(121_000));
        assert_eq!(usd(verdict.cost.estimated_usd), Some(41_000));
        assert_eq!(verdict.cost.source, CostSource::Estimated);
        let tally = AttemptTally::read(&run_dir).expect("tally");
        assert_eq!((tally.opened, tally.settled, tally.abandoned), (1, 0, 1));
        // The daily cost log counts it.
        let costs_log = dir.path().join(".roko/learn/costs.jsonl");
        let cost_rows = || -> Vec<serde_json::Value> {
            std::fs::read_to_string(&costs_log)
                .expect("costs log")
                .lines()
                .map(|line| serde_json::from_str(line).expect("cost row"))
                .collect()
        };
        let rows = cost_rows();
        let [row] = rows.as_slice() else {
            panic!("one cost row: {rows:?}");
        };
        assert_eq!(row["attempt_key"], identity.attempt_key.as_str());
        assert_eq!(row["outcome"], "abandoned");
        assert_eq!(row["cost_source"], "estimated");
        assert_eq!(usd(row["cost_usd"].as_f64()), Some(121_000));
        resumed.finish(false).expect("finish");

        // A second resume finds nothing held: it charges nothing more and
        // writes no second verdict.
        let resumed_again =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("second resume");
        assert!(resumed_again.settled_holds().is_none());
        assert!(
            resumed_again
                .extension(INTERRUPTED_ATTEMPT_EXTENSION)
                .is_none()
        );
        assert_eq!(
            RunRecords::load(&run_dir).expect("records").verdicts.len(),
            1
        );
        assert_eq!(cost_rows().len(), 1);
    }

    #[test]
    fn graph_drift_is_rejected_without_force() {
        let dir = tempdir().expect("tempdir");
        let graph_v1 = graph("p", 1);
        let checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph_v1, false, false)
                .expect("fresh checkpoint");
        drop(checkpoint);

        let error =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph("p", 2), false, false)
                .err()
                .expect("drift must fail");
        assert!(error.to_string().contains("graph has changed"));
    }

    #[test]
    fn force_resume_archives_drifted_state_and_starts_new_run() {
        let dir = tempdir().expect("tempdir");
        let graph_v1 = graph("p", 1);
        let old = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph_v1, false, false)
            .expect("fresh checkpoint");
        let old_run = old.run_id().to_string();
        drop(old);

        let replacement =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph("p", 2), false, true)
                .expect("replacement checkpoint");
        assert_ne!(replacement.run_id(), old_run);
        assert_eq!(replacement.replayed_entries(), 0);
    }

    #[test]
    fn explicit_manifest_is_rejected_for_multiple_plans() {
        let dir = tempdir().expect("tempdir");
        let error =
            resolve_checkpoint_paths(dir.path(), Some(Path::new("checkpoint.json")), "p", 2)
                .expect_err("ambiguous file must fail");
        assert!(error.to_string().contains("only resume one plan"));
    }

    #[test]
    fn bare_resume_plan_default_maps_to_canonical_root_for_multi_plan_runs() {
        let dir = tempdir().expect("tempdir");
        let canonical = dir.path().join(".roko/state/graph/p/checkpoint.json");
        // The clap `default_missing_value`, relative and as `roko resume`
        // passes it (absolute).
        for requested in [
            PathBuf::from(".roko/state/graph"),
            dir.path().join(".roko/state/graph"),
        ] {
            for plan_count in [1, 8] {
                let paths = resolve_checkpoint_paths(dir.path(), Some(&requested), "p", plan_count)
                    .unwrap_or_else(|error| {
                        panic!("{} with {plan_count} plans: {error}", requested.display())
                    });
                assert_eq!(paths.manifest, canonical, "{}", requested.display());
            }
        }
    }

    #[test]
    fn checkpoint_records_interrupted_status() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");
        assert_eq!(checkpoint.status(), GraphCheckpointStatus::Running);
        checkpoint
            .finish_with_status(GraphCheckpointStatus::Interrupted)
            .expect("finish");
        let manifest: serde_json::Value = serde_json::from_slice(
            &std::fs::read(&checkpoint.paths().manifest).expect("read manifest"),
        )
        .expect("parse manifest");
        assert_eq!(manifest["status"], "interrupted");

        // An interrupted checkpoint stays resumable.
        let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume interrupted checkpoint");
        assert_eq!(resumed.run_id(), checkpoint.run_id());
        assert_eq!(resumed.status(), GraphCheckpointStatus::Running);
    }

    /// Mark the open checkpoint `manifest` interrupted by `by`, as a forced
    /// exit marks every open checkpoint; whether it was marked.
    fn mark_interrupted(manifest: &Path, by: &'static str) -> bool {
        let marked = mark_open_checkpoints_interrupted_where(by, Duration::from_secs(5), |open| {
            open == manifest
        });
        marked == 1
    }

    /// bug-4641e3: a forced exit marks a checkpoint that still reads
    /// `running` as `interrupted`, and leaves one its run finalized alone.
    #[test]
    fn a_running_checkpoint_is_marked_interrupted_and_a_finished_one_kept() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");
        let manifest = checkpoint.paths().manifest.clone();
        let by = "SIGHUP";

        assert!(mark_interrupted(&manifest, by));
        assert_eq!(
            canonical_checkpoint_status(dir.path(), "p"),
            Some(GraphCheckpointStatus::Interrupted)
        );
        assert_eq!(
            canonical_stop_cause(dir.path(), "p").as_deref(),
            Some("SIGHUP")
        );
        assert!(!mark_interrupted(&manifest, by), "marked again");

        checkpoint
            .finish_with_status(GraphCheckpointStatus::Failed)
            .expect("finish");
        assert!(!mark_interrupted(&manifest, by), "marked when finished");
        assert_eq!(
            canonical_checkpoint_status(dir.path(), "p"),
            Some(GraphCheckpointStatus::Failed)
        );
    }

    /// gap-fab2cc: an interrupted run's checkpoint names the stop request
    /// that ended it, and a later run that nothing stopped clears the record.
    #[test]
    fn checkpoint_records_the_stop_cause() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");
        checkpoint
            .record_stop_cause(Some("deadline"))
            .expect("record the stop");
        checkpoint
            .finish_with_status(GraphCheckpointStatus::Interrupted)
            .expect("finish");
        assert_eq!(
            canonical_stop_cause(dir.path(), "p").as_deref(),
            Some("deadline")
        );

        checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume the interrupted checkpoint");
        checkpoint.record_stop_cause(None).expect("record no stop");
        checkpoint
            .finish_with_status(GraphCheckpointStatus::Succeeded)
            .expect("finish");
        assert_eq!(canonical_stop_cause(dir.path(), "p"), None);
    }

    // ─── v3 extension and receipt tests ──────────────────────────────────

    #[test]
    fn fresh_checkpoint_has_v3_schema_and_empty_extensions() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        assert!(checkpoint.extensions().is_empty());
        assert!(checkpoint.receipts().is_empty());
    }

    #[test]
    fn extension_registration_roundtrip() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");

        let ext = CheckpointExtension {
            namespace: "roko.workspace.attempt".into(),
            schema_version: 1,
            required: false,
            fingerprint: "abc123".into(),
            value: serde_json::json!({"lease_id": "lease-1"}),
        };
        checkpoint.register_extension(ext).expect("register");

        let retrieved = checkpoint
            .extension(WORKSPACE_ATTEMPT_EXTENSION)
            .expect("extension exists");
        assert_eq!(retrieved.fingerprint, "abc123");
        assert!(!retrieved.required);
    }

    #[test]
    fn duplicate_extension_same_fingerprint_is_idempotent() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");

        let ext = CheckpointExtension {
            namespace: "roko.test".into(),
            schema_version: 1,
            required: false,
            fingerprint: "same".into(),
            value: serde_json::json!({}),
        };
        checkpoint.register_extension(ext.clone()).expect("first");
        checkpoint
            .register_extension(ext)
            .expect("idempotent second");
        assert_eq!(checkpoint.extensions().len(), 1);
    }

    #[test]
    fn duplicate_extension_different_fingerprint_fails() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");

        let ext1 = CheckpointExtension {
            namespace: "roko.test".into(),
            schema_version: 1,
            required: false,
            fingerprint: "fp-a".into(),
            value: serde_json::json!({}),
        };
        let ext2 = CheckpointExtension {
            namespace: "roko.test".into(),
            schema_version: 1,
            required: false,
            fingerprint: "fp-b".into(),
            value: serde_json::json!({}),
        };
        checkpoint.register_extension(ext1).expect("first");
        let err = checkpoint
            .register_extension(ext2)
            .expect_err("different fingerprint must fail");
        assert!(err.to_string().contains("different fingerprint"));
    }

    #[test]
    fn receipt_lifecycle_prepared_committed_settled() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");

        // Prepare
        let entry = checkpoint
            .prepare_receipt("r1".into(), "test-owner".into(), "corr-1".into())
            .expect("prepare");
        assert_eq!(entry.state, ReceiptState::Prepared);

        // Commit
        let entry = checkpoint
            .commit_receipt("r1", Some("commit-abc".into()))
            .expect("commit");
        assert_eq!(entry.state, ReceiptState::Committed);
        assert_eq!(entry.evidence_ref.as_deref(), Some("commit-abc"));

        // Settle
        let entry = checkpoint.settle_receipt("r1").expect("settle");
        assert_eq!(entry.state, ReceiptState::Settled);
    }

    #[test]
    fn receipt_idempotent_same_state_transitions() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");

        checkpoint
            .prepare_receipt("r1".into(), "owner".into(), "corr".into())
            .expect("prepare");
        // Repeat prepare is idempotent.
        let entry = checkpoint
            .prepare_receipt("r1".into(), "owner".into(), "corr".into())
            .expect("idempotent prepare");
        assert_eq!(entry.state, ReceiptState::Prepared);

        checkpoint.commit_receipt("r1", None).expect("commit");
        // Repeat commit is idempotent.
        let entry = checkpoint
            .commit_receipt("r1", None)
            .expect("idempotent commit");
        assert_eq!(entry.state, ReceiptState::Committed);

        checkpoint.settle_receipt("r1").expect("settle");
        // Repeat settle is idempotent.
        let entry = checkpoint.settle_receipt("r1").expect("idempotent settle");
        assert_eq!(entry.state, ReceiptState::Settled);
    }

    #[test]
    fn receipt_skip_commit_fails() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");

        checkpoint
            .prepare_receipt("r1".into(), "owner".into(), "corr".into())
            .expect("prepare");

        // Try to settle without committing first -- must fail.
        let err = checkpoint
            .settle_receipt("r1")
            .expect_err("skip commit must fail");
        assert!(err.to_string().contains("must commit first"));
    }

    #[test]
    fn receipt_commit_already_settled_is_noop() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");

        checkpoint
            .prepare_receipt("r1".into(), "owner".into(), "corr".into())
            .expect("prepare");
        checkpoint
            .commit_receipt("r1", Some("ev".into()))
            .expect("commit");
        checkpoint.settle_receipt("r1").expect("settle");

        // Commit after settle is a no-op (already past Committed).
        let entry = checkpoint
            .commit_receipt("r1", None)
            .expect("commit after settle is noop");
        assert_eq!(entry.state, ReceiptState::Settled);
    }

    #[test]
    fn receipt_nonexistent_key_fails() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");

        assert!(checkpoint.commit_receipt("nope", None).is_err());
        assert!(checkpoint.settle_receipt("nope").is_err());
    }

    #[test]
    fn record_receipt_error_preserves_state() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");

        checkpoint
            .prepare_receipt("r1".into(), "owner".into(), "corr".into())
            .expect("prepare");
        checkpoint
            .record_receipt_error("r1", "timeout")
            .expect("record error");

        let entry = checkpoint.receipt("r1").expect("receipt exists");
        assert_eq!(entry.state, ReceiptState::Prepared);
        assert_eq!(entry.last_error.as_deref(), Some("timeout"));
    }

    #[test]
    fn v2_manifest_migrates_to_v3_on_resume() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);

        // Create a fresh v3 checkpoint, then manually rewrite the manifest as v2.
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");
        checkpoint
            .take_recorder()
            .record("p", "task-1", 0, Vec::new())
            .expect("record");
        let manifest_path = checkpoint.paths().manifest.clone();
        checkpoint.finish(false).expect("finish");
        write_as_schema(checkpoint.paths(), 2);

        // Read, downgrade to v2 (remove extensions/receipts), and rewrite.
        let bytes = std::fs::read(&manifest_path).expect("read manifest");
        let mut value: serde_json::Value = serde_json::from_slice(&bytes).expect("parse manifest");
        value["schema_version"] = serde_json::json!(2);
        value.as_object_mut().unwrap().remove("extensions");
        value.as_object_mut().unwrap().remove("receipts");
        std::fs::write(
            &manifest_path,
            serde_json::to_vec_pretty(&value).expect("serialize v2"),
        )
        .expect("write v2 manifest");

        // Resume should succeed with in-memory migration to v3.
        let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume v2 manifest");
        assert_eq!(resumed.replayed_entries(), 1);
        assert!(resumed.extensions().is_empty());
        assert!(resumed.receipts().is_empty());
    }

    #[test]
    fn unsupported_schema_version_fails_closed() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);

        let checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        let manifest_path = checkpoint.paths().manifest.clone();
        drop(checkpoint);

        // Rewrite as v99 (unsupported).
        let bytes = std::fs::read(&manifest_path).expect("read manifest");
        let mut value: serde_json::Value = serde_json::from_slice(&bytes).expect("parse manifest");
        value["schema_version"] = serde_json::json!(99);
        std::fs::write(
            &manifest_path,
            serde_json::to_vec_pretty(&value).expect("serialize v99"),
        )
        .expect("write v99 manifest");

        let err = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect_err("unsupported version must fail");
        assert!(err.to_string().contains("unsupported"));
    }

    #[test]
    fn v1_schema_version_fails_closed() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);

        let checkpoint = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        let manifest_path = checkpoint.paths().manifest.clone();
        drop(checkpoint);

        // Rewrite as v1 (below minimum).
        let bytes = std::fs::read(&manifest_path).expect("read manifest");
        let mut value: serde_json::Value = serde_json::from_slice(&bytes).expect("parse manifest");
        value["schema_version"] = serde_json::json!(1);
        std::fs::write(
            &manifest_path,
            serde_json::to_vec_pretty(&value).expect("serialize v1"),
        )
        .expect("write v1 manifest");

        let err = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect_err("v1 schema must fail closed");
        assert!(err.to_string().contains("unsupported"));
    }

    #[test]
    fn extensions_persist_across_checkpoint_roundtrip() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);

        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");
        checkpoint
            .register_extension(CheckpointExtension {
                namespace: "roko.workspace.attempt".into(),
                schema_version: 1,
                required: false,
                fingerprint: "ws-fp".into(),
                value: serde_json::json!({"lease_id": "lease-42"}),
            })
            .expect("register extension");
        checkpoint
            .prepare_receipt("r1".into(), "test".into(), "corr".into())
            .expect("prepare receipt");
        checkpoint
            .commit_receipt("r1", Some("evidence-1".into()))
            .expect("commit receipt");
        checkpoint
            .take_recorder()
            .record("p", "task-1", 0, Vec::new())
            .expect("record");
        checkpoint.persist_manifest().expect("persist");
        checkpoint.finish(false).expect("finish");

        // Resume and verify extensions and receipts survived.
        let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume checkpoint");
        let ext = resumed
            .extension(WORKSPACE_ATTEMPT_EXTENSION)
            .expect("extension survived resume");
        assert_eq!(ext.fingerprint, "ws-fp");

        let receipt = resumed.receipt("r1").expect("receipt survived resume");
        assert_eq!(receipt.state, ReceiptState::Committed);
        assert_eq!(receipt.evidence_ref.as_deref(), Some("evidence-1"));
    }

    #[test]
    fn resume_records_the_attempts_a_stop_cut_off() {
        use roko_learn::telemetry::{
            AttemptIdentity, AttemptKey, AttemptVerdictRecord, TelemetryWriter,
            TelemetryWriterConfig,
        };

        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        // task-1 recorded its output, but the process stopped before its
        // verdict line was written.
        fresh
            .take_recorder()
            .record("p", "task-1", 0, Vec::new())
            .expect("record");
        fresh.finish(false).expect("finish");
        let run_id = fresh.run_id().to_string();
        let identity = |plan: &str, task: &str, attempt: u32| {
            AttemptIdentity::new(&AttemptKey::new(run_id.as_str(), plan, task, attempt))
        };
        let open = |plan: &str, task: &str, attempt: u32| {
            AttemptOpenRecord::new(identity(plan, task, attempt), 1_000 * i64::from(attempt))
        };
        let settle = |task: &str, attempt: u32, outcome: AttemptOutcome| {
            AttemptVerdictRecord::settle(identity("p", task, attempt), outcome, true)
        };
        let run_dir = RokoLayout::for_project(dir.path()).run_dir(&run_id);
        let writer = TelemetryWriter::spawn(&run_dir, TelemetryWriterConfig::default())
            .expect("spawn writer");
        for (plan, task, attempt) in [
            ("p", "task-1", 1),
            ("p", "task-2", 1),
            ("p", "task-2", 2),
            ("p", "task-3", 1),
            ("p", "task-4", 1),
            ("q", "task-5", 1),
        ] {
            assert!(writer.submit(open(plan, task, attempt)));
        }
        assert!(writer.submit(settle("task-2", 1, AttemptOutcome::GateFailed)));
        assert!(writer.submit(settle("task-3", 1, AttemptOutcome::Cancelled)));
        assert!(writer.submit(settle("task-4", 1, AttemptOutcome::GateFailed)));
        assert_eq!(writer.close().written, 9);

        // task-2's second attempt never settled, and the run cancelled
        // task-3's; task-4's attempt failed, and task-5 is another plan's.
        let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume checkpoint");
        let value = resumed
            .extension(INTERRUPTED_ATTEMPT_EXTENSION)
            .expect("the interrupted attempts are recorded")
            .value
            .clone();
        let recorded: InterruptedAttempts = serde_json::from_value(value).expect("attempts");
        let expected = |task: &str, attempt: u32, cancelled: bool| InterruptedAttempt {
            task_id: task.to_string(),
            attempt_key: identity("p", task, attempt).attempt_key,
            started_at_ms: Some(1_000 * i64::from(attempt)),
            cancelled,
            spent_micro_usd: None,
            estimated_micro_usd: None,
            refused_micro_usd: None,
        };
        assert_eq!(
            recorded.attempts,
            [expected("task-2", 2, false), expected("task-3", 1, true)]
        );
        let persisted = read_manifest(&resumed.paths().manifest).expect("manifest");
        assert!(
            persisted
                .extensions
                .contains_key(INTERRUPTED_ATTEMPT_EXTENSION)
        );
        // The attempt the stop cut off is settled `abandoned`, with no cost:
        // this ledger held no hold for it (bug-b7f6a8). The cancelled one
        // kept its own verdict.
        let records = RunRecords::load(&run_dir).expect("records");
        let abandoned: Vec<&str> = records
            .verdicts
            .iter()
            .filter(|verdict| verdict.record.outcome == AttemptOutcome::Abandoned)
            .map(|verdict| verdict.record.identity.attempt_key.as_str())
            .collect();
        assert_eq!(abandoned, [identity("p", "task-2", 2).attempt_key]);
        assert_eq!(
            records
                .verdicts
                .last()
                .expect("verdict")
                .record
                .cost
                .billed_usd,
            None
        );

        // Once every task's latest attempt has settled, the next resume drops
        // the record.
        resumed.finish(false).expect("finish");
        let writer = TelemetryWriter::spawn(&run_dir, TelemetryWriterConfig::default())
            .expect("spawn writer");
        assert!(writer.submit(open("p", "task-3", 2)));
        assert!(writer.submit(settle("task-3", 2, AttemptOutcome::GateFailed)));
        assert_eq!(writer.close().written, 2);
        let resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("second resume");
        assert!(resumed.extension(INTERRUPTED_ATTEMPT_EXTENSION).is_none());
    }

    #[test]
    fn resume_sets_aside_a_torn_activity_record() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        fresh
            .take_recorder()
            .record("p", "task-1", 0, Vec::new())
            .expect("record");
        fresh.finish(false).expect("finish");
        let run_id = fresh.run_id().to_string();
        let activities = fresh.paths().activities.clone();
        let committed = std::fs::read(&activities).expect("committed log");
        // The process died while it appended a record, in the middle of a
        // multi-byte character.
        let torn: &[u8] = b"{\"graph_id\":\"p\",\"node_id\":\"task-2\",\"text\":\"\xe2\x82";
        let mut log = std::fs::OpenOptions::new()
            .append(true)
            .open(&activities)
            .expect("open log");
        std::io::Write::write_all(&mut log, torn).expect("tear the log");
        drop(log);

        // The preview changes no file, and expects what the resume does.
        let preview = preview_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("preview");
        assert_eq!(preview.action, ResumeAction::Resume);
        assert_eq!(preview.restored_tasks, ["task-1"]);

        let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("a torn record does not block resume");
        assert_eq!(resumed.replayed_entries(), 1);
        assert_eq!(std::fs::read(&activities).expect("log"), committed);
        let set_aside: Vec<Vec<u8>> = std::fs::read_dir(activities.parent().expect("dir"))
            .expect("checkpoint dir")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| path.to_string_lossy().contains(".uncommitted."))
            .map(|path| std::fs::read(path).expect("set-aside bytes"))
            .collect();
        assert_eq!(set_aside, [torn.to_vec()]);

        // The resumed run appends after the last complete record.
        resumed
            .take_recorder()
            .record("p", "task-2", 0, Vec::new())
            .expect("record");
        let replayer = ActivityReplayer::load_scoped(&activities, "p", &run_id).expect("log");
        assert_eq!(replayer.entry_count(), 2);
    }

    /// Contents of the files a resume set aside from `path`
    /// (`<name>.uncommitted.<unix ms>`), in byte order.
    fn set_aside_from(path: &Path) -> Vec<Vec<u8>> {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("file name");
        let prefix = format!("{name}.uncommitted.");
        let mut found: Vec<Vec<u8>> = std::fs::read_dir(path.parent().expect("dir"))
            .expect("checkpoint dir")
            .map(|entry| entry.expect("entry").path())
            .filter(|candidate| {
                candidate
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(&prefix))
            })
            .map(|candidate| std::fs::read(candidate).expect("set-aside bytes"))
            .collect();
        found.sort();
        found
    }

    /// gap-dc1d16: a resume uses exactly the generation the manifest names.
    /// A record that reached the log after the last commit and a torn record
    /// are set aside, and the committed bytes of the log stay as they were;
    /// spend an older roko wrote to its cost ledger after the last commit is
    /// not taken.
    #[test]
    fn resume_selects_single_immutable_generation() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        let run_id = fresh.run_id().to_string();
        let paths = fresh.paths().clone();
        // Node A's record and the spend so far are committed.
        fresh
            .take_recorder()
            .record("p", "task-1", 0, Vec::new())
            .expect("record node A");
        fresh
            .take_cost_ledger()
            .persist(125_000, 0, Vec::new())
            .expect("persist the spend");
        let committed = std::fs::read(&paths.activities).expect("committed log");
        let generation = read_manifest(&paths.manifest).expect("manifest").generation;

        // Node B's record and more spend reach the files, but the process
        // dies before it commits them, while it appends another record.
        ActivityRecorder::create(&run_id, &paths.activities)
            .expect("recorder")
            .record("p", "task-2", 0, Vec::new())
            .expect("record node B");
        let torn: &[u8] = b"{\"graph_id\":\"p\",\"node_id\":\"task-3\"";
        let mut log = std::fs::OpenOptions::new()
            .append(true)
            .open(&paths.activities)
            .expect("open log");
        std::io::Write::write_all(&mut log, torn).expect("tear the log");
        drop(log);
        let written = std::fs::read(&paths.activities).expect("log");
        let uncommitted = written[committed.len()..].to_vec();
        // An older roko (v4) wrote more spend to its cost ledger, and died
        // before it committed it.
        write_as_schema(&paths, LEDGER_SCHEMA_VERSION);
        let mut ledger: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&paths.costs).expect("read")).expect("parse");
        ledger["spent_micro_usd"] = serde_json::json!(900_000);
        std::fs::write(&paths.costs, ledger.to_string()).expect("write the ledger");
        drop(fresh);

        let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume the committed generation");
        assert_eq!(resumed.replayed_entries(), 1);
        let replayer = resumed.take_replayer().expect("replayer");
        assert!(replayer.lookup("task-1", 0).is_some());
        assert!(replayer.lookup("task-2", 0).is_none());
        assert_eq!(resumed.take_cost_ledger().spent_micro_usd(), 125_000);
        assert_eq!(std::fs::read(&paths.activities).expect("log"), committed);
        assert_eq!(set_aside_from(&paths.activities), [uncommitted]);
        let manifest = read_manifest(&paths.manifest).expect("manifest");
        assert!(manifest.generation > generation);
        let stamp = manifest.committed.expect("the committed generation");
        assert_eq!(stamp.activity_bytes, committed.len() as u64);
        assert_eq!(
            stamp.activity_blake3,
            blake3::hash(&committed).to_hex().to_string()
        );
        assert_eq!(stamp.spent_micro_usd, 125_000);
    }

    /// gap-dc1d16: resuming the same checkpoint twice derives the same state,
    /// and neither resume rewrites the log: the record a resume refuses stays
    /// in it, and the second resume refuses it again.
    #[test]
    fn resuming_twice_derives_the_same_state() {
        let dir = tempdir().expect("tempdir");
        let graph = verify_graph("p");
        let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        let mut recorder = fresh.take_recorder();
        // task-1's verify steps never passed; task-2 has none to pass.
        recorder
            .record("p", "task-1", 0, verdict_output("BLOCK: not applied", None))
            .expect("record task-1");
        recorder
            .record(
                "p",
                "task-2",
                0,
                verdict_output("done", Some(TaskGateVerdict::Passed)),
            )
            .expect("record task-2");
        drop(recorder);
        fresh
            .take_cost_ledger()
            .persist(40_000, 0, Vec::new())
            .expect("persist the spend");
        fresh.finish(false).expect("finish");
        let log = std::fs::read(&fresh.paths().activities).expect("log");

        let derive = || {
            let mut resumed =
                prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                    .expect("resume");
            let replayer = resumed.take_replayer().expect("replayer");
            let restored = ["task-1", "task-2"].map(|node| replayer.lookup(node, 0).is_some());
            assert_eq!(
                std::fs::read(&resumed.paths().activities).expect("log"),
                log
            );
            (
                resumed.replayed_entries(),
                restored,
                resumed.invalidated_activities().to_vec(),
                resumed.gate_verdicts(),
                resumed.take_cost_ledger().spent_micro_usd(),
            )
        };
        let first = derive();
        assert_eq!(first.1, [false, true]);
        assert_eq!(first.2.len(), 1);
        assert_eq!(first.2[0].node_id, "task-1");
        assert_eq!(first.4, 40_000);
        assert_eq!(derive(), first);
    }

    /// gap-dc1d16: a checkpoint from before generations (schema v3) resumes
    /// as generation 0, with its log's complete records and its ledger's
    /// cost, and carries a generation from then on.
    #[test]
    fn a_v3_checkpoint_resumes_as_generation_zero() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        fresh
            .take_recorder()
            .record("p", "task-1", 0, Vec::new())
            .expect("record");
        fresh
            .take_cost_ledger()
            .persist(70_000, 0, Vec::new())
            .expect("persist the spend");
        fresh.finish(false).expect("finish");
        let paths = fresh.paths().clone();
        let committed = std::fs::read(&paths.activities).expect("log");
        // An older roko wrote the manifest and its cost ledger, and died
        // while it appended.
        write_as_schema(&paths, PRE_GENERATION_SCHEMA_VERSION);
        let mut log = std::fs::OpenOptions::new()
            .append(true)
            .open(&paths.activities)
            .expect("open log");
        std::io::Write::write_all(&mut log, b"{\"graph_id\":").expect("tear the log");
        drop(log);

        let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume a v3 checkpoint");
        assert_eq!(resumed.replayed_entries(), 1);
        assert_eq!(resumed.take_cost_ledger().spent_micro_usd(), 70_000);
        assert_eq!(std::fs::read(&paths.activities).expect("log"), committed);
        let manifest = read_manifest(&paths.manifest).expect("manifest");
        assert_eq!(manifest.schema_version, CHECKPOINT_SCHEMA_VERSION);
        assert_eq!(manifest.generation, 1);
        let stamp = manifest.committed.expect("the committed generation");
        assert_eq!(stamp.activity_bytes, committed.len() as u64);
        assert_eq!(stamp.spent_micro_usd, 70_000);
    }

    /// gap-dc1d16: a resume fails closed, and changes no file, when bytes a
    /// generation committed have changed.
    #[test]
    fn resume_fails_closed_when_committed_records_change() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut fresh = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        fresh
            .take_recorder()
            .record("p", "task-1", 0, Vec::new())
            .expect("record");
        fresh.finish(false).expect("finish");
        let paths = fresh.paths().clone();
        let log = std::fs::read_to_string(&paths.activities).expect("log");
        let edited = log.replace("task-1", "task-9");
        std::fs::write(&paths.activities, &edited).expect("edit the log");
        let manifest = std::fs::read(&paths.manifest).expect("manifest");

        let error = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect_err("changed committed records must fail closed");
        assert!(format!("{error:#}").contains("changed after generation"));
        assert_eq!(
            std::fs::read_to_string(&paths.activities).expect("log"),
            edited
        );
        assert_eq!(std::fs::read(&paths.manifest).expect("manifest"), manifest);
    }

    /// gap-dc1d16: a forced exit marks an open checkpoint interrupted through
    /// its commit point, so a record committed afterwards keeps the status.
    #[test]
    fn a_commit_after_a_forced_exit_mark_keeps_the_interrupted_status() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");
        let manifest = checkpoint.paths().manifest.clone();
        assert!(mark_interrupted(&manifest, "SIGHUP"));
        checkpoint
            .take_recorder()
            .record("p", "task-1", 0, Vec::new())
            .expect("record");
        assert_eq!(
            canonical_checkpoint_status(dir.path(), "p"),
            Some(GraphCheckpointStatus::Interrupted)
        );
        let committed = read_manifest(&manifest)
            .expect("manifest")
            .committed
            .expect("the committed generation");
        let log = std::fs::read(&checkpoint.paths().activities).expect("log");
        assert_eq!(committed.activity_bytes, log.len() as u64);
    }

    #[test]
    fn checkpoint_writes_store_the_safety_provenance_summary() {
        use roko_agent::safety::{ProvenanceCall, ProvenanceIntent, SafetyProvenanceSink};
        use roko_core::extension::CamelTaintLevel;

        use crate::safety_provenance::SafetyProvenanceSummary;

        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut checkpoint =
            prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
                .expect("fresh checkpoint");
        let stored = |checkpoint: &PreparedGraphCheckpoint| -> Option<SafetyProvenanceSummary> {
            let manifest = read_manifest(&checkpoint.paths().manifest).expect("manifest");
            let extension = manifest.extensions.get(EXT_SAFETY_PROVENANCE)?;
            Some(serde_json::from_value(extension.value.clone()).expect("summary"))
        };
        checkpoint.persist_manifest().expect("persist");
        assert_eq!(
            stored(&checkpoint),
            None,
            "without a sink there is no extension"
        );

        let sink = Arc::new(GraphProvenanceSink::open(dir.path()).expect("provenance sink"));
        checkpoint.attach_safety_provenance(Arc::clone(&sink));
        checkpoint.persist_manifest().expect("persist");
        assert_eq!(stored(&checkpoint).expect("extension").records, 0);

        // A terminal write stores the summary as it stands then.
        let intent = ProvenanceIntent {
            call: ProvenanceCall {
                run_id: checkpoint.run_id().to_string(),
                task_id: "task-1".to_string(),
                attempt_id: "1".to_string(),
                turn_id: "1".to_string(),
                call_id: "call-1".to_string(),
                tool: "read_file".to_string(),
                args_digest: roko_core::ContentHash::keyed(&sink.digest_key(), b"arguments"),
            },
            taint: CamelTaintLevel::Untrusted,
        };
        sink.record_intent(&intent).expect("record the intent");
        checkpoint.finish(false).expect("finish");
        let summary = stored(&checkpoint).expect("extension");
        assert_eq!(summary.records, 1);
        assert_eq!(summary, sink.summary());
    }

    /// Record one tool call of run `run_id` with `sink`, its turn tainted at
    /// `taint`: an intent, then its outcome. Returns the call's argument and
    /// result digests.
    fn record_tool_call(
        sink: &GraphProvenanceSink,
        run_id: &str,
        taint: roko_core::extension::CamelTaintLevel,
    ) -> (roko_core::ContentHash, roko_core::ContentHash) {
        use roko_agent::safety::{
            ProvenanceCall, ProvenanceIntent, ProvenanceOutcome, ProvenanceVerdict,
            SafetyProvenanceSink,
        };

        let key = sink.digest_key();
        let call = ProvenanceCall {
            run_id: run_id.to_string(),
            task_id: "task-1".to_string(),
            attempt_id: "1".to_string(),
            turn_id: "1".to_string(),
            call_id: "call-1".to_string(),
            tool: "fetch".to_string(),
            args_digest: roko_core::ContentHash::keyed(&key, b"arguments"),
        };
        let intent = ProvenanceIntent {
            call: call.clone(),
            taint,
        };
        let ack = sink.record_intent(&intent).expect("record the intent");
        let result = roko_core::ContentHash::keyed(&key, b"result");
        let outcome = ProvenanceOutcome {
            call: call.clone(),
            intent: Some(ack.record_id),
            verdict: ProvenanceVerdict::Succeeded,
            reason: None,
            result_digest: Some(result),
            taint,
        };
        sink.record_outcome(&outcome).expect("record the outcome");
        (call.args_digest, result)
    }

    /// Run plan `p` once in `dir`, recording one untrusted tool call, and
    /// finish it failed so that it can resume.
    fn run_with_provenance(dir: &Path, graph: &Graph) {
        let mut checkpoint = prepare_graph_checkpoint(dir, None, "p", 1, graph, false, false)
            .expect("fresh checkpoint");
        let sink = checkpoint
            .open_safety_provenance(dir)
            .expect("open provenance");
        let run_id = checkpoint.run_id().to_string();
        let untrusted = roko_core::extension::CamelTaintLevel::Untrusted;
        record_tool_call(&sink, &run_id, untrusted);
        checkpoint.finish(false).expect("finish");
    }

    /// How resuming plan `p` in `dir` fails to restore its safety provenance.
    fn restore_error(dir: &Path, graph: &Graph) -> String {
        let mut resumed = prepare_graph_checkpoint(dir, None, "p", 1, graph, false, false)
            .expect("resume checkpoint");
        let error = resumed
            .open_safety_provenance(dir)
            .expect_err("the restore must fail closed");
        format!("{error:#}")
    }

    #[test]
    fn safety_provenance_restores_taint_after_restart() {
        use roko_core::extension::CamelTaintLevel;

        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut first = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        let sink = first
            .open_safety_provenance(dir.path())
            .expect("open provenance");
        let run_id = first.run_id().to_string();
        let (args, result) = record_tool_call(&sink, &run_id, CamelTaintLevel::Untrusted);
        first.finish(false).expect("finish");
        drop((first, sink));

        // Another process resumes the run, and the lineage comes back first.
        let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume checkpoint");
        let restored = resumed
            .open_safety_provenance(dir.path())
            .expect("restore provenance");
        let taint = restored.taint();
        assert_eq!(taint.get_level(&args), Some(CamelTaintLevel::Untrusted));
        assert_eq!(taint.get_level(&result), Some(CamelTaintLevel::Untrusted));
        assert_eq!(taint.derived_from(&result), [args]);
        assert_eq!(restored.summary().records, 2);
        let stored = resumed
            .stored_safety_provenance()
            .expect("stored provenance")
            .expect("a summary");
        assert_eq!(stored, restored.summary());
    }

    #[test]
    fn safety_provenance_restore_tracks_calls_after_the_last_save() {
        use roko_core::extension::CamelTaintLevel;

        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        let mut first = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("fresh checkpoint");
        let sink = first
            .open_safety_provenance(dir.path())
            .expect("open provenance");
        let run_id = first.run_id().to_string();
        // The process dies after the call, before another checkpoint write.
        let (args, result) = record_tool_call(&sink, &run_id, CamelTaintLevel::External);
        drop((first, sink));

        let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume checkpoint");
        let restored = resumed
            .open_safety_provenance(dir.path())
            .expect("restore provenance");
        let taint = restored.taint();
        assert_eq!(taint.get_level(&result), Some(CamelTaintLevel::External));
        assert_eq!(taint.derived_from(&result), [args]);
    }

    #[test]
    fn safety_provenance_restore_fails_closed_on_a_tampered_custody_log() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        run_with_provenance(dir.path(), &graph);
        let log = RokoLayout::for_project(dir.path()).custody_log();
        let text = std::fs::read_to_string(&log).expect("custody log");
        let tampered = text.replacen("tool_outcome:fetch", "tool_outcome:fetch2", 1);
        assert_ne!(tampered, text);
        std::fs::write(&log, tampered).expect("tamper with the custody log");

        let error = restore_error(dir.path(), &graph);
        assert!(error.contains("custody chain"), "{error}");
    }

    #[test]
    fn safety_provenance_restore_fails_closed_on_a_missing_witness_root() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        run_with_provenance(dir.path(), &graph);
        let log = RokoLayout::for_project(dir.path()).witness_log();
        std::fs::remove_file(&log).expect("remove the witness log");

        let error = restore_error(dir.path(), &graph);
        assert!(error.contains("witness"), "{error}");
    }

    #[test]
    fn safety_provenance_restore_fails_closed_on_a_taint_downgrade() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        run_with_provenance(dir.path(), &graph);
        let path = dir.path().join(".roko/state/graph/p/checkpoint.json");
        let mut manifest = read_manifest(&path).expect("manifest");
        let extension = manifest
            .extensions
            .get_mut(EXT_SAFETY_PROVENANCE)
            .expect("the provenance extension");
        // Everything the run proved tainted now reads as trusted.
        extension.value["taint"] = roko_agent::safety::TaintTracker::new().to_json();
        write_manifest_atomic(&path, &manifest).expect("write the manifest");

        let error = restore_error(dir.path(), &graph);
        assert!(error.contains("taint index"), "{error}");
    }

    #[test]
    fn safety_provenance_restore_fails_closed_on_an_unknown_version() {
        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        run_with_provenance(dir.path(), &graph);
        let path = dir.path().join(".roko/state/graph/p/checkpoint.json");
        let mut manifest = read_manifest(&path).expect("manifest");
        manifest.extensions.insert(
            "roko.safety-provenance@2".to_string(),
            CheckpointExtension {
                namespace: "roko.safety-provenance".into(),
                schema_version: 2,
                required: false,
                fingerprint: "from-a-later-build".into(),
                value: serde_json::json!({}),
            },
        );
        write_manifest_atomic(&path, &manifest).expect("write the manifest");

        let error = restore_error(dir.path(), &graph);
        assert!(error.contains("cannot read"), "{error}");
    }

    #[test]
    fn safety_provenance_starts_on_broken_history_and_checks_only_its_own_records() {
        use roko_agent::safety::provenance::{Custody, CustodyLogger};

        let dir = tempdir().expect("tempdir");
        let graph = graph("p", 1);
        // Custody history no run can verify, as older builds and concurrent
        // processes leave it: a garbage line, a record edited after it was
        // sealed, and a record appended twice.
        let log = RokoLayout::for_project(dir.path()).custody_log();
        let logger = CustodyLogger::new(&log);
        let old = |action: &str, when: i64| Custody::new(action, "older-build", when, Vec::new());
        crate::custody::log_chained(&logger, old("old-a", 1)).expect("old record");
        crate::custody::log_chained(&logger, old("old-b", 2)).expect("old record");
        let text = std::fs::read_to_string(&log).expect("custody log");
        let first = text.lines().next().expect("a first record").to_string();
        let edited = text.replacen("old-b", "old-B", 1);
        std::fs::write(&log, format!("not json at all\n{edited}{first}\n")).expect("break it");
        assert!(crate::custody::cmd_custody_verify(dir.path()).is_err());

        // A fresh run still records its calls, and its resume checks only them.
        run_with_provenance(dir.path(), &graph);
        let mut resumed = prepare_graph_checkpoint(dir.path(), None, "p", 1, &graph, false, false)
            .expect("resume checkpoint");
        let restored = resumed
            .open_safety_provenance(dir.path())
            .expect("restore provenance");
        assert_eq!(restored.summary().records, 2);
        drop((resumed, restored));

        // Tampering with the run's own records still fails its resume closed.
        let text = std::fs::read_to_string(&log).expect("custody log");
        let tampered = text.replacen("tool_outcome:fetch", "tool_outcome:fetch2", 1);
        std::fs::write(&log, tampered).expect("tamper with the run's records");
        let error = restore_error(dir.path(), &graph);
        assert!(error.contains("custody chain"), "{error}");
    }

    #[test]
    fn receipt_state_ordering() {
        assert!(ReceiptState::Prepared < ReceiptState::Committed);
        assert!(ReceiptState::Committed < ReceiptState::Settled);
    }

    #[test]
    fn checkpoint_extension_serde_roundtrip() {
        let ext = CheckpointExtension {
            namespace: "roko.gate.verdict".into(),
            schema_version: 1,
            required: true,
            fingerprint: "fp-gate".into(),
            value: serde_json::json!({"passed": true, "rung": 3}),
        };
        let json = serde_json::to_string(&ext).expect("serialize");
        let deser: CheckpointExtension = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(ext, deser);
    }

    #[test]
    fn receipt_ledger_entry_serde_roundtrip() {
        let entry = ReceiptLedgerEntry {
            idempotency_key: "key-1".into(),
            owner: "graph-dispatch".into(),
            correlation_id: "corr-42".into(),
            state: ReceiptState::Committed,
            evidence_ref: Some("sha256:abc".into()),
            updated_at_ms: 1_000_000,
            last_error: None,
        };
        let json = serde_json::to_string(&entry).expect("serialize");
        let deser: ReceiptLedgerEntry = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(entry, deser);
    }

    /// gap-4ec59f: `roko plan status` finds where a delivered plan's work
    /// went in its checkpoint, and nothing for a plan whose delivery failed.
    /// bug-2f70cd: with what its check started from, such as a cold check.
    #[test]
    fn recorded_batch_delivery_reads_only_a_delivered_plan() {
        let dir = tempdir().expect("tempdir");
        let cold = "a cold check: the regression checkout starts from no build trees";
        for (plan, state) in [("p-delivered", "delivered"), ("p-conflict", "conflict")] {
            let checkpoint = dir.path().join(".roko/state/graph").join(plan);
            std::fs::create_dir_all(&checkpoint).expect("checkpoint dir");
            let manifest = serde_json::json!({
                "extensions": {
                    BATCH_EXTENSION: {"value": {
                        "branch": "roko/batch/run-1",
                        "state": state,
                        "merge_commit": "a".repeat(40),
                    }},
                    DELIVERY_EXTENSION: {"value": {"receipt": {"extensions": {
                        DELIVERY_BUILD_TREES_EXTENSION: {"cold": true, "started_from": cold},
                    }}}},
                }
            });
            std::fs::write(checkpoint.join("checkpoint.json"), manifest.to_string())
                .expect("checkpoint");
        }

        assert_eq!(
            recorded_batch_delivery(dir.path(), "p-delivered"),
            Some(RecordedBatchDelivery {
                branch: "roko/batch/run-1".to_string(),
                merge_commit: "a".repeat(40),
                checks: Vec::new(),
                check_log: None,
                build_trees: Some(DeliveryBuildTrees {
                    cold: true,
                    started_from: cold.to_string(),
                }),
                partial: false,
            })
        );
        assert_eq!(recorded_batch_delivery(dir.path(), "p-conflict"), None);
        assert_eq!(recorded_batch_delivery(dir.path(), "p-missing"), None);
    }

    #[test]
    fn known_extension_namespace_constants_format() {
        assert_eq!(WORKSPACE_ATTEMPT_EXTENSION, "roko.workspace.attempt@1");
        assert_eq!(GATE_VERDICT_EXTENSION, "roko.gate.verdict@1");
    }
}
