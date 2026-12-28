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
//!
//! # Layout
//!
//! This file holds the checkpoint's types, its schema versions and extension
//! keys, and its paths ([`GraphCheckpointPaths`]); each concern that acts on
//! them is a child module, which sees the types' private fields:
//!
//! - `resume`: preparing a fresh or resumed checkpoint, generation
//!   selection, identity and fingerprint matching, and the resume preview;
//! - `prepared`: what a run records through its [`PreparedGraphCheckpoint`];
//! - `commit`: the commit protocol (generations, atomic manifest writes);
//! - `cost`: the plan's cost, holds and the pre-v5 cost ledger;
//! - `abandoned`: settling the attempts a run left open, and marking open
//!   checkpoints interrupted;
//! - `set_aside`: setting a checkpoint aside and putting it back;
//! - `inspect`: inspecting a canonical checkpoint without preparing it;
//! - `convert`: a plan's conversion to its Graph;
//! - `view`: the lenient reads the status views use ([`CheckpointView`]).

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

mod abandoned;
mod commit;
mod convert;
mod cost;
mod inspect;
mod prepared;
mod resume;
mod set_aside;
mod view;

pub use abandoned::*;
use commit::*;
pub(crate) use convert::*;
pub use inspect::*;
use prepared::*;
pub use resume::*;
pub use set_aside::*;
pub use view::{
    CheckpointView, RecordedBatchDelivery, RecordedCheckpointRun, canonical_checkpoint_plans,
    canonical_checkpoint_status, canonical_checkpoint_status_now, canonical_plan_dir,
    canonical_stop_cause, canonical_task_outcomes, delivery_check_log, recorded_batch_delivery,
    recorded_batch_run, recorded_checkpoint_runs, recorded_plan_check_failure,
    recorded_run_batch_branch,
};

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
/// "deadline" | "conductor" | "cancel" | "tui-closed" | "time-limit" |
/// "shutdown"}`. Absent when nothing stopped it.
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
    /// A stop request (a signal, a host's cancel or shutdown, a closed
    /// operator TUI, the FAST deadline, the run's time limit or the
    /// conductor) stopped the run before every node finished; recorded
    /// Activities remain resumable.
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

/// The run a checkpoint manifest records and how it stands, read from any
/// schema version without migrating it.
#[derive(Deserialize)]
struct ManifestRun {
    plan_id: String,
    run_id: String,
    status: GraphCheckpointStatus,
}

/// What [`restore_set_aside_checkpoint`] did (bug-cbdb6b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredRun {
    /// What a resume does with the plan's checkpoint, the run's again.
    pub restored: ResumePreview,
    /// The checkpoint set aside in its place, if the plan had another one.
    pub set_aside: Option<SetAsideCheckpoint>,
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

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

#[cfg(test)]
mod tests;
