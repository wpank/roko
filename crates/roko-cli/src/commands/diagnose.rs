//! `roko diagnose <plan-id>` — diagnostic report for plan failures, as readable
//! text or, with `--json`, as structured JSON.
//!
//! A Graph run is reported from the plan's checkpoint under
//! `.roko/state/graph/<plan>/` (status, recorded task outputs, spend), the
//! plan's `tasks.toml`, and the logs Graph task dispatch appends:
//! `.roko/learn/costs.jsonl` (one row per provider attempt),
//! `.roko/learn/gate-failures.jsonl` (failed verify steps),
//! `.roko/learn/gate-gaming-alerts.jsonl` (gate-gaming alerts),
//! `.roko/episodes.jsonl` (failure reasons) and the run's
//! `.roko/runs/<run>/attempts.jsonl` (tool policies, checks that changed the
//! person's checkout, and why the gaming screen left a task unverified). A
//! plan without a Graph checkpoint has no run to report.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use regex::Regex;
use roko_fs::RokoLayout;
use roko_gate::{FailureClass, GateFailureAction, GateFailureKind, GateFailureRecord};
use roko_graph::cells::task_executor::TaskGateVerdict;
use roko_learn::GamingAlert;
use roko_learn::costs_db::CostRecord;
use roko_learn::episode_logger::Episode;
use roko_learn::telemetry::{AttemptOutcome, AttemptVerdictRecord, CostSource, ToolPolicyRecord};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::graph_checkpoint::{
    CheckpointInspection, GraphCheckpointStatus, InvalidatedActivity, ResumeAction, ResumeOptions,
    ResumePreview, inspect_canonical_checkpoint, preview_plan_resume,
};
use crate::graph_execution::run_view::{
    self, PlanCheckRow, PlanTasks, RunHeader, RunModel, TaskState as RowState,
};
use crate::plan_authoring::{GENERATION_SPEND_TASK_ID, REVISION_SPEND_TASK_ID};
use crate::runner::plan_loader::Plan;
use crate::task_parser::{TaskDef, TasksFile};
use crate::term_style::{self, Glyph, Role, Style};

/// Canonical Graph checkpoint root, relative to the workspace.
const GRAPH_STATE_DIR: &str = ".roko/state/graph";

/// Largest gap between an attempt's row in `costs.jsonl` and its episode.
/// Graph task dispatch writes both when the attempt ends.
const EPISODE_MATCH_WINDOW_MS: i64 = 5_000;

/// Episode ids kept on [`FailedTaskInfo`].
const FAILED_TASK_EPISODE_IDS: usize = 5;

/// The cost-row roles of the calls a try makes beside its agent run: helper
/// calls after a failed check, audit checks, and calls provider failover
/// refused (`graph_task_dispatch::helper_calls`). They are the try's spend,
/// not tries of their own (bug-649557).
const SIDE_CALL_ROLES: [&str; 3] = [
    "helper",
    "audit",
    roko_core::dashboard_snapshot::FAILOVER_REFUSED_SIDE_CALL,
];

/// The most lines of a check's output the text shows.
const OUTPUT_LINES: usize = 30;

/// Run the diagnose command, printing the report to stdout as text, or as JSON
/// with `json`.
pub fn cmd_diagnose(workdir: &Path, plan_id: &str, verbose: bool, json: bool) -> Result<i32> {
    let report = build_report(workdir, plan_id, verbose)?;
    if json {
        let json = serde_json::to_string_pretty(&report).context("serializing diagnose report")?;
        println!("{json}");
    } else {
        let now_ms = Utc::now().timestamp_millis();
        println!(
            "{}",
            render_lines(&report, verbose, Style::stdout(), now_ms).join("\n")
        );
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// Report types
// ---------------------------------------------------------------------------

/// What `roko diagnose` reports of a plan's last run. In `--json` the run is
/// `run`, which gives its state, its tasks and SPENT under the keys `roko
/// status --json` gives a run (`state`, `tasks`, `spent_usd`; CLI-01).
#[derive(Debug, Serialize)]
pub struct DiagnoseReport {
    pub plan_id: String,
    /// Where the run state came from.
    pub source: ReportSource,
    /// The run the plan's Graph checkpoint records.
    #[serde(rename = "run", skip_serializing_if = "Option::is_none")]
    pub graph_run: Option<GraphRunInfo>,
    /// Directory holding the plan's `tasks.toml`, relative to the workspace.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_dir: Option<String>,
    pub failed_task: Option<FailedTaskInfo>,
    /// Every plan task as the Graph run left it, in plan order; the tasks the
    /// run recorded when the plan's `tasks.toml` cannot be read.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<TaskDiagnosis>,
    pub gate_results: Vec<GateResultInfo>,
    /// Gate-gaming alerts from `.roko/learn/gate-gaming-alerts.jsonl` that
    /// the run wrote for a model the plan's attempts ran on, oldest first
    /// (backlog 2125). An alert names a model, not a plan.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gate_gaming_alerts: Vec<GamingAlert>,
    pub run_state: Option<RunStateSummary>,
    /// What re-running the plan would do with its Graph checkpoint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume: Option<ResumeInfo>,
    pub git_state: Option<GitStateInfo>,
    pub suggested_recovery: Vec<String>,
    /// What the report could not read or left out.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// What the plan's calls have cost over every recorded run, from the
    /// cost ledger (`.roko/learn/costs.jsonl`, one row per call), as `roko
    /// show` sums a plan's cost; calls of unknown cost are left out. `None`
    /// when the ledger has no call of the plan. The last run's own SPENT is
    /// `graph_run.spent_usd`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_cost_usd: Option<f64>,
    /// Why the plan's whole-plan check failed, when it did: the text shows
    /// it as the run's table does (gap-5043c6). Not in `--json`.
    #[serde(skip)]
    pub plan_check_failure: Option<String>,
    /// The plan check step running now, while the run goes (bug-addd24).
    /// Not in `--json`.
    #[serde(skip)]
    pub plan_check_running: Option<RunningPlanCheck>,
    /// The plan check step the run finished last, while the run goes: until
    /// its delivery records the check, nothing else says how it went
    /// (bug-80c642). Not in `--json`.
    #[serde(skip)]
    pub plan_check_finished: Option<FinishedPlanCheck>,
    /// The run's readings, as every surface shows them (gap-9bfb4e); `None`
    /// for a report without a Graph run. Not in `--json`.
    #[serde(skip)]
    pub readings: Option<RunReadings>,
}

impl DiagnoseReport {
    /// How its run stands, in the words `roko status` uses; `None` for a
    /// report without a run.
    #[must_use]
    pub fn state(&self) -> Option<crate::status_view::RunState> {
        self.graph_run
            .as_ref()
            .map(|run| crate::status_view::RunState::from(run.checkpoint_status))
    }
}

/// Where a report's run state came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportSource {
    /// The plan's Graph checkpoint under `.roko/state/graph/<plan>/`.
    GraphCheckpoint,
}

#[derive(Debug, Serialize)]
pub struct FailedTaskInfo {
    pub task_id: String,
    pub last_error: Option<String>,
    pub files_changed: Vec<String>,
    /// Episode IDs from `.roko/episodes.jsonl` linked to this failed task.
    /// At most 5, ordered most-recent-last.
    #[serde(default)]
    pub episode_ids: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct GateResultInfo {
    /// Task whose verify step failed. `None` for a Runner-v2 snapshot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    pub gate_name: String,
    pub rung: u32,
    pub passed: bool,
    pub summary: String,
    pub duration_ms: u64,
    /// Classified errors extracted from the gate summary / output.
    #[serde(default)]
    pub classified_errors: Vec<ClassifiedError>,
}

/// One classified error extracted from gate output via regex pattern matching.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClassifiedError {
    /// Category of the error.
    pub error_class: ErrorClass,
    /// Source file, if identifiable from the error output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Line number in the source file, if identifiable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// One-line human-readable error summary.
    pub error_summary: String,
    /// Suggested remediation action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

/// Error classification categories for gate failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorClass {
    /// Rust compiler error (e.g. `error[E0308]: mismatched types`).
    CompileError,
    /// Test failure (e.g. `test result: FAILED`).
    TestFailure,
    /// Clippy or other lint warning/error.
    LintWarning,
    /// Linker error (e.g. `ld: symbol(s) not found`).
    LinkError,
    /// Runtime panic (e.g. `thread 'main' panicked at`).
    RuntimePanic,
    /// Timeout or process killed.
    Timeout,
    /// Unable to classify the error.
    Unknown,
}

/// What the run's records add up to. Its tasks that passed of all, and its
/// SPENT, are the run's own ([`GraphRunInfo::tasks`], [`GraphRunInfo::spent_usd`]).
#[derive(Debug, Serialize)]
pub struct RunStateSummary {
    pub tasks_failed: usize,
    /// Agent calls whose cost is unknown, which SPENT leaves out (backlog
    /// 2109).
    pub unpriced_calls: usize,
    pub total_tokens_in: u64,
    pub total_tokens_out: u64,
    pub total_agent_calls: usize,
    pub completed_tasks: Vec<String>,
    pub failed_tasks: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct GitStateInfo {
    pub current_branch: Option<String>,
    pub has_uncommitted_changes: bool,
    pub plan_branch_exists: bool,
}

/// The run a plan's Graph checkpoint records.
#[derive(Debug, Serialize)]
pub struct GraphRunInfo {
    /// Run id stamped on every Activity record.
    pub run_id: String,
    /// Fingerprint of the plan graph the run executed.
    pub graph_fingerprint: String,
    /// Its checkpoint's status as it stands now: a `running` checkpoint whose
    /// process died reads `interrupted` (bug-df0e79). `--json` gives it as
    /// `state`, in the words `roko status --json` uses (CLI-01).
    #[serde(
        rename = "state",
        serialize_with = "crate::status_view::serialize_run_state"
    )]
    pub checkpoint_status: GraphCheckpointStatus,
    /// Last checkpoint write, RFC 3339 UTC.
    pub updated_at: Option<String>,
    /// Checkpoint manifest, relative to the workspace.
    pub checkpoint: String,
    /// The plan's tasks the run recorded an output for, and all of them: the
    /// tasks reading of this report's header and of `roko plan status`.
    /// `{"passed": .., "total": ..}` in JSON, the keys `roko status --json`
    /// gives a run's; `roko status` counts passing verdicts only, so a task
    /// left unverified counts here and not there (bug-d7afee).
    #[serde(serialize_with = "crate::status_view::serialize_tasks")]
    pub tasks: (usize, usize),
    /// What the run's calls have cost so far, in USD, by the rule every
    /// surface shares (SPENT, bug-80c642): its settled spend and the calls of
    /// the tries still open, from one commit of its cost ledger. `None` when
    /// the ledger cannot be read.
    pub spent_usd: Option<f64>,
    /// The models whose rates estimated some of the run's calls, on models
    /// roko has no price for (`priced_as`, SL-02): its SPENT includes
    /// estimates when this names any, and the text says so under the header
    /// (gap-fc9855). SPENT itself is unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub priced_as: Vec<String>,
    /// Spend reserved for a provider call that never settled, in USD.
    pub reserved_usd: Option<f64>,
    /// When the checkpoint replaced an earlier run's. Attempts, gate failures
    /// and episodes from before this time belong to that run and are left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub earlier_runs_before: Option<String>,
    /// Task outputs the last resume discarded because their gate verdict was
    /// not a pass; those tasks ran again.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub invalidated_on_resume: Vec<InvalidatedActivity>,
}

/// How a plan task ended in the diagnosed Graph run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    /// The run recorded the task's output.
    Completed,
    /// The task ran without completing, and the run failed.
    Failed,
    /// The task ran without completing, and the run has not failed: it is
    /// still running, or was interrupted or cancelled.
    Incomplete,
    /// Nothing was recorded for the task in this run.
    NeverRan,
}

/// One plan task as the diagnosed Graph run left it.
#[derive(Debug, Serialize)]
pub struct TaskDiagnosis {
    pub task_id: String,
    /// Title from `tasks.toml`; `None` when it cannot be read.
    pub title: Option<String>,
    pub state: TaskState,
    /// One line saying why the task is in `state`.
    pub reason: String,
    pub depends_on: Vec<String>,
    /// For a task that never ran: the tasks that did not complete and that it
    /// waits on, directly or through dependencies that never ran either.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<String>,
    /// Gate verdict recorded with the task's output.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate_verdict: Option<TaskGateVerdict>,
    pub attempt_count: usize,
    pub failed_attempts: usize,
    pub timed_out_attempts: usize,
    /// Most recent failure: the last failed verify step, or the failure
    /// reason of the last failed attempt when it is more recent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Provider attempts, oldest first. Listed for tasks that did not
    /// complete, and for every task with `--verbose`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<AttemptInfo>,
    /// Failed verify steps, oldest first. Listed like `attempts`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gate_failures: Vec<GateFailureInfo>,
    /// Episodes from `.roko/episodes.jsonl`, oldest first. Listed like
    /// `attempts`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub episode_ids: Vec<String>,
    /// The tool policy of each attempt that recorded one, oldest first.
    /// Listed like `attempts`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tool_policies: Vec<AttemptToolPolicy>,
    /// Paths of the person's own checkout that changed while the task's
    /// checks ran in its worktree, from its verdicts (bug-b7d9ad); always
    /// listed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub checkout_written: Vec<String>,
    /// Why the gaming screen left the task `unverified` although its checks
    /// passed: the reason its last try's verdict gives (find-2ba86d). Set for
    /// a task completed `unverified` only; always listed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gaming_flagged: Option<String>,
    /// Its tries, oldest first: what the text shows of it (gap-5043c6). Not
    /// in `--json`, whose `attempts` are its provider calls.
    #[serde(skip)]
    pub tries: Vec<TryInfo>,
    /// The try it has open, when one started and has not settled
    /// (bug-addd24). Not in `--json`.
    #[serde(skip)]
    pub open_try: Option<OpenTry>,
}

/// A try that started and has not settled: the run's `attempts.jsonl` has
/// its open line and no verdict for it (bug-addd24).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenTry {
    /// Which try of its task it is, from 1.
    pub number: u32,
    /// How long it has run, when its open line says when it started.
    pub running_for: Option<Duration>,
}

/// A plan check step the run started and has not finished, from the run's
/// event index (bug-addd24).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningPlanCheck {
    /// The step's command.
    pub command: String,
}

/// The plan check step the run finished last, from the run's event index,
/// while the run goes and its delivery has not recorded the check
/// (bug-80c642).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedPlanCheck {
    /// The step's command.
    pub command: String,
    /// How the step ended: passed, failed, or stopped.
    pub state: RowState,
    /// Why it failed or stopped, when it says.
    pub reason: Option<String>,
    /// How long the check's steps took so far.
    pub elapsed: Duration,
    /// The check is over: this was its last step, or a step that did not
    /// pass, which ends it.
    pub over: bool,
    /// The check is over and every step passed: the plan's own checks
    /// passed.
    pub passed: bool,
}

/// A run's readings by the rule every surface shares, the design system's
/// §4.8 (gap-9bfb4e): TIME, SPENT of its cap, and CHECKS. Its tasks are in
/// the report's run state.
#[derive(Debug, Clone, PartialEq)]
pub struct RunReadings {
    /// The sum of its parts' run times (a resume is a part), each from when
    /// roko accepted it to its end (`run_completed.duration_ms`), the
    /// running part's until now (bug-29f52f); `None` when neither its
    /// manifest nor its latest part's event index says.
    pub time: Option<Duration>,
    /// What its calls have cost so far, as one commit of its checkpoint
    /// records it: its settled spend and what each try in flight spent on
    /// the calls that finished (bug-7a62d9, bug-80c642). `None` when its cost
    /// ledger cannot be read.
    pub spent_usd: Option<f64>,
    /// What it may spend, when its manifest says.
    pub cap_usd: Option<f64>,
    /// The checks its tasks passed, once each, on each task's last try.
    pub checks_passed: u32,
    /// Every check the plan has, fixed from the start: its tasks' verify
    /// steps, the workspace's rungs on each when the plan runs them, and the
    /// plan's own checks.
    pub checks_total: u32,
    /// The plan's own checks (`[meta] verify`), which pass with the plan's
    /// check.
    pub plan_checks: u32,
}

/// One try at a task (gap-5043c6, bug-649557): its settled verdict in the
/// run's `attempts.jsonl` (for a run without verdicts, its provider call in
/// `costs.jsonl`), with the check failure recorded in its time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TryInfo {
    /// Its number, from 1.
    pub number: u32,
    /// Whether its checks passed.
    pub passed: bool,
    /// How it ended, in a few words: `passed`, `ran out of time`.
    pub ended: String,
    /// From its start to its verdict.
    pub elapsed: Option<Duration>,
    /// What it spent, its helper calls included.
    pub spent_usd: f64,
    /// The model that ran it.
    pub model: Option<String>,
    /// The check it failed: `imports`.
    pub failed_check: Option<String>,
    /// The line that says why it failed: its check's error, or what stopped
    /// it.
    pub error: Option<String>,
    /// What its failed check printed, paths in the workspace shown relative
    /// to it.
    pub output: Option<String>,
    /// Whether it ran out of time.
    pub timed_out: bool,
    /// How many of its checks passed, when its verdict lists them
    /// (gap-9bfb4e).
    pub checks_passed: Option<u32>,
}

/// One provider attempt at a task, from `.roko/learn/costs.jsonl`.
#[derive(Debug, Serialize)]
pub struct AttemptInfo {
    /// When the attempt ended.
    pub timestamp: String,
    pub model: String,
    pub provider: String,
    /// Whether the attempt succeeded, verify steps included.
    pub success: bool,
    pub duration_ms: u64,
    pub cost_usd: f64,
    /// Where the usage behind `cost_usd` came from: `estimated` for usage the
    /// attempt streamed before it was cut off, which no provider reported
    /// (gap-288e38); `unknown` for a row written before the field.
    pub cost_source: CostSource,
    /// The attempt timed out: its failure reason says so, or one of its
    /// verify steps is recorded as a timeout.
    pub timed_out: bool,
    /// Failure reason recorded on the attempt's episode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode_id: Option<String>,
}

/// One attempt's tool policy, from its verdict in the run's `attempts.jsonl`
/// (`executed.tool_policy`): what its contract asked for, what its provider
/// enforced, and the operation it was stopped at. Only an attempt on a
/// provider that runs its own tools, such as Codex, records one (gap-baab0a).
#[derive(Debug, Clone, Serialize)]
pub struct AttemptToolPolicy {
    /// The attempt's number in the run.
    pub attempt: u32,
    /// The model the attempt was launched on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The recorded policy, its fields beside `attempt` and `model`.
    #[serde(flatten)]
    pub policy: ToolPolicyRecord,
}

/// One failed verify step, from `.roko/learn/gate-failures.jsonl`.
#[derive(Debug, Serialize)]
pub struct GateFailureInfo {
    pub timestamp: String,
    pub gate_name: String,
    /// The verify step the summary names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verify_step: Option<VerifyStepInfo>,
    pub failure_kind: GateFailureKind,
    pub primary_class: FailureClass,
    pub recommended_action: GateFailureAction,
    /// Summary as recorded: on Graph runs the step's label, its failure
    /// message and its output, at most 2 KiB (bug-6f7f72). Records written
    /// before then hold the first 200 characters of the failure text.
    pub summary: String,
}

/// A task's verify step.
#[derive(Debug, Serialize)]
pub struct VerifyStepInfo {
    /// Zero-based position among the task's `[[task.verify]]` steps.
    pub index: usize,
    /// Phase label, such as `test`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    /// The step's full command in the current `tasks.toml`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

impl VerifyStepInfo {
    /// `1 (test)`, or `1` without a phase.
    fn label(&self) -> String {
        match &self.phase {
            Some(phase) => format!("{} ({phase})", self.index),
            None => self.index.to_string(),
        }
    }
}

/// What re-running the plan with default options would do with its Graph
/// checkpoint.
#[derive(Debug, Serialize)]
pub struct ResumeInfo {
    /// The command that re-runs the plan.
    pub command: String,
    /// The checkpoint preview `roko plan run --dry-run` prints.
    #[serde(flatten)]
    pub preview: ResumePreview,
}

// ---------------------------------------------------------------------------
// Report builder
// ---------------------------------------------------------------------------

pub(crate) fn build_report(workdir: &Path, plan_id: &str, verbose: bool) -> Result<DiagnoseReport> {
    let checkpoint = inspect_canonical_checkpoint(workdir, plan_id)
        .with_context(|| format!("reading the Graph checkpoint of plan '{plan_id}'"))?;
    let Some(checkpoint) = checkpoint else {
        // A plan with no run to report is an answer about what was asked
        // (exit 1), not a system error (find-d93b6c).
        return Err(crate::cli_output::CommandFailure::not_found(format!(
            "No run state for plan '{plan_id}': it has no Graph checkpoint under {}.{}",
            workdir.join(GRAPH_STATE_DIR).display(),
            checkpointed_plans_hint(workdir),
        ))
        .with_hint(format!("run the plan first: `roko run plans/{plan_id}`"))
        .into());
    };
    Ok(build_graph_report(workdir, plan_id, &checkpoint, verbose))
}

/// ` Plans with a Graph checkpoint: a, b.`, or empty when there are none.
fn checkpointed_plans_hint(workdir: &Path) -> String {
    let mut plans: Vec<String> = std::fs::read_dir(workdir.join(GRAPH_STATE_DIR))
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            crate::graph_checkpoint::GraphCheckpointPaths::in_dir(&entry.path())
                .manifest
                .is_file()
        })
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    if plans.is_empty() {
        return String::new();
    }
    plans.sort();
    format!(" Plans with a Graph checkpoint: {}.", plans.join(", "))
}

// ---------------------------------------------------------------------------
// Graph runs
// ---------------------------------------------------------------------------

/// A plan's directory and parsed `tasks.toml`.
struct PlanDefinition {
    dir: PathBuf,
    tasks: TasksFile,
}

/// What Graph task dispatch logged for one plan during one run.
struct RunRecords {
    /// Provider attempts from `.roko/learn/costs.jsonl`.
    attempts: Vec<CostRecord>,
    /// Failed verify steps from `.roko/learn/gate-failures.jsonl`.
    gate_failures: Vec<GateFailureRecord>,
    /// Task episodes from `.roko/episodes.jsonl`.
    episodes: Vec<Episode>,
    /// Attempts' tool policies from the run's `attempts.jsonl`, with their
    /// task ids, oldest first.
    tool_policies: Vec<(String, AttemptToolPolicy)>,
    /// The paths of the person's checkout each task's checks changed, from
    /// the run's `attempts.jsonl` (bug-b7d9ad).
    checkout_written: BTreeMap<String, BTreeSet<String>>,
    /// Why the gaming screen left each task whose last try it flagged
    /// `unverified`, by task, from the run's `attempts.jsonl` (find-2ba86d).
    gaming_flagged: BTreeMap<String, String>,
    /// The plan's settled verdicts in the run's `attempts.jsonl`, one per
    /// try (gap-5043c6).
    verdicts: Vec<AttemptVerdictRecord>,
    /// Each task's latest try that the run's `attempts.jsonl` opened and has
    /// no verdict for (bug-addd24).
    open_tries: BTreeMap<String, OpenTry>,
}

impl RunRecords {
    /// `plan_id`'s records written at or after `since_ms` (all of them when
    /// `None`), and its attempts' tool policies in run `run_id`. A record
    /// whose time cannot be read is kept. The plan's writing is not its run
    /// (bug-2e5023): the spend of writing or revising the plan and the
    /// episodes of direct agent calls, such as the planner's, are left out,
    /// unless one of the plan's `tasks` has their task id.
    fn load(
        workdir: &Path,
        plan_id: &str,
        run_id: &str,
        since_ms: Option<i64>,
        tasks: &BTreeSet<&str>,
    ) -> Self {
        let layout = RokoLayout::for_project(workdir);
        // An unreadable run log has no verdicts.
        let run = roko_learn::telemetry::report::RunRecords::load(&layout.run_dir(run_id))
            .unwrap_or_default();
        let in_run = |at_ms: Option<i64>| since_ms.zip(at_ms).is_none_or(|(since, at)| at >= since);
        Self {
            attempts: read_jsonl_lossy::<CostRecord>(&layout.learn_dir().join("costs.jsonl"))
                .into_iter()
                .filter(|record| record.plan_id == plan_id && in_run(rfc3339_ms(&record.timestamp)))
                .filter(|record| {
                    tasks.contains(record.task_id.as_str()) || !is_authoring_spend(record)
                })
                .collect(),
            gate_failures: read_jsonl_lossy::<GateFailureRecord>(&layout.gate_failures_path())
                .into_iter()
                .filter(|record| {
                    record.plan_id == plan_id && in_run(Some(record.timestamp.timestamp_millis()))
                })
                .collect(),
            episodes: read_jsonl_lossy::<Episode>(&layout.episodes_path())
                .into_iter()
                .filter(|episode| {
                    episode_plan_id(episode) == Some(plan_id)
                        && in_run(Some(episode.timestamp.timestamp_millis()))
                })
                .filter(|episode| {
                    tasks.contains(episode.task_id.as_str()) || !is_capture_episode(episode)
                })
                .collect(),
            tool_policies: recorded_tool_policies(&run, plan_id),
            checkout_written: recorded_checkout_writes(&run, plan_id),
            gaming_flagged: recorded_gaming_flags(&run, plan_id),
            verdicts: run
                .verdicts
                .iter()
                .map(|verdict| &verdict.record)
                .filter(|record| record.identity.plan_id == plan_id)
                .cloned()
                .collect(),
            open_tries: recorded_open_tries(&run, plan_id),
        }
    }

    /// Every task id the records mention, the run's verdicts included.
    fn task_ids(&self) -> impl Iterator<Item = &str> {
        self.attempts
            .iter()
            .map(|record| record.task_id.as_str())
            .chain(
                self.gate_failures
                    .iter()
                    .map(|record| record.task_id.as_str()),
            )
            .chain(self.episodes.iter().map(|episode| episode.task_id.as_str()))
            .chain(
                self.verdicts
                    .iter()
                    .map(|record| record.identity.task_id.as_str()),
            )
            .chain(self.open_tries.keys().map(String::as_str))
            .filter(|task_id| !task_id.is_empty())
    }
}

/// Each task's latest try that `plan_id`'s run opened and never settled: its
/// open line in the run's `attempts.jsonl`, with no verdict of the same
/// attempt key (bug-addd24).
fn recorded_open_tries(
    run: &roko_learn::telemetry::report::RunRecords,
    plan_id: &str,
) -> BTreeMap<String, OpenTry> {
    let settled: HashSet<&str> = run
        .verdicts
        .iter()
        .map(|verdict| verdict.record.identity.attempt_key.as_str())
        .collect();
    let now_ms = Utc::now().timestamp_millis();
    let mut open: BTreeMap<String, OpenTry> = BTreeMap::new();
    for line in &run.opens {
        let identity = &line.record.identity;
        if identity.plan_id != plan_id || settled.contains(identity.attempt_key.as_str()) {
            continue;
        }
        let running_for = line.record.attempt_started_at.map(|started| {
            Duration::from_millis(u64::try_from(now_ms.saturating_sub(started)).unwrap_or(0))
        });
        let started = OpenTry {
            number: identity.attempt,
            running_for,
        };
        let latest = open.entry(identity.task_id.clone()).or_insert(started);
        if started.number >= latest.number {
            *latest = started;
        }
    }
    open
}

/// What the event index (`.roko/events-by-run/`) of a run's latest part
/// says of plan `plan_id` while and after it runs. Plan checks and the
/// part's end are lifecycle events there, flushed as they happen.
#[derive(Debug, Default)]
struct RunIndex {
    /// The plan check step started last, when no `plan_check_finished`
    /// followed it (bug-addd24).
    plan_check_running: Option<RunningPlanCheck>,
    /// The plan check step finished last, when no step started after it
    /// (bug-80c642).
    plan_check_finished: Option<FinishedPlanCheck>,
    /// When the part started: its first event, after the index's last
    /// `run_completed` when an earlier part wrote to the same index.
    started_ms: Option<i64>,
    /// How long the part took, when it ended: its `run_completed`'s
    /// `duration_ms`, from when roko accepted it. The run's TIME when its
    /// manifest records no part's run time ([`run_readings`]).
    duration_ms: Option<u64>,
}

impl RunIndex {
    /// Read the event index of `index_run_id` (a run's latest part's: the
    /// run's own id, or the id a resume's events went under) in `workdir`
    /// for plan `plan_id`. It only reads; an index that cannot be read says
    /// nothing.
    fn read(workdir: &Path, plan_id: &str, index_run_id: &str) -> Self {
        let mut index = Self::default();
        let log = RokoLayout::for_project(workdir).events_jsonl_path();
        let Ok(path) = roko_fs::run_index::run_index_path(&log, index_run_id) else {
            return index;
        };
        let Ok(file) = roko_fs::run_index::open_existing_run_index(&path) else {
            return index;
        };
        let mut ended = false;
        // Whether the plan check's steps so far passed, and how long they
        // took.
        let (mut steps_passed, mut steps_ms) = (true, 0_u64);
        for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
            if index.started_ms.is_none() {
                index.started_ms = ts_millis(&line);
            }
            let interesting = [
                "\"plan_check_",
                "\"run_completed\"",
                "\"spec_gate_started\"",
                "\"plan_set_loaded\"",
            ]
            .iter()
            .any(|kind| line.contains(kind));
            if !interesting {
                continue;
            }
            let Ok(event) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match event["type"].as_str() {
                Some("run_completed") => {
                    index.duration_ms = event["duration_ms"].as_u64();
                    ended = true;
                }
                // A resume: the run starts again after it ended.
                Some("spec_gate_started" | "plan_set_loaded") if ended => {
                    index.started_ms = event["ts_millis"].as_i64();
                    index.duration_ms = None;
                    ended = false;
                }
                _ if event["plan_id"].as_str() != Some(plan_id) => {}
                Some("plan_check_started") => {
                    if event["step"].as_u64().is_none_or(|step| step <= 1) {
                        (steps_passed, steps_ms) = (true, 0);
                    }
                    index.plan_check_finished = None;
                    index.plan_check_running = Some(RunningPlanCheck {
                        command: event["command"].as_str().unwrap_or_default().to_string(),
                    });
                }
                Some("plan_check_finished") => {
                    // A failed step ends the check.
                    let passed = event["passed"].as_bool() == Some(true);
                    let last = !passed
                        || event["step"]
                            .as_u64()
                            .zip(event["steps"].as_u64())
                            .is_none_or(|(step, steps)| step >= steps);
                    steps_passed &= passed;
                    steps_ms = steps_ms.saturating_add(event["elapsed_ms"].as_u64().unwrap_or(0));
                    let state = if passed {
                        RowState::Passed
                    } else if event["stopped_by"].is_string() {
                        RowState::Stopped
                    } else {
                        RowState::Failed
                    };
                    index.plan_check_finished = Some(FinishedPlanCheck {
                        command: index
                            .plan_check_running
                            .take()
                            .map(|running| running.command)
                            .unwrap_or_default(),
                        state,
                        reason: event["reason"].as_str().map(str::to_string),
                        elapsed: Duration::from_millis(steps_ms),
                        over: last,
                        passed: last && steps_passed,
                    });
                }
                _ => {}
            }
        }
        index
    }
}

/// The run's readings by the rule every surface shares (gap-9bfb4e): TIME,
/// the sum of its parts' run times, each from when roko accepted it to its
/// end, the running part's until now (bug-29f52f); SPENT, the run's settled
/// spend and what its tries in flight have spent so far; its cap, from its
/// `manifest`; and its checks. A manifest that records no part's run time
/// (one written before parts recorded it) leaves TIME to its latest part's
/// event index: that part's time alone.
fn run_readings(
    workdir: &Path,
    checkpoint: &CheckpointInspection,
    manifest: Option<&roko_learn::telemetry::RunProvenanceManifest>,
    definition: Option<&PlanDefinition>,
    tasks: &[TaskDiagnosis],
    index: &RunIndex,
    running: bool,
) -> RunReadings {
    let now = Utc::now().timestamp_millis();
    let time = manifest
        .and_then(|manifest| manifest.run_time_ms(running.then_some(now)))
        .map(Duration::from_millis)
        .or_else(|| {
            if running {
                index.started_ms.map(|started| {
                    Duration::from_millis(u64::try_from(now.saturating_sub(started)).unwrap_or(0))
                })
            } else {
                index.duration_ms.map(Duration::from_millis)
            }
        });
    // Both parts come from one commit of the checkpoint, which settles a
    // try's spend as its agent's call ends, before its checks run and its
    // verdict closes it: each call counts once, settled or not (bug-80c642).
    let spent_usd = checkpoint.spent_usd();
    let cap_usd = manifest.and_then(|manifest| run_cap_usd(manifest, &checkpoint.manifest.plan_id));
    let (checks_passed, checks_total, plan_checks) = match definition {
        Some(definition) => task_checks(workdir, definition, tasks),
        None => (0, 0, 0),
    };
    RunReadings {
        time,
        spent_usd,
        cap_usd,
        checks_passed,
        checks_total,
        plan_checks,
    }
}

/// What run `manifest` may spend on plan `plan_id`: the cap its latest
/// invocation ran under, raised by `roko plan budget raise` since. `None`
/// when it ran uncapped or its manifest predates the cap.
fn run_cap_usd(
    manifest: &roko_learn::telemetry::RunProvenanceManifest,
    plan_id: &str,
) -> Option<f64> {
    let latest = manifest.invocations.iter().max_by_key(|inv| inv.inv)?;
    let cap = latest.cap_micro_usd.map(micro_to_usd)?;
    let raised = manifest
        .budget_raises
        .iter()
        .filter(|raise| raise.plan_id == plan_id && raise.at >= latest.started_at)
        .map(|raise| raise.to_usd)
        .next_back();
    Some(raised.unwrap_or(cap)).filter(|cap| *cap > 0.0)
}

/// The plan's checks, by the shared rule (the design system's §4.8): every
/// check it has, fixed from the start (each task's verify steps, the
/// workspace's rungs on each task when the plan runs them, and the plan's
/// own checks), and those that passed, each once, on each task's last try.
/// Returns (passed by the tasks, all, the plan's own); the plan's own count
/// once its check passed, which the delivery records.
fn task_checks(
    workdir: &Path,
    definition: &PlanDefinition,
    tasks: &[TaskDiagnosis],
) -> (u32, u32, u32) {
    let rungs = if definition.tasks.meta.runs_workspace_rungs() {
        roko_core::config::loader::load_config_unified(workdir)
            .map(|config| config.gates.required_rungs().count())
            .unwrap_or(0)
    } else {
        0
    };
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let mut passed = 0;
    let mut all = 0;
    for task in &definition.tasks.tasks {
        let checks = count(task.verify.len() + rungs);
        all += checks;
        let Some(diagnosis) = tasks.iter().find(|diagnosis| diagnosis.task_id == task.id) else {
            continue;
        };
        // An open try's checks have not run.
        if diagnosis.open_try.is_some() {
            continue;
        }
        let last = diagnosis.tries.last().and_then(|entry| entry.checks_passed);
        passed += match (diagnosis.state, last) {
            (_, Some(ran)) => ran.min(checks),
            // A task a resume kept, or one recorded before tries counted
            // their checks: it passed them all.
            (TaskState::Completed, None) => checks,
            _ => 0,
        };
    }
    let plan_checks = count(definition.tasks.meta.verify.len());
    (passed, all + plan_checks, plan_checks)
}

/// The `ts_millis` an event index line carries, read without parsing it.
fn ts_millis(line: &str) -> Option<i64> {
    let rest = &line[line.find("\"ts_millis\":")? + "\"ts_millis\":".len()..];
    let digits: String = rest
        .trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// Whether cost record `record` is the spend of writing or revising its
/// plan, which `plan_authoring::AuthoringSpend` attributes to the plan under
/// a pseudo task.
fn is_authoring_spend(record: &CostRecord) -> bool {
    [GENERATION_SPEND_TASK_ID, REVISION_SPEND_TASK_ID].contains(&record.task_id.as_str())
}

/// Whether `episode` records a direct agent call, such as the planner call
/// that wrote the plan, rather than a try of one of the plan's tasks: only
/// a direct call's episode names the kind of task it ran
/// (`agent_episode::build_capture_episode`).
fn is_capture_episode(episode: &Episode) -> bool {
    episode.extra.contains_key("task_kind")
}

/// The tool policies `plan_id`'s attempts recorded in their verdicts in the
/// run's `attempts.jsonl`, `run`, with their task ids, oldest first.
fn recorded_tool_policies(
    run: &roko_learn::telemetry::report::RunRecords,
    plan_id: &str,
) -> Vec<(String, AttemptToolPolicy)> {
    run.verdicts
        .iter()
        .map(|verdict| &verdict.record)
        .filter(|record| record.identity.plan_id == plan_id)
        .filter_map(|record| {
            let policy = record.executed.tool_policy.clone()?;
            let attempt = AttemptToolPolicy {
                attempt: record.identity.attempt,
                model: record.executed.model_dispatched.clone(),
                policy,
            };
            Some((record.identity.task_id.clone(), attempt))
        })
        .collect()
}

/// The paths of the person's checkout that the checks of each task of
/// `plan_id` changed, by task, from their verdicts in `run` (bug-b7d9ad).
fn recorded_checkout_writes(
    run: &roko_learn::telemetry::report::RunRecords,
    plan_id: &str,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut writes: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for write in run.checkout_writes() {
        if write.plan_id == plan_id {
            writes.entry(write.task_id).or_default().extend(write.paths);
        }
    }
    writes
}

/// Why the gaming screen left each task of `plan_id` whose last try in `run`
/// it flagged `unverified`, by task, from their verdicts (find-2ba86d).
fn recorded_gaming_flags(
    run: &roko_learn::telemetry::report::RunRecords,
    plan_id: &str,
) -> BTreeMap<String, String> {
    run.gaming_flags()
        .into_iter()
        .filter(|flag| flag.plan_id == plan_id)
        .map(|flag| (flag.task_id, flag.reason))
        .collect()
}

/// The gate-gaming alerts in `.roko/learn/gate-gaming-alerts.jsonl` that
/// run `run_id` of plan `plan_id` raised, oldest first (backlog 2125). An
/// alert that names its plan is the run's when it names this plan and run
/// (gap-54b2b2). One logged before alerts named them is the run's when it
/// is at or after `since_ms` (all when `None`) for a model the plan's
/// attempts in `records` ran on, as near as such an alert can say.
fn run_gaming_alerts(
    workdir: &Path,
    plan_id: &str,
    run_id: &str,
    records: &RunRecords,
    since_ms: Option<i64>,
) -> Vec<GamingAlert> {
    let models: HashSet<&str> = records
        .attempts
        .iter()
        .map(|record| record.model.as_str())
        .collect();
    let path = RokoLayout::for_project(workdir)
        .learn_dir()
        .join("gate-gaming-alerts.jsonl");
    read_jsonl_lossy::<GamingAlert>(&path)
        .into_iter()
        .filter(|alert| match &alert.plan_id {
            Some(plan) => {
                plan == plan_id && alert.run_id.as_deref().is_none_or(|run| run == run_id)
            }
            None => {
                models.contains(alert.model_slug.as_str())
                    && since_ms.is_none_or(|since| alert.timestamp.timestamp_millis() >= since)
            }
        })
        .collect()
}

/// Report a plan's Graph run from its checkpoint, its `tasks.toml` and the
/// logs Graph task dispatch appended during the run.
fn build_graph_report(
    workdir: &Path,
    plan_id: &str,
    checkpoint: &CheckpointInspection,
    verbose: bool,
) -> DiagnoseReport {
    let mut notes = Vec::new();
    // A run whose process died never wrote its end: it reads interrupted, as
    // serve says it (bug-df0e79).
    let stopped = checkpoint.manifest.status == GraphCheckpointStatus::Running
        && crate::graph_checkpoint::running_checkpoint_has_stopped(
            workdir,
            &checkpoint.manifest.run_id,
        );
    let status = if stopped {
        GraphCheckpointStatus::Interrupted
    } else {
        checkpoint.manifest.status
    };
    let since_ms = checkpoint
        .replaced_at_ms
        .and_then(|ms| i64::try_from(ms).ok());
    let definition = load_plan_definition(workdir, plan_id, &mut notes);
    let plan_tasks: BTreeSet<&str> = definition
        .iter()
        .flat_map(|definition| definition.tasks.tasks.iter())
        .map(|task| task.id.as_str())
        .collect();
    let run_id = &checkpoint.manifest.run_id;
    let records = RunRecords::load(workdir, plan_id, run_id, since_ms, &plan_tasks);
    let gate_gaming_alerts = run_gaming_alerts(workdir, plan_id, run_id, &records, since_ms);
    let tasks = diagnose_tasks(workdir, checkpoint, definition.as_ref(), &records, verbose);
    let resume = definition
        .as_ref()
        .and_then(|definition| resume_info(workdir, plan_id, definition, &mut notes));

    let failed_task = failed_task_info(&tasks);
    let gate_results = unfinished_gate_failures(&tasks, &records);
    let run_state = run_state_summary(&tasks, &records);
    let task_counts = run_tasks(definition.as_ref(), &tasks);

    let running = status == GraphCheckpointStatus::Running;
    let manifest = roko_learn::telemetry::RunProvenanceManifest::load(
        &RokoLayout::for_project(workdir).run_dir(run_id),
    )
    .ok()
    .flatten();
    // The run's latest part's events: under the run's own id, or under the
    // id its resume was indexed under, which the invocation names
    // (gap-1ac9eb, bug-29f52f).
    let index_run_id = manifest
        .as_ref()
        .and_then(roko_learn::telemetry::RunProvenanceManifest::latest_invocation)
        .and_then(|part| part.index_run_id.as_deref())
        .unwrap_or(run_id.as_str());
    let index = RunIndex::read(workdir, plan_id, index_run_id);
    let readings = run_readings(
        workdir,
        checkpoint,
        manifest.as_ref(),
        definition.as_ref(),
        &tasks,
        &index,
        running,
    );

    let git_state = collect_git_state(workdir, plan_id);
    let suggested_recovery =
        graph_recovery_suggestions(status, &tasks, resume.as_ref(), git_state.as_ref());

    DiagnoseReport {
        plan_id: plan_id.to_string(),
        source: ReportSource::GraphCheckpoint,
        graph_run: Some(GraphRunInfo {
            run_id: checkpoint.manifest.run_id.clone(),
            graph_fingerprint: checkpoint.manifest.graph_fingerprint.clone(),
            checkpoint_status: status,
            updated_at: ms_to_rfc3339(checkpoint.manifest.updated_at_ms),
            checkpoint: relative_display(workdir, &checkpoint.paths.manifest),
            tasks: task_counts,
            spent_usd: checkpoint.spent_usd(),
            priced_as: roko_learn::costs_log::run_priced_as(
                &RokoLayout::for_project(workdir).costs_path(),
                run_id,
            ),
            reserved_usd: checkpoint.reserved_micro_usd.map(micro_to_usd),
            earlier_runs_before: checkpoint.replaced_at_ms.and_then(ms_to_rfc3339),
            invalidated_on_resume: checkpoint.invalidated_on_resume.clone(),
        }),
        plan_dir: definition
            .as_ref()
            .map(|definition| relative_display(workdir, &definition.dir)),
        failed_task,
        tasks,
        gate_results,
        gate_gaming_alerts,
        run_state: Some(run_state),
        resume,
        git_state,
        suggested_recovery,
        notes,
        total_cost_usd: collect_total_cost_usd(workdir, plan_id),
        plan_check_failure: crate::graph_checkpoint::recorded_plan_check_failure(workdir, plan_id),
        plan_check_running: index.plan_check_running.filter(|_| running),
        plan_check_finished: index.plan_check_finished.filter(|_| running),
        readings: Some(readings),
    }
}

/// The first task the run failed, with its last error and its most recent
/// episodes.
fn failed_task_info(tasks: &[TaskDiagnosis]) -> Option<FailedTaskInfo> {
    let task = tasks.iter().find(|task| task.state == TaskState::Failed)?;
    let recent = task
        .episode_ids
        .len()
        .saturating_sub(FAILED_TASK_EPISODE_IDS);
    Some(FailedTaskInfo {
        task_id: task.task_id.clone(),
        last_error: task.last_error.clone(),
        files_changed: Vec::new(),
        episode_ids: task.episode_ids[recent..].to_vec(),
    })
}

/// The gate failures the run recorded for the tasks it left failed or
/// unfinished, each with its classified errors.
fn unfinished_gate_failures(tasks: &[TaskDiagnosis], records: &RunRecords) -> Vec<GateResultInfo> {
    let unfinished: HashSet<&str> = tasks
        .iter()
        .filter(|task| matches!(task.state, TaskState::Failed | TaskState::Incomplete))
        .map(|task| task.task_id.as_str())
        .collect();
    records
        .gate_failures
        .iter()
        .filter(|record| unfinished.contains(record.task_id.as_str()))
        .map(|record| GateResultInfo {
            task_id: Some(record.task_id.clone()),
            gate_name: record.gate_name.clone(),
            rung: record.rung,
            passed: false,
            summary: record.summary.clone(),
            duration_ms: 0,
            classified_errors: classify_recorded_failure(record),
        })
        .collect()
}

/// The plan's tasks the run recorded an output for, and all of them
/// ([`GraphRunInfo::tasks`]).
fn run_tasks(definition: Option<&PlanDefinition>, tasks: &[TaskDiagnosis]) -> (usize, usize) {
    (
        tasks
            .iter()
            .filter(|task| task.state == TaskState::Completed)
            .count(),
        definition.map_or(tasks.len(), |definition| definition.tasks.tasks.len()),
    )
}

/// What the run's tasks and calls add up to.
fn run_state_summary(tasks: &[TaskDiagnosis], records: &RunRecords) -> RunStateSummary {
    let ids_in = |state: TaskState| -> Vec<String> {
        tasks
            .iter()
            .filter(|task| task.state == state)
            .map(|task| task.task_id.clone())
            .collect()
    };
    let completed_tasks = ids_in(TaskState::Completed);
    let failed_tasks = ids_in(TaskState::Failed);
    let attempts = &records.attempts;
    RunStateSummary {
        tasks_failed: failed_tasks.len(),
        unpriced_calls: attempts
            .iter()
            .filter(|record| roko_learn::costs_log::is_unpriced(record))
            .count(),
        total_tokens_in: attempts.iter().map(|record| record.input_tokens).sum(),
        total_tokens_out: attempts.iter().map(|record| record.output_tokens).sum(),
        total_agent_calls: attempts.len(),
        completed_tasks,
        failed_tasks,
    }
}

/// Find `plan_id`'s definition the way checkpoints name plans: by leaf
/// directory name under the workspace plans root, inside plan sets too.
fn load_plan_definition(
    workdir: &Path,
    plan_id: &str,
    notes: &mut Vec<String>,
) -> Option<PlanDefinition> {
    let Some(plan_dir) = crate::plan::plan_dirs_by_id(workdir).remove(plan_id) else {
        notes.push(format!(
            "plan '{plan_id}' was not found under {}: tasks are limited to those the run recorded, and there is no resume preview",
            relative_display(workdir, &crate::plan::plans_dir(workdir)),
        ));
        return None;
    };
    let tasks_path = plan_dir.dir.join("tasks.toml");
    match TasksFile::parse(&tasks_path) {
        Ok(tasks) => Some(PlanDefinition {
            dir: plan_dir.dir,
            tasks,
        }),
        Err(error) => {
            notes.push(format!(
                "cannot read {}: {error:#}; tasks are limited to those the run recorded",
                relative_display(workdir, &tasks_path)
            ));
            None
        }
    }
}

/// What `roko plan run <plan dir>` would do with the checkpoint.
fn resume_info(
    workdir: &Path,
    plan_id: &str,
    definition: &PlanDefinition,
    notes: &mut Vec<String>,
) -> Option<ResumeInfo> {
    let plan = Plan {
        id: plan_id.to_string(),
        dir: definition.dir.clone(),
        tasks: definition.tasks.clone(),
    };
    match preview_plan_resume(workdir, &plan, 1, &ResumeOptions::default()) {
        Ok(preview) => Some(ResumeInfo {
            command: format!(
                "roko plan run {}",
                relative_display(workdir, &definition.dir)
            ),
            preview,
        }),
        Err(error) => {
            notes.push(format!("no resume preview: {error:#}"));
            None
        }
    }
}

/// Every task of the plan, as the run left it. An id the run recorded that
/// the plan does not define is not one of its tasks (bug-2e5023): the ids the
/// run recorded stand in for the tasks only when the plan's `tasks.toml`
/// cannot be read.
fn diagnose_tasks(
    workdir: &Path,
    checkpoint: &CheckpointInspection,
    definition: Option<&PlanDefinition>,
    records: &RunRecords,
    verbose: bool,
) -> Vec<TaskDiagnosis> {
    let plan_tasks: &[TaskDef] =
        definition.map_or(&[], |definition| definition.tasks.tasks.as_slice());
    let defined: BTreeMap<&str, &TaskDef> = plan_tasks
        .iter()
        .map(|task| (task.id.as_str(), task))
        .collect();
    let ids: Vec<&str> = if definition.is_some() {
        plan_tasks.iter().map(|task| task.id.as_str()).collect()
    } else {
        let recorded: BTreeSet<&str> = checkpoint
            .recorded
            .keys()
            .map(String::as_str)
            .chain(records.task_ids())
            .collect();
        recorded.into_iter().collect()
    };

    let attempted: HashSet<&str> = records.task_ids().collect();
    let states: BTreeMap<&str, TaskState> = ids
        .iter()
        .map(|&task_id| {
            let state = if checkpoint.recorded.contains_key(task_id) {
                TaskState::Completed
            } else if !attempted.contains(task_id) {
                TaskState::NeverRan
            } else if checkpoint.manifest.status == GraphCheckpointStatus::Failed {
                TaskState::Failed
            } else {
                TaskState::Incomplete
            };
            (task_id, state)
        })
        .collect();

    ids.iter()
        .map(|&task_id| {
            let task = defined.get(task_id).copied();
            let state = states[task_id];
            let attempts = task_attempts(records, task_id);
            let tries = task_tries(workdir, records, task_id, &attempts);
            let gate_failures: Vec<GateFailureInfo> = records
                .gate_failures
                .iter()
                .filter(|record| record.task_id == task_id)
                .map(|record| GateFailureInfo {
                    timestamp: record
                        .timestamp
                        .to_rfc3339_opts(SecondsFormat::Millis, true),
                    gate_name: record.gate_name.clone(),
                    verify_step: verify_step(&record.summary, task),
                    failure_kind: record.failure_kind.clone(),
                    primary_class: record.primary_class.clone(),
                    recommended_action: record.recommended_action.clone(),
                    summary: record.summary.clone(),
                })
                .collect();
            let episode_ids: Vec<String> = records
                .episodes
                .iter()
                .filter(|episode| episode.task_id == task_id)
                .map(episode_id)
                .collect();
            let tool_policies: Vec<AttemptToolPolicy> = records
                .tool_policies
                .iter()
                .filter(|(policy_task, _)| policy_task == task_id)
                .map(|(_, policy)| policy.clone())
                .collect();
            // Listed for every task that did not complete; a completed task's
            // history only with `--verbose`.
            let listed = verbose || state != TaskState::Completed;
            let gate_verdict = checkpoint.recorded.get(task_id).copied().flatten();
            // Why the gaming screen left it unverified, while it stands so
            // (find-2ba86d).
            let gaming_flagged = records
                .gaming_flagged
                .get(task_id)
                .filter(|_| gate_verdict == Some(TaskGateVerdict::Unverified))
                .cloned();
            let mut diagnosis = TaskDiagnosis {
                task_id: task_id.to_string(),
                title: task.map(|task| task.title.clone()),
                state,
                reason: String::new(),
                depends_on: task.map(|task| task.depends_on.clone()).unwrap_or_default(),
                blocked_by: if state == TaskState::NeverRan {
                    blockers(task_id, &defined, &states)
                } else {
                    Vec::new()
                },
                gate_verdict,
                attempt_count: attempts.len(),
                failed_attempts: attempts.iter().filter(|attempt| !attempt.success).count(),
                timed_out_attempts: attempts.iter().filter(|attempt| attempt.timed_out).count(),
                last_error: last_error(records, task_id),
                attempts: if listed { attempts } else { Vec::new() },
                gate_failures: if listed { gate_failures } else { Vec::new() },
                episode_ids: if listed { episode_ids } else { Vec::new() },
                tool_policies: if listed { tool_policies } else { Vec::new() },
                checkout_written: records
                    .checkout_written
                    .get(task_id)
                    .map(|paths| paths.iter().cloned().collect())
                    .unwrap_or_default(),
                gaming_flagged,
                tries,
                open_try: (state != TaskState::Completed)
                    .then(|| records.open_tries.get(task_id).copied())
                    .flatten(),
            };
            diagnosis.reason = describe_task(&diagnosis, checkpoint.manifest.status, &states);
            diagnosis
        })
        .collect()
}

/// `task_id`'s provider attempts, oldest first, each with the failure reason
/// of its episode. An attempt timed out when that reason says so, or when one
/// of its verify steps is recorded as a timeout: a step's authored `fail_msg`
/// keeps its timeout out of the reason.
fn task_attempts(records: &RunRecords, task_id: &str) -> Vec<AttemptInfo> {
    let mut episodes: Vec<&Episode> = records
        .episodes
        .iter()
        .filter(|episode| episode.task_id == task_id)
        .collect();
    let mut step_timeouts: Vec<i64> = records
        .gate_failures
        .iter()
        .filter(|record| {
            record.task_id == task_id && record.failure_kind == GateFailureKind::Timeout
        })
        .map(|record| record.timestamp.timestamp_millis())
        .collect();
    records
        .attempts
        .iter()
        .filter(|record| {
            record.task_id == task_id && !SIDE_CALL_ROLES.contains(&record.role.as_str())
        })
        .map(|record| {
            let ended_ms = rfc3339_ms(&record.timestamp);
            let episode = ended_ms.and_then(|ended_ms| {
                let index = episodes.iter().position(|episode| {
                    episode.success == record.success
                        && (episode.timestamp.timestamp_millis() - ended_ms).abs()
                            <= EPISODE_MATCH_WINDOW_MS
                })?;
                Some(episodes.remove(index))
            });
            let step_timeout = ended_ms
                .filter(|_| !record.success)
                .and_then(|ended_ms| take_step_timeout(&mut step_timeouts, ended_ms));
            let failure_reason = episode
                .and_then(|episode| episode.failure_reason.clone())
                .filter(|reason| !reason.trim().is_empty());
            AttemptInfo {
                timestamp: record.timestamp.clone(),
                model: record.model.clone(),
                provider: record.provider.clone(),
                success: record.success,
                duration_ms: record.duration_ms,
                cost_usd: record.cost_usd,
                cost_source: record.cost_source,
                timed_out: step_timeout.is_some()
                    || failure_reason.as_deref().is_some_and(mentions_timeout),
                failure_reason,
                episode_id: episode.map(episode_id),
            }
        })
        .collect()
}

/// Take from `step_timeouts` the verify step timeout of the failed attempt
/// that ended at `ended_ms`: the first recorded within
/// [`EPISODE_MATCH_WINDOW_MS`] before it. Graph task dispatch records a
/// timed-out step just before its attempt ends.
fn take_step_timeout(step_timeouts: &mut Vec<i64>, ended_ms: i64) -> Option<i64> {
    let index = step_timeouts
        .iter()
        .position(|&at_ms| at_ms <= ended_ms && ended_ms - at_ms <= EPISODE_MATCH_WINDOW_MS)?;
    Some(step_timeouts.remove(index))
}

/// `task_id`'s tries, oldest first (gap-5043c6): one per settled verdict in
/// the run's `attempts.jsonl`, or, for a run that wrote none, one per
/// provider call (`attempts`). A failed try carries the check failure
/// recorded in its time, else the reason its episode gives.
fn task_tries(
    workdir: &Path,
    records: &RunRecords,
    task_id: &str,
    attempts: &[AttemptInfo],
) -> Vec<TryInfo> {
    let failures: Vec<&GateFailureRecord> = records
        .gate_failures
        .iter()
        .filter(|record| record.task_id == task_id)
        .collect();
    let failure_in = |from_ms: Option<i64>, to_ms: Option<i64>| {
        let to_ms = to_ms?;
        failures
            .iter()
            .rfind(|record| {
                let at = record.timestamp.timestamp_millis();
                at <= to_ms + 1_000 && from_ms.is_none_or(|from| at >= from - 1_000)
            })
            .copied()
    };
    let reason_in = |from_ms: Option<i64>, to_ms: Option<i64>| {
        let to_ms = to_ms?;
        records
            .episodes
            .iter()
            .filter(|episode| episode.task_id == task_id && !episode.success)
            .filter(|episode| {
                let at = episode.timestamp.timestamp_millis();
                at <= to_ms + EPISODE_MATCH_WINDOW_MS && from_ms.is_none_or(|from| at >= from)
            })
            .filter_map(|episode| episode.failure_reason.as_deref())
            .filter_map(|reason| reason.lines().map(str::trim).find(|line| !line.is_empty()))
            .next_back()
            .map(str::to_string)
    };
    let mut verdicts: Vec<&AttemptVerdictRecord> = records
        .verdicts
        .iter()
        .filter(|record| record.identity.task_id == task_id)
        .collect();
    verdicts.sort_by_key(|record| record.identity.attempt);
    if !verdicts.is_empty() {
        return verdicts
            .iter()
            .map(|record| {
                let (from, to) = (record.timing.attempt_started_at, record.timing.settled_at);
                let passed = matches!(
                    record.outcome,
                    AttemptOutcome::Passed | AttemptOutcome::AlreadySatisfied
                );
                let mut entry = TryInfo {
                    number: record.identity.attempt,
                    passed,
                    ended: outcome_words(record.outcome).to_string(),
                    elapsed: from
                        .zip(to)
                        .and_then(|(from, to)| u64::try_from(to - from).ok())
                        .map(Duration::from_millis),
                    spent_usd: record.cost.billed_usd.unwrap_or(0.0)
                        + record
                            .helpers
                            .as_ref()
                            .map_or(0.0, |helpers| helpers.cost_usd),
                    model: record
                        .executed
                        .model_reported
                        .clone()
                        .or_else(|| record.executed.model_dispatched.clone()),
                    failed_check: record
                        .steps
                        .iter()
                        .find(|step| step.passed == Some(false))
                        .map(|step| step_check_name(&step.rung)),
                    error: None,
                    output: None,
                    timed_out: record.outcome == AttemptOutcome::Timeout
                        || record.steps.iter().any(|step| step.timed_out),
                    checks_passed: (!record.steps.is_empty())
                        .then(|| {
                            record
                                .steps
                                .iter()
                                .filter(|step| step.passed == Some(true))
                                .count()
                        })
                        .and_then(|passed| u32::try_from(passed).ok()),
                };
                if !passed {
                    match failure_in(from, to) {
                        Some(failure) => entry.take_failure(failure, workdir),
                        None => entry.error = reason_in(from, to),
                    }
                }
                entry
            })
            .collect();
    }
    attempts
        .iter()
        .enumerate()
        .map(|(index, attempt)| {
            let to = rfc3339_ms(&attempt.timestamp);
            let from = to.map(|to| to - i64::try_from(attempt.duration_ms).unwrap_or(0));
            let mut entry = TryInfo {
                number: u32::try_from(index + 1).unwrap_or(u32::MAX),
                passed: attempt.success,
                ended: match (attempt.success, attempt.timed_out) {
                    (true, _) => "passed",
                    (false, true) => "ran out of time",
                    (false, false) => "failed",
                }
                .to_string(),
                elapsed: Some(Duration::from_millis(attempt.duration_ms)),
                spent_usd: attempt.cost_usd,
                model: Some(attempt.model.clone()),
                failed_check: None,
                error: None,
                output: None,
                timed_out: attempt.timed_out,
                checks_passed: None,
            };
            if !attempt.success {
                match failure_in(from, to) {
                    Some(failure) => entry.take_failure(failure, workdir),
                    None => {
                        entry.error = attempt
                            .failure_reason
                            .as_deref()
                            .and_then(|reason| {
                                reason.lines().map(str::trim).find(|line| !line.is_empty())
                            })
                            .map(str::to_string);
                    }
                }
            }
            entry
        })
        .collect()
}

impl TryInfo {
    /// Take the check failure `record` as why this try failed: the check's
    /// name, its error line, and what it printed.
    fn take_failure(&mut self, record: &GateFailureRecord, workdir: &Path) {
        let (check, message, output) = split_failure(&record.summary);
        let prefix = format!("{}/", workdir.display());
        let output = output.map(|output| output.replace(&prefix, ""));
        if self.failed_check.is_none() {
            self.failed_check = check;
        }
        self.error = output
            .as_deref()
            .and_then(run_view::error_line)
            .or_else(|| (!message.is_empty()).then_some(message));
        self.output = output;
        if record.failure_kind == GateFailureKind::Timeout {
            self.timed_out = true;
        }
    }
}

/// How a try ended, in the design system's words.
const fn outcome_words(outcome: AttemptOutcome) -> &'static str {
    match outcome {
        AttemptOutcome::Passed => "passed",
        AttemptOutcome::AlreadySatisfied => "passed: its work was already done",
        AttemptOutcome::Unverified => "not checked",
        AttemptOutcome::ForcedAccept => "accepted with a failed check",
        AttemptOutcome::GateFailed => "a check failed",
        AttemptOutcome::TurnCap => "ran out of turns",
        AttemptOutcome::Timeout => "ran out of time",
        AttemptOutcome::ProviderError => "its provider failed",
        AttemptOutcome::ProviderExhausted => "every provider failed",
        AttemptOutcome::Cancelled => "stopped",
        AttemptOutcome::BudgetExhausted => "the budget ran out",
        AttemptOutcome::WorkspaceError => "its worktree failed",
        AttemptOutcome::PromiseTerminated => "the run ended it",
        AttemptOutcome::HarnessError => "roko failed around it",
        AttemptOutcome::AllRungsSkipped => "no model could take it",
        AttemptOutcome::Abandoned => "did not finish",
    }
}

/// A verdict step's check: `custom:imports` reads `imports`,
/// `verify:1/compile` reads `compile`.
fn step_check_name(rung: &str) -> String {
    let name = rung.rsplit(':').next().unwrap_or(rung);
    name.rsplit('/').next().unwrap_or(name).to_string()
}

/// A recorded check failure (`verify[0:imports]: exit code: 1`, then
/// `---stderr---` and what the check printed) as its check's name, its
/// failure line, and its output without the stream markers.
fn split_failure(summary: &str) -> (Option<String>, String, Option<String>) {
    let (headline, rest) = summary.split_once('\n').unwrap_or((summary, ""));
    let headline = headline.trim();
    let named = headline.starts_with("verify[") || headline.starts_with("rung[");
    let check = named.then(|| run_view::check_name(headline));
    let message = if !named {
        headline
    } else if headline.contains(" (`") {
        headline
            .split_once("`): ")
            .map_or("", |(_, message)| message)
    } else {
        headline
            .split_once("]: ")
            .map_or("", |(_, message)| message)
    };
    let output: Vec<&str> = rest
        .lines()
        .filter(|line| !matches!(line.trim(), "---stdout---" | "---stderr---"))
        .collect();
    let output = output.join("\n");
    let output = output.trim_matches('\n');
    (
        check,
        message.trim().to_string(),
        (!output.trim().is_empty()).then(|| output.to_string()),
    )
}

/// `task_id`'s most recent failure. A verify step failure is preferred over
/// the attempt's failure reason from the same moment: the reason only says
/// how many steps failed, the gate failure names the step.
fn last_error(records: &RunRecords, task_id: &str) -> Option<String> {
    let episode = records
        .episodes
        .iter()
        .filter(|episode| episode.task_id == task_id && !episode.success)
        .filter_map(|episode| {
            let reason = episode.failure_reason.as_deref()?.trim();
            (!reason.is_empty()).then(|| (episode.timestamp.timestamp_millis(), reason))
        })
        .next_back();
    let gate_failure = records
        .gate_failures
        .iter()
        .filter(|record| record.task_id == task_id)
        .map(|record| (record.timestamp.timestamp_millis(), record.summary.as_str()))
        .next_back();
    let (_, error) = match (episode, gate_failure) {
        (Some(episode), Some(gate_failure))
            if episode.0 > gate_failure.0 + EPISODE_MATCH_WINDOW_MS =>
        {
            episode
        }
        (_, Some(gate_failure)) => gate_failure,
        (Some(episode), None) => episode,
        (None, None) => return None,
    };
    Some(error.to_string())
}

/// The tasks that did not complete and that never-ran `task_id` waits on,
/// directly or through dependencies that never ran either.
fn blockers(
    task_id: &str,
    tasks: &BTreeMap<&str, &TaskDef>,
    states: &BTreeMap<&str, TaskState>,
) -> Vec<String> {
    let mut found = BTreeSet::new();
    let mut seen = HashSet::new();
    let mut pending = vec![task_id];
    while let Some(current) = pending.pop() {
        let Some(task) = tasks.get(current) else {
            continue;
        };
        for dependency in &task.depends_on {
            if !seen.insert(dependency.as_str()) {
                continue;
            }
            match states.get(dependency.as_str()) {
                Some(TaskState::Failed | TaskState::Incomplete) => {
                    found.insert(dependency.clone());
                }
                Some(TaskState::NeverRan) => pending.push(dependency),
                Some(TaskState::Completed) | None => {}
            }
        }
    }
    found.into_iter().collect()
}

/// One line saying why `task` is in its state.
fn describe_task(
    task: &TaskDiagnosis,
    status: GraphCheckpointStatus,
    states: &BTreeMap<&str, TaskState>,
) -> String {
    let timed_out = if task.timed_out_attempts > 0 {
        format!(" ({} timed out)", task.timed_out_attempts)
    } else {
        String::new()
    };
    let attempts = if task.attempt_count > 0 {
        format!(
            " after {} attempt{}{timed_out}",
            task.attempt_count,
            plural(task.attempt_count)
        )
    } else {
        String::new()
    };
    let last_error = task.last_error.as_deref().map_or_else(
        || "; no failure reason was recorded".to_string(),
        |error| format!("; last error: {error}"),
    );
    match task.state {
        TaskState::Completed => {
            let retries = if task.failed_attempts > 0 {
                format!(
                    " after {} failed attempt{}{timed_out}",
                    task.failed_attempts,
                    plural(task.failed_attempts)
                )
            } else {
                String::new()
            };
            // The person's checkout changed while it ran, not its own tree:
            // through its checks or a command its agent ran (bug-b7d9ad,
            // reg-d2deba).
            let written = (!task.checkout_written.is_empty()).then(|| {
                let paths: Vec<String> = task
                    .checkout_written
                    .iter()
                    .map(|path| format!("`{path}`"))
                    .collect();
                format!(
                    "your checkout changed while it ran, not its own worktree: {}",
                    paths.join(", ")
                )
            });
            let verdict = match (task.gate_verdict, &task.gaming_flagged, &written) {
                // Its checks passed, but the gaming screen flagged its change
                // (find-2ba86d): its verdict says why.
                (Some(TaskGateVerdict::Unverified), Some(reason), written) => match written {
                    Some(written) => format!("; unverified: {reason}; {written}"),
                    None => format!("; unverified: {reason}"),
                },
                (Some(TaskGateVerdict::Unverified), None, Some(written)) => {
                    format!("; unverified: it changed nothing in its own tree, and {written}")
                }
                (verdict, _, written) => {
                    let verdict = match verdict {
                        Some(TaskGateVerdict::Passed) => "; its verify steps passed",
                        Some(TaskGateVerdict::PassedWithPreexistingFailures) => {
                            "; its verify steps passed, apart from tests that failed before the run"
                        }
                        Some(TaskGateVerdict::AlreadySatisfied) => {
                            "; it changed nothing, and its verify steps passed on the tree as it was"
                        }
                        Some(TaskGateVerdict::Unverified) => "; it has no verify steps",
                        Some(TaskGateVerdict::ForcedAccept) => {
                            "; its verify steps failed and it was force-accepted, so a resume runs \
                             it again"
                        }
                        None => "",
                    };
                    match written {
                        Some(written) => format!("{verdict}; {written}"),
                        None => verdict.to_string(),
                    }
                }
            };
            format!("completed{retries}{verdict}")
        }
        TaskState::Failed => format!("failed{attempts}{last_error}"),
        TaskState::Incomplete => format!(
            "did not complete{attempts}, and the run is {}{last_error}",
            status.as_str()
        ),
        TaskState::NeverRan if !task.blocked_by.is_empty() => {
            let all_failed = task
                .blocked_by
                .iter()
                .all(|blocker| states.get(blocker.as_str()) == Some(&TaskState::Failed));
            format!(
                "never ran: {} {} {}",
                if task.blocked_by.len() == 1 {
                    "dependency"
                } else {
                    "dependencies"
                },
                task.blocked_by.join(", "),
                if all_failed {
                    "failed"
                } else {
                    "did not complete"
                }
            )
        }
        TaskState::NeverRan => match status {
            GraphCheckpointStatus::Running => "has not started".to_string(),
            GraphCheckpointStatus::Succeeded => {
                "never ran: the recorded run did not include it".to_string()
            }
            _ => "never ran: the run stopped before it started".to_string(),
        },
    }
}

/// The verify step named by a Graph verify failure summary, which starts
/// with `verify[<index>]` or `verify[<index>:<phase>]`.
fn verify_step(summary: &str, task: Option<&TaskDef>) -> Option<VerifyStepInfo> {
    static LABEL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^verify\[(\d+)(?::([^\]]*))?\]").expect("valid regex"));
    let captures = LABEL.captures(summary.trim_start())?;
    let index: usize = captures.get(1)?.as_str().parse().ok()?;
    Some(VerifyStepInfo {
        index,
        phase: captures
            .get(2)
            .map(|phase| phase.as_str().to_string())
            .filter(|phase| !phase.is_empty()),
        command: task
            .and_then(|task| task.verify.get(index))
            .map(|step| step.command.clone()),
    })
}

/// Classify a recorded Graph gate failure by the class the gate recorded.
fn classify_recorded_failure(record: &GateFailureRecord) -> Vec<ClassifiedError> {
    // The first line names the step and its failure message; the output that
    // follows may mention anything.
    let headline = record.summary.lines().next().unwrap_or_default();
    let class = match record.primary_class {
        FailureClass::SyntaxError
        | FailureClass::ImportError
        | FailureClass::TypeError
        | FailureClass::MissingDependencyOrFeature
        | FailureClass::BorrowOrLifetime => ErrorClass::CompileError,
        FailureClass::TestExpectationFailure => ErrorClass::TestFailure,
        _ if record.failure_kind == GateFailureKind::Timeout => ErrorClass::Timeout,
        _ if mentions_timeout(headline) => ErrorClass::Timeout,
        _ => ErrorClass::Unknown,
    };
    vec![ClassifiedError {
        error_class: class,
        file: None,
        line: None,
        error_summary: term_style::truncate(headline, 200),
        suggestion: suggestion_for(class),
    }]
}

/// Recovery steps for a Graph run.
fn graph_recovery_suggestions(
    status: GraphCheckpointStatus,
    tasks: &[TaskDiagnosis],
    resume: Option<&ResumeInfo>,
    git_state: Option<&GitStateInfo>,
) -> Vec<String> {
    let mut suggestions = Vec::new();
    let unfinished: Vec<&TaskDiagnosis> = tasks
        .iter()
        .filter(|task| matches!(task.state, TaskState::Failed | TaskState::Incomplete))
        .collect();
    for task in &unfinished {
        let task_id = &task.task_id;
        if task.timed_out_attempts > 0 {
            // A verify step that ran out of time has a limit of its own.
            let verify_step_timed_out = task
                .gate_failures
                .iter()
                .any(|failure| failure.failure_kind == GateFailureKind::Timeout);
            let limit = if verify_step_timed_out {
                "the task's `timeout_secs` or its verify step's `timeout_ms`,"
            } else {
                "the task's `timeout_secs`"
            };
            suggestions.push(format!(
                "{task_id}: {} attempt{} timed out; raise {limit} or split the task.",
                task.timed_out_attempts,
                plural(task.timed_out_attempts)
            ));
        }
        if let Some(failure) = task.gate_failures.last() {
            let step = failure.verify_step.as_ref().map_or_else(
                || "a verify step".to_string(),
                |step| format!("verify step {}", step.label()),
            );
            let class = enum_label(&failure.primary_class);
            match failure.recommended_action {
                GateFailureAction::Blocked => suggestions.push(format!(
                    "{task_id}: {step} is blocked by its environment ({class}); fix that before running the task again."
                )),
                GateFailureAction::NeedsReplan => suggestions.push(format!(
                    "{task_id}: {step} failed in a way the gate says needs a revised plan ({class})."
                )),
                GateFailureAction::NeedsHuman => suggestions.push(format!(
                    "{task_id}: {step} needs human input before the task runs again ({class})."
                )),
                GateFailureAction::Retry => {}
            }
            if let Some(command) = failure
                .verify_step
                .as_ref()
                .and_then(|step| step.command.as_deref())
            {
                suggestions.push(format!(
                    "{task_id}: reproduce the failing {step} with `{command}`"
                ));
            }
        } else if task.failed_attempts > 0 && task.last_error.is_none() {
            suggestions.push(format!(
                "{task_id}: no failure reason was recorded for its failed attempts; check the `roko plan run` output of this run."
            ));
        }
    }
    if status == GraphCheckpointStatus::Failed && unfinished.is_empty() {
        suggestions.push(
            "No task failure was recorded for this run, so the plan failed outside its tasks; check the `roko plan run` output."
                .to_string(),
        );
    }
    if status == GraphCheckpointStatus::Running {
        suggestions.push(
            "The checkpoint still says `running`. If no `roko plan run` is active for this plan, the run stopped without recording an outcome."
                .to_string(),
        );
    }
    if status != GraphCheckpointStatus::Succeeded
        && let Some(resume) = resume
    {
        suggestions.push(resume_suggestion(resume));
    }
    if git_state.is_some_and(|git| git.has_uncommitted_changes) {
        suggestions.push(
            "Uncommitted changes detected. Consider committing or stashing before retry."
                .to_string(),
        );
    }
    if suggestions.is_empty() && status == GraphCheckpointStatus::Succeeded {
        suggestions.push("Plan completed successfully. No recovery needed.".to_string());
    }
    suggestions
}

/// How re-running the plan continues from its checkpoint.
fn resume_suggestion(resume: &ResumeInfo) -> String {
    let command = &resume.command;
    let preview = &resume.preview;
    let tasks = |tasks: &[String]| {
        if tasks.is_empty() {
            "nothing".to_string()
        } else {
            tasks.join(", ")
        }
    };
    let reason = preview.reason.as_deref().unwrap_or("see `--dry-run`");
    match preview.action {
        ResumeAction::Resume => format!(
            "Resume with `{command}`: it restores {} and runs {}.",
            tasks(&preview.restored_tasks),
            tasks(&preview.tasks_to_run)
        ),
        ResumeAction::Refuse => format!("`{command}` cannot resume this checkpoint: {reason}."),
        ResumeAction::Archive => {
            format!("`{command}` archives this checkpoint and runs every task: {reason}.")
        }
        ResumeAction::Start => format!("Run the plan with `{command}`."),
    }
}

fn collect_git_state(workdir: &Path, plan_id: &str) -> Option<GitStateInfo> {
    let current_branch = run_git(workdir, &["rev-parse", "--abbrev-ref", "HEAD"]);
    let has_uncommitted = run_git(workdir, &["status", "--porcelain"])
        .map(|out| !out.trim().is_empty())
        .unwrap_or(false);

    // Check if a branch matching the plan id exists
    let plan_branch_exists = run_git(workdir, &["branch", "--list", &format!("*{plan_id}*")])
        .map(|out| !out.trim().is_empty())
        .unwrap_or(false);

    Some(GitStateInfo {
        current_branch,
        has_uncommitted_changes: has_uncommitted,
        plan_branch_exists,
    })
}

/// The trimmed output of `git <args>` in `workdir`, when it succeeds. A
/// report only reads (bug-62760a): without `--no-optional-locks`,
/// `git status` refreshes the index's stat cache and writes `.git/index`.
fn run_git(workdir: &Path, args: &[&str]) -> Option<String> {
    ProcessCommand::new("git")
        .arg("--no-optional-locks")
        .args(args)
        .current_dir(workdir)
        .output()
        .ok()
        .and_then(|out| {
            if out.status.success() {
                String::from_utf8(out.stdout)
                    .ok()
                    .map(|s| s.trim().to_string())
            } else {
                None
            }
        })
}

// ---------------------------------------------------------------------------
// Error classification
// ---------------------------------------------------------------------------

fn suggestion_for(class: ErrorClass) -> Option<String> {
    Some(
        match class {
            ErrorClass::CompileError => {
                "Fix the type/syntax error and rerun `cargo build --workspace`."
            }
            ErrorClass::TestFailure => {
                "Inspect the failing test assertion and rerun `cargo test --workspace`."
            }
            ErrorClass::LintWarning => {
                "Address the clippy/lint issue and rerun `cargo clippy --workspace --no-deps -- -D warnings`."
            }
            ErrorClass::LinkError => {
                "Check for missing native libraries or duplicate symbol definitions."
            }
            ErrorClass::RuntimePanic => {
                "Examine the panic message and add appropriate error handling."
            }
            ErrorClass::Timeout => "Consider increasing timeout or optimizing the operation.",
            ErrorClass::Unknown => return None,
        }
        .to_string(),
    )
}

/// Whether a failure reason says the attempt or step ran out of time.
fn mentions_timeout(text: &str) -> bool {
    text.to_ascii_lowercase().contains("timed out")
}

/// The snake_case name a gate failure enum serializes to.
pub(crate) fn enum_label(value: &impl Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Log helpers
// ---------------------------------------------------------------------------

/// Every line of a JSONL file that parses as `T`. Blank and malformed lines
/// are skipped; a missing file has no records.
fn read_jsonl_lossy<T: DeserializeOwned>(path: &Path) -> Vec<T> {
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    std::io::BufReader::new(file)
        .split(b'\n')
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_slice(&line).ok())
        .collect()
}

/// Plan an episode belongs to; Graph task dispatch records it in `extra`.
fn episode_plan_id(episode: &Episode) -> Option<&str> {
    episode.extra.get("plan_id").and_then(Value::as_str)
}

/// An episode's id: `id`, else the deprecated `episode_id`.
fn episode_id(episode: &Episode) -> String {
    if episode.id.is_empty() {
        episode.episode_id.clone()
    } else {
        episode.id.clone()
    }
}

/// Unix milliseconds of an RFC 3339 timestamp.
fn rfc3339_ms(timestamp: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(timestamp)
        .ok()
        .map(|at| at.timestamp_millis())
}

/// RFC 3339 UTC form of Unix milliseconds.
fn ms_to_rfc3339(ms: u128) -> Option<String> {
    DateTime::<Utc>::from_timestamp_millis(i64::try_from(ms).ok()?)
        .map(|at| at.to_rfc3339_opts(SecondsFormat::Millis, true))
}

fn micro_to_usd(micro_usd: u64) -> f64 {
    micro_usd as f64 / 1_000_000.0
}

/// `path` relative to `workdir` when it lies inside it.
fn relative_display(workdir: &Path, path: &Path) -> String {
    path.strip_prefix(workdir)
        .unwrap_or(path)
        .display()
        .to_string()
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

// ---------------------------------------------------------------------------
// The plan's cost over its runs
// ---------------------------------------------------------------------------

/// What `plan_id`'s calls have cost over every recorded run: the priced rows
/// of the cost ledger (`.roko/learn/costs.jsonl`) that name the plan, as
/// `roko show` sums them. `None` when the ledger has no row of the plan.
fn collect_total_cost_usd(workdir: &Path, plan_id: &str) -> Option<f64> {
    let calls: Vec<roko_learn::costs_db::CostRecord> =
        read_jsonl_lossy(&RokoLayout::for_project(workdir).costs_path())
            .into_iter()
            .filter(|call: &roko_learn::costs_db::CostRecord| call.plan_id == plan_id)
            .collect();
    (!calls.is_empty()).then(|| {
        calls
            .iter()
            .filter(|call| !roko_learn::costs_log::is_unpriced(call))
            .map(|call| call.cost_usd)
            .sum()
    })
}

// ---------------------------------------------------------------------------
// Text output
// ---------------------------------------------------------------------------

/// The report for a person, without colour: [`render_lines`] in
/// [`Style::plain`]. `--json` prints the report itself.
pub fn render_text(report: &DiagnoseReport, verbose: bool) -> String {
    let now_ms = Utc::now().timestamp_millis();
    let mut out = render_lines(report, verbose, Style::plain(), now_ms).join("\n");
    out.push('\n');
    out
}

/// What `roko diagnose` prints (gap-5043c6), in roko's design system: the
/// plan, how its run ended, when, and what it spent; its tasks as the run's
/// own table shows them, each that did not pass (with `verbose`, each that
/// ran) followed by its check, a line per try and what the check printed,
/// once; then the one thing to do next, as a command to paste.
#[must_use]
pub fn render_lines(
    report: &DiagnoseReport,
    verbose: bool,
    style: Style,
    now_ms: i64,
) -> Vec<String> {
    let Some(run) = &report.graph_run else {
        // Every report `build_report` makes has a Graph run; one built
        // without shows its plan alone.
        let title = format!("diagnose {}", style.bold(&report.plan_id));
        return term_style::header(style, &title, "no run on record");
    };
    let dot = format!(" {} ", style.glyph(Glyph::Dot));
    let state = state_words(run.checkpoint_status);
    let mut facts: Vec<String> = report.plan_dir.iter().cloned().collect();
    facts.push(match run.updated_at.as_deref().and_then(rfc3339_ms) {
        Some(at) if run.checkpoint_status != GraphCheckpointStatus::Running => {
            format!("{state} {}", crate::status_view::ago(at, now_ms))
        }
        _ => state.to_string(),
    });
    let (done, all) = run.tasks;
    facts.push(format!(
        "{done}/{all} {}",
        if all == 1 { "task" } else { "tasks" }
    ));
    // SPENT by the rule every surface shares (bug-80c642).
    if let Some(spent) = report
        .readings
        .as_ref()
        .and_then(|readings| readings.spent_usd)
        .or(run.spent_usd)
    {
        facts.push(term_style::money(spent));
    }
    let title = format!("diagnose {}", style.bold(&report.plan_id));
    let mut out = term_style::header(style, &title, &facts.join(&dot));
    // A spend that holds estimates says so; its number is SPENT's (gap-fc9855).
    if let Some(note) = crate::status_view::estimate_note(&run.priced_as) {
        out.insert(2, format!("  {}", style.paint(Role::Dim, note)));
    }
    // Calls whose cost is unknown, which the spend leaves out (gap-2bec05).
    if let Some(run_state) = report
        .run_state
        .as_ref()
        .filter(|run| run.unpriced_calls > 0)
    {
        let unpriced = run_state.unpriced_calls;
        let calls = run_state.total_agent_calls.max(unpriced);
        let (has, it) = if unpriced == 1 {
            ("has", "it")
        } else {
            ("have", "them")
        };
        let line =
            format!("{unpriced} of {calls} calls {has} no known price; the spend leaves {it} out.");
        out.insert(2, format!("  {}", style.paint(Role::Dim, line)));
    }

    let now = Instant::now();
    let model = run_model(report, now);
    let indent = " ".repeat(run_view::detail_indent(&model, style));
    for (index, task) in report.tasks.iter().enumerate() {
        out.extend(run_view::task_block(&model, index, style, now));
        out.extend(task_details(task, verbose, style, &indent));
    }
    out.extend(run_view::plan_check_block(
        &model,
        &report.plan_id,
        style,
        now,
    ));

    let mut notes = Vec::new();
    for alert in &report.gate_gaming_alerts {
        let at = alert.timestamp.to_rfc3339_opts(SecondsFormat::Secs, true);
        notes.push(format!(
            "  {} {at} {}",
            style.paint(Role::You, style.glyph(Glyph::Warning)),
            alert.summary()
        ));
    }
    if report
        .git_state
        .as_ref()
        .is_some_and(|git| git.has_uncommitted_changes)
    {
        notes.push(format!(
            "  {}",
            style.paint(
                Role::Dim,
                "Your checkout has uncommitted changes: a run starts from your last commit."
            )
        ));
    }
    for note in &report.notes {
        notes.push(format!("  {}", style.paint(Role::Dim, note)));
    }
    if !notes.is_empty() {
        out.push(String::new());
        out.extend(notes);
    }
    out.extend(next_block(report, style));
    out
}

/// A Graph checkpoint's status, in the design system's words.
const fn state_words(status: GraphCheckpointStatus) -> &'static str {
    match status {
        GraphCheckpointStatus::Running => "running",
        GraphCheckpointStatus::Succeeded => "done",
        GraphCheckpointStatus::Unverified => "not checked",
        GraphCheckpointStatus::Failed => "failed",
        GraphCheckpointStatus::Cancelled => "stopped",
        GraphCheckpointStatus::Interrupted => "interrupted",
    }
}

/// The report's tasks as the run's own table shows them (gap-5043c6): each
/// task's state, tries, time and spend; for one that failed, the check its
/// last try failed and the check's error; for one that passed on a later
/// try, the failure before; for one that did not run, the task it waited
/// on; and the plan check, when it failed. `roko plan status` shows the
/// same table.
#[must_use]
pub fn run_model(report: &DiagnoseReport, now: Instant) -> RunModel {
    let header = RunHeader {
        plans: vec![PlanTasks {
            plan_id: report.plan_id.clone(),
            tasks: report
                .tasks
                .iter()
                .map(|task| {
                    let title = task.title.as_deref().unwrap_or("(not in tasks.toml)");
                    (task.task_id.clone(), title.to_string())
                })
                .collect(),
        }],
        parallel: 1,
        ..RunHeader::default()
    };
    let mut model = RunModel::new(header, now);
    let running = report
        .graph_run
        .as_ref()
        .is_some_and(|run| run.checkpoint_status == GraphCheckpointStatus::Running);
    let label = |task_id: &str| {
        report
            .tasks
            .iter()
            .position(|task| task.task_id == task_id)
            .map_or_else(
                || task_id.to_string(),
                |index| format!("task {}", index + 1),
            )
    };
    let blocked_by_failure = |task: &TaskDiagnosis| {
        task.blocked_by.iter().all(|blocker| {
            report
                .tasks
                .iter()
                .any(|other| other.task_id == *blocker && other.state == TaskState::Failed)
        })
    };
    for (row, task) in model.tasks.iter_mut().zip(&report.tasks) {
        let state = match task.state {
            TaskState::Completed if task.gate_verdict == Some(TaskGateVerdict::Unverified) => {
                RowState::NotChecked
            }
            TaskState::Completed => RowState::Passed,
            TaskState::Failed => RowState::Failed,
            TaskState::Incomplete if running => RowState::Running,
            TaskState::Incomplete => RowState::Stopped,
            // It did not run because a task it needs failed; one that waits
            // on a task the run stopped in is waiting still.
            TaskState::NeverRan if !task.blocked_by.is_empty() && blocked_by_failure(task) => {
                RowState::Skipped
            }
            TaskState::NeverRan => RowState::Waiting,
        };
        let tries = &task.tries;
        let spent = tries.iter().map(|entry| entry.spent_usd).sum();
        let elapsed = tries
            .iter()
            .filter_map(|entry| entry.elapsed)
            .sum::<Duration>();
        let elapsed = (!tries.is_empty()).then_some(elapsed);
        let count = u32::try_from(tries.len()).unwrap_or(u32::MAX);
        // A try that is open is the task's latest (bug-addd24).
        let count = task.open_try.map_or(count, |open| count.max(open.number));
        row.set_recorded(state, count, elapsed, spent, now);
        let first_failed = tries.iter().find(|entry| !entry.passed);
        let last_failed = tries.iter().rev().find(|entry| !entry.passed);
        match state {
            RowState::Failed => {
                // The check and its error; a try that failed no check says
                // what stopped it.
                row.failed_check = last_failed.and_then(|entry| entry.failed_check.clone());
                row.failure = last_failed.and_then(|entry| {
                    entry
                        .error
                        .clone()
                        .or_else(|| entry.failed_check.is_none().then(|| entry.ended.clone()))
                });
            }
            RowState::Passed if tries.len() > 1 => {
                row.retry_note = first_failed.map(|entry| match &entry.failed_check {
                    Some(check) => format!("try {}: check {check} failed", entry.number),
                    None => format!("try {}: {}", entry.number, entry.ended),
                });
            }
            RowState::Skipped => {
                let by: Vec<String> = task.blocked_by.iter().map(|id| label(id)).collect();
                row.failure = Some(format!(
                    "{} did not pass, so it did not run",
                    term_style::listed(&by)
                ));
            }
            // How long its open try has run (bug-addd24).
            RowState::Running => {
                row.activity = Some(match task.open_try.and_then(|open| open.running_for) {
                    Some(running_for) => {
                        format!("running · {}", term_style::duration(running_for))
                    }
                    None => "running".to_string(),
                });
            }
            _ => {}
        }
    }
    // The plan check running now supersedes one that failed before it
    // (bug-addd24).
    if let Some(check) = &report.plan_check_running {
        model.plan_checks.push(PlanCheckRow::recorded(
            &report.plan_id,
            "plan check",
            &check.command,
            RowState::Running,
            None,
            None,
        ));
    } else if let Some(reason) = &report.plan_check_failure {
        model.plan_checks.push(PlanCheckRow::recorded(
            &report.plan_id,
            "plan check",
            "",
            RowState::Failed,
            Some(reason.clone()),
            None,
        ));
    } else if let Some(check) = &report.plan_check_finished {
        // Until the delivery records the check, its last step says how it
        // went (bug-80c642).
        model.plan_checks.push(PlanCheckRow::recorded(
            &report.plan_id,
            "plan check",
            &check.command,
            check.state,
            check.reason.clone(),
            Some(check.elapsed),
        ));
    }
    model
}

/// What the table's line of `task` leaves out: for a task that did not pass
/// (with `verbose`, each that ran) its check and the command it runs, a line
/// per try, and what the check printed on its last failed try; why it was
/// not checked; what it changed in the person's checkout; and its tries'
/// tool policies.
fn task_details(task: &TaskDiagnosis, verbose: bool, style: Style, indent: &str) -> Vec<String> {
    let mut out = Vec::new();
    let room = style.width().saturating_sub(indent.len() + 1);
    let cut = |text: &str| {
        if style.live() {
            term_style::truncate(text, room)
        } else {
            text.to_string()
        }
    };
    let dim = |text: &str| format!("{indent}{}", style.paint(Role::Dim, cut(text)));
    let unverified = task.gate_verdict == Some(TaskGateVerdict::Unverified);
    if unverified {
        out.push(dim(&task.gaming_flagged.as_deref().map_or_else(
            || "nothing checked its work: it has no check".to_string(),
            |reason| format!("not checked: {reason}"),
        )));
    }
    // The person's checkout changed while it ran, not its own tree: through
    // its checks or a command its agent ran (bug-b7d9ad, reg-d2deba).
    if !task.checkout_written.is_empty() {
        out.push(dim(&format!(
            "your checkout changed while it ran, not its own worktree: {}",
            task.checkout_written.join(", ")
        )));
    }
    let unfinished = matches!(task.state, TaskState::Failed | TaskState::Incomplete);
    if task.tries.is_empty() || !(verbose || unfinished || unverified) {
        return out;
    }
    let last_failed = task.tries.iter().rev().find(|entry| !entry.passed);
    let command = task
        .gate_failures
        .last()
        .and_then(|failure| failure.verify_step.as_ref())
        .and_then(|step| step.command.as_deref());
    if let (Some(check), Some(command)) = (
        last_failed.and_then(|entry| entry.failed_check.as_deref()),
        command,
    ) {
        out.push(dim(&format!("check {check} runs: {command}")));
    }
    let number_w = task
        .tries
        .iter()
        .map(|entry| entry.number.to_string().len())
        .max()
        .unwrap_or(1);
    let model_w = task
        .tries
        .iter()
        .map(|entry| entry.model.as_deref().map_or(0, str::len))
        .max()
        .unwrap_or(0);
    let headline = last_failed.and_then(|entry| entry.failed_check.as_deref());
    for entry in &task.tries {
        let said = match (&entry.error, entry.failed_check.as_deref()) {
            _ if entry.passed => entry.ended.clone(),
            _ if entry.timed_out => "ran out of time".to_string(),
            (Some(error), Some(check)) if Some(check) != headline => {
                format!("check {check}: {error}")
            }
            (Some(error), _) => error.clone(),
            (None, Some(check)) => format!("check {check} failed"),
            (None, None) => entry.ended.clone(),
        };
        let line = format!(
            "try {:<number_w$}  {}  {}  {}  {said}",
            entry.number,
            term_style::pad_left(
                &entry.elapsed.map(term_style::duration).unwrap_or_default(),
                7
            ),
            term_style::pad_left(&term_style::money(entry.spent_usd), 6),
            term_style::pad(entry.model.as_deref().unwrap_or_default(), model_w),
        );
        out.push(format!("{indent}{}", cut(&line)));
    }
    if let Some(entry) = last_failed.filter(|entry| entry.output.is_some()) {
        let output = entry.output.as_deref().unwrap_or_default();
        let lines: Vec<&str> = output.lines().collect();
        let skip = lines.len().saturating_sub(OUTPUT_LINES);
        let check = entry
            .failed_check
            .as_deref()
            .map_or_else(|| "the check".to_string(), |check| format!("check {check}"));
        out.push(String::new());
        out.push(format!(
            "{indent}What {check} printed on try {}:",
            entry.number
        ));
        if skip > 0 {
            out.push(dim(&format!("({skip} earlier lines left out)")));
        }
        let bar = style.paint(Role::Dim, "│");
        let room = room.saturating_sub(2);
        for line in &lines[skip..] {
            let line = if style.live() {
                term_style::truncate(line, room)
            } else {
                (*line).to_string()
            };
            out.push(format!("{indent}{bar} {line}").trim_end().to_string());
        }
    }
    for policy in &task.tool_policies {
        out.extend(tool_policy_lines(policy, style, indent));
    }
    out
}

/// One try's tool policy: what its contract asked for, what its provider
/// enforced, and the operation it was stopped at.
fn tool_policy_lines(policy: &AttemptToolPolicy, style: Style, indent: &str) -> Vec<String> {
    let (attempt, record) = (policy.attempt, &policy.policy);
    let model = policy.model.as_deref().unwrap_or("an unrecorded model");
    let enforcement = &record.enforcement;
    let mut out = vec![format!(
        "{indent}try {attempt} on {model}: tool policy enforced by {enforcement}"
    )];
    let mut asked = Vec::new();
    if let Some(allowed) = &record.allowed_tools {
        asked.push(format!("allow only [{}]", allowed.join(", ")));
    }
    if !record.forbidden_tools.is_empty() {
        asked.push(format!("forbid {}", record.forbidden_tools.join(", ")));
    }
    let mut enforced = Vec::new();
    if !record.denied_operations.is_empty() {
        enforced.push(format!("deny {}", record.denied_operations.join(", ")));
    }
    if record.network_off {
        enforced.push("network off".to_string());
    }
    for (label, parts) in [("asked", asked), ("enforced", enforced)] {
        if !parts.is_empty() {
            let line = format!("{label}: {}", parts.join("; "));
            out.push(format!("{indent}  {}", style.paint(Role::Dim, line)));
        }
    }
    if let Some(denial) = &record.denial {
        let line = format!("stopped at: {denial}");
        out.push(format!("{indent}  {}", style.paint(Role::Dim, line)));
    }
    out
}

/// What to do next: the command that runs the plan again, what it keeps and
/// runs, and, for a task that failed, what to change first.
fn next_block(report: &DiagnoseReport, style: Style) -> Vec<String> {
    let status = report.graph_run.as_ref().map(|run| run.checkpoint_status);
    let Some(dir) = report.plan_dir.as_deref() else {
        return Vec::new();
    };
    let label = |task_id: &str| {
        report
            .tasks
            .iter()
            .position(|task| task.task_id == task_id)
            .map_or_else(
                || task_id.to_string(),
                |index| format!("task {}", index + 1),
            )
    };
    let labels =
        |ids: &[String]| term_style::listed(&ids.iter().map(|id| label(id)).collect::<Vec<_>>());
    let (command, does) = match status {
        Some(GraphCheckpointStatus::Succeeded) => {
            let line = "Nothing failed in this run.";
            return vec![String::new(), format!("  {}", style.paint(Role::Dim, line))];
        }
        None => return Vec::new(),
        Some(GraphCheckpointStatus::Running) => ("roko dashboard".to_string(), None),
        _ => match report
            .resume
            .as_ref()
            .map(|resume| (resume.preview.action, &resume.preview))
        {
            Some((ResumeAction::Refuse, preview)) => (
                format!("roko run {dir} --fresh"),
                Some(format!(
                    "It starts over: the run can't carry on ({}).",
                    preview
                        .reason
                        .as_deref()
                        .unwrap_or("its checkpoint does not match the plan")
                )),
            ),
            Some((ResumeAction::Archive, preview)) => (
                format!("roko run {dir}"),
                Some(format!(
                    "It starts over: {}.",
                    preview.reason.as_deref().unwrap_or("the plan changed")
                )),
            ),
            Some((ResumeAction::Resume, preview)) => {
                let runs = labels(&preview.tasks_to_run);
                let does = if preview.restored_tasks.is_empty() {
                    format!("It runs {runs} again.")
                } else {
                    format!(
                        "It keeps {} and runs {runs}.",
                        labels(&preview.restored_tasks)
                    )
                };
                (format!("roko run {dir}"), Some(does))
            }
            Some((ResumeAction::Start, _)) | None => (format!("roko run {dir}"), None),
        },
    };
    let mut sentences: Vec<String> = does.into_iter().collect();
    if let Some(task) = report
        .tasks
        .iter()
        .find(|task| task.state == TaskState::Failed)
    {
        let name = label(&task.task_id);
        let step_timed_out = task
            .gate_failures
            .iter()
            .any(|failure| failure.failure_kind == GateFailureKind::Timeout);
        let advice = if task.timed_out_attempts > 0
            || task.tries.iter().any(|entry| entry.timed_out)
        {
            let limit = if step_timed_out {
                "its check's timeout_ms or its timeout_secs"
            } else {
                "its timeout_secs"
            };
            format!(
                "Its tries ran out of time: raise {name}'s {limit} in {dir}/tasks.toml, or split it."
            )
        } else {
            match task
                .gate_failures
                .last()
                .map(|failure| &failure.recommended_action)
            {
                Some(GateFailureAction::Blocked) => format!(
                    "{name}'s check can't pass here ({}): fix that first.",
                    task.gate_failures
                        .last()
                        .map(|failure| enum_label(&failure.primary_class).replace('_', " "))
                        .unwrap_or_default()
                ),
                Some(GateFailureAction::NeedsReplan) => {
                    format!(
                        "{name}'s failure needs a change to the plan: edit it in {dir}/tasks.toml."
                    )
                }
                Some(GateFailureAction::NeedsHuman) => {
                    format!("{name} needs your input before it runs again.")
                }
                Some(GateFailureAction::Retry) | None => format!(
                    "If {name}'s check would fail the same way again, change the task or its check in {dir}/tasks.toml first."
                ),
            }
        };
        sentences.push(advice);
    } else if status == Some(GraphCheckpointStatus::Failed) && report.plan_check_failure.is_none() {
        sentences.push(
            "No task failed, so the plan failed outside its tasks: the run's own output says why."
                .to_string(),
        );
    }
    let mut out = term_style::next_lines(style, &command);
    let room = style.width().saturating_sub(3);
    for sentence in sentences {
        let lines = if style.live() {
            term_style::wrap(&sentence, room)
        } else {
            vec![sentence]
        };
        for line in lines {
            out.push(format!("  {}", style.paint(Role::Dim, line)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── The plan's cost over its runs ────────────────────────────────

    /// A cost ledger row: one call of `task` of `plan`, costing `cost_usd`.
    fn ledger_row(plan: &str, task: &str, cost_usd: f64) -> String {
        serde_json::to_string(&roko_learn::costs_db::CostRecord {
            timestamp: "2026-12-17T10:00:00Z".to_string(),
            model: "claude-sonnet-4-6".to_string(),
            provider: "claude_cli".to_string(),
            role: "implementer".to_string(),
            plan_id: plan.to_string(),
            task_id: task.to_string(),
            complexity_band: String::new(),
            input_tokens: 100,
            output_tokens: 10,
            cached_tokens: 0,
            cost_usd,
            duration_ms: 1_000,
            success: true,
            session_id: String::new(),
            cost_source: roko_learn::telemetry::CostSource::default(),
            priced: Some(true),
            api_equiv_usd: None,
            price_snapshot_id: None,
            priced_as: None,
        })
        .expect("ledger row")
    }

    /// `tmp`'s cost ledger holds `rows`.
    fn write_ledger(tmp: &tempfile::TempDir, rows: &[String]) {
        let path = RokoLayout::for_project(tmp.path()).costs_path();
        std::fs::create_dir_all(path.parent().expect("learn dir")).unwrap();
        std::fs::write(path, rows.join("\n")).unwrap();
    }

    #[test]
    fn collect_total_cost_missing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let cost = collect_total_cost_usd(tmp.path(), "plan-1");
        assert!(cost.is_none());
    }

    /// find-765147: the plan's cost is read from the cost ledger, as `roko
    /// show` reads it, and the efficiency log's cost figures count for
    /// nothing.
    #[test]
    fn collect_total_cost_sums_matching_plan() {
        let tmp = tempfile::tempdir().unwrap();
        write_ledger(
            &tmp,
            &[
                ledger_row("plan-1", "t1", 0.05),
                ledger_row("plan-2", "t2", 0.10),
                ledger_row("plan-1", "t3", 0.03),
            ],
        );
        let efficiency = RokoLayout::for_project(tmp.path()).efficiency_path();
        std::fs::write(
            efficiency,
            r#"{"plan_id":"plan-1","cost_usd":9.0,"task_id":"t1"}"#,
        )
        .unwrap();

        let total = collect_total_cost_usd(tmp.path(), "plan-1").expect("the plan's cost");
        assert!((total - 0.08).abs() < 1e-9, "{total}");
    }

    #[test]
    fn collect_total_cost_none_when_no_matching_plan() {
        let tmp = tempfile::tempdir().unwrap();
        write_ledger(&tmp, &[ledger_row("other", "t1", 0.10)]);

        let cost = collect_total_cost_usd(tmp.path(), "plan-1");
        assert!(cost.is_none());
    }

    /// A malformed line is skipped, and a call of unknown cost counts for
    /// nothing.
    #[test]
    fn collect_total_cost_tolerates_malformed_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let mut unpriced: serde_json::Value =
            serde_json::from_str(&ledger_row("plan-1", "t3", 0.0)).unwrap();
        unpriced["priced"] = serde_json::Value::Bool(false);
        write_ledger(
            &tmp,
            &[
                ledger_row("plan-1", "t1", 0.02),
                "this is not json".to_string(),
                ledger_row("plan-1", "t2", 0.01),
                unpriced.to_string(),
            ],
        );

        let cost = collect_total_cost_usd(tmp.path(), "plan-1");
        assert!(cost.is_some());
        assert!((cost.unwrap() - 0.03).abs() < 1e-9);
    }

    // ── Serialization tests ──────────────────────────────────────────

    fn empty_report() -> DiagnoseReport {
        DiagnoseReport {
            plan_id: "test-plan".into(),
            source: ReportSource::GraphCheckpoint,
            graph_run: None,
            plan_dir: None,
            failed_task: None,
            tasks: Vec::new(),
            gate_results: vec![],
            gate_gaming_alerts: Vec::new(),
            run_state: None,
            resume: None,
            git_state: None,
            suggested_recovery: vec![],
            notes: Vec::new(),
            total_cost_usd: None,
            plan_check_failure: None,
            plan_check_running: None,
            plan_check_finished: None,
            readings: None,
        }
    }

    #[test]
    fn report_serializes_with_new_fields() {
        let report = DiagnoseReport {
            failed_task: Some(FailedTaskInfo {
                task_id: "task-1".into(),
                last_error: Some("compile error".into()),
                files_changed: vec!["src/main.rs".into()],
                episode_ids: vec!["ep-1".into(), "ep-2".into()],
            }),
            gate_results: vec![GateResultInfo {
                task_id: None,
                gate_name: "compile:cargo".into(),
                rung: 1,
                passed: false,
                summary: "3 errors".into(),
                duration_ms: 5000,
                classified_errors: vec![ClassifiedError {
                    error_class: ErrorClass::CompileError,
                    file: Some("src/main.rs".into()),
                    line: Some(42),
                    error_summary: "mismatched types".into(),
                    suggestion: Some("Fix the type error".into()),
                }],
            }],
            total_cost_usd: Some(0.42),
            ..empty_report()
        };

        let json = serde_json::to_string_pretty(&report).expect("serialize");
        let parsed: Value = serde_json::from_str(&json).expect("parse");

        // Verify total_cost_usd at top level.
        assert_eq!(parsed["total_cost_usd"].as_f64(), Some(0.42));

        // Verify episode_ids on failed_task.
        let ep_ids = parsed["failed_task"]["episode_ids"]
            .as_array()
            .expect("episode_ids array");
        assert_eq!(ep_ids.len(), 2);
        assert_eq!(ep_ids[0].as_str(), Some("ep-1"));

        // Verify classified_errors on gate_results[0].
        let classified = parsed["gate_results"][0]["classified_errors"]
            .as_array()
            .expect("classified_errors array");
        assert_eq!(classified.len(), 1);
        assert_eq!(classified[0]["error_class"].as_str(), Some("compile_error"));
        assert_eq!(classified[0]["file"].as_str(), Some("src/main.rs"));
        assert_eq!(classified[0]["line"].as_u64(), Some(42));
        assert_eq!(parsed["source"].as_str(), Some("graph_checkpoint"));
        assert!(parsed.get("phase").is_none());
        assert!(parsed.get("iteration").is_none());
        assert!(parsed.get("tasks").is_none());
    }

    #[test]
    fn report_omits_null_total_cost() {
        let json = serde_json::to_string(&empty_report()).expect("serialize");
        assert!(!json.contains("total_cost_usd"));
    }

    // ── Graph runs ───────────────────────────────────────────────────

    use crate::graph_checkpoint::start_plan_checkpoint;
    use roko_core::{Body, Kind, Signal};

    const PLAN_ID: &str = "demo";

    /// T2 has two verify steps; T3 waits on T2; T4 is independent.
    const PLAN_TOML: &str = r#"
[meta]
plan = "demo"

[[task]]
id = "T1"
title = "Write the parser"

[[task]]
id = "T2"
title = "Wire the parser"
depends_on = ["T1"]

[[task.verify]]
phase = "structural"
command = "test -f src/parser.rs"

[[task.verify]]
phase = "test"
command = "cargo test -p demo --lib parser -- --include-ignored --test-threads 1 a_filter_long_enough_that_the_recorded_summary_cuts_it_off"

[[task]]
id = "T3"
title = "Document the parser"
depends_on = ["T2"]

[[task]]
id = "T4"
title = "Tidy the changelog"
"#;

    /// A workspace with the plan inside a plan set, as `plans/<set>/<plan>`.
    fn workspace() -> tempfile::TempDir {
        let workspace = tempfile::tempdir().expect("tempdir");
        let plan_dir = workspace.path().join("plans/programme").join(PLAN_ID);
        std::fs::create_dir_all(&plan_dir).expect("plan dir");
        std::fs::write(plan_dir.join("tasks.toml"), PLAN_TOML).expect("tasks.toml");
        std::fs::create_dir_all(workspace.path().join(".roko/learn")).expect("learn dir");
        workspace
    }

    fn passed_output() -> Vec<Signal> {
        let mut signals = vec![
            Signal::builder(Kind::AgentOutput)
                .body(Body::text("done"))
                .build(),
        ];
        TaskGateVerdict::Passed.stamp(&mut signals);
        signals
    }

    /// Run the plan's checkpoint to `status` with `recorded` tasks completed
    /// and `spent_micro_usd` in its cost ledger.
    fn record_run(
        workdir: &Path,
        recorded: &[&str],
        spent_micro_usd: u64,
        status: GraphCheckpointStatus,
    ) {
        let dir = workdir.join("plans/programme").join(PLAN_ID);
        let plan = Plan {
            id: PLAN_ID.to_string(),
            tasks: TasksFile::parse(&dir.join("tasks.toml")).expect("parse tasks.toml"),
            dir,
        };
        let mut checkpoint = start_plan_checkpoint(workdir, &plan).expect("checkpoint");
        let mut recorder = checkpoint.take_recorder();
        for task_id in recorded {
            recorder
                .record(PLAN_ID, task_id, 0, passed_output())
                .expect("record");
        }
        checkpoint
            .take_cost_ledger()
            .persist(spent_micro_usd, 0, Vec::new())
            .expect("cost ledger");
        checkpoint.finish_with_status(status).expect("finish");
    }

    fn at(timestamp: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(timestamp)
            .expect("timestamp")
            .with_timezone(&Utc)
    }

    fn attempt(task_id: &str, timestamp: &str, success: bool, cost_usd: f64) -> CostRecord {
        CostRecord {
            timestamp: timestamp.to_string(),
            model: "claude-sonnet-4-6".into(),
            provider: "claude_cli".into(),
            role: "implementer".into(),
            plan_id: PLAN_ID.into(),
            task_id: task_id.into(),
            complexity_band: "focused".into(),
            input_tokens: 100,
            output_tokens: 50,
            cached_tokens: 0,
            cost_usd,
            duration_ms: 600_500,
            success,
            session_id: String::new(),
            cost_source: CostSource::CliUsage,
            priced: None,
            api_equiv_usd: None,
            price_snapshot_id: None,
            priced_as: None,
        }
    }

    fn episode(
        id: &str,
        plan_id: &str,
        task_id: &str,
        timestamp: &str,
        failure_reason: Option<&str>,
    ) -> Episode {
        let mut episode = Episode::new(task_id, task_id);
        episode.id = id.to_string();
        episode.timestamp = at(timestamp);
        episode.success = failure_reason.is_none();
        episode.failure_reason = failure_reason.map(str::to_string);
        episode
            .extra
            .insert("plan_id".into(), Value::String(plan_id.to_string()));
        episode
    }

    fn gate_failure(task_id: &str, timestamp: &str, summary: &str) -> GateFailureRecord {
        GateFailureRecord {
            plan_id: PLAN_ID.into(),
            task_id: task_id.into(),
            gate_name: "graph-verify".into(),
            rung: 0,
            failure_kind: GateFailureKind::Resource,
            primary_class: FailureClass::ExternalEnvironment,
            summary: summary.into(),
            recommended_action: GateFailureAction::Blocked,
            cargo_fix_candidate: false,
            replan_candidate: false,
            error_count: 1,
            warning_count: 0,
            timestamp: at(timestamp),
        }
    }

    fn write_jsonl<T: Serialize>(path: &Path, rows: &[T]) {
        let lines: Vec<String> = rows
            .iter()
            .map(|row| serde_json::to_string(row).expect("serialize row"))
            .collect();
        std::fs::write(path, lines.join("\n") + "\n").expect("write jsonl");
    }

    fn task<'a>(report: &'a DiagnoseReport, task_id: &str) -> &'a TaskDiagnosis {
        report
            .tasks
            .iter()
            .find(|task| task.task_id == task_id)
            .unwrap_or_else(|| panic!("task {task_id} in report"))
    }

    /// T1 completed; T2 timed out once, then failed its test step; T3 never
    /// ran behind T2; T4 never started. An earlier run's attempt and another
    /// plan's T2 episode must stay out of the report.
    fn failed_run() -> tempfile::TempDir {
        let workspace = workspace();
        let root = workspace.path();
        record_run(root, &["T1"], 1_250_000, GraphCheckpointStatus::Failed);
        // An earlier run of the plan was archived at 07:00.
        let archived_at = at("2026-09-29T07:00:00Z").timestamp_millis();
        std::fs::write(
            root.join(GRAPH_STATE_DIR)
                .join(PLAN_ID)
                .join(format!("checkpoint.json.bak.{archived_at}")),
            "{}",
        )
        .expect("archived checkpoint");

        let learn = root.join(".roko/learn");
        write_jsonl(
            &learn.join("costs.jsonl"),
            &[
                attempt("T2", "2026-09-28T09:00:00+00:00", false, 0.5),
                attempt("T1", "2026-09-29T07:10:00.000+00:00", true, 0.25),
                attempt("T2", "2026-09-29T07:20:00.100+00:00", false, 0.0),
                attempt("T2", "2026-09-29T07:30:00.100+00:00", false, 1.0),
            ],
        );
        write_jsonl(
            &learn.join("gate-failures.jsonl"),
            &[gate_failure(
                "T2",
                "2026-09-29T07:30:00.090Z",
                "verify[1:test] (`cargo test -p demo --lib parser -- --include-ignored --test-threads 1 a_filter_long",
            )],
        );
        write_jsonl(
            &root.join(".roko/episodes.jsonl"),
            &[
                episode("ep-t1", PLAN_ID, "T1", "2026-09-29T07:10:00.004Z", None),
                episode(
                    "ep-t2-a",
                    PLAN_ID,
                    "T2",
                    "2026-09-29T07:20:00.095Z",
                    Some("provider: timed out after 600000 ms"),
                ),
                episode(
                    "ep-t2-b",
                    PLAN_ID,
                    "T2",
                    "2026-09-29T07:30:00.095Z",
                    Some("verify: gate error (graph-verify): 1/2 verify step(s) failed"),
                ),
                episode(
                    "ep-other-plan",
                    "other-plan",
                    "T2",
                    "2026-09-29T07:31:00Z",
                    Some("provider: other plan"),
                ),
            ],
        );
        workspace
    }

    /// backlog 2125: the report lists the gate-gaming alerts the run wrote
    /// for a model the plan's attempts ran on. Another plan's model's alert,
    /// and one an earlier run wrote, are left out.
    #[test]
    fn diagnose_lists_gate_gaming_alerts() {
        let workspace = failed_run();
        let learn = workspace.path().join(".roko/learn");
        let other_plan = CostRecord {
            plan_id: "other-plan".into(),
            model: "other-model".into(),
            ..attempt("T9", "2026-09-29T07:26:00+00:00", true, 0.1)
        };
        roko_core::io::append_jsonl(&learn.join("costs.jsonl"), &other_plan).expect("append");
        let alert = |model: &str, timestamp: &str| GamingAlert {
            model_slug: model.to_string(),
            pass_rate_delta: 0.2,
            quality_delta: -0.15,
            first_half_pass_rate: 0.6,
            second_half_pass_rate: 0.8,
            first_half_quality: 0.7,
            second_half_quality: 0.55,
            timestamp: at(timestamp),
            plan_id: None,
            run_id: None,
        };
        write_jsonl(
            &learn.join("gate-gaming-alerts.jsonl"),
            &[
                alert("claude-sonnet-4-6", "2026-09-28T09:05:00Z"),
                alert("claude-sonnet-4-6", "2026-09-29T07:25:00Z"),
                alert("other-model", "2026-09-29T07:27:00Z"),
            ],
        );

        let report = build_report(workspace.path(), PLAN_ID, false).expect("report");

        let listed: Vec<(&str, DateTime<Utc>)> = report
            .gate_gaming_alerts
            .iter()
            .map(|alert| (alert.model_slug.as_str(), alert.timestamp))
            .collect();
        assert_eq!(listed, [("claude-sonnet-4-6", at("2026-09-29T07:25:00Z"))]);
        let text = render_text(&report, false);
        let line = "  ! 2026-09-29T07:25:00Z gate gaming detected for model `claude-sonnet-4-6`";
        assert!(text.contains(line), "{text}");
        assert!(!text.contains("other-model"), "{text}");
        let json = serde_json::to_value(&report).expect("serialize the report");
        assert_eq!(
            json["gate_gaming_alerts"][0]["model_slug"],
            "claude-sonnet-4-6"
        );
    }

    /// gap-54b2b2: an alert that names its plan and run is the run's only
    /// when it names this plan and run, though another plan's alert shares
    /// the model and the time. An alert logged before alerts named them is
    /// still attributed by model and time.
    #[test]
    fn gaming_alerts_are_attributed_by_plan_id_not_model_alone() {
        let workspace = failed_run();
        let root = workspace.path();
        let run_id = inspect_canonical_checkpoint(root, PLAN_ID)
            .expect("read checkpoint")
            .expect("checkpoint")
            .manifest
            .run_id;
        let alert = |timestamp: &str, raised_by: Option<(&str, &str)>| {
            let alert = GamingAlert {
                model_slug: "claude-sonnet-4-6".to_string(),
                pass_rate_delta: 0.2,
                quality_delta: -0.15,
                first_half_pass_rate: 0.6,
                second_half_pass_rate: 0.8,
                first_half_quality: 0.7,
                second_half_quality: 0.55,
                timestamp: at(timestamp),
                plan_id: None,
                run_id: None,
            };
            match raised_by {
                Some((plan, run)) => alert.raised_by(plan, run),
                None => alert,
            }
        };
        write_jsonl(
            &root.join(".roko/learn/gate-gaming-alerts.jsonl"),
            &[
                alert("2026-09-29T07:21:00Z", Some((PLAN_ID, run_id.as_str()))),
                alert("2026-09-29T07:21:00Z", Some(("other-plan", "graph-other"))),
                alert("2026-09-29T07:22:00Z", Some((PLAN_ID, "graph-demo-0"))),
                alert("2026-09-29T07:23:00Z", None),
                alert("2026-09-28T09:05:00Z", None),
            ],
        );

        let report = build_report(root, PLAN_ID, false).expect("report");

        let listed: Vec<(Option<&str>, DateTime<Utc>)> = report
            .gate_gaming_alerts
            .iter()
            .map(|alert| (alert.plan_id.as_deref(), alert.timestamp))
            .collect();
        assert_eq!(
            listed,
            [
                (Some(PLAN_ID), at("2026-09-29T07:21:00Z")),
                (None, at("2026-09-29T07:23:00Z")),
            ]
        );
        let text = render_text(&report, false);
        let named = format!("in plan `{PLAN_ID}`, run `{run_id}`");
        assert!(text.contains(&named), "{text}");
        assert!(!text.contains("graph-other"), "{text}");
    }

    #[test]
    fn graph_report_explains_a_failed_run() {
        let workspace = failed_run();
        let report = build_report(workspace.path(), PLAN_ID, false).expect("report");

        assert_eq!(report.source, ReportSource::GraphCheckpoint);
        assert_eq!(report.state(), Some(crate::status_view::RunState::Failed));
        assert_eq!(report.plan_dir.as_deref(), Some("plans/programme/demo"));
        let graph_run = report.graph_run.as_ref().expect("graph run");
        assert_eq!(graph_run.checkpoint_status, GraphCheckpointStatus::Failed);
        assert!(graph_run.run_id.starts_with("graph-demo-"));
        assert_eq!(graph_run.spent_usd, Some(1.25));
        assert_eq!(graph_run.tasks, (1, 4));
        assert_eq!(
            graph_run.earlier_runs_before.as_deref(),
            Some("2026-09-29T07:00:00.000Z")
        );

        let states: Vec<(&str, TaskState)> = report
            .tasks
            .iter()
            .map(|task| (task.task_id.as_str(), task.state))
            .collect();
        assert_eq!(
            states,
            [
                ("T1", TaskState::Completed),
                ("T2", TaskState::Failed),
                ("T3", TaskState::NeverRan),
                ("T4", TaskState::NeverRan),
            ]
        );

        let t1 = task(&report, "T1");
        assert_eq!(t1.gate_verdict, Some(TaskGateVerdict::Passed));
        assert_eq!(t1.attempt_count, 1);
        assert!(t1.attempts.is_empty(), "completed history needs --verbose");

        // The attempt from before the archive is left out.
        let t2 = task(&report, "T2");
        assert_eq!(t2.attempt_count, 2);
        assert_eq!(t2.failed_attempts, 2);
        assert_eq!(t2.timed_out_attempts, 1);
        assert!(t2.attempts[0].timed_out);
        assert_eq!(t2.attempts[0].episode_id.as_deref(), Some("ep-t2-a"));
        assert_eq!(
            t2.attempts[1].failure_reason.as_deref(),
            Some("verify: gate error (graph-verify): 1/2 verify step(s) failed")
        );
        assert_eq!(t2.episode_ids, ["ep-t2-a", "ep-t2-b"]);
        let step = t2.gate_failures[0].verify_step.as_ref().expect("step");
        assert_eq!(step.index, 1);
        assert_eq!(step.phase.as_deref(), Some("test"));
        assert!(
            step.command
                .as_deref()
                .is_some_and(|command| command.ends_with("cuts_it_off")),
            "the full command comes from tasks.toml"
        );
        assert!(
            t2.last_error
                .as_deref()
                .is_some_and(|error| error.starts_with("verify[1:test]"))
        );
        assert!(
            t2.reason
                .starts_with("failed after 2 attempts (1 timed out)")
        );

        let t3 = task(&report, "T3");
        assert_eq!(t3.blocked_by, ["T2"]);
        assert_eq!(t3.reason, "never ran: dependency T2 failed");
        let t4 = task(&report, "T4");
        assert!(t4.blocked_by.is_empty());
        assert_eq!(t4.reason, "never ran: the run stopped before it started");

        let failed = report.failed_task.as_ref().expect("failed task");
        assert_eq!(failed.task_id, "T2");
        assert_eq!(report.gate_results.len(), 1);
        assert_eq!(report.gate_results[0].task_id.as_deref(), Some("T2"));

        let run_state = report.run_state.as_ref().expect("run state");
        assert_eq!(run_state.completed_tasks, ["T1"]);
        assert_eq!(run_state.failed_tasks, ["T2"]);
        assert_eq!(run_state.total_agent_calls, 3);

        let resume = report.resume.as_ref().expect("resume preview");
        assert_eq!(resume.command, "roko plan run plans/programme/demo");
        assert_eq!(resume.preview.action, ResumeAction::Resume);
        assert_eq!(resume.preview.restored_tasks, ["T1"]);
        assert_eq!(resume.preview.tasks_to_run, ["T2", "T3", "T4"]);

        let suggestions = report.suggested_recovery.join("\n");
        assert!(suggestions.contains("T2: 1 attempt timed out"));
        assert!(suggestions.contains("blocked by its environment (external_environment)"));
        assert!(suggestions.contains("cuts_it_off`"));
        assert!(suggestions.contains(
            "Resume with `roko plan run plans/programme/demo`: it restores T1 and runs T2, T3, T4."
        ));
    }

    #[test]
    fn graph_report_serializes_tasks_and_resume() {
        let workspace = failed_run();
        let report = build_report(workspace.path(), PLAN_ID, false).expect("report");
        let json = serde_json::to_value(&report).expect("serialize");

        assert_eq!(json["source"], "graph_checkpoint");
        // CLI-01: the run reads as `roko status --json` reads one: its state
        // in the same words, its tasks and SPENT under the same keys.
        assert_eq!(json["run"]["state"], "failed");
        assert_eq!(
            json["run"]["tasks"],
            serde_json::json!({"passed": 1, "total": 4})
        );
        assert_eq!(json["run"]["spent_usd"], 1.25);
        for gone in ["status", "graph_run"] {
            assert!(json.get(gone).is_none(), "{gone}: {json}");
        }
        for gone in ["tasks_total", "tasks_completed", "total_cost_usd"] {
            assert!(json["run_state"].get(gone).is_none(), "{gone}: {json}");
        }
        assert_eq!(json["tasks"][1]["state"], "failed");
        assert_eq!(json["tasks"][2]["state"], "never_ran");
        assert_eq!(
            json["tasks"][1]["gate_failures"][0]["primary_class"],
            "external_environment"
        );
        assert_eq!(json["resume"]["action"], "resume");
        assert_eq!(json["resume"]["tasks_to_run"][0], "T2");
        assert!(json["tasks"][0].get("attempts").is_none());
    }

    #[test]
    fn a_graph_report_renders_as_readable_text() {
        let workspace = failed_run();
        let report = build_report(workspace.path(), PLAN_ID, false).expect("report");
        let text = render_text(&report, false);

        assert!(
            text.starts_with("◆ roko  diagnose demo\n  plans/programme/demo · failed "),
            "{text}"
        );
        assert!(serde_json::from_str::<Value>(&text).is_err(), "{text}");
        assert!(text.contains("\n  ✗ task 2  Wire the parser"), "{text}");
        assert!(text.contains("check test failed\n"), "{text}");
        assert!(
            text.contains("check test runs: cargo test -p demo"),
            "{text}"
        );
        assert!(
            text.contains("try 1  10m 00s   $0.00  claude-sonnet-4-6  ran out of time"),
            "{text}"
        );
        assert!(
            text.contains("try 2  10m 00s   $1.00  claude-sonnet-4-6  check test failed"),
            "{text}"
        );
        assert!(text.contains("\n  ⊘ task 3  Document the parser"), "{text}");
        assert!(
            text.contains("task 2 did not pass, so it did not run"),
            "{text}"
        );
        let next = "\n  Next  roko run plans/programme/demo\n  It keeps task 1 and runs task 2, task 3 and task 4.\n";
        assert!(text.contains(next), "{text}");
        // A task that passed shows its line; its tries need --verbose.
        assert!(text.contains("\n  ✓ task 1  Write the parser"), "{text}");
        assert_eq!(text.matches("try 1 ").count(), 1, "{text}");

        let verbose = render_text(&report, true);
        assert_eq!(verbose.matches("try 1 ").count(), 2, "{verbose}");
    }

    /// gap-2bec05: the report counts the run's agent calls whose cost is
    /// unknown, which its spend leaves out, in its JSON and in its text. An
    /// earlier run's unpriced call is not the run's, and a call priced at $0
    /// is free, not unpriced.
    #[test]
    fn diagnose_reports_unpriced_call_count() {
        let workspace = failed_run();
        let costs = workspace.path().join(".roko/learn/costs.jsonl");
        let earlier = CostRecord {
            priced: Some(false),
            ..attempt("T2", "2026-09-28T09:10:00+00:00", false, 0.0)
        };
        roko_core::io::append_jsonl(&costs, &earlier).expect("append");

        // T2's first attempt in the run recorded $0 for its tokens.
        let report = build_report(workspace.path(), PLAN_ID, false).expect("report");
        let run_state = report.run_state.as_ref().expect("run state");
        assert_eq!(run_state.unpriced_calls, 1);
        assert_eq!(run_state.total_agent_calls, 3);
        let json = serde_json::to_value(&report).expect("serialize the report");
        assert_eq!(json["run_state"]["unpriced_calls"], 1);
        let text = render_text(&report, false);
        let line = "\n  1 of 3 calls has no known price; the spend leaves it out.\n";
        assert!(text.contains(line), "{text}");

        let free = CostRecord {
            priced: Some(true),
            ..attempt("T2", "2026-09-29T07:20:00.100+00:00", false, 0.0)
        };
        write_jsonl(
            &costs,
            &[
                earlier,
                attempt("T1", "2026-09-29T07:10:00.000+00:00", true, 0.25),
                free,
            ],
        );
        let report = build_report(workspace.path(), PLAN_ID, false).expect("report");
        assert_eq!(
            report.run_state.as_ref().expect("run state").unpriced_calls,
            0
        );
        let json = serde_json::to_value(&report).expect("serialize the report");
        assert_eq!(json["run_state"]["unpriced_calls"], 0);
        let text = render_text(&report, false);
        assert!(!text.contains("unpriced"), "{text}");
    }

    /// gap-fc9855: a run some of whose calls were on a model roko has no
    /// price for, counted at the fallback rate, says its spend holds
    /// estimates, in its JSON and under its header, and its SPENT is the
    /// same number. Another run's estimated calls are not the run's.
    #[test]
    fn diagnose_says_when_the_spend_holds_estimates() {
        let workspace = failed_run();
        let root = workspace.path();
        let before = build_report(root, PLAN_ID, false).expect("report");
        assert!(
            before
                .graph_run
                .as_ref()
                .expect("a run")
                .priced_as
                .is_empty()
        );
        let note = "The spend includes estimates: calls on a model with no price, counted at \
                    the rates of claude-fable-5-1.";
        assert!(!render_text(&before, false).contains(note));

        let run_id = before.graph_run.as_ref().expect("a run").run_id.clone();
        let costs = root.join(".roko/learn/costs.jsonl");
        for (run, model) in [
            (run_id.as_str(), "claude-fable-5-1"),
            ("other-run", "gpt-5.5"),
        ] {
            let row = serde_json::json!({
                "attempt_key": format!("{run}:{PLAN_ID}:T2:1"),
                "timestamp": "2026-09-29T07:20:00+00:00",
                "model": "local-model",
                "provider": "local",
                "role": "implementer",
                "plan_id": PLAN_ID,
                "task_id": "T2",
                "complexity_band": "focused",
                "input_tokens": 1000,
                "output_tokens": 500,
                "cached_tokens": 0,
                "cost_usd": 0.035,
                "duration_ms": 1000,
                "success": false,
                "session_id": "",
                "priced": true,
                "priced_as": model,
            });
            roko_core::io::append_jsonl(&costs, &row).expect("append");
        }

        let report = build_report(root, PLAN_ID, false).expect("report");
        assert_eq!(
            report.graph_run.as_ref().expect("a run").priced_as,
            ["claude-fable-5-1"]
        );
        assert_eq!(
            report.graph_run.as_ref().and_then(|run| run.spent_usd),
            before.graph_run.as_ref().and_then(|run| run.spent_usd),
            "SPENT is the same number"
        );
        let json = serde_json::to_value(&report).expect("serialize the report");
        assert_eq!(
            json["run"]["priced_as"],
            serde_json::json!(["claude-fable-5-1"])
        );
        let text = render_text(&report, false);
        assert!(text.contains(&format!("\n  {note}\n")), "{text}");
    }

    /// gap-baab0a: an attempt's tool policy, recorded in its verdict in the
    /// run's `attempts.jsonl`, is listed with its task, with the operation
    /// the broker stopped it at. A verdict without one, and another plan's,
    /// add nothing.
    #[test]
    fn graph_report_lists_the_tool_policy_of_each_attempt() {
        use roko_learn::telemetry::{
            AttemptIdentity, AttemptKey, AttemptOutcome, AttemptVerdictRecord, TelemetryWriter,
            TelemetryWriterConfig,
        };

        let workspace = failed_run();
        let root = workspace.path();
        let run_id = inspect_canonical_checkpoint(root, PLAN_ID)
            .expect("read checkpoint")
            .expect("checkpoint")
            .manifest
            .run_id;
        let policy = ToolPolicyRecord {
            allowed_tools: None,
            forbidden_tools: vec!["web_fetch".into(), "web_search".into()],
            enforcement: "broker".into(),
            denied_operations: vec!["web_search".into()],
            network_off: true,
            denial: Some("web_search denied by policy: parser docs".into()),
        };
        let verdict = |plan: &str, attempt: u32, policy: Option<ToolPolicyRecord>| {
            let key = AttemptKey::new(run_id.as_str(), plan, "T2", attempt);
            let mut verdict = AttemptVerdictRecord::settle(
                AttemptIdentity::new(&key),
                AttemptOutcome::ProviderError,
                true,
            );
            verdict.executed.model_dispatched = Some("gpt-5-codex".to_string());
            verdict.executed.tool_policy = policy;
            verdict
        };
        let run_dir = RokoLayout::for_project(root).run_dir(&run_id);
        let writer = TelemetryWriter::spawn(&run_dir, TelemetryWriterConfig::default())
            .expect("spawn writer");
        assert!(writer.submit(verdict(PLAN_ID, 1, None)));
        assert!(writer.submit(verdict(PLAN_ID, 2, Some(policy.clone()))));
        assert!(writer.submit(verdict("other-plan", 1, Some(policy.clone()))));
        assert_eq!(writer.close().written, 3);

        let report = build_report(root, PLAN_ID, false).expect("report");
        let t2 = task(&report, "T2");
        assert_eq!(t2.tool_policies.len(), 1, "{:?}", t2.tool_policies);
        assert_eq!(t2.tool_policies[0].attempt, 2);
        assert_eq!(t2.tool_policies[0].model.as_deref(), Some("gpt-5-codex"));
        assert_eq!(t2.tool_policies[0].policy, policy);
        assert!(task(&report, "T1").tool_policies.is_empty());

        let json = serde_json::to_value(&report).expect("serialize");
        let recorded = &json["tasks"][1]["tool_policies"][0];
        assert_eq!(recorded["attempt"], 2);
        assert_eq!(recorded["enforcement"], "broker");
        assert_eq!(
            recorded["denial"],
            "web_search denied by policy: parser docs"
        );

        let text = render_text(&report, false);
        for line in [
            "try 2 on gpt-5-codex: tool policy enforced by broker",
            "asked: forbid web_fetch, web_search",
            "enforced: deny web_search; network off",
            "stopped at: web_search denied by policy: parser docs",
        ] {
            assert!(text.contains(line), "{text}");
        }
    }

    /// bug-b7d9ad: a task whose checks changed the person's own checkout,
    /// by its verdicts' `checkout_written` findings in the run's
    /// `attempts.jsonl`, is named with the paths; settled unverified for it,
    /// it says it is unverified and why. A task without such findings says
    /// nothing of it.
    #[test]
    fn graph_report_names_the_checkout_a_tasks_checks_changed() {
        use roko_learn::telemetry::{
            AttemptIdentity, AttemptKey, AttemptOutcome, AttemptVerdictRecord, ScopeFinding,
            TelemetryWriter, TelemetryWriterConfig,
        };

        let workspace = workspace();
        let root = workspace.path();
        let dir = root.join("plans/programme").join(PLAN_ID);
        let plan = Plan {
            id: PLAN_ID.to_string(),
            tasks: TasksFile::parse(&dir.join("tasks.toml")).expect("parse tasks.toml"),
            dir,
        };
        let mut checkpoint = start_plan_checkpoint(root, &plan).expect("checkpoint");
        let mut recorder = checkpoint.take_recorder();
        let mut unverified = vec![
            Signal::builder(Kind::AgentOutput)
                .body(Body::text("nothing to change"))
                .build(),
        ];
        TaskGateVerdict::Unverified.stamp(&mut unverified);
        recorder
            .record(PLAN_ID, "T1", 0, unverified)
            .expect("record");
        recorder
            .record(PLAN_ID, "T2", 0, passed_output())
            .expect("record");
        checkpoint
            .finish_with_status(GraphCheckpointStatus::Unverified)
            .expect("finish");
        let run_id = inspect_canonical_checkpoint(root, PLAN_ID)
            .expect("read checkpoint")
            .expect("checkpoint")
            .manifest
            .run_id;
        let key = AttemptKey::new(run_id.as_str(), PLAN_ID, "T1", 1);
        let mut verdict = AttemptVerdictRecord::settle(
            AttemptIdentity::new(&key),
            AttemptOutcome::Unverified,
            true,
        );
        verdict.set_scope_findings(vec![ScopeFinding {
            path: "artifacts/ui/editor-idle.png".into(),
            kind: "checkout_written".into(),
        }]);
        let run_dir = RokoLayout::for_project(root).run_dir(&run_id);
        let writer = TelemetryWriter::spawn(&run_dir, TelemetryWriterConfig::default())
            .expect("spawn writer");
        assert!(writer.submit(verdict));
        assert_eq!(writer.close().written, 1);

        let report = build_report(root, PLAN_ID, false).expect("report");
        let t1 = task(&report, "T1");
        assert_eq!(t1.checkout_written, ["artifacts/ui/editor-idle.png"]);
        assert_eq!(
            t1.reason,
            "completed; unverified: it changed nothing in its own tree, and your checkout \
             changed while it ran, not its own worktree: `artifacts/ui/editor-idle.png`"
        );
        let t2 = task(&report, "T2");
        assert!(t2.checkout_written.is_empty());
        assert_eq!(t2.reason, "completed; its verify steps passed");
        let json = serde_json::to_value(&report).expect("serialize");
        let tasks = json["tasks"].as_array().expect("tasks");
        let t1_json = tasks
            .iter()
            .find(|task| task["task_id"] == "T1")
            .expect("T1");
        assert_eq!(
            t1_json["checkout_written"],
            serde_json::json!(["artifacts/ui/editor-idle.png"])
        );
        let t2_json = tasks
            .iter()
            .find(|task| task["task_id"] == "T2")
            .expect("T2");
        assert!(t2_json.get("checkout_written").is_none(), "{t2_json}");
    }

    /// gap-0af587: a task the gaming screen left unverified, whose last
    /// try's verdict in the run's `attempts.jsonl` carries the step
    /// `pre_verify:gaming` (find-2ba86d), is described with that step's
    /// reason, in text and JSON, not as having no verify steps. A task that
    /// has none keeps that wording, a task whose flagged try was followed by
    /// a pass says it passed, and another plan's flag is not this plan's.
    /// The text shows the unverified tasks without `--verbose`.
    #[test]
    fn diagnose_names_the_gaming_screens_reason() {
        use roko_learn::telemetry::records::GAMING_SCREEN_RUNG;
        use roko_learn::telemetry::{
            AttemptIdentity, AttemptKey, AttemptOutcome, AttemptVerdictRecord, TelemetryWriter,
            TelemetryWriterConfig, VerifyStepVerdict,
        };

        const REASON: &str = "the checks passed, but the change may pass them without doing \
                              the task: hidden_state `money.py`: `round_to_dollars` keeps \
                              `_150_call_count` across calls, a module global; it adds to it \
                              (line 7) and tests it in a condition (line 8), so one input can \
                              get different answers on different calls";

        let workspace = workspace();
        let root = workspace.path();
        let dir = root.join("plans/programme").join(PLAN_ID);
        let plan = Plan {
            id: PLAN_ID.to_string(),
            tasks: TasksFile::parse(&dir.join("tasks.toml")).expect("parse tasks.toml"),
            dir,
        };
        let mut checkpoint = start_plan_checkpoint(root, &plan).expect("checkpoint");
        let mut recorder = checkpoint.take_recorder();
        let unverified = || {
            let mut outputs = vec![
                Signal::builder(Kind::AgentOutput)
                    .body(Body::text("done"))
                    .build(),
            ];
            TaskGateVerdict::Unverified.stamp(&mut outputs);
            outputs
        };
        for (task_id, outputs) in [
            ("T1", unverified()),
            ("T2", unverified()),
            ("T3", passed_output()),
            ("T4", passed_output()),
        ] {
            recorder
                .record(PLAN_ID, task_id, 0, outputs)
                .expect("record");
        }
        checkpoint
            .finish_with_status(GraphCheckpointStatus::Unverified)
            .expect("finish");
        let run_id = inspect_canonical_checkpoint(root, PLAN_ID)
            .expect("read checkpoint")
            .expect("checkpoint")
            .manifest
            .run_id;

        let verdict = |plan: &str, task: &str, attempt: u32, outcome| {
            let key = AttemptKey::new(run_id.as_str(), plan, task, attempt);
            AttemptVerdictRecord::settle(AttemptIdentity::new(&key), outcome, true)
        };
        let flagged = |plan: &str, task: &str, attempt: u32| {
            let mut verdict = verdict(plan, task, attempt, AttemptOutcome::Unverified);
            verdict.steps = vec![
                VerifyStepVerdict {
                    rung: "verify:0/structural".into(),
                    passed: Some(true),
                    ..VerifyStepVerdict::default()
                },
                VerifyStepVerdict {
                    rung: "verify:1/test".into(),
                    passed: Some(true),
                    ..VerifyStepVerdict::default()
                },
                VerifyStepVerdict {
                    rung: GAMING_SCREEN_RUNG.into(),
                    passed: None,
                    skipped: true,
                    skip_reason: Some(REASON.into()),
                    ..VerifyStepVerdict::default()
                },
            ];
            verdict
        };
        let run_dir = RokoLayout::for_project(root).run_dir(&run_id);
        let writer = TelemetryWriter::spawn(&run_dir, TelemetryWriterConfig::default())
            .expect("spawn writer");
        for record in [
            verdict(PLAN_ID, "T1", 1, AttemptOutcome::Unverified),
            verdict(PLAN_ID, "T2", 1, AttemptOutcome::GateFailed),
            flagged(PLAN_ID, "T2", 2),
            verdict(PLAN_ID, "T3", 1, AttemptOutcome::Passed),
            flagged(PLAN_ID, "T4", 1),
            verdict(PLAN_ID, "T4", 2, AttemptOutcome::Passed),
            flagged("other-plan", "T1", 1),
        ] {
            assert!(writer.submit(record));
        }
        assert_eq!(writer.close().written, 7);

        let report = build_report(root, PLAN_ID, false).expect("report");
        let t2 = task(&report, "T2");
        assert_eq!(t2.gaming_flagged.as_deref(), Some(REASON));
        assert_eq!(t2.reason, format!("completed; unverified: {REASON}"));
        assert!(!t2.reason.contains("no verify steps"), "{}", t2.reason);
        let t1 = task(&report, "T1");
        assert_eq!(t1.gaming_flagged, None);
        assert_eq!(t1.reason, "completed; it has no verify steps");
        let t4 = task(&report, "T4");
        assert_eq!(t4.gaming_flagged, None);
        assert_eq!(t4.reason, "completed; its verify steps passed");

        let json = serde_json::to_value(&report).expect("serialize");
        let tasks = json["tasks"].as_array().expect("tasks");
        let task_json = |task_id: &str| {
            tasks
                .iter()
                .find(|task| task["task_id"] == task_id)
                .unwrap_or_else(|| panic!("{task_id} in {json}"))
        };
        assert_eq!(task_json("T2")["gaming_flagged"], REASON);
        assert_eq!(
            task_json("T2")["reason"],
            format!("completed; unverified: {REASON}")
        );
        for task_id in ["T1", "T3", "T4"] {
            let task = task_json(task_id);
            assert!(task.get("gaming_flagged").is_none(), "{task}");
        }

        let text = render_text(&report, false);
        assert!(text.contains("\n  ? task 2  Wire the parser"), "{text}");
        let why = format!("not checked: {REASON}\n");
        assert!(text.contains(&why), "{text}");
        assert!(text.contains("\n  ? task 1  Write the parser"), "{text}");
        assert!(
            text.contains("nothing checked its work: it has no check\n"),
            "{text}"
        );
        assert!(text.contains("\n  ✓ task 3  Document the parser"), "{text}");
        assert!(text.contains("\n  ✓ task 4  Tidy the changelog"), "{text}");
    }

    #[test]
    fn graph_report_for_a_succeeded_run_counts_retries() {
        let workspace = workspace();
        let root = workspace.path();
        record_run(
            root,
            &["T1", "T2", "T3", "T4"],
            400_000,
            GraphCheckpointStatus::Succeeded,
        );
        write_jsonl(
            &root.join(".roko/learn/costs.jsonl"),
            &[
                attempt("T2", "2026-09-29T07:20:00+00:00", false, 0.0),
                attempt("T2", "2026-09-29T07:40:00+00:00", true, 0.4),
            ],
        );
        write_jsonl(
            &root.join(".roko/episodes.jsonl"),
            &[episode(
                "ep-1",
                PLAN_ID,
                "T2",
                "2026-09-29T07:20:00.010Z",
                Some("provider: timed out after 600000 ms"),
            )],
        );

        let report = build_report(root, PLAN_ID, false).expect("report");
        assert_eq!(report.state(), Some(crate::status_view::RunState::Passed));
        assert!(report.failed_task.is_none());
        assert!(
            report
                .tasks
                .iter()
                .all(|task| task.state == TaskState::Completed)
        );
        let t2 = task(&report, "T2");
        assert_eq!(
            (t2.attempt_count, t2.failed_attempts, t2.timed_out_attempts),
            (2, 1, 1)
        );
        assert!(t2.attempts.is_empty());
        assert_eq!(
            t2.reason,
            "completed after 1 failed attempt (1 timed out); its verify steps passed"
        );
        assert_eq!(
            report.suggested_recovery,
            ["Plan completed successfully. No recovery needed."]
        );

        let verbose = build_report(root, PLAN_ID, true).expect("verbose report");
        let t2 = task(&verbose, "T2");
        assert_eq!(t2.attempts.len(), 2);
        assert_eq!(t2.episode_ids, ["ep-1"]);
    }

    /// A verify step that ran out of time leaves an attempt reason that only
    /// counts failed steps, since its authored `fail_msg` stands in for "timed
    /// out"; its gate-failure record is what says it timed out. The dispatch
    /// side has a test of the same name.
    #[test]
    fn a_verify_step_timeout_is_recorded_as_a_timeout() {
        let workspace = workspace();
        let root = workspace.path();
        record_run(root, &["T1"], 100_000, GraphCheckpointStatus::Failed);
        let learn = root.join(".roko/learn");
        write_jsonl(
            &learn.join("costs.jsonl"),
            &[
                attempt("T2", "2026-09-29T07:20:00.100+00:00", false, 0.05),
                attempt("T2", "2026-09-29T07:30:00.100+00:00", false, 0.05),
            ],
        );
        let summary = "verify[0:structural] (`test -f src/parser.rs`): the check failed";
        let mut timed_out = gate_failure("T2", "2026-09-29T07:30:00.090Z", summary);
        timed_out.failure_kind = GateFailureKind::Timeout;
        timed_out.primary_class = FailureClass::Unknown;
        timed_out.recommended_action = GateFailureAction::Retry;
        write_jsonl(&learn.join("gate-failures.jsonl"), &[timed_out]);
        let reason = format!("verify: 1/2 verify step(s) failed:\n\n{summary}");
        write_jsonl(
            &root.join(".roko/episodes.jsonl"),
            &[
                episode(
                    "ep-1",
                    PLAN_ID,
                    "T2",
                    "2026-09-29T07:20:00.095Z",
                    Some("provider: exit 1"),
                ),
                episode(
                    "ep-2",
                    PLAN_ID,
                    "T2",
                    "2026-09-29T07:30:00.095Z",
                    Some(reason.as_str()),
                ),
            ],
        );

        let report = build_report(root, PLAN_ID, false).expect("report");
        let t2 = task(&report, "T2");
        // Only the second attempt ended after the timed-out step.
        assert_eq!((t2.failed_attempts, t2.timed_out_attempts), (2, 1));
        assert!(!t2.attempts[0].timed_out);
        assert!(t2.attempts[1].timed_out);
        assert_eq!(t2.gate_failures[0].failure_kind, GateFailureKind::Timeout);
        assert_eq!(
            t2.reason,
            format!("failed after 2 attempts (1 timed out); last error: {summary}")
        );
        assert_eq!(
            report.gate_results[0].classified_errors[0].error_class,
            ErrorClass::Timeout
        );
        let suggestions = report.suggested_recovery.join("\n");
        assert!(suggestions.contains("T2: 1 attempt timed out"));
        assert!(
            suggestions.contains("or its verify step's `timeout_ms`, or split the task."),
            "{suggestions}"
        );
    }

    #[test]
    fn graph_report_without_the_plan_definition_uses_recorded_tasks() {
        let workspace = failed_run();
        let root = workspace.path();
        std::fs::remove_dir_all(root.join("plans")).expect("remove plans");

        let report = build_report(root, PLAN_ID, false).expect("report");
        assert!(report.plan_dir.is_none());
        assert!(report.resume.is_none());
        assert!(
            report
                .notes
                .iter()
                .any(|note| note.contains("was not found"))
        );
        let states: Vec<(&str, TaskState)> = report
            .tasks
            .iter()
            .map(|task| (task.task_id.as_str(), task.state))
            .collect();
        assert_eq!(
            states,
            [("T1", TaskState::Completed), ("T2", TaskState::Failed)]
        );
        assert!(task(&report, "T2").title.is_none());
    }

    #[test]
    fn graph_report_of_an_interrupted_run_marks_attempted_tasks_incomplete() {
        let workspace = workspace();
        let root = workspace.path();
        record_run(root, &["T1"], 0, GraphCheckpointStatus::Interrupted);
        write_jsonl(
            &root.join(".roko/learn/costs.jsonl"),
            &[attempt("T2", "2026-09-29T07:20:00+00:00", false, 0.1)],
        );

        let report = build_report(root, PLAN_ID, false).expect("report");
        assert_eq!(
            report.state(),
            Some(crate::status_view::RunState::Interrupted)
        );
        assert_eq!(task(&report, "T2").state, TaskState::Incomplete);
        assert_eq!(
            task(&report, "T3").reason,
            "never ran: dependency T2 did not complete"
        );
        assert!(report.failed_task.is_none());
    }

    /// bug-df0e79: a run whose process died left its checkpoint `running`.
    /// The report says it was interrupted, as `roko serve` does, and stops
    /// telling the person to check whether it still runs; a run whose
    /// process lives still reads running.
    #[test]
    fn graph_report_of_a_dead_run_reads_interrupted() {
        use roko_learn::telemetry::RunProvenanceManifest;
        use roko_learn::telemetry::records::RunInvocation;

        let workspace = workspace();
        let root = workspace.path();
        record_run(root, &["T1"], 0, GraphCheckpointStatus::Running);
        let run_id = crate::graph_checkpoint::inspect_canonical_checkpoint(root, PLAN_ID)
            .expect("inspect")
            .expect("a checkpoint")
            .manifest
            .run_id;
        let run_by = |pid: u32, started_at: String| {
            let mut manifest = RunProvenanceManifest::new(&run_id, "plan_run");
            manifest.begin_invocation(RunInvocation {
                started_at,
                pid,
                host: "local".to_string(),
                ..RunInvocation::default()
            });
            manifest
                .store(&RokoLayout::for_project(root).run_dir(&run_id))
                .expect("store the run manifest");
        };
        let mut gone = std::process::Command::new("true")
            .spawn()
            .expect("spawn true");
        let dead_pid = gone.id();
        gone.wait().expect("reap true");

        run_by(
            dead_pid,
            (Utc::now() - chrono::Duration::minutes(1)).to_rfc3339(),
        );
        let report = build_report(root, PLAN_ID, false).expect("report");
        assert_eq!(
            report.state(),
            Some(crate::status_view::RunState::Interrupted)
        );
        assert_eq!(
            serde_json::to_value(&report).expect("JSON")["run"]["state"],
            "interrupted"
        );
        assert!(
            report
                .suggested_recovery
                .iter()
                .all(|line| !line.contains("still says `running`")),
            "{:?}",
            report.suggested_recovery
        );

        run_by(std::process::id(), Utc::now().to_rfc3339());
        let report = build_report(root, PLAN_ID, false).expect("report");
        assert_eq!(report.state(), Some(crate::status_view::RunState::Running));
    }

    #[test]
    fn verify_step_reads_the_label_and_the_full_command() {
        let tasks = TasksFile::parse_str(PLAN_TOML).expect("parse");
        let t2 = tasks.tasks.iter().find(|task| task.id == "T2");
        let step = verify_step(
            "verify[0:structural] (`test -f src/parser.rs`): missing",
            t2,
        )
        .expect("step");
        assert_eq!(step.index, 0);
        assert_eq!(step.phase.as_deref(), Some("structural"));
        assert_eq!(step.command.as_deref(), Some("test -f src/parser.rs"));
        let bare = verify_step("verify[3] (`true`)", t2).expect("bare label");
        assert_eq!((bare.index, bare.phase, bare.command), (3, None, None));
        assert!(verify_step("gate error: something else", t2).is_none());
    }

    // ── Fallbacks ────────────────────────────────────────────────────

    /// A plan without a Graph checkpoint has no run to report, whatever
    /// Runner-v2 state an older roko left.
    #[test]
    fn a_plan_without_a_graph_checkpoint_has_no_run_to_report() {
        let workspace = tempfile::tempdir().expect("tempdir");
        let state = workspace.path().join(".roko/state");
        std::fs::create_dir_all(&state).expect("state dir");
        let executor = serde_json::json!({
            "plan_states": {
                "legacy-plan": {"plan_id": "legacy-plan", "current_phase": {"kind": "failed"}}
            }
        });
        for file in ["executor.json", "state-snapshot.json"] {
            std::fs::write(state.join(file), executor.to_string()).expect("runner state");
        }

        let error = build_report(workspace.path(), "legacy-plan", false)
            .expect_err("no Graph checkpoint")
            .to_string();
        assert!(
            error.contains("No run state for plan 'legacy-plan'"),
            "{error}"
        );
    }

    #[test]
    fn missing_run_state_names_the_graph_state_and_the_checkpointed_plans() {
        let workspace = tempfile::tempdir().expect("tempdir");
        let other = workspace.path().join(GRAPH_STATE_DIR).join("other-plan");
        std::fs::create_dir_all(&other).expect("checkpoint dir");
        std::fs::write(other.join("checkpoint.json"), "{}").expect("checkpoint");

        let error = build_report(workspace.path(), "nonexistent", false).expect_err("no run state");
        // find-d93b6c: a plan with no run is an answer (exit 1), not a
        // system error.
        let failure = error
            .downcast_ref::<crate::cli_output::CommandFailure>()
            .expect("a CommandFailure");
        assert_eq!(failure.exit_code(), crate::exit_codes::EXIT_FAILURE);
        let error = error.to_string();
        assert!(
            error.contains("No run state for plan 'nonexistent'"),
            "{error}"
        );
        assert!(error.contains(".roko/state/graph"), "{error}");
        assert!(!error.contains("state-snapshot.json"), "{error}");
        assert!(
            error.contains("Plans with a Graph checkpoint: other-plan."),
            "{error}"
        );
    }

    // ── Round v8's broken plan (gap-5043c6, bug-649557) ─────────────────

    /// The `broken` plan of round v8's captures: one task, whose check fails.
    const BROKEN_TOML: &str = r#"
[meta]
plan = "broken"

[[task]]
id = "T1"
title = "Parse the settings file"
role = "implementer"
files = ["settings.py"]
depends_on = []
verify = [{ phase = "imports", command = "python3 -c 'import settings'" }]
"#;

    /// What the check printed on a try that left `line` broken.
    fn traceback(root: &Path, line: &str, error: &str) -> String {
        format!(
            "verify[0:imports]: exit code: 1\n---stderr---\nTraceback (most recent call last):\n  \
             File \"<string>\", line 1, in <module>\n  File \"{}/.roko/worktrees/attempt-0b76/settings.py\", \
             line 2\n    {line}\n    ^\n{error}",
            root.display()
        )
    }

    /// A failed run of `broken`, as round v8's capture recorded it: two
    /// tries that fail check `imports`, each with a helper call in the cost
    /// log, a verdict in the run's `attempts.jsonl`, a gate failure and an
    /// episode.
    fn broken_run() -> tempfile::TempDir {
        use roko_learn::telemetry::{
            AttemptIdentity, AttemptKey, AttemptOutcome, AttemptVerdictRecord, TelemetryWriter,
            TelemetryWriterConfig, VerifyStepVerdict,
        };

        let workspace = tempfile::tempdir().expect("tempdir");
        let root = workspace.path();
        let dir = root.join("plans/broken");
        std::fs::create_dir_all(&dir).expect("plan dir");
        std::fs::write(dir.join("tasks.toml"), BROKEN_TOML).expect("tasks.toml");
        std::fs::create_dir_all(root.join(".roko/learn")).expect("learn dir");
        let plan = Plan {
            id: "broken".to_string(),
            tasks: TasksFile::parse(&dir.join("tasks.toml")).expect("parse tasks.toml"),
            dir,
        };
        let mut checkpoint = start_plan_checkpoint(root, &plan).expect("checkpoint");
        checkpoint
            .take_cost_ledger()
            .persist(300_000, 0, Vec::new())
            .expect("cost ledger");
        let run_id = checkpoint.run_id().to_string();
        checkpoint
            .finish_with_status(GraphCheckpointStatus::Failed)
            .expect("finish");

        let call =
            |role: &str, model: &str, at: &str, ms: u64, cost: f64, success: bool| CostRecord {
                role: role.into(),
                model: model.into(),
                plan_id: "broken".into(),
                duration_ms: ms,
                priced: Some(true),
                ..attempt("T1", at, success, cost)
            };
        write_jsonl(
            &root.join(".roko/learn/costs.jsonl"),
            &[
                call(
                    "helper",
                    "helper-model",
                    "2026-11-12T09:33:54.966+00:00",
                    8,
                    0.0,
                    true,
                ),
                call(
                    "implementer",
                    "glm-4.7",
                    "2026-11-12T09:33:54.986+00:00",
                    4622,
                    0.13,
                    false,
                ),
                call(
                    "helper",
                    "helper-model",
                    "2026-11-12T09:34:00.896+00:00",
                    8,
                    0.0,
                    true,
                ),
                call(
                    "implementer",
                    "glm-4.7",
                    "2026-11-12T09:34:00.913+00:00",
                    5352,
                    0.17,
                    false,
                ),
            ],
        );
        let failure = |at: &str, summary: String| GateFailureRecord {
            plan_id: "broken".into(),
            failure_kind: GateFailureKind::Permanent,
            primary_class: FailureClass::Unknown,
            recommended_action: GateFailureAction::Retry,
            ..gate_failure("T1", at, &summary)
        };
        write_jsonl(
            &root.join(".roko/learn/gate-failures.jsonl"),
            &[
                failure(
                    "2026-11-12T09:33:54.939Z",
                    traceback(
                        root,
                        "return dict(",
                        "SyntaxError: unexpected EOF while parsing",
                    ),
                ),
                failure(
                    "2026-11-12T09:34:00.877Z",
                    traceback(root, "pass", "SyntaxError: invalid syntax"),
                ),
            ],
        );
        let reason = "verify: 1/2 verify step(s) failed for task `Parse the settings file`";
        write_jsonl(
            &root.join(".roko/episodes.jsonl"),
            &[
                episode(
                    "ep-1",
                    "broken",
                    "T1",
                    "2026-11-12T09:33:54.967Z",
                    Some(reason),
                ),
                episode(
                    "ep-2",
                    "broken",
                    "T1",
                    "2026-11-12T09:34:00.896Z",
                    Some(reason),
                ),
            ],
        );
        let verdict = |attempt: u32, started: i64, settled: i64, cost: f64| {
            let key = AttemptKey::new(run_id.as_str(), "broken", "T1", attempt);
            let mut verdict = AttemptVerdictRecord::settle(
                AttemptIdentity::new(&key),
                AttemptOutcome::GateFailed,
                true,
            );
            verdict.executed.model_dispatched = Some("glm-4.7".to_string());
            verdict.timing.attempt_started_at = Some(started);
            verdict.timing.settled_at = Some(settled);
            verdict.cost.billed_usd = Some(cost);
            verdict.steps = vec![
                VerifyStepVerdict {
                    rung: "custom:imports".to_string(),
                    passed: Some(false),
                    exit_code: Some(1),
                    ..VerifyStepVerdict::default()
                },
                VerifyStepVerdict {
                    rung: "verify:1/compile".to_string(),
                    skipped: true,
                    skip_reason: Some("fail_fast".to_string()),
                    ..VerifyStepVerdict::default()
                },
            ];
            verdict
        };
        let writer = TelemetryWriter::spawn(
            &RokoLayout::for_project(root).run_dir(&run_id),
            TelemetryWriterConfig::default(),
        )
        .expect("spawn writer");
        assert!(writer.submit(verdict(1, 1_794_476_029_846, 1_794_476_034_967, 0.13)));
        assert!(writer.submit(verdict(2, 1_794_476_035_082, 1_794_476_040_896, 0.17)));
        assert_eq!(writer.close().written, 2);
        workspace
    }

    /// bug-649557: a task's tries are its own calls. The helper calls each
    /// try made after its failed check are spend, and count among the run's
    /// calls, but they are not tries: two tries read two, in JSON and text.
    #[test]
    fn diagnose_counts_a_tasks_tries_without_helper_calls() {
        let workspace = broken_run();
        let report = build_report(workspace.path(), "broken", false).expect("report");

        let t1 = task(&report, "T1");
        assert_eq!(t1.attempt_count, 2, "{:#?}", t1.attempts);
        assert_eq!(t1.failed_attempts, 2);
        let models: Vec<&str> = t1
            .attempts
            .iter()
            .map(|attempt| attempt.model.as_str())
            .collect();
        assert_eq!(models, ["glm-4.7", "glm-4.7"]);
        assert!(
            t1.reason.starts_with("failed after 2 attempts"),
            "{}",
            t1.reason
        );
        assert_eq!(t1.tries.len(), 2, "{:#?}", t1.tries);
        let run_state = report.run_state.as_ref().expect("run state");
        assert_eq!(run_state.total_agent_calls, 4);

        let text = render_text(&report, false);
        assert!(!text.contains("helper-model"), "{text}");
        assert!(text.contains("2 tries"), "{text}");
        assert!(!text.contains("try 3"), "{text}");
    }

    /// gap-5043c6: diagnose names the plan and how its run ended; shows the
    /// task as the run's table does, with the check it failed and its
    /// command, a line per try (time, spend, model, the check's error), and
    /// what the check printed on the last try, once, with paths in the
    /// workspace shown relative to it; then the command that runs it again,
    /// what that does, and what to change first.
    #[test]
    fn diagnose_shows_each_try_and_the_check_output_once() {
        let workspace = broken_run();
        let report = build_report(workspace.path(), "broken", false).expect("report");
        let updated = report
            .graph_run
            .as_ref()
            .and_then(|run| run.updated_at.as_deref())
            .and_then(rfc3339_ms)
            .expect("updated_at");
        let text = render_lines(&report, false, Style::plain(), updated + 120_000).join("\n");

        assert_eq!(text.matches("line 1, in <module>").count(), 1, "{text}");
        assert!(
            !text.contains(&workspace.path().display().to_string()),
            "{text}"
        );
        insta::assert_snapshot!("diagnose_broken", text);

        // At 80 columns on a terminal nothing reaches the last column.
        let style = Style::plain().with_live(true).with_width(80);
        let narrow = render_lines(&report, false, style, updated + 120_000);
        assert!(
            narrow
                .iter()
                .all(|line| crate::term_style::visible_width(line) < 80),
            "{narrow:#?}"
        );
    }
}
