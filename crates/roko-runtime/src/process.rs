//! Process lifecycle management — spawn, track, kill, reap.
//!
//! Extracts the core process supervision patterns from `apps/mori/src/agent/connection.rs`
//! and `apps/mori/src/agent/mod.rs` into reusable, domain-agnostic primitives.
//!
//! The key abstraction is [`ProcessHandle`], which wraps a `tokio::process::Child` and
//! provides:
//! - Unique process identity via [`ProcessId`].
//! - Cooperative shutdown with configurable grace period.
//! - Exit status tracking.
//!
//! A child's stdin is closed, and its stdout and stderr go to bounded logs in
//! [`SpawnConfig::output_dir`] or nowhere: never into a pipe nobody reads,
//! where the child would block once the pipe is full (`output`).
//!
//! Each child belongs to one task, [`watch_child`], from its spawn to its exit
//! (ASYNC-06). The task waits for the child, so it is reaped the moment it
//! exits, and stops or kills it when its handle asks or its own cancellation
//! token fires; the handle only asks the task and reads the exit it saw. A
//! child that exits by itself leaves the supervisor's table at once, its exit
//! recorded, so nothing counts a dead child as running, and the task ends with
//! the child.
//!
//! [`ProcessSupervisor`] manages a pool of handles and provides bulk operations
//! (shut down all, kill all, wait for all).

mod output;

pub use output::{OUTPUT_LOG_MAX_BYTES, STDERR_LOG, STDOUT_LOG};

use std::{
    collections::HashMap,
    fmt,
    path::{Path, PathBuf},
    process::ExitStatus,
    sync::{
        Arc, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
use nix::{
    errno::Errno,
    sys::signal::{Signal, kill},
    unistd::Pid,
};
use parking_lot::Mutex;
use tokio::{
    process::{Child, Command},
    sync::{mpsc, oneshot, watch},
    task::JoinSet,
    time::timeout,
};
use tracing::{debug, info, warn};

use crate::cancel::CancelToken;

const DEFAULT_GRACE_PERIOD: Duration = Duration::from_secs(5);

/// Default location for durable process-session state under a workspace.
#[must_use]
pub fn default_process_session_ledger_path(workdir: &Path) -> PathBuf {
    roko_core::layout::RokoLayout::for_project(workdir).process_sessions_path()
}

/// Monotonically increasing process identifier, unique within a single runtime.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct ProcessId(pub u64);

impl fmt::Display for ProcessId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "pid:{}", self.0)
    }
}

static NEXT_PID: AtomicU64 = AtomicU64::new(1);

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis().min(u128::from(u64::MAX))).unwrap_or(u64::MAX)
        })
}

impl ProcessId {
    /// Allocate the next unique process ID.
    pub fn next() -> Self {
        Self(NEXT_PID.fetch_add(1, Ordering::Relaxed))
    }
}

/// Configuration for spawning a managed process.
#[derive(Debug, Clone)]
pub struct SpawnConfig {
    /// The executable to run.
    pub program: String,
    /// Command-line arguments.
    pub args: Vec<String>,
    /// Working directory. If `None`, inherits the current directory.
    pub working_dir: Option<PathBuf>,
    /// Environment variables to set (additive to the inherited env).
    pub env: HashMap<String, String>,
    /// How long to wait after asking the process to stop before force-killing it.
    pub grace_period: Duration,
    /// Optional external cancellation trigger for this specific child process.
    pub cancellation: Option<CancelToken>,
    /// Optional durable session metadata for resume and interruption diagnosis.
    pub session: Option<ProcessSessionConfig>,
    /// The directory the child's stdout and stderr are kept in, as
    /// [`STDOUT_LOG`] and [`STDERR_LOG`], each holding its newest output (at
    /// most [`OUTPUT_LOG_MAX_BYTES`], and as much again in `<log>.1`). `None`
    /// discards them.
    pub output_dir: Option<PathBuf>,
    /// Human-readable label for logging.
    pub label: String,
}

/// Erlang/OTP-style supervision strategy for managed processes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SupervisionStrategy {
    /// Restart only the failed process.
    OneForOne {
        /// Maximum restarts in the configured time window.
        max_restarts: u32,
        /// Sliding restart window in milliseconds.
        within_ms: u64,
        /// Fallback tier label for escalation.
        fallback_tier: String,
    },
    /// Restart every managed process when one fails.
    OneForAll {
        /// Maximum restarts in the configured time window.
        max_restarts: u32,
    },
    /// Restart the failed process and those started after it.
    RestForOne {
        /// Maximum restarts in the configured time window.
        max_restarts: u32,
    },
}

impl Default for SupervisionStrategy {
    fn default() -> Self {
        Self::OneForOne {
            max_restarts: 0,
            within_ms: 0,
            fallback_tier: "standard".into(),
        }
    }
}

impl SupervisionStrategy {
    const fn max_restarts(&self) -> u32 {
        match self {
            Self::OneForOne { max_restarts, .. }
            | Self::OneForAll { max_restarts }
            | Self::RestForOne { max_restarts } => *max_restarts,
        }
    }

    const fn within_ms(&self) -> u64 {
        match self {
            Self::OneForOne { within_ms, .. } => *within_ms,
            Self::OneForAll { .. } | Self::RestForOne { .. } => 0,
        }
    }

    fn fallback_tier(&self) -> Option<&str> {
        match self {
            Self::OneForOne { fallback_tier, .. } => Some(fallback_tier.as_str()),
            _ => None,
        }
    }
}

impl Default for SpawnConfig {
    fn default() -> Self {
        Self {
            program: String::new(),
            args: Vec::new(),
            working_dir: None,
            env: HashMap::new(),
            grace_period: DEFAULT_GRACE_PERIOD,
            cancellation: None,
            session: None,
            output_dir: None,
            label: String::from("unnamed"),
        }
    }
}

/// Durable metadata attached to a supervised child process.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProcessSessionConfig {
    /// Stable session id shared by resume attempts.
    pub session_id: String,
    /// Unique invocation id for this child process.
    pub invocation_id: String,
    /// Backend/provider identifier.
    pub backend_id: String,
    /// Optional task id this process is serving.
    #[serde(default)]
    pub task_id: Option<String>,
    /// Reuse policy id active for this invocation.
    #[serde(default)]
    pub reuse_policy_id: Option<String>,
    /// Whether this interrupted invocation may be resumed.
    #[serde(default)]
    pub resumable: bool,
    /// Optional request timeout in milliseconds.
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// JSON file where session records should be persisted.
    pub ledger_path: PathBuf,
}

/// Durable state for a process-backed invocation.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ProcessSessionState {
    /// Process was spawned and has not recorded a terminal state.
    Started,
    /// Process exited with status 0.
    Succeeded,
    /// Process exited with a non-zero status.
    Failed,
    /// Supervisor wait timed out and the process remained tracked.
    TimedOut,
    /// Process was cancelled or force-killed by the supervisor.
    Cancelled,
}

impl ProcessSessionState {
    /// Whether this state is terminal for normal execution.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }

    /// Whether a session in this state can be offered for resume.
    #[must_use]
    pub const fn is_resumable(self) -> bool {
        matches!(self, Self::Started | Self::TimedOut | Self::Cancelled)
    }
}

/// One durable process-session ledger row.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProcessSessionRecord {
    /// Stable session id shared by resume attempts.
    pub session_id: String,
    /// Unique invocation id for this child process.
    pub invocation_id: String,
    /// Backend/provider identifier.
    pub backend_id: String,
    /// Optional task id this process is serving.
    #[serde(default)]
    pub task_id: Option<String>,
    /// Reuse policy id active for this invocation.
    #[serde(default)]
    pub reuse_policy_id: Option<String>,
    /// Whether interrupted states may be resumed.
    #[serde(default)]
    pub resumable: bool,
    /// Supervisor process id.
    pub process_id: ProcessId,
    /// OS process id, if known.
    #[serde(default)]
    pub os_pid: Option<u32>,
    /// Human-readable process label.
    pub label: String,
    /// Program path.
    pub program: String,
    /// Command arguments.
    pub args: Vec<String>,
    /// Unix milliseconds when the process was spawned.
    pub started_at_ms: u64,
    /// Unix milliseconds when the latest state was recorded.
    pub updated_at_ms: u64,
    /// Unix milliseconds when the process ended, if known.
    #[serde(default)]
    pub ended_at_ms: Option<u64>,
    /// Timeout configured for the invocation.
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// Current durable state.
    pub state: ProcessSessionState,
    /// Optional structured reason string.
    #[serde(default)]
    pub reason: Option<String>,
}

/// Operator-facing aggregate over the durable process-session ledger.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProcessSessionStateSummary {
    /// Total durable records in the ledger.
    pub total: usize,
    /// Records currently in `started`.
    pub started: usize,
    /// Records that reached `succeeded`.
    pub succeeded: usize,
    /// Records that reached `failed`.
    pub failed: usize,
    /// Records that reached `timed_out`.
    pub timed_out: usize,
    /// Records that reached `cancelled`.
    pub cancelled: usize,
    /// Latest records that are eligible for resume under their own metadata.
    pub resumable: usize,
    /// Resumable records older than the operator's configured staleness window.
    pub stale: usize,
    /// Latest update timestamp observed in the ledger.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_updated_at_ms: Option<u64>,
}

/// Resume compatibility policy applied to a durable process-session record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessResumePolicy {
    /// Expected backend/provider id. Mismatches fail closed.
    pub expected_backend_id: Option<String>,
    /// Expected task id. Mismatches fail closed.
    pub expected_task_id: Option<String>,
    /// Maximum allowed age since the latest ledger update.
    pub max_staleness_ms: Option<u64>,
    /// Current wall-clock time in Unix milliseconds.
    pub now_ms: Option<u64>,
}

/// Process-session ledger persisted as JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProcessSessionLedger {
    /// Ledger rows.
    #[serde(default)]
    pub records: Vec<ProcessSessionRecord>,
}

impl ProcessSessionLedger {
    /// Load a ledger from disk. Missing files load as empty ledgers.
    ///
    /// # Errors
    ///
    /// Returns JSON or filesystem errors other than missing-file.
    pub fn load(path: &std::path::Path) -> std::io::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err),
        }
    }

    /// Save the ledger to disk via tmp + rename.
    ///
    /// # Errors
    ///
    /// Returns filesystem or JSON serialization errors.
    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(&tmp, json)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    /// Insert or replace a record by invocation id.
    pub fn upsert(&mut self, record: ProcessSessionRecord) {
        if let Some(existing) = self
            .records
            .iter_mut()
            .find(|existing| existing.invocation_id == record.invocation_id)
        {
            *existing = record;
        } else {
            self.records.push(record);
        }
    }

    /// Find the newest record for a session id.
    #[must_use]
    pub fn latest_for_session(&self, session_id: &str) -> Option<&ProcessSessionRecord> {
        self.records
            .iter()
            .filter(|record| record.session_id == session_id)
            .max_by_key(|record| record.updated_at_ms)
    }

    /// Validate that a session has a resumable latest record.
    pub fn validate_resume(
        &self,
        session_id: &str,
    ) -> Result<&ProcessSessionRecord, ProcessResumeError> {
        self.validate_resume_with_policy(session_id, &ProcessResumePolicy::default())
    }

    /// Validate that a session has a resumable latest record matching a policy.
    pub fn validate_resume_with_policy(
        &self,
        session_id: &str,
        policy: &ProcessResumePolicy,
    ) -> Result<&ProcessSessionRecord, ProcessResumeError> {
        let record = self
            .latest_for_session(session_id)
            .ok_or(ProcessResumeError::NotFound)?;
        if !record.resumable {
            return Err(ProcessResumeError::NotResumable);
        }
        if !record.state.is_resumable() {
            return Err(ProcessResumeError::TerminalState(record.state));
        }
        if let Some(expected) = &policy.expected_backend_id
            && &record.backend_id != expected
        {
            return Err(ProcessResumeError::BackendMismatch {
                expected: expected.clone(),
                actual: record.backend_id.clone(),
            });
        }
        if let Some(expected) = &policy.expected_task_id
            && record.task_id.as_ref() != Some(expected)
        {
            return Err(ProcessResumeError::TaskMismatch {
                expected: expected.clone(),
                actual: record.task_id.clone(),
            });
        }
        if let Some(max_staleness_ms) = policy.max_staleness_ms {
            let now_ms = policy.now_ms.unwrap_or_else(unix_ms);
            let age_ms = now_ms.saturating_sub(record.updated_at_ms);
            if age_ms > max_staleness_ms {
                return Err(ProcessResumeError::Stale {
                    max_staleness_ms,
                    age_ms,
                });
            }
        }
        Ok(record)
    }

    /// Build an operator-facing state summary.
    #[must_use]
    pub fn state_summary(
        &self,
        stale_after_ms: Option<u64>,
        now_ms: u64,
    ) -> ProcessSessionStateSummary {
        let mut summary = ProcessSessionStateSummary::default();
        for record in &self.records {
            summary.total += 1;
            summary.latest_updated_at_ms = Some(
                summary
                    .latest_updated_at_ms
                    .map_or(record.updated_at_ms, |latest| {
                        latest.max(record.updated_at_ms)
                    }),
            );
            match record.state {
                ProcessSessionState::Started => summary.started += 1,
                ProcessSessionState::Succeeded => summary.succeeded += 1,
                ProcessSessionState::Failed => summary.failed += 1,
                ProcessSessionState::TimedOut => summary.timed_out += 1,
                ProcessSessionState::Cancelled => summary.cancelled += 1,
            }
            if record.resumable && record.state.is_resumable() {
                summary.resumable += 1;
                if stale_after_ms
                    .is_some_and(|max_age| now_ms.saturating_sub(record.updated_at_ms) > max_age)
                {
                    summary.stale += 1;
                }
            }
        }
        summary
    }
}

/// Resume validation error for process session ledgers.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProcessResumeError {
    /// No record exists for the requested session.
    #[error("process session not found")]
    NotFound,
    /// Record is not marked resumable.
    #[error("process session is not marked resumable")]
    NotResumable,
    /// Latest record is terminal.
    #[error("process session reached terminal state {0:?}")]
    TerminalState(ProcessSessionState),
    /// Latest record belongs to a different backend/provider.
    #[error("process session backend mismatch: expected {expected}, found {actual}")]
    BackendMismatch {
        /// Expected backend id.
        expected: String,
        /// Actual backend id in the ledger.
        actual: String,
    },
    /// Latest record belongs to a different task.
    #[error("process session task mismatch: expected {expected}, found {actual:?}")]
    TaskMismatch {
        /// Expected task id.
        expected: String,
        /// Actual task id in the ledger.
        actual: Option<String>,
    },
    /// Latest record is older than the configured resume staleness window.
    #[error("process session is stale: age {age_ms} ms exceeds {max_staleness_ms} ms")]
    Stale {
        /// Configured maximum staleness.
        max_staleness_ms: u64,
        /// Observed age.
        age_ms: u64,
    },
}

/// Outcome of a completed process.
#[derive(Debug, Clone)]
pub struct ProcessOutcome {
    /// The internal process identifier.
    pub id: ProcessId,
    /// Human-readable label.
    pub label: String,
    /// Exit status, if available.
    pub exit_status: Option<ExitStatus>,
    /// True if the process was killed by the supervisor (not a natural exit).
    pub was_killed: bool,
}

/// Live snapshot of a supervised child process.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProcessSnapshot {
    /// The internal process identifier.
    pub id: ProcessId,
    /// Human-readable label.
    pub label: String,
    /// OS process id, if available.
    #[serde(default)]
    pub os_pid: Option<u32>,
    /// Process uptime in milliseconds.
    pub uptime_ms: u64,
    /// Durable session id attached to this process, if any.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Durable invocation id attached to this process, if any.
    #[serde(default)]
    pub invocation_id: Option<String>,
    /// Backend/provider id attached to this process, if any.
    #[serde(default)]
    pub backend_id: Option<String>,
    /// Task id attached to this process, if any.
    #[serde(default)]
    pub task_id: Option<String>,
    /// Reuse policy id attached to this process, if any.
    #[serde(default)]
    pub reuse_policy_id: Option<String>,
    /// Whether this process-session can be offered for resume.
    pub resumable: bool,
    /// Configured timeout in milliseconds.
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

/// A handle to a managed child process. The child itself belongs to the task
/// that waits for it ([`watch_child`]): the handle asks that task to stop or
/// kill it, and reads the exit the task saw. Dropping the handle kills the
/// child, as dropping the child would.
pub struct ProcessHandle {
    /// Internal unique identifier.
    pub id: ProcessId,
    /// Human-readable label.
    pub label: String,
    os_pid: Option<u32>,
    grace_period: Duration,
    cancel: CancelToken,
    spawn_config: SpawnConfig,
    session: Option<ProcessSessionConfig>,
    started_at: Instant,
    /// Requests to the task that owns the child.
    requests: mpsc::UnboundedSender<Request>,
    /// The child's end once that task saw it: its exit status, or `None`
    /// when waiting for it failed.
    exit: watch::Receiver<Option<Option<ExitStatus>>>,
}

/// What a [`ProcessHandle`] asks of the task that owns its child.
enum Request {
    /// Stop it: SIGTERM, then a kill once the grace period passes.
    Stop(oneshot::Sender<Stopped>),
    /// Kill it at once.
    Kill(oneshot::Sender<Stopped>),
}

/// How a stop or a kill left a child.
#[derive(Debug, Clone, Copy)]
struct Stopped {
    /// Its exit status, when it could be read.
    status: Option<ExitStatus>,
    /// It was killed: it did not exit within its grace period, or a kill
    /// was asked for.
    killed: bool,
    /// It had exited before the request came.
    already_exited: bool,
}

impl ProcessHandle {
    fn record_session_state(&self, state: ProcessSessionState, reason: Option<String>) {
        let Some(session) = &self.session else {
            return;
        };
        let mut ledger = match ProcessSessionLedger::load(&session.ledger_path) {
            Ok(ledger) => ledger,
            Err(err) => {
                warn!(
                    path = %session.ledger_path.display(),
                    error = %err,
                    "failed to load process session ledger"
                );
                ProcessSessionLedger::default()
            }
        };
        let now = unix_ms();
        let existing_started_at = ledger
            .records
            .iter()
            .find(|record| record.invocation_id == session.invocation_id)
            .map(|record| record.started_at_ms)
            .unwrap_or(now);
        ledger.upsert(ProcessSessionRecord {
            session_id: session.session_id.clone(),
            invocation_id: session.invocation_id.clone(),
            backend_id: session.backend_id.clone(),
            task_id: session.task_id.clone(),
            reuse_policy_id: session.reuse_policy_id.clone(),
            resumable: session.resumable,
            process_id: self.id,
            os_pid: self.os_pid,
            label: self.label.clone(),
            program: self.spawn_config.program.clone(),
            args: self.spawn_config.args.clone(),
            started_at_ms: existing_started_at,
            updated_at_ms: now,
            ended_at_ms: state.is_terminal().then_some(now),
            timeout_ms: session.timeout_ms,
            state,
            reason,
        });
        if let Err(err) = ledger.save(&session.ledger_path) {
            warn!(
                path = %session.ledger_path.display(),
                error = %err,
                "failed to save process session ledger"
            );
        }
    }

    fn outcome(&self, exit_status: Option<ExitStatus>, was_killed: bool) -> ProcessOutcome {
        ProcessOutcome {
            id: self.id,
            label: self.label.clone(),
            exit_status,
            was_killed,
        }
    }

    /// Record in the session ledger how a stop or a kill left the child:
    /// how it exited when it had exited before (`exited_before` says so),
    /// else `cancelled`.
    fn record_stop(&self, stopped: Stopped, exited_before: &str) {
        if stopped.already_exited {
            self.record_exit(stopped.status, exited_before);
        } else {
            let reason = if stopped.killed {
                "force killed"
            } else {
                "shutdown requested"
            };
            self.record_session_state(ProcessSessionState::Cancelled, Some(reason.to_string()));
        }
    }

    /// Record in the session ledger that the child exited by itself, with
    /// `status`, for `reason`.
    fn record_exit(&self, status: Option<ExitStatus>, reason: &str) {
        let state = if status.as_ref().is_some_and(ExitStatus::success) {
            ProcessSessionState::Succeeded
        } else {
            ProcessSessionState::Failed
        };
        self.record_session_state(state, Some(reason.to_string()));
    }

    /// Ask the task that owns the child to stop or kill it, and wait for its
    /// answer. A task that has ended answered by ending: its child had
    /// exited, and its exit is the answer.
    async fn ask(&mut self, request: fn(oneshot::Sender<Stopped>) -> Request) -> Stopped {
        let (reply, answer) = oneshot::channel();
        if self.requests.send(request(reply)).is_ok()
            && let Ok(stopped) = answer.await
        {
            return stopped;
        }
        Stopped {
            status: self.wait().await.ok(),
            killed: false,
            already_exited: true,
        }
    }

    async fn force_kill(&mut self) -> ProcessOutcome {
        self.cancel.cancel();
        let stopped = self.ask(Request::Kill).await;
        self.record_stop(stopped, "process exited before force kill");
        self.outcome(stopped.status, stopped.killed)
    }

    /// Whether the child has exited.
    fn has_exited(&self) -> bool {
        self.exit.borrow().is_some()
    }

    /// The OS-level PID, if available.
    pub const fn os_pid(&self) -> Option<u32> {
        self.os_pid
    }

    /// Check if the process has exited without blocking.
    ///
    /// # Errors
    ///
    /// Returns an error when the child exited but its exit status could not
    /// be read.
    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        match *self.exit.borrow() {
            None => Ok(None),
            Some(Some(status)) => Ok(Some(status)),
            Some(None) => Err(unknown_exit()),
        }
    }

    /// Wait for the process to exit.
    ///
    /// # Errors
    ///
    /// Returns an error when the child's exit status could not be read.
    pub async fn wait(&mut self) -> std::io::Result<ExitStatus> {
        match self.exit.wait_for(Option::is_some).await {
            Ok(exit) => (*exit).flatten().ok_or_else(unknown_exit),
            Err(_) => Err(unknown_exit()),
        }
    }

    /// Gracefully shut down: on Unix send `SIGTERM`, wait `grace_period`, then
    /// escalate to a force kill. On Windows the supervisor waits for the grace
    /// period and then uses `Child::kill()`.
    pub async fn shutdown(&mut self) -> ProcessOutcome {
        debug!(id = %self.id, label = %self.label, "shutting down process");
        self.cancel.cancel();
        let stopped = self.ask(Request::Stop).await;
        self.record_stop(stopped, "process exited before shutdown");
        self.outcome(stopped.status, stopped.killed)
    }

    /// The cancellation token associated with this process.
    pub const fn cancel_token(&self) -> &CancelToken {
        &self.cancel
    }

    /// How long this process has been alive.
    pub fn uptime(&self) -> Duration {
        self.started_at.elapsed()
    }
}

enum WaitResult {
    Completed(ProcessOutcome),
    TimedOut(Box<ProcessHandle>),
}

impl fmt::Debug for ProcessHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProcessHandle")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("os_pid", &self.os_pid)
            .finish_non_exhaustive()
    }
}

/// The error of a child whose exit status could not be read.
fn unknown_exit() -> std::io::Error {
    std::io::Error::other("the supervised process ended, but its exit status could not be read")
}

/// The handles a supervisor holds, by id.
type Handles = Mutex<HashMap<ProcessId, ProcessHandle>>;

/// What the task that owns a child needs to know of it.
struct Watched {
    id: ProcessId,
    label: String,
    os_pid: Option<u32>,
    grace_period: Duration,
}

/// The task that owns supervised child `child` from its spawn to its exit
/// (ASYNC-06). It waits for the child to exit, which reaps it, while it
/// serves its handle's requests to stop or kill it; and it stops the child
/// when `cancellation`, the child's own token, fires, taking its handle out of
/// `handles` first, as a supervisor's shutdown does. When the child exits it
/// says so on `exit`. A child that exited by itself, whose handle is still in
/// `handles`, leaves them, and its exit is recorded in its session ledger; a
/// handle someone took out is theirs to record. A handle that is dropped
/// kills its child. The task ends with the child.
async fn watch_child(
    mut child: Child,
    watched: Watched,
    mut requests: mpsc::UnboundedReceiver<Request>,
    exit: watch::Sender<Option<Option<ExitStatus>>>,
    handles: Weak<Handles>,
    mut cancellation: Option<CancelToken>,
) {
    enum Woke {
        Exited(Option<ExitStatus>),
        Asked(Option<Request>),
        Cancelled,
    }
    let status = loop {
        let token = cancellation.clone();
        let cancelled = async move {
            match token {
                Some(token) => token.cancelled().await,
                None => std::future::pending().await,
            }
        };
        let woke = tokio::select! {
            status = child.wait() => Woke::Exited(status.ok()),
            request = requests.recv() => Woke::Asked(request),
            () = cancelled => Woke::Cancelled,
        };
        match woke {
            Woke::Exited(status) => break status,
            Woke::Asked(Some(Request::Stop(reply))) => {
                let stopped = stop_child(&mut child, &watched).await;
                let _ = reply.send(stopped);
                break stopped.status;
            }
            Woke::Asked(Some(Request::Kill(reply))) => {
                let stopped = kill_child(&mut child, &watched).await;
                let _ = reply.send(stopped);
                break stopped.status;
            }
            // Its handle is gone: nobody can stop the child any more.
            Woke::Asked(None) => break kill_child(&mut child, &watched).await.status,
            Woke::Cancelled => {
                cancellation = None;
                let held = handles
                    .upgrade()
                    .and_then(|handles| handles.lock().remove(&watched.id));
                // A handle someone took out is theirs to stop.
                if let Some(handle) = held {
                    handle.cancel.cancel();
                    let stopped = stop_child(&mut child, &watched).await;
                    handle.record_stop(stopped, "process exited before shutdown");
                    break stopped.status;
                }
            }
        }
    };
    // Said before the handle leaves the table: a handle put back after a
    // wait sees the exit and is not put back.
    exit.send_replace(Some(status));
    let held = handles
        .upgrade()
        .and_then(|handles| handles.lock().remove(&watched.id));
    if let Some(handle) = held {
        debug!(id = %watched.id, label = %watched.label, code = ?status.and_then(|status| status.code()), "supervised process exited");
        handle.record_exit(status, "process exited");
    }
}

/// Whether `child` has exited, and how.
fn exited(child: &mut Child, watched: &Watched) -> Option<ExitStatus> {
    match child.try_wait() {
        Ok(status) => status,
        Err(error) => {
            warn!(id = %watched.id, label = %watched.label, %error, "error checking process status");
            None
        }
    }
}

/// Stop `child`: SIGTERM on Unix, then up to its grace period for it to
/// exit, then a kill. A child that has exited already is left as it is.
async fn stop_child(child: &mut Child, watched: &Watched) -> Stopped {
    if let Some(status) = exited(child, watched) {
        return Stopped {
            status: Some(status),
            killed: false,
            already_exited: true,
        };
    }
    #[cfg(unix)]
    send_signal(watched, Signal::SIGTERM);
    match timeout(watched.grace_period, child.wait()).await {
        Ok(Ok(status)) => {
            info!(id = %watched.id, label = %watched.label, code = ?status.code(), "process exited within grace period");
            return Stopped {
                status: Some(status),
                killed: false,
                already_exited: false,
            };
        }
        Ok(Err(error)) => {
            warn!(id = %watched.id, label = %watched.label, %error, "error waiting for process");
        }
        Err(_) => {
            debug!(id = %watched.id, label = %watched.label, "grace period expired, force killing");
        }
    }
    kill_child(child, watched).await
}

/// Kill `child` at once, and wait for it. A child that has exited already
/// is left as it is.
async fn kill_child(child: &mut Child, watched: &Watched) -> Stopped {
    if let Some(status) = exited(child, watched) {
        return Stopped {
            status: Some(status),
            killed: false,
            already_exited: true,
        };
    }
    #[cfg(unix)]
    send_signal(watched, Signal::SIGKILL);
    let _ = child.start_kill();
    let status = child.wait().await.ok();
    warn!(id = %watched.id, label = %watched.label, "process force-killed");
    Stopped {
        status,
        killed: true,
        already_exited: false,
    }
}

/// Send `signal` to the child `watched` names. Only the task that owns the
/// child calls this, after `try_wait` found it running: until that task
/// reaps it, its pid is its own, so no other process can get the signal.
#[cfg(unix)]
fn send_signal(watched: &Watched, signal: Signal) {
    let Some(pid) = watched.os_pid else {
        return;
    };
    let Ok(raw_pid) = i32::try_from(pid) else {
        warn!(id = %watched.id, label = %watched.label, os_pid = pid, "child pid does not fit into a platform pid_t");
        return;
    };
    match kill(Pid::from_raw(raw_pid), signal) {
        Ok(()) => {
            debug!(id = %watched.id, label = %watched.label, signal = ?signal, "sent signal to child process");
        }
        Err(Errno::ESRCH) => {
            debug!(id = %watched.id, label = %watched.label, signal = ?signal, "child already exited before signalling");
        }
        Err(err) => {
            warn!(id = %watched.id, label = %watched.label, signal = ?signal, error = %err, "failed to send signal to child process");
        }
    }
}

/// Manages a pool of child processes with bulk lifecycle operations.
pub struct ProcessSupervisor {
    handles: Arc<Handles>,
    restart_history: Mutex<HashMap<String, Vec<Instant>>>,
    cancel: CancelToken,
    strategy: SupervisionStrategy,
    /// The task that owns each child ([`watch_child`]), which also watches its
    /// cancellation token (gap-7b065c). Keeping the `JoinHandle`s lets
    /// `shutdown_all` wait for them and `Drop` stop them, and surfaces a
    /// task's panic; `spawn` prunes finished ones, so the list holds the tasks
    /// of live children.
    background_tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl std::fmt::Debug for ProcessSupervisor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessSupervisor")
            .field("strategy", &self.strategy)
            .finish_non_exhaustive()
    }
}

impl ProcessSupervisor {
    /// Create a new supervisor with a root cancellation token.
    pub fn new(cancel: CancelToken) -> Self {
        Self {
            handles: Arc::new(Mutex::new(HashMap::new())),
            restart_history: Mutex::new(HashMap::new()),
            cancel,
            strategy: SupervisionStrategy::default(),
            background_tasks: Mutex::new(Vec::new()),
        }
    }

    /// Drop the finished tasks of exited children and log any that panicked
    /// (gap-7b065c). `spawn` calls this before it records a new task.
    async fn reap_background_tasks(&self) {
        let finished: Vec<_> = {
            let mut tasks = self.background_tasks.lock();
            let mut remaining = Vec::with_capacity(tasks.len());
            let mut done = Vec::new();
            for handle in tasks.drain(..) {
                if handle.is_finished() {
                    done.push(handle);
                } else {
                    remaining.push(handle);
                }
            }
            *tasks = remaining;
            done
        };
        for handle in finished {
            if let Err(err) = handle.await
                && err.is_panic()
            {
                warn!("cancellation watcher panicked: {err}");
            }
        }
    }

    /// Override the supervision strategy.
    #[must_use]
    pub fn with_strategy(mut self, strategy: SupervisionStrategy) -> Self {
        self.strategy = strategy;
        self
    }

    /// Current supervision strategy.
    #[must_use]
    pub const fn strategy(&self) -> &SupervisionStrategy {
        &self.strategy
    }

    /// Spawn a new managed process.
    ///
    /// # Errors
    ///
    /// Returns any I/O error from configuring or spawning the child process.
    pub async fn spawn(&self, config: SpawnConfig) -> std::io::Result<ProcessId> {
        let id = ProcessId::next();
        let child_cancel = self.cancel.child();
        let external_cancellation = config.cancellation.clone();
        let spawn_config = config.clone();
        let session = config.session.clone();
        let label = config.label.clone();

        // The child's output goes to its logs or nowhere, never into a pipe
        // nobody reads (`output`).
        let output_dir = config.output_dir.as_deref();
        let stdout_log = open_output_log(output_dir, STDOUT_LOG, &label).await;
        let stderr_log = open_output_log(output_dir, STDERR_LOG, &label).await;
        let to_log = |log: &Option<output::OutputLog>| {
            if log.is_some() {
                std::process::Stdio::piped()
            } else {
                std::process::Stdio::null()
            }
        };

        let mut cmd = Command::new(&config.program);
        cmd.args(&config.args)
            .stdin(std::process::Stdio::null())
            .stdout(to_log(&stdout_log))
            .stderr(to_log(&stderr_log))
            .kill_on_drop(true);

        if let Some(ref dir) = config.working_dir {
            cmd.current_dir(dir);
        }
        for (k, v) in &config.env {
            cmd.env(k, v);
        }

        let mut child = cmd.spawn()?;
        let os_pid = child.id();
        if let (Some(log), Some(pipe)) = (stdout_log, child.stdout.take()) {
            tokio::spawn(output::drain(pipe, log, label.clone()));
        }
        if let (Some(log), Some(pipe)) = (stderr_log, child.stderr.take()) {
            tokio::spawn(output::drain(pipe, log, label.clone()));
        }

        info!(
            id = %id,
            label = %config.label,
            os_pid = ?os_pid,
            program = %config.program,
            "spawned process"
        );

        let (requests, asked) = mpsc::unbounded_channel();
        let (exited, exit) = watch::channel(None);
        let handle = ProcessHandle {
            id,
            label: label.clone(),
            os_pid,
            grace_period: config.grace_period,
            cancel: child_cancel,
            spawn_config,
            session,
            started_at: Instant::now(),
            requests,
            exit,
        };

        handle.record_session_state(ProcessSessionState::Started, None);
        // The handle goes in first, so a child that exits at once finds it.
        self.handles.lock().insert(id, handle);
        let watched = Watched {
            id,
            label,
            os_pid,
            grace_period: config.grace_period,
        };
        let task = tokio::spawn(watch_child(
            child,
            watched,
            asked,
            exited,
            Arc::downgrade(&self.handles),
            external_cancellation,
        ));
        self.reap_background_tasks().await;
        self.background_tasks.lock().push(task);

        Ok(id)
    }

    /// Shut down a single process by ID.
    pub async fn shutdown(&self, id: ProcessId) -> Option<ProcessOutcome> {
        let mut handle = self.handles.lock().remove(&id)?;
        Some(handle.shutdown().await)
    }

    /// Shut down all managed processes, returning their outcomes.
    pub async fn shutdown_all(&self) -> Vec<ProcessOutcome> {
        self.cancel.cancel();
        let handles: Vec<_> = {
            let mut map = self.handles.lock();
            map.drain().map(|(_, h)| h).collect()
        };

        let mut outcomes = Vec::with_capacity(handles.len());
        for mut handle in handles {
            outcomes.push(handle.shutdown().await);
        }

        // Every child is gone, so the task that owned it has ended or is ending.
        let watchers: Vec<_> = self.background_tasks.lock().drain(..).collect();
        for task in watchers {
            task.abort();
            if let Err(err) = task.await
                && err.is_panic()
            {
                warn!("cancellation watcher panicked: {err}");
            }
        }

        outcomes
    }

    /// Wait for all managed processes to exit within `timeout` per process.
    ///
    /// Any process that does not exit in time is reinserted into the
    /// supervisor so a subsequent [`ProcessSupervisor::kill_all`] call can
    /// forcefully terminate it.
    pub async fn wait_all(&self, wait_timeout: Duration) -> Vec<ProcessOutcome> {
        let handles: Vec<_> = {
            let mut map = self.handles.lock();
            map.drain().map(|(_, handle)| handle).collect()
        };

        let mut waiters = JoinSet::new();
        for mut handle in handles {
            waiters.spawn(async move {
                let id = handle.id;
                match timeout(wait_timeout, handle.wait()).await {
                    Ok(Ok(status)) => {
                        let state = if status.success() {
                            ProcessSessionState::Succeeded
                        } else {
                            ProcessSessionState::Failed
                        };
                        handle.record_session_state(state, Some("process exited".to_string()));
                        WaitResult::Completed(handle.outcome(Some(status), false))
                    }
                    Ok(Err(err)) => {
                        warn!(id = %id, label = %handle.label, error = %err, "error waiting for process during shutdown");
                        handle.record_session_state(
                            ProcessSessionState::TimedOut,
                            Some(format!("wait error: {err}")),
                        );
                        WaitResult::TimedOut(Box::new(handle))
                    }
                    Err(_) => {
                        debug!(id = %id, label = %handle.label, "process wait timed out during shutdown");
                        handle.record_session_state(
                            ProcessSessionState::TimedOut,
                            Some(format!("wait timed out after {} ms", wait_timeout.as_millis())),
                        );
                        WaitResult::TimedOut(Box::new(handle))
                    }
                }
            });
        }

        let mut completed = Vec::new();
        let mut timed_out = Vec::new();
        while let Some(result) = waiters.join_next().await {
            match result {
                Ok(WaitResult::Completed(outcome)) => completed.push(outcome),
                Ok(WaitResult::TimedOut(handle)) => timed_out.push(*handle),
                Err(err) => {
                    warn!(error = %err, "process shutdown wait task failed");
                }
            }
        }

        if !timed_out.is_empty() {
            let mut map = self.handles.lock();
            for mut handle in timed_out {
                // A child that exited after its wait ran out is not put back:
                // the task that owns it no longer finds it (`watch_child`).
                if handle.has_exited() {
                    let status = handle.try_wait().ok().flatten();
                    handle.record_exit(status, "process exited");
                    completed.push(handle.outcome(status, false));
                } else {
                    map.insert(handle.id, handle);
                }
            }
        }

        completed
    }

    /// Force-kill all managed processes and return their outcomes.
    pub async fn kill_all(&self) -> Vec<ProcessOutcome> {
        self.cancel.cancel();
        let handles: Vec<_> = {
            let mut map = self.handles.lock();
            map.drain().map(|(_, handle)| handle).collect()
        };

        let mut outcomes = Vec::with_capacity(handles.len());
        for mut handle in handles {
            outcomes.push(handle.force_kill().await);
        }
        outcomes
    }

    /// Number of currently tracked processes.
    #[allow(clippy::unused_async)] // Preserve the existing async API for callers across crates.
    pub async fn count(&self) -> usize {
        self.handles.lock().len()
    }

    /// List all tracked process IDs and their labels.
    #[allow(clippy::unused_async)] // Preserve the existing async API for callers across crates.
    pub async fn list(&self) -> Vec<(ProcessId, String)> {
        self.handles
            .lock()
            .iter()
            .map(|(id, h)| (*id, h.label.clone()))
            .collect()
    }

    /// List detailed live process snapshots for operator status surfaces.
    #[allow(clippy::unused_async)] // Preserve the existing async API style for supervisor reads.
    pub async fn snapshots(&self) -> Vec<ProcessSnapshot> {
        self.handles
            .lock()
            .values()
            .map(|handle| {
                let uptime_ms =
                    u64::try_from(handle.uptime().as_millis().min(u128::from(u64::MAX)))
                        .unwrap_or(u64::MAX);
                ProcessSnapshot {
                    id: handle.id,
                    label: handle.label.clone(),
                    os_pid: handle.os_pid,
                    uptime_ms,
                    session_id: handle
                        .session
                        .as_ref()
                        .map(|session| session.session_id.clone()),
                    invocation_id: handle
                        .session
                        .as_ref()
                        .map(|session| session.invocation_id.clone()),
                    backend_id: handle
                        .session
                        .as_ref()
                        .map(|session| session.backend_id.clone()),
                    task_id: handle
                        .session
                        .as_ref()
                        .and_then(|session| session.task_id.clone()),
                    reuse_policy_id: handle
                        .session
                        .as_ref()
                        .and_then(|session| session.reuse_policy_id.clone()),
                    resumable: handle
                        .session
                        .as_ref()
                        .is_some_and(|session| session.resumable),
                    timeout_ms: handle
                        .session
                        .as_ref()
                        .and_then(|session| session.timeout_ms),
                }
            })
            .collect()
    }

    /// List all tracked OS process IDs and their labels.
    ///
    /// Entries without an assigned OS PID are skipped.
    #[allow(clippy::unused_async)] // Preserve the existing async API for callers across crates.
    pub async fn active_pids(&self) -> Vec<(u32, String)> {
        self.handles
            .lock()
            .values()
            .filter_map(|handle| handle.os_pid.map(|pid| (pid, handle.label.clone())))
            .collect()
    }

    /// Restart one process according to the configured strategy.
    pub async fn restart_process(&self, id: ProcessId) -> Option<ProcessId> {
        let mut handle = self.handles.lock().remove(&id)?;
        let label = handle.label.clone();
        let strategy = self.strategy.clone();
        let fallback_tier = strategy.fallback_tier().unwrap_or("standard");

        if !self.allow_restart(&label, strategy.max_restarts(), strategy.within_ms()) {
            warn!(
                id = %id,
                label = %label,
                strategy = ?strategy,
                fallback_tier = %fallback_tier,
                "restart budget exhausted"
            );
            return None;
        }

        let _ = handle.shutdown().await;
        let config = handle.spawn_config.clone();
        match self.spawn(config).await {
            Ok(new_id) => {
                info!(old_id = %id, new_id = %new_id, label = %label, "restarted process");
                Some(new_id)
            }
            Err(err) => {
                warn!(old_id = %id, label = %label, error = %err, "failed to restart process");
                None
            }
        }
    }

    /// Restart the failed process and any peers selected by the strategy.
    pub async fn restart_wave(&self, failed: ProcessId) -> Vec<ProcessId> {
        let ids = self.recovery_targets(failed);
        let mut restarted = Vec::new();
        for id in ids {
            if let Some(new_id) = self.restart_process(id).await {
                restarted.push(new_id);
            }
        }
        restarted
    }

    fn recovery_targets(&self, failed: ProcessId) -> Vec<ProcessId> {
        let mut ids: Vec<ProcessId> = self.handles.lock().keys().copied().collect();
        ids.sort_by_key(|id| id.0);

        match self.strategy {
            SupervisionStrategy::OneForOne { .. } => {
                ids.into_iter().filter(|id| *id == failed).collect()
            }
            SupervisionStrategy::OneForAll { .. } => ids,
            SupervisionStrategy::RestForOne { .. } => {
                ids.into_iter().filter(|id| id.0 >= failed.0).collect()
            }
        }
    }

    fn allow_restart(&self, label: &str, max_restarts: u32, within_ms: u64) -> bool {
        if max_restarts == 0 {
            return false;
        }

        let mut history = self.restart_history.lock();
        let entries = history.entry(label.to_string()).or_default();
        let now = Instant::now();
        if within_ms > 0 {
            let window = Duration::from_millis(within_ms);
            entries.retain(|ts| now.duration_since(*ts) <= window);
        }

        let max_restarts = usize::try_from(max_restarts).unwrap_or(usize::MAX);
        if entries.len() >= max_restarts {
            drop(history);
            return false;
        }

        entries.push(now);
        drop(history);
        true
    }
}

/// The log `name` of the child `label` names, in `dir`; `None` when there is
/// no directory, or the log cannot be started there (the child's stream is
/// then discarded).
async fn open_output_log(dir: Option<&Path>, name: &str, label: &str) -> Option<output::OutputLog> {
    let dir = dir?;
    match output::OutputLog::create(dir, name).await {
        Ok(log) => Some(log),
        Err(error) => {
            warn!(
                label,
                dir = %dir.display(),
                log = name,
                %error,
                "cannot keep a supervised process's output; it is discarded"
            );
            None
        }
    }
}

impl Drop for ProcessSupervisor {
    /// Kill every live child: stopping the task that owns it drops the
    /// child, which kills it (`kill_on_drop`), as dropping its handle tells
    /// a task that is still running to do.
    fn drop(&mut self) {
        self.cancel.cancel();
        let children = std::mem::take(&mut *self.handles.lock());
        if !children.is_empty() {
            warn!(
                count = children.len(),
                "ProcessSupervisor dropped with live children; force-killing"
            );
        }
        drop(children);
        for task in self.background_tasks.get_mut().drain(..) {
            task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shutdown_all() {
        let cancel = CancelToken::new();
        let supervisor = ProcessSupervisor::new(cancel);

        // Spawn a long-running process.
        supervisor
            .spawn(SpawnConfig {
                program: "sleep".into(),
                args: vec!["60".into()],
                label: "test-sleep".into(),
                grace_period: Duration::from_millis(100),
                ..Default::default()
            })
            .await
            .expect("spawn should succeed");

        assert_eq!(supervisor.count().await, 1);

        let outcomes = supervisor.shutdown_all().await;
        assert_eq!(outcomes.len(), 1);
        assert_eq!(supervisor.count().await, 0);
    }

    #[tokio::test]
    async fn cancellation_watchers_are_tracked_pruned_and_stopped() {
        let supervisor = ProcessSupervisor::new(CancelToken::new());
        let sleeper = |label: &str, token: &CancelToken| SpawnConfig {
            program: "sleep".into(),
            args: vec!["60".into()],
            label: label.into(),
            grace_period: Duration::from_millis(100),
            cancellation: Some(token.clone()),
            ..Default::default()
        };

        let first = CancelToken::new();
        supervisor
            .spawn(sleeper("watched-1", &first))
            .await
            .expect("spawn should succeed");
        assert_eq!(supervisor.background_tasks.lock().len(), 1);

        // The watcher stops its child once the token fires, then finishes.
        first.cancel();
        let deadline = Instant::now() + Duration::from_secs(5);
        while supervisor.count().await > 0 || !supervisor.background_tasks.lock()[0].is_finished() {
            assert!(Instant::now() < deadline, "the watcher never finished");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        // The next spawn prunes the finished watcher before recording its own.
        let second = CancelToken::new();
        supervisor
            .spawn(sleeper("watched-2", &second))
            .await
            .expect("spawn should succeed");
        assert_eq!(supervisor.background_tasks.lock().len(), 1);

        // Shutdown stops the live watcher along with the child.
        let outcomes = supervisor.shutdown_all().await;
        assert_eq!(outcomes.len(), 1);
        assert!(supervisor.background_tasks.lock().is_empty());
    }

    /// ASYNC-06: a child with a cancellation token of its own that exits by
    /// itself leaves no task behind: the task that watches its token ends
    /// with it, though the token never fires.
    #[tokio::test]
    async fn a_watched_child_that_exits_ends_its_watcher() {
        let supervisor = ProcessSupervisor::new(CancelToken::new());
        let token = CancelToken::new();
        supervisor
            .spawn(SpawnConfig {
                program: "true".into(),
                label: "watched-exits".into(),
                cancellation: Some(token.clone()),
                ..Default::default()
            })
            .await
            .expect("spawn should succeed");

        let deadline = Instant::now() + Duration::from_secs(30);
        while !supervisor
            .background_tasks
            .lock()
            .iter()
            .all(tokio::task::JoinHandle::is_finished)
        {
            assert!(Instant::now() < deadline, "the watcher outlived its child");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!token.is_cancelled());
        assert_eq!(supervisor.count().await, 0);
    }

    #[tokio::test]
    async fn active_pids_reports_spawned_processes() {
        let cancel = CancelToken::new();
        let supervisor = ProcessSupervisor::new(cancel);

        let id = supervisor
            .spawn(SpawnConfig {
                program: "sleep".into(),
                args: vec!["60".into()],
                label: "test-active-pids".into(),
                ..Default::default()
            })
            .await
            .expect("spawn should succeed");

        let active_pids = supervisor.active_pids().await;
        assert_eq!(active_pids.len(), 1);
        assert_eq!(
            supervisor.list().await,
            vec![(id, "test-active-pids".into())]
        );
        assert_eq!(active_pids[0].1, "test-active-pids");
        assert!(active_pids[0].0 > 0);
    }

    #[test]
    fn process_id_uniqueness() {
        let a = ProcessId::next();
        let b = ProcessId::next();
        assert_ne!(a, b);
    }

    #[test]
    fn process_id_next_is_monotonic() {
        let ids: Vec<ProcessId> = (0..100).map(|_| ProcessId::next()).collect();
        for window in ids.windows(2) {
            assert!(
                window[1].0 > window[0].0,
                "expected {:?} > {:?}",
                window[1],
                window[0]
            );
        }
    }

    #[test]
    fn process_id_display_format() {
        let id = ProcessId(42);
        assert_eq!(format!("{id}"), "pid:42");
    }

    #[test]
    fn process_id_serde_roundtrip() {
        let id = ProcessId(99);
        let json = serde_json::to_string(&id).unwrap();
        let back: ProcessId = serde_json::from_str(&json).unwrap();
        assert_eq!(id, back);
    }

    #[test]
    fn supervision_strategy_one_for_one_serde_roundtrip() {
        let strategy = SupervisionStrategy::OneForOne {
            max_restarts: 5,
            within_ms: 60_000,
            fallback_tier: "premium".into(),
        };
        let json = serde_json::to_string(&strategy).unwrap();
        let back: SupervisionStrategy = serde_json::from_str(&json).unwrap();
        assert_eq!(strategy, back);
        assert!(json.contains("\"kind\":\"one_for_one\""));
    }

    #[test]
    fn supervision_strategy_one_for_all_serde_roundtrip() {
        let strategy = SupervisionStrategy::OneForAll { max_restarts: 3 };
        let json = serde_json::to_string(&strategy).unwrap();
        let back: SupervisionStrategy = serde_json::from_str(&json).unwrap();
        assert_eq!(strategy, back);
        assert!(json.contains("\"kind\":\"one_for_all\""));
    }

    #[test]
    fn supervision_strategy_rest_for_one_serde_roundtrip() {
        let strategy = SupervisionStrategy::RestForOne { max_restarts: 7 };
        let json = serde_json::to_string(&strategy).unwrap();
        let back: SupervisionStrategy = serde_json::from_str(&json).unwrap();
        assert_eq!(strategy, back);
        assert!(json.contains("\"kind\":\"rest_for_one\""));
    }

    #[test]
    fn supervision_strategy_default_is_one_for_one() {
        let strategy = SupervisionStrategy::default();
        match &strategy {
            SupervisionStrategy::OneForOne {
                max_restarts,
                within_ms,
                fallback_tier,
            } => {
                assert_eq!(*max_restarts, 0);
                assert_eq!(*within_ms, 0);
                assert_eq!(fallback_tier, "standard");
            }
            other => panic!("expected OneForOne, got {other:?}"),
        }
    }

    #[test]
    fn supervision_strategy_accessors() {
        let ofo = SupervisionStrategy::OneForOne {
            max_restarts: 5,
            within_ms: 10_000,
            fallback_tier: "premium".into(),
        };
        assert_eq!(ofo.max_restarts(), 5);
        assert_eq!(ofo.within_ms(), 10_000);
        assert_eq!(ofo.fallback_tier(), Some("premium"));

        let ofa = SupervisionStrategy::OneForAll { max_restarts: 3 };
        assert_eq!(ofa.max_restarts(), 3);
        assert_eq!(ofa.within_ms(), 0);
        assert_eq!(ofa.fallback_tier(), None);

        let rfo = SupervisionStrategy::RestForOne { max_restarts: 7 };
        assert_eq!(rfo.max_restarts(), 7);
        assert_eq!(rfo.within_ms(), 0);
        assert_eq!(rfo.fallback_tier(), None);
    }

    #[test]
    fn default_process_session_ledger_path_format() {
        let path = default_process_session_ledger_path(Path::new("/workspace"));
        assert_eq!(
            path,
            PathBuf::from("/workspace/.roko/state/process-sessions.json")
        );
    }

    #[test]
    fn default_process_session_ledger_path_nested() {
        let path = default_process_session_ledger_path(Path::new("/a/b/c"));
        assert_eq!(
            path,
            PathBuf::from("/a/b/c/.roko/state/process-sessions.json")
        );
    }

    #[test]
    fn default_process_session_ledger_path_relative() {
        let path = default_process_session_ledger_path(Path::new("my-project"));
        assert_eq!(
            path,
            PathBuf::from("my-project/.roko/state/process-sessions.json")
        );
    }
}
