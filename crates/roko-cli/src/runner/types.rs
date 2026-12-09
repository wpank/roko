//! Core types for the runner v2 event-driven plan executor.
//!
//! These types form the protocol between the agent stream parser, the event
//! loop, and the TUI bridge.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::github_ops::GitHubOps;
use roko_agent::SafetyLayer;
use roko_core::config::TimeoutConfig;
use roko_core::config::schema::RokoConfig;
use roko_core::defaults::{
    DEFAULT_MAX_AUTO_FIX_ITERATIONS, DEFAULT_PLAN_TIMEOUT_SECS, DEFAULT_RUNNER_CONFIG_MAX_RETRIES,
    DEFAULT_RUNNER_GATE_CONCURRENCY, DEFAULT_RUNNER_MAX_CONCURRENT_TASKS,
    DEFAULT_RUNNER_RETRY_BACKOFF_MAX_SECS, DEFAULT_RUNNER_RETRY_BACKOFF_MULTIPLIER_FALLBACK,
    DEFAULT_RUNNER_RETRY_BACKOFF_SHIFT_CAP, MODEL_FOCUSED,
};
use roko_fs::RokoLayout;

const fn default_true() -> bool {
    true
}

// ---------------------------------------------------------------------------
// ControlCommand — file-based IPC for CLI control of a running plan
// ---------------------------------------------------------------------------

/// A command written to `.roko/state/control.json` by CLI subcommands and
/// consumed (then deleted) by the runner event loop every 250 ms.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlCommand {
    /// The control action to perform.
    pub command: ControlAction,
    /// Optional plan identifier for plan-scoped commands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_id: Option<String>,
    /// Optional task identifier for task-scoped retry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    /// The new ceiling, in USD, of a [`ControlAction::RaiseBudget`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_usd: Option<f64>,
}

/// Control actions that can be sent to a running plan executor.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ControlAction {
    /// Pause the runner: finish the current agent turn, then stop dispatching.
    Pause,
    /// Resume dispatching after a pause.
    Resume,
    /// Cancel a specific plan (requires `plan_id`).
    Cancel,
    /// Retry failed tasks in a plan (optionally a specific task).
    Retry,
    /// Raise the budget ceiling of a running plan (requires `plan_id`) to
    /// `budget_usd` for the rest of its run (backlog 2118).
    RaiseBudget,
}

impl ControlCommand {
    /// Read and remove the control file atomically. Returns `None` if the file
    /// does not exist or cannot be parsed.
    pub fn poll(state_dir: &Path) -> Option<Self> {
        let path = state_dir.join("control.json");
        let content = std::fs::read_to_string(&path).ok()?;
        let _ = std::fs::remove_file(&path);
        serde_json::from_str(&content).ok()
    }

    /// Write this command to the control file for the runner to pick up.
    pub fn write(&self, state_dir: &Path) -> std::io::Result<()> {
        let path = state_dir.join("control.json");
        std::fs::create_dir_all(state_dir)?;
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        std::fs::write(&path, json)
    }
}

/// Effective plan wall-clock timeout in seconds; `0` is none. A Graph plan
/// run stops once it has run this long (bug-bfb75a,
/// [`crate::graph_execution::time_limit`]).
///
/// `[timeouts].plan_total_secs` is the canonical setting. If that field is
/// still at its default but the legacy `[runner].plan_timeout_secs` field was
/// changed, honor the legacy value so older project configs keep working.
///
/// **#336**: The `[runner].plan_timeout_secs` fallback is scheduled for removal.
/// Projects should migrate to `[timeouts].plan_total_secs` in their `roko.toml`.
#[must_use]
pub fn effective_plan_timeout_secs(roko_config: &RokoConfig) -> u64 {
    let timeout_secs = roko_config.timeouts.plan_total_secs;
    let runner_secs = roko_config.runner.plan_timeout_secs;
    if roko_config.timeouts.plan_total_secs == DEFAULT_PLAN_TIMEOUT_SECS
        && runner_secs != DEFAULT_PLAN_TIMEOUT_SECS
        && runner_secs > 0
    {
        tracing::warn!(
            runner_plan_timeout_secs = runner_secs,
            "[runner].plan_timeout_secs is deprecated; migrate to [timeouts].plan_total_secs"
        );
        runner_secs
    } else {
        timeout_secs
    }
}

// ─── Agent Events ───────────────────────────────────────────────────────

// Events emitted by provider runtime adapters. Re-exporting the canonical
// runtime event keeps runner code away from provider-specific stream schemas.
pub use roko_agent::AgentRuntimeEvent as AgentEvent;

// ─── Verify Completion ────────────────────────────────────────────────────

/// Which runtime effect produced a gate-like completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateCompletionKind {
    /// Verification-only probe before starting an implementation agent.
    Preflight,
    /// Gate ladder rung after implementation/autofix.
    Gate,
    /// Plan-level task verify commands after all gates pass.
    PlanVerify,
    /// Plan merge/finalization plus post-merge regression gate.
    Merge,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateEffectRef {
    pub attempt: TaskAttemptRef,
    pub kind: GateCompletionKind,
    pub rung: u32,
    pub generation: u64,
}

/// Coarse runner-level failure kind for retry policy and prompt shaping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunnerFailureKind {
    Transient,
    Permanent,
    Resource,
    Structural,
    /// The request exceeded the model's context window. Retryable with a
    /// reduced context budget (the runner shrinks `plan_context_tokens` by 25%
    /// before re-dispatching).
    ContextOverflow,
    Unknown,
}

impl RunnerFailureKind {
    pub const fn is_retryable(self) -> bool {
        matches!(
            self,
            Self::Transient | Self::Structural | Self::ContextOverflow | Self::Unknown
        )
    }

    pub const fn retry_cooldown_secs(self) -> u64 {
        match self {
            Self::Transient => 2,
            Self::Permanent => 0,
            Self::Resource => 0,
            Self::Structural => 5,
            Self::ContextOverflow => 1,
            Self::Unknown => 1,
        }
    }

    pub fn from_output(output: &str) -> Self {
        let lower = output.to_ascii_lowercase();
        if lower.contains("out of memory")
            || lower.contains("oom")
            || lower.contains("no space left")
            || lower.contains("disk full")
            || lower.contains("cannot allocate memory")
            || lower.contains("too many open files")
        {
            return Self::Resource;
        }
        if lower.contains("timed out")
            || lower.contains("timeout")
            || lower.contains("connection reset")
            || lower.contains("connection refused")
            || lower.contains("overloaded")
            || lower.contains("rate_limit")
            || lower.contains("rate limit")
            || lower.contains("api error: 529")
            || lower.contains(" 529 ")
            || lower.contains("\"529\"")
            || lower.contains("429")
            || lower.contains("intermittent")
            || lower.contains("flaky")
        {
            return Self::Transient;
        }
        if lower.contains("context overflow")
            || lower.contains("context_overflow")
            || lower.contains("context window")
            || lower.contains("context length exceeded")
            || lower.contains("maximum context length")
            || lower.contains("token limit")
            || lower.contains("prompt is too long")
            || lower.contains("request too large")
        {
            return Self::ContextOverflow;
        }
        if lower.contains("verify script")
            || lower.contains("acceptance contract")
            || lower.contains("architectural conflict")
            || lower.contains("unsafe stub")
        {
            return Self::Structural;
        }
        if output.trim().is_empty() {
            Self::Unknown
        } else {
            Self::Permanent
        }
    }
}

/// Result of a gate run, sent back through the gate channel.
#[derive(Debug, Clone)]
pub struct GateCompletion {
    pub kind: GateCompletionKind,
    /// Exact task attempt that dispatched this gate. Merge completions do not
    /// currently belong to a task attempt.
    pub attempt: Option<TaskAttemptRef>,
    pub effect: Option<GateEffectRef>,
    pub plan_id: String,
    pub task_id: String,
    pub rung: u32,
    pub passed: bool,
    pub failure_kind: Option<RunnerFailureKind>,
    pub verdicts: Vec<GateVerdictSummary>,
    pub output: String,
    pub duration_ms: u64,
    /// Labels of the canonical rungs that were actually selected and executed
    /// by the gate pipeline (e.g. `["compile", "lint", "test"]`).  Empty for
    /// sentinel completions (PlanVerify / Merge) and auto-passed gates.
    pub selected_rungs: Vec<String>,
}

/// Minimal gate verdict for reporting.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateVerdictSummary {
    #[serde(rename = "gate", alias = "gate_name")]
    pub gate_name: String,
    pub passed: bool,
    /// True when the gate did not run (stub / not wired). Skipped verdicts
    /// are neutral: they count as neither pass nor fail.
    #[serde(default)]
    pub skipped: bool,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_kind: Option<RunnerFailureKind>,
    /// Canonical rung index (0-6) that produced this verdict, when available.
    /// `None` for verify-step verdicts and sentinel gates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rung_index: Option<u32>,
}

// ─── Stderr Classification ──────────────────────────────────────────────

/// Severity classification for agent stderr lines, applied before persistence
/// so that downstream consumers (TUI, HTTP, query index) can distinguish
/// provider warnings, real errors, and informational/infra noise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StderrSeverity {
    /// Provider/CLI warning that does not abort the task.
    Warning,
    /// Hard error (panic, failure, abort).
    Error,
    /// Informational / infra-level chatter (banners, INFO lines).
    Infra,
}

impl StderrSeverity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Infra => "infra",
        }
    }

    /// Rule-based classification of a stderr line.
    ///
    /// Order matters: explicit "info"/"INFO" markers take precedence over
    /// substrings that happen to live inside an info banner; explicit warning
    /// markers beat error words inside an info banner; otherwise default to
    /// `Error` so we never silently downgrade a hard failure.
    pub fn from_message(message: &str) -> Self {
        let trimmed = message.trim();
        if trimmed.is_empty() {
            return Self::Infra;
        }
        let lower = trimmed.to_ascii_lowercase();

        // Explicit info markers — provider banners, "INFO ..." log lines.
        if message.contains("INFO")
            || lower.starts_with("info ")
            || lower.starts_with("info:")
            || lower.starts_with("[info]")
            || lower.contains(" info ")
            || lower.contains("debug")
            || lower.contains("trace")
        {
            // Promote to Error/Warning if the line *also* clearly indicates one.
            if lower.contains("error") || lower.contains("panic") || lower.contains("failed") {
                return Self::Error;
            }
            if lower.contains("warn") {
                return Self::Warning;
            }
            return Self::Infra;
        }

        if lower.contains("warn") {
            return Self::Warning;
        }
        if lower.contains("error") || lower.contains("failed") || lower.contains("panic") {
            return Self::Error;
        }

        // Default: an unannotated stderr line is treated as an error so we
        // never silently downgrade a real failure.
        Self::Error
    }
}

// ─── Normalized Event Category ──────────────────────────────────────────

/// Provider-agnostic event category emitted by the projection layer.
///
/// Every runtime event flowing through [`projection::Projection`](super::projection::Projection)
/// is mapped to exactly one `EventCategory` so that TUI / HTTP-SSE / non-TUI
/// CLI subscribers can filter, route, and index events without parsing the
/// nested provider-specific payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventCategory {
    /// Run-level lifecycle (`run.started`, `run.completed`, `resume.marker`).
    Run,
    /// Plan-level lifecycle (`plan.started`, `plan.completed`).
    Plan,
    /// Task attempt lifecycle (`task.attempt.started`, `task.attempt.completed`).
    Task,
    /// Resume markers and recovery hints.
    Resume,
    /// Agent process lifecycle (`agent.started`, `agent.dispatch.completed`,
    /// `agent.completed`, `agent.exited`, `agent.error`, `agent.system_init`).
    AgentLifecycle,
    /// Agent textual output (assistant deltas, structured messages).
    AgentMessage,
    /// Agent tool call start/finish.
    AgentTool,
    /// Per-turn token usage.
    Token,
    /// Authoritative cost updates.
    Cost,
    /// Gate dispatch and verdict events.
    Gate,
    /// Prompt assembly diagnostics.
    Prompt,
    /// Merge backend application and conflict evidence.
    Merge,
    /// Retry policy decisions.
    Retry,
    /// Dream / consolidation events.
    Dream,
    /// Fallback for unknown / coerced events.
    Other,
}

impl EventCategory {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Plan => "plan",
            Self::Task => "task",
            Self::Resume => "resume",
            Self::AgentLifecycle => "agent_lifecycle",
            Self::AgentMessage => "agent_message",
            Self::AgentTool => "agent_tool",
            Self::Token => "token",
            Self::Cost => "cost",
            Self::Gate => "gate",
            Self::Prompt => "prompt",
            Self::Merge => "merge",
            Self::Retry => "retry",
            Self::Dream => "dream",
            Self::Other => "other",
        }
    }

    /// Map a `RunnerEvent` to its category. Stable mapping used by the
    /// projection facade and the on-disk event index.
    pub fn from_runner_event(event: &RunnerEvent) -> Self {
        match event {
            RunnerEvent::ResumeMarker { .. } => Self::Resume,
            RunnerEvent::RunStarted { .. } | RunnerEvent::RunCompleted { .. } => Self::Run,
            RunnerEvent::PlanStarted { .. } | RunnerEvent::PlanCompleted { .. } => Self::Plan,
            RunnerEvent::TaskAttemptStarted { .. }
            | RunnerEvent::TaskAttemptCompleted { .. }
            | RunnerEvent::TaskAttemptCancellationRequested { .. }
            | RunnerEvent::TaskAttemptCancellationFailed { .. } => Self::Task,
            RunnerEvent::TimeoutRecorded { timeout, .. } => {
                if timeout.attempt.is_some() {
                    Self::Task
                } else {
                    Self::Run
                }
            }
            RunnerEvent::TimeoutSalvagedToGate { .. } => Self::Task,
            RunnerEvent::AgentDispatchStarted { .. }
            | RunnerEvent::AgentDispatchCompleted { .. }
            | RunnerEvent::AgentCompleted { .. } => Self::AgentLifecycle,
            RunnerEvent::GateDispatchStarted { .. } | RunnerEvent::GateCompleted { .. } => {
                Self::Gate
            }
            RunnerEvent::PromptAssembled { .. } => Self::Prompt,
            RunnerEvent::MergeBackendCompleted { .. } => Self::Merge,
            RunnerEvent::RetryDecision { .. } => Self::Retry,
            RunnerEvent::BudgetExceeded { .. } => Self::Plan,
            RunnerEvent::RunPaused { .. } | RunnerEvent::RunResumed { .. } => Self::Run,
            RunnerEvent::BatchPause { .. } | RunnerEvent::BatchResume { .. } => Self::Run,
            RunnerEvent::PlanCancelled { .. } => Self::Plan,
            RunnerEvent::ConductorIntervention { .. } => Self::Run,
        }
    }

    /// Map an `AgentEvent` to its category.
    pub fn from_agent_event(event: &AgentEvent) -> Self {
        match event {
            AgentEvent::Started { .. }
            | AgentEvent::SystemInit { .. }
            | AgentEvent::Error { .. }
            | AgentEvent::Exited { .. } => Self::AgentLifecycle,
            AgentEvent::MessageDelta { .. } => Self::AgentMessage,
            AgentEvent::ToolCall { .. } | AgentEvent::ToolOutput { .. } => Self::AgentTool,
            AgentEvent::TokenUsage { .. } => Self::Token,
            AgentEvent::TurnCompleted { .. } => Self::Cost,
        }
    }

    /// Map a free-form event-type string to its category. Returns
    /// `(category, coerced)` where `coerced = true` indicates the input did
    /// not match any known prefix and was bucketed into `Other`.
    pub fn from_event_type(event_type: &str) -> (Self, bool) {
        let cat = if let Some(rest) = event_type.strip_prefix("agent.") {
            match rest {
                "message_delta" => Self::AgentMessage,
                "tool_call" | "tool_output" => Self::AgentTool,
                "token_usage" => Self::Token,
                "turn_completed" => Self::Cost,
                _ => Self::AgentLifecycle,
            }
        } else if event_type.starts_with("plan.") {
            Self::Plan
        } else if event_type.starts_with("task.") {
            Self::Task
        } else if event_type.starts_with("gate.") {
            Self::Gate
        } else if event_type.starts_with("prompt.") {
            Self::Prompt
        } else if event_type.starts_with("merge.") {
            Self::Merge
        } else if event_type.starts_with("retry.") {
            Self::Retry
        } else if event_type.starts_with("run.") {
            Self::Run
        } else if event_type.starts_with("resume.") {
            Self::Resume
        } else if event_type.starts_with("dream.") {
            Self::Dream
        } else {
            return (Self::Other, true);
        };
        (cat, false)
    }
}

// ─── Runtime Lifecycle Events ───────────────────────────────────────────

/// Stable reference to one task attempt within a run.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TaskAttemptRef {
    pub plan_id: String,
    pub task_id: String,
    pub attempt: u32,
}

/// Identity of one concrete asynchronous ownership effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OwnerEffectRef(pub u64);

impl TaskAttemptRef {
    pub fn new(plan_id: impl Into<String>, task_id: impl Into<String>, attempt: u32) -> Self {
        Self {
            plan_id: plan_id.into(),
            task_id: task_id.into(),
            attempt: attempt.max(1),
        }
    }

    pub fn key(&self) -> String {
        format!("{}:{}:{}", self.plan_id, self.task_id, self.attempt)
    }

    pub fn task_key(&self) -> String {
        format!("{}:{}", self.plan_id, self.task_id)
    }
}

/// Overall lifecycle status of a runner invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunnerRunStatus {
    Initialized,
    Running,
    Completed,
    Cancelled,
    Failed,
}

/// Terminal run outcome persisted in `run.completed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Succeeded,
    Failed,
    Cancelled,
}

/// Terminal plan outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanOutcome {
    Succeeded,
    Failed,
    Skipped,
}

/// Non-terminal and terminal plan lifecycle status held in the state projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanLifecycleStatus {
    Started,
    Succeeded,
    Failed,
    Skipped,
}

impl From<PlanOutcome> for PlanLifecycleStatus {
    fn from(value: PlanOutcome) -> Self {
        match value {
            PlanOutcome::Succeeded => Self::Succeeded,
            PlanOutcome::Failed => Self::Failed,
            PlanOutcome::Skipped => Self::Skipped,
        }
    }
}

/// Per-task lifecycle status aggregated from its attempts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskLifecycleStatus {
    Started,
    Running,
    Retrying,
    Passed,
    Failed,
    Exhausted,
    Cancelled,
    TimedOut,
}

impl TaskLifecycleStatus {
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Passed | Self::Failed | Self::Exhausted | Self::Cancelled | Self::TimedOut
        )
    }
}

/// Task attempt status in the runner projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskAttemptStatus {
    Started,
    DispatchingAgent,
    AgentRunning,
    AgentCompleted,
    Gating,
    GateFailed,
    Retrying,
    Cancelling,
    CancellationFailed,
    /// Agent timed out after producing a diff; runner-owned safety/gates now
    /// own the exact attempt and no provider retry is allowed.
    SalvagedToGate,
    Passed,
    Failed,
    Exhausted,
    Cancelled,
    TimedOut,
    Superseded,
}

impl TaskAttemptStatus {
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Passed
                | Self::Failed
                | Self::Exhausted
                | Self::Cancelled
                | Self::TimedOut
                | Self::Superseded
        )
    }

    pub fn can_transition_to(self, next: Self) -> bool {
        if self == next {
            return true;
        }

        match self {
            Self::Started => matches!(
                next,
                Self::DispatchingAgent
                    | Self::AgentRunning
                    | Self::AgentCompleted
                    | Self::SalvagedToGate
                    | Self::Gating
                    | Self::Passed
                    | Self::Failed
                    | Self::Cancelling
            ),
            Self::DispatchingAgent => matches!(
                next,
                Self::AgentRunning
                    | Self::AgentCompleted
                    | Self::SalvagedToGate
                    | Self::Gating
                    | Self::Failed
                    | Self::Cancelling
            ),
            Self::AgentRunning => matches!(
                next,
                Self::AgentCompleted
                    | Self::SalvagedToGate
                    | Self::Gating
                    | Self::Failed
                    | Self::Cancelling
            ),
            Self::AgentCompleted => matches!(
                next,
                Self::Gating | Self::Passed | Self::Failed | Self::Cancelling
            ),
            Self::Gating => matches!(
                next,
                Self::Passed | Self::GateFailed | Self::Failed | Self::Cancelling
            ),
            Self::GateFailed => matches!(
                next,
                Self::Retrying | Self::Failed | Self::Exhausted | Self::Cancelling
            ),
            Self::Retrying => matches!(
                next,
                Self::Superseded | Self::Failed | Self::Exhausted | Self::Cancelling
            ),
            Self::CancellationFailed => matches!(next, Self::Cancelling),
            Self::Cancelling => matches!(
                next,
                Self::Cancelled | Self::TimedOut | Self::SalvagedToGate | Self::CancellationFailed
            ),
            Self::SalvagedToGate => matches!(next, Self::Gating | Self::Failed | Self::Cancelling),
            Self::Failed => matches!(next, Self::Retrying | Self::Exhausted | Self::Cancelling),
            Self::Passed
            | Self::Exhausted
            | Self::Cancelled
            | Self::TimedOut
            | Self::Superseded => false,
        }
    }
}

/// Terminal task attempt outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskAttemptOutcome {
    Passed,
    Failed,
    Exhausted,
    Cancelled,
    TimedOut,
}

/// Cause recorded for a deadline expiry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeoutKind {
    HardRun,
    TaskAttempt,
    GateEffect,
    AgentSilence,
    SchedulerNoProgress,
    LostEffect,
}

/// Typed timeout fact. Monotonic elapsed time drives enforcement while the
/// wall-clock timestamp exists only for audit and replay ordering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeoutEvent {
    pub kind: TimeoutKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<TaskAttemptRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<GateEffectRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_effect: Option<OwnerEffectRef>,
    pub limit_ms: u64,
    pub monotonic_elapsed_ms: u64,
    pub observed_at_ms: u64,
}

/// Latest exact-attempt provider and usage projection captured before timeout
/// settlement clears live process state.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TimeoutAgentSnapshot {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider: String,
    #[serde(default)]
    pub tokens_in: u64,
    #[serde(default)]
    pub tokens_out: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
    #[serde(default)]
    pub reasoning_tokens: u64,
    #[serde(default)]
    pub cost_usd: f64,
}

/// Result of an agent dispatch lifecycle step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentDispatchOutcome {
    Spawned,
    SpawnFailed,
    Completed,
    Failed,
    Exited,
}

/// Retry policy decision after a gate-like failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryAction {
    RetryAfterBackoff,
    Exhausted,
    NotRetryable,
    /// Escalate to structural self-correction after N retries fail with the
    /// same approach. The runner picks a [`StructuralReplanStrategy`] based on
    /// the failure pattern and mutates the DAG.
    Replan,
}

/// Maximum number of replan attempts per task before falling through to
/// [`RetryAction::Exhausted`].
pub const MAX_REPLANS_PER_TASK: u32 = 3;

/// Structural self-correction strategies applied when retries are exhausted
/// and the failure suggests the task decomposition is wrong, not just the
/// implementation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StructuralReplanStrategy {
    /// Combine the current task with the next task in the DAG.
    MergeWithNext,
    /// Break the failing task into smaller subtasks.
    SplitTask,
    /// Insert a new prerequisite task before the failing task.
    InsertPrecondition,
    /// Modify the implementation strategy (model/approach change).
    ChangeApproach,
}

impl StructuralReplanStrategy {
    /// Human-readable label for logs and metrics.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::MergeWithNext => "merge_with_next",
            Self::SplitTask => "split_task",
            Self::InsertPrecondition => "insert_precondition",
            Self::ChangeApproach => "change_approach",
        }
    }
}

impl std::fmt::Display for StructuralReplanStrategy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// A single replan ledger entry tracking one structural replan attempt.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplanLedgerEntry {
    pub task_id: String,
    pub plan_id: String,
    pub strategy: StructuralReplanStrategy,
    pub attempt: u32,
    pub gate_failure_summary: String,
    pub timestamp: String,
}

/// Persistent ledger tracking replan attempts per task.
///
/// Persisted to `.roko/state/replan-ledger.json` and restored on
/// crash/resume so replans are not repeated.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReplanLedger {
    pub entries: Vec<ReplanLedgerEntry>,
}

impl ReplanLedger {
    /// Count replan attempts for a specific task.
    pub fn attempts_for_task(&self, plan_id: &str, task_id: &str) -> u32 {
        self.entries
            .iter()
            .filter(|e| e.plan_id == plan_id && e.task_id == task_id)
            .count() as u32
    }

    /// Check if a specific strategy was already tried for a task.
    pub fn strategy_tried(
        &self,
        plan_id: &str,
        task_id: &str,
        strategy: StructuralReplanStrategy,
    ) -> bool {
        self.entries
            .iter()
            .any(|e| e.plan_id == plan_id && e.task_id == task_id && e.strategy == strategy)
    }

    /// Select the next untried strategy for a task, returning `None` if all
    /// have been tried or the replan cap is reached.
    pub fn next_strategy(&self, plan_id: &str, task_id: &str) -> Option<StructuralReplanStrategy> {
        if self.attempts_for_task(plan_id, task_id) >= MAX_REPLANS_PER_TASK {
            return None;
        }
        let candidates = [
            StructuralReplanStrategy::ChangeApproach,
            StructuralReplanStrategy::SplitTask,
            StructuralReplanStrategy::InsertPrecondition,
            StructuralReplanStrategy::MergeWithNext,
        ];
        candidates
            .into_iter()
            .find(|&s| !self.strategy_tried(plan_id, task_id, s))
    }

    /// Record a replan attempt.
    pub fn record(
        &mut self,
        plan_id: &str,
        task_id: &str,
        strategy: StructuralReplanStrategy,
        gate_failure_summary: &str,
    ) {
        let stamp = EventStamp::now();
        self.entries.push(ReplanLedgerEntry {
            task_id: task_id.to_string(),
            plan_id: plan_id.to_string(),
            strategy,
            attempt: self.attempts_for_task(plan_id, task_id) + 1,
            gate_failure_summary: gate_failure_summary.to_string(),
            timestamp: stamp.timestamp,
        });
    }
}

/// Single retry policy result for a failed task attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryDecision {
    pub action: RetryAction,
    pub failure_kind: RunnerFailureKind,
    pub current_attempt: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_attempt: Option<u32>,
    pub cooldown_ms: u64,
    pub retryable: bool,
    pub exhausted: bool,
    pub reason: String,
}

impl RetryDecision {
    pub fn for_failure(
        failure_kind: RunnerFailureKind,
        current_attempt: u32,
        retry_budget: u32,
        reason: impl Into<String>,
    ) -> Self {
        let current_attempt = current_attempt.max(1);
        let retryable = failure_kind.is_retryable();
        let can_retry = retryable && current_attempt <= retry_budget;
        let action = if can_retry {
            RetryAction::RetryAfterBackoff
        } else if retryable {
            RetryAction::Exhausted
        } else {
            RetryAction::NotRetryable
        };
        let next_attempt = can_retry.then(|| current_attempt.saturating_add(1));
        let cooldown_ms = if can_retry {
            retry_delay(failure_kind, current_attempt).as_millis() as u64
        } else {
            0
        };
        Self {
            action,
            failure_kind,
            current_attempt,
            next_attempt,
            cooldown_ms,
            retryable,
            exhausted: retryable && !can_retry,
            reason: reason.into(),
        }
    }

    pub const fn should_retry(&self) -> bool {
        matches!(
            self.action,
            RetryAction::RetryAfterBackoff | RetryAction::Replan
        )
    }

    pub const fn terminal_outcome(&self) -> Option<TaskAttemptOutcome> {
        match self.action {
            RetryAction::RetryAfterBackoff | RetryAction::Replan => None,
            RetryAction::Exhausted => Some(TaskAttemptOutcome::Exhausted),
            RetryAction::NotRetryable => Some(TaskAttemptOutcome::Failed),
        }
    }

    pub const fn attempt_status(&self) -> TaskAttemptStatus {
        match self.action {
            RetryAction::RetryAfterBackoff | RetryAction::Replan => TaskAttemptStatus::Retrying,
            RetryAction::Exhausted => TaskAttemptStatus::Exhausted,
            RetryAction::NotRetryable => TaskAttemptStatus::Failed,
        }
    }
}

pub fn retry_delay(failure_kind: RunnerFailureKind, attempt: u32) -> Duration {
    let base = failure_kind.retry_cooldown_secs();
    if base == 0 {
        return Duration::ZERO;
    }
    let multiplier = 1u64
        .checked_shl(attempt.min(DEFAULT_RUNNER_RETRY_BACKOFF_SHIFT_CAP))
        .unwrap_or(DEFAULT_RUNNER_RETRY_BACKOFF_MULTIPLIER_FALLBACK);
    Duration::from_secs(
        base.saturating_mul(multiplier)
            .min(DEFAULT_RUNNER_RETRY_BACKOFF_MAX_SECS),
    )
}

/// Snapshot/resume decision made before the event loop starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResumeOutcome {
    Fresh,
    Resumed,
    IgnoredStale,
    ReadFailed,
    Corrupt,
}

/// Durable resume marker for recovery/debugging projections.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResumeMarker {
    pub outcome: ResumeOutcome,
    pub snapshot_path: String,
    pub snapshot_plan_ids: Vec<String>,
    pub current_plan_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Compact per-plan summary embedded in `run.completed`.
///
/// Every task belongs to exactly one category. The invariant
/// `tasks_completed + tasks_failed + tasks_blocked + tasks_skipped
///  + tasks_active + tasks_pending == tasks_total` always holds.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanRunSummary {
    pub plan_id: String,
    pub completed: bool,
    pub tasks_total: usize,
    pub tasks_completed: usize,
    pub tasks_failed: usize,
    #[serde(default)]
    pub tasks_blocked: usize,
    #[serde(default)]
    pub tasks_skipped: usize,
    #[serde(default)]
    pub tasks_cancelled: usize,
    #[serde(default)]
    pub tasks_orphaned: usize,
    #[serde(default)]
    pub tasks_nonterminal: usize,
    /// Per-task classification details.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<TaskRunSummary>,
}

/// Detail entry for a blocked or skipped task.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskStatusDetail {
    pub task_id: String,
    pub reason: String,
}

/// Mutually exclusive task outcome category for reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskRunCategory {
    /// Task passed all gates and was committed.
    Completed,
    /// Task exhausted retries or terminally failed.
    Failed,
    /// Task could not start because a dependency was not met.
    Blocked,
    /// Task was transitively skipped (prerequisite failed or plan timed out).
    Skipped,
    /// Task attempt was cancelled before completion.
    Cancelled,
    /// Plan terminalized without producing an outcome for this task.
    Orphaned,
    /// Task has not reached a terminal outcome (still running or pending).
    Nonterminal,
}

/// Per-task classification in a run report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRunSummary {
    pub plan_id: String,
    pub task_id: String,
    pub category: TaskRunCategory,
    pub reason: String,
}

/// Per-phase wall-clock durations for a single task attempt.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct TaskPhaseDurations {
    /// Time spent setting up the dispatch (model routing, prompt assembly).
    pub dispatch_ms: u64,
    /// Time spent starting the selected CLI or provider bridge runtime.
    #[serde(default)]
    pub startup_ms: u64,
    /// Time spent in the agent (LLM calls + tool execution).
    pub agent_ms: u64,
    /// Time spent running gate checks.
    pub gate_ms: u64,
    /// Time spent on post-gate cleanup (commit, worktree merge, etc.).
    pub cleanup_ms: u64,
}

impl TaskPhaseDurations {
    /// Total wall-clock time across all phases.
    pub fn total_ms(&self) -> u64 {
        self.dispatch_ms
            .saturating_add(self.startup_ms)
            .saturating_add(self.agent_ms)
            .saturating_add(self.gate_ms)
            .saturating_add(self.cleanup_ms)
    }
}

/// Per-attempt projection maintained by [`RunState`](super::state::RunState).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskAttemptLifecycle {
    #[serde(flatten)]
    pub attempt: TaskAttemptRef,
    pub status: TaskAttemptStatus,
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_kind: Option<RunnerFailureKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_action: Option<RetryAction>,
}

/// Materialized lifecycle for one task, independent of a specific attempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskLifecycle {
    pub plan_id: String,
    pub task_id: String,
    pub status: TaskLifecycleStatus,
    pub current_attempt: u32,
    pub next_attempt: u32,
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_failure_kind: Option<RunnerFailureKind>,
}

/// The well-known task ID used for synthetic plan-verification operations.
///
/// Plan-verify entries live in `RunnerLifecycleProjection::plan_verification`,
/// not in the executable `tasks` map, so they never inflate `total_tasks`.
pub const PLAN_VERIFY_TASK_ID: &str = "plan-verify";

/// Materialized lifecycle projection updated from typed runner events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunnerLifecycleProjection {
    pub run_id: String,
    pub status: RunnerRunStatus,
    pub total_tasks: usize,
    #[serde(default)]
    pub resumed: bool,
    #[serde(default)]
    pub plans: std::collections::HashMap<String, PlanLifecycleStatus>,
    #[serde(default)]
    pub tasks: std::collections::HashMap<String, TaskLifecycle>,
    /// Synthetic plan-verification lifecycle entries, keyed by `plan_id:plan-verify`.
    ///
    /// Separated from `tasks` so they never count against `total_tasks`.
    #[serde(default)]
    pub plan_verification: std::collections::HashMap<String, TaskLifecycle>,
    #[serde(default)]
    pub task_attempts: std::collections::HashMap<String, TaskAttemptLifecycle>,
    #[serde(default)]
    pub last_resume_marker: Option<ResumeMarker>,
    /// Last durable run-scoped timeout, retained for shutdown/resume diagnosis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global_timeout: Option<TimeoutEvent>,
    #[serde(default)]
    pub events_seen: u64,
}

impl RunnerLifecycleProjection {
    pub fn new(total_tasks: usize) -> Self {
        Self {
            run_id: new_run_id(),
            status: RunnerRunStatus::Initialized,
            total_tasks,
            resumed: false,
            plans: std::collections::HashMap::new(),
            tasks: std::collections::HashMap::new(),
            plan_verification: std::collections::HashMap::new(),
            task_attempts: std::collections::HashMap::new(),
            last_resume_marker: None,
            global_timeout: None,
            events_seen: 0,
        }
    }
}

/// Normalized runtime event emitted by the runner event loop.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum RunnerEvent {
    #[serde(rename = "resume.marker")]
    ResumeMarker {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        marker: ResumeMarker,
    },
    #[serde(rename = "run.started")]
    RunStarted {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        plan_ids: Vec<String>,
        total_tasks: usize,
        resumed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resume_session: Option<String>,
    },
    #[serde(rename = "run.completed")]
    RunCompleted {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        outcome: RunOutcome,
        total_tasks: usize,
        tasks_completed: usize,
        tasks_failed: usize,
        #[serde(default)]
        tasks_blocked: usize,
        #[serde(default)]
        tasks_skipped: usize,
        #[serde(default)]
        tasks_active: usize,
        #[serde(default)]
        tasks_pending: usize,
        #[serde(default)]
        tasks_cancelled: usize,
        #[serde(default)]
        tasks_orphaned: usize,
        #[serde(default)]
        tasks_nonterminal: usize,
        total_agent_calls: usize,
        total_cost_usd: f64,
        duration_ms: u64,
        /// True when terminalization could not prove every owned effect was
        /// absent before the settlement budget expired.
        #[serde(default)]
        cleanup_degraded: bool,
        /// Agent identities whose exact runtime ownership remains durable.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        surviving_agent_ids: Vec<String>,
        /// Process IDs retained for startup orphan cleanup.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        surviving_agent_pids: Vec<u32>,
        plans: Vec<PlanRunSummary>,
    },
    #[serde(rename = "plan.started")]
    PlanStarted {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        plan_id: String,
    },
    #[serde(rename = "plan.completed")]
    PlanCompleted {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        plan_id: String,
        outcome: PlanOutcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// Accumulated USD cost for this plan at completion time.
        #[serde(default)]
        cost_usd: f64,
        /// Number of tasks completed within this plan.
        #[serde(default)]
        tasks_completed: usize,
        /// Number of tasks that failed within this plan.
        #[serde(default)]
        tasks_failed: usize,
    },
    #[serde(rename = "task.attempt.started")]
    TaskAttemptStarted {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        #[serde(flatten)]
        attempt: TaskAttemptRef,
        title: String,
        status: TaskAttemptStatus,
    },
    #[serde(rename = "task.attempt.completed")]
    TaskAttemptCompleted {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        #[serde(flatten)]
        attempt: TaskAttemptRef,
        outcome: TaskAttemptOutcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure_kind: Option<RunnerFailureKind>,
        duration_ms: u64,
        #[serde(default)]
        phase_durations: TaskPhaseDurations,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        model: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        provider: String,
        /// Whether this terminal is eligible to update a dispatched prompt
        /// experiment. False for failures before a provider actually starts.
        #[serde(default = "default_true")]
        prompt_experiment_observation_eligible: bool,
    },
    #[serde(rename = "task.attempt.cancellation_requested")]
    TaskAttemptCancellationRequested {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        #[serde(flatten)]
        attempt: TaskAttemptRef,
    },
    #[serde(rename = "task.attempt.cancellation_failed")]
    TaskAttemptCancellationFailed {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        #[serde(flatten)]
        attempt: TaskAttemptRef,
        reason: String,
    },
    #[serde(rename = "timeout.recorded")]
    TimeoutRecorded {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        timeout: TimeoutEvent,
        #[serde(default)]
        duration_ms: u64,
        #[serde(default)]
        phase_durations: TaskPhaseDurations,
        #[serde(default)]
        agent_snapshot: TimeoutAgentSnapshot,
    },
    /// A timed-out provider was fully stopped, an owned diff was found, and
    /// the exact attempt was durably transferred to ordinary gate ownership.
    #[serde(rename = "timeout.salvaged_to_gate")]
    TimeoutSalvagedToGate {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        timeout: TimeoutEvent,
        phase_durations: TaskPhaseDurations,
        agent_snapshot: TimeoutAgentSnapshot,
        /// Combined immutable-base plus tracked/untracked content identity,
        /// revalidated inside the ordinary gate producer before it starts.
        input_fingerprint: String,
        changed_paths: usize,
    },
    #[serde(rename = "agent.dispatch.started")]
    AgentDispatchStarted {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        #[serde(flatten)]
        attempt: TaskAttemptRef,
        agent_id: String,
        role: String,
        requested_model: String,
    },
    #[serde(rename = "agent.dispatch.completed")]
    AgentDispatchCompleted {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        #[serde(flatten)]
        attempt: TaskAttemptRef,
        agent_id: String,
        outcome: AgentDispatchOutcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pid: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    #[serde(rename = "agent.completed")]
    AgentCompleted {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        #[serde(flatten)]
        attempt: TaskAttemptRef,
        agent_id: String,
        outcome: AgentDispatchOutcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        total_cost_usd: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turns: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    #[serde(rename = "gate.dispatch.started")]
    GateDispatchStarted {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        #[serde(flatten)]
        attempt: TaskAttemptRef,
        kind: GateCompletionKind,
        rung: u32,
    },
    #[serde(rename = "gate.completed")]
    GateCompleted {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        #[serde(flatten)]
        attempt: TaskAttemptRef,
        kind: GateCompletionKind,
        rung: u32,
        passed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure_kind: Option<RunnerFailureKind>,
        duration_ms: u64,
        output: String,
        verdicts: Vec<GateVerdictSummary>,
    },
    #[serde(rename = "prompt.assembled")]
    PromptAssembled {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        #[serde(flatten)]
        attempt: TaskAttemptRef,
        role: String,
        requested_model: String,
        system_prompt_chars: usize,
        user_prompt_chars: usize,
        estimated_tokens: u32,
        included_sections: Vec<String>,
        dropped_sections: Vec<String>,
        knowledge_ids: Vec<String>,
        playbook_ids: Vec<String>,
        /// Raw-content-free durable prompt experiment assignments applied to
        /// canonical sections for this attempt.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        experiment_assignments: Vec<crate::dispatch::PromptExperimentAssignmentDiagnostic>,
    },
    #[serde(rename = "merge.backend.completed")]
    MergeBackendCompleted {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        #[serde(flatten)]
        attempt: TaskAttemptRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch_name: Option<String>,
        passed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure_kind: Option<RunnerFailureKind>,
        duration_ms: u64,
        output: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        conflict_paths: Vec<String>,
        verdicts: Vec<GateVerdictSummary>,
    },
    #[serde(rename = "retry.decision")]
    RetryDecision {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        #[serde(flatten)]
        attempt: TaskAttemptRef,
        action: RetryAction,
        failure_kind: RunnerFailureKind,
        current_attempt: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_attempt: Option<u32>,
        cooldown_ms: u64,
        #[serde(default)]
        retryable: bool,
        #[serde(default)]
        exhausted: bool,
        reason: String,
    },
    /// Emitted when cumulative plan cost exceeds the configured `max_plan_usd`
    /// budget ceiling and `budget_override` is not active.
    #[serde(rename = "budget.exceeded")]
    BudgetExceeded {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        plan_id: String,
        /// Cumulative USD spent on this plan at the time of the breach.
        spent_usd: f64,
        /// The configured ceiling that was exceeded.
        limit_usd: f64,
    },
    /// Emitted when the runner pauses execution via control command or batch
    /// controller.
    #[serde(rename = "run.paused")]
    RunPaused {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        reason: String,
    },
    /// Emitted when the runner resumes after a pause.
    #[serde(rename = "run.resumed")]
    RunResumed {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
    },
    /// Emitted when the runner enters a batch pause checkpoint.
    #[serde(rename = "batch.pause")]
    BatchPause {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        completed: usize,
        total: usize,
        batch_size: usize,
    },
    /// Emitted when the runner resumes from a batch pause.
    #[serde(rename = "batch.resume")]
    BatchResume {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
    },
    /// Emitted when a plan is cancelled via control command.
    #[serde(rename = "plan.cancelled")]
    PlanCancelled {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        plan_id: String,
        reason: String,
    },
    /// Emitted when the conductor supervisor fires an intervention (nudge,
    /// force-advance, restart, or fail) in response to watcher signals.
    #[serde(rename = "conductor.intervention")]
    ConductorIntervention {
        timestamp: String,
        timestamp_ms: u64,
        run_id: String,
        /// The conductor decision label ("nudge", "force_advance", "restart", "fail").
        decision: String,
        /// Which watcher triggered the intervention.
        watcher: String,
        /// Human-readable reason or message.
        reason: String,
        /// The targeted task ID, if applicable.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task_id: Option<String>,
    },
}

impl RunnerEvent {
    /// Run identifier shared by every durable runner lifecycle event.
    pub fn run_id(&self) -> &str {
        match self {
            Self::ResumeMarker { run_id, .. }
            | Self::RunStarted { run_id, .. }
            | Self::RunCompleted { run_id, .. }
            | Self::PlanStarted { run_id, .. }
            | Self::PlanCompleted { run_id, .. }
            | Self::TaskAttemptStarted { run_id, .. }
            | Self::TaskAttemptCompleted { run_id, .. }
            | Self::TaskAttemptCancellationRequested { run_id, .. }
            | Self::TaskAttemptCancellationFailed { run_id, .. }
            | Self::TimeoutRecorded { run_id, .. }
            | Self::TimeoutSalvagedToGate { run_id, .. }
            | Self::AgentDispatchStarted { run_id, .. }
            | Self::AgentDispatchCompleted { run_id, .. }
            | Self::AgentCompleted { run_id, .. }
            | Self::GateDispatchStarted { run_id, .. }
            | Self::GateCompleted { run_id, .. }
            | Self::PromptAssembled { run_id, .. }
            | Self::MergeBackendCompleted { run_id, .. }
            | Self::RetryDecision { run_id, .. }
            | Self::BudgetExceeded { run_id, .. }
            | Self::RunPaused { run_id, .. }
            | Self::RunResumed { run_id, .. }
            | Self::BatchPause { run_id, .. }
            | Self::BatchResume { run_id, .. }
            | Self::PlanCancelled { run_id, .. }
            | Self::ConductorIntervention { run_id, .. } => run_id,
        }
    }

    /// Whether durable persistence of this event proves scheduler progress.
    pub const fn is_scheduler_milestone(&self) -> bool {
        matches!(
            self,
            Self::RunStarted { .. }
                | Self::PlanStarted { .. }
                | Self::PlanCompleted { .. }
                | Self::TaskAttemptStarted { .. }
                | Self::TaskAttemptCompleted { .. }
                | Self::TimeoutSalvagedToGate { .. }
                | Self::GateDispatchStarted { .. }
                | Self::GateCompleted { .. }
                | Self::MergeBackendCompleted { .. }
                | Self::RetryDecision { .. }
                | Self::BudgetExceeded { .. }
        )
    }

    pub fn resume_marker(run_id: &str, marker: ResumeMarker) -> Self {
        let stamp = EventStamp::now();
        Self::ResumeMarker {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            marker,
        }
    }

    pub fn run_started(
        run_id: &str,
        plan_ids: Vec<String>,
        total_tasks: usize,
        resumed: bool,
        resume_session: Option<String>,
    ) -> Self {
        let stamp = EventStamp::now();
        Self::RunStarted {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            plan_ids,
            total_tasks,
            resumed,
            resume_session,
        }
    }

    pub fn run_completed(
        run_id: &str,
        outcome: RunOutcome,
        totals: RunTotals,
        plans: Vec<PlanRunSummary>,
    ) -> Self {
        let stamp = EventStamp::now();
        Self::RunCompleted {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            outcome,
            total_tasks: totals.total_tasks,
            tasks_completed: totals.tasks_completed,
            tasks_failed: totals.tasks_failed,
            tasks_blocked: totals.tasks_blocked,
            tasks_skipped: totals.tasks_skipped,
            tasks_active: totals.tasks_active,
            tasks_pending: totals.tasks_pending,
            tasks_cancelled: totals.tasks_cancelled,
            tasks_orphaned: totals.tasks_orphaned,
            tasks_nonterminal: totals.tasks_nonterminal,
            total_agent_calls: totals.total_agent_calls,
            total_cost_usd: totals.total_cost_usd,
            duration_ms: totals.duration_ms,
            cleanup_degraded: false,
            surviving_agent_ids: Vec::new(),
            surviving_agent_pids: Vec::new(),
            plans,
        }
    }

    pub fn plan_started(run_id: &str, plan_id: &str) -> Self {
        let stamp = EventStamp::now();
        Self::PlanStarted {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            plan_id: plan_id.to_string(),
        }
    }

    pub fn plan_completed(
        run_id: &str,
        plan_id: &str,
        outcome: PlanOutcome,
        reason: Option<String>,
        cost_usd: f64,
        tasks_completed: usize,
        tasks_failed: usize,
    ) -> Self {
        let stamp = EventStamp::now();
        Self::PlanCompleted {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            plan_id: plan_id.to_string(),
            outcome,
            reason,
            cost_usd,
            tasks_completed,
            tasks_failed,
        }
    }

    pub fn budget_exceeded(run_id: &str, plan_id: &str, spent_usd: f64, limit_usd: f64) -> Self {
        let stamp = EventStamp::now();
        Self::BudgetExceeded {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            plan_id: plan_id.to_string(),
            spent_usd,
            limit_usd,
        }
    }

    pub fn task_attempt_started(run_id: &str, attempt: TaskAttemptRef, title: &str) -> Self {
        let stamp = EventStamp::now();
        Self::TaskAttemptStarted {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            attempt,
            title: title.to_string(),
            status: TaskAttemptStatus::Started,
        }
    }

    pub fn task_attempt_completed(
        run_id: &str,
        attempt: TaskAttemptRef,
        outcome: TaskAttemptOutcome,
        failure_kind: Option<RunnerFailureKind>,
        duration_ms: u64,
        model: impl Into<String>,
        provider: impl Into<String>,
    ) -> Self {
        let stamp = EventStamp::now();
        Self::TaskAttemptCompleted {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            attempt,
            outcome,
            failure_kind,
            duration_ms,
            phase_durations: TaskPhaseDurations::default(),
            model: model.into(),
            provider: provider.into(),
            prompt_experiment_observation_eligible: true,
        }
    }

    pub fn task_attempt_completed_with_timing(
        run_id: &str,
        attempt: TaskAttemptRef,
        outcome: TaskAttemptOutcome,
        failure_kind: Option<RunnerFailureKind>,
        phase_durations: TaskPhaseDurations,
        model: impl Into<String>,
        provider: impl Into<String>,
    ) -> Self {
        let stamp = EventStamp::now();
        Self::TaskAttemptCompleted {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            attempt,
            outcome,
            failure_kind,
            duration_ms: phase_durations.total_ms(),
            phase_durations,
            model: model.into(),
            provider: provider.into(),
            prompt_experiment_observation_eligible: true,
        }
    }

    pub fn task_attempt_cancellation_requested(run_id: &str, attempt: TaskAttemptRef) -> Self {
        let stamp = EventStamp::now();
        Self::TaskAttemptCancellationRequested {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            attempt,
        }
    }

    pub fn task_attempt_cancellation_failed(
        run_id: &str,
        attempt: TaskAttemptRef,
        reason: impl Into<String>,
    ) -> Self {
        let stamp = EventStamp::now();
        Self::TaskAttemptCancellationFailed {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            attempt,
            reason: reason.into(),
        }
    }

    pub fn timeout_recorded(run_id: &str, timeout: TimeoutEvent) -> Self {
        let stamp = EventStamp::now();
        Self::TimeoutRecorded {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            timeout,
            duration_ms: 0,
            phase_durations: TaskPhaseDurations::default(),
            agent_snapshot: TimeoutAgentSnapshot::default(),
        }
    }

    pub fn timeout_salvaged_to_gate(
        run_id: &str,
        timeout: TimeoutEvent,
        phase_durations: TaskPhaseDurations,
        agent_snapshot: TimeoutAgentSnapshot,
        input_fingerprint: String,
        changed_paths: usize,
    ) -> Self {
        let stamp = EventStamp::now();
        Self::TimeoutSalvagedToGate {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            timeout,
            phase_durations,
            agent_snapshot,
            input_fingerprint,
            changed_paths,
        }
    }

    pub fn agent_dispatch_started(
        run_id: &str,
        attempt: TaskAttemptRef,
        agent_id: &str,
        role: &str,
        requested_model: &str,
    ) -> Self {
        let stamp = EventStamp::now();
        Self::AgentDispatchStarted {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            attempt,
            agent_id: agent_id.to_string(),
            role: role.to_string(),
            requested_model: requested_model.to_string(),
        }
    }

    pub fn agent_dispatch_completed(
        run_id: &str,
        attempt: TaskAttemptRef,
        agent_id: &str,
        outcome: AgentDispatchOutcome,
        model: Option<String>,
        pid: Option<u32>,
        message: Option<String>,
    ) -> Self {
        let stamp = EventStamp::now();
        Self::AgentDispatchCompleted {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            attempt,
            agent_id: agent_id.to_string(),
            outcome,
            provider: None,
            model,
            pid,
            message,
        }
    }

    pub fn agent_completed(
        run_id: &str,
        attempt: TaskAttemptRef,
        agent_id: &str,
        outcome: AgentDispatchOutcome,
        completion: AgentCompletionSummary,
    ) -> Self {
        let stamp = EventStamp::now();
        Self::AgentCompleted {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            attempt,
            agent_id: agent_id.to_string(),
            outcome,
            session_id: completion.session_id,
            total_cost_usd: completion.total_cost_usd,
            turns: completion.turns,
            exit_code: completion.exit_code,
            message: completion.message,
        }
    }

    pub fn gate_dispatch_started(
        run_id: &str,
        attempt: TaskAttemptRef,
        kind: GateCompletionKind,
        rung: u32,
    ) -> Self {
        let stamp = EventStamp::now();
        Self::GateDispatchStarted {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            attempt,
            kind,
            rung,
        }
    }

    pub fn gate_completed(
        run_id: &str,
        attempt: TaskAttemptRef,
        completion: &GateCompletion,
    ) -> Self {
        let stamp = EventStamp::now();
        Self::GateCompleted {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            attempt,
            kind: completion.kind,
            rung: completion.rung,
            passed: completion.passed,
            failure_kind: completion.failure_kind,
            duration_ms: completion.duration_ms,
            output: completion.output.clone(),
            verdicts: completion.verdicts.clone(),
        }
    }

    pub fn prompt_assembled(
        run_id: &str,
        attempt: TaskAttemptRef,
        role: &str,
        requested_model: &str,
        system_prompt_chars: usize,
        user_prompt_chars: usize,
        diagnostics: PromptAssemblyDiagnostics,
    ) -> Self {
        let stamp = EventStamp::now();
        Self::PromptAssembled {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            attempt,
            role: role.to_string(),
            requested_model: requested_model.to_string(),
            system_prompt_chars,
            user_prompt_chars,
            estimated_tokens: diagnostics.estimated_tokens,
            included_sections: diagnostics.included_sections,
            dropped_sections: diagnostics.dropped_sections,
            knowledge_ids: diagnostics.knowledge_ids,
            playbook_ids: diagnostics.playbook_ids,
            experiment_assignments: diagnostics.experiment_assignments,
        }
    }

    pub fn merge_backend_completed(
        run_id: &str,
        attempt: TaskAttemptRef,
        completion: &GateCompletion,
        branch_name: Option<String>,
        conflict_paths: Vec<String>,
    ) -> Self {
        let stamp = EventStamp::now();
        Self::MergeBackendCompleted {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            attempt,
            branch_name,
            passed: completion.passed,
            failure_kind: completion.failure_kind,
            duration_ms: completion.duration_ms,
            output: completion.output.clone(),
            conflict_paths,
            verdicts: completion.verdicts.clone(),
        }
    }

    pub fn conductor_intervention(run_id: &str, decision: &roko_core::ConductorDecision) -> Self {
        let stamp = EventStamp::now();
        let (dec_label, watcher, reason, task_id) = match decision {
            roko_core::ConductorDecision::Nudge {
                watcher,
                message,
                task_id,
            } => ("nudge", watcher.clone(), message.clone(), task_id.clone()),
            roko_core::ConductorDecision::ForceAdvance {
                watcher,
                reason,
                task_id,
            } => (
                "force_advance",
                watcher.clone(),
                reason.clone(),
                Some(task_id.clone()),
            ),
            roko_core::ConductorDecision::Restart { watcher, reason } => {
                ("restart", watcher.clone(), reason.clone(), None)
            }
            roko_core::ConductorDecision::Fail { watcher, reason } => {
                ("fail", watcher.clone(), format!("{reason:?}"), None)
            }
            roko_core::ConductorDecision::Continue => {
                ("continue", String::new(), String::new(), None)
            }
            _ => ("unknown", String::new(), String::new(), None),
        };
        Self::ConductorIntervention {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            decision: dec_label.to_string(),
            watcher,
            reason,
            task_id,
        }
    }

    pub fn retry_decision(run_id: &str, attempt: TaskAttemptRef, decision: RetryDecision) -> Self {
        let stamp = EventStamp::now();
        Self::RetryDecision {
            timestamp: stamp.timestamp,
            timestamp_ms: stamp.timestamp_ms,
            run_id: run_id.to_string(),
            attempt,
            action: decision.action,
            failure_kind: decision.failure_kind,
            current_attempt: decision.current_attempt,
            next_attempt: decision.next_attempt,
            cooldown_ms: decision.cooldown_ms,
            retryable: decision.retryable,
            exhausted: decision.exhausted,
            reason: decision.reason,
        }
    }

    pub const fn event_type(&self) -> &'static str {
        match self {
            Self::ResumeMarker { .. } => "resume.marker",
            Self::RunStarted { .. } => "run.started",
            Self::RunCompleted { .. } => "run.completed",
            Self::PlanStarted { .. } => "plan.started",
            Self::PlanCompleted { .. } => "plan.completed",
            Self::TaskAttemptStarted { .. } => "task.attempt.started",
            Self::TaskAttemptCompleted { .. } => "task.attempt.completed",
            Self::TaskAttemptCancellationRequested { .. } => "task.attempt.cancellation_requested",
            Self::TaskAttemptCancellationFailed { .. } => "task.attempt.cancellation_failed",
            Self::TimeoutRecorded { .. } => "timeout.recorded",
            Self::TimeoutSalvagedToGate { .. } => "timeout.salvaged_to_gate",
            Self::AgentDispatchStarted { .. } => "agent.dispatch.started",
            Self::AgentDispatchCompleted { .. } => "agent.dispatch.completed",
            Self::AgentCompleted { .. } => "agent.completed",
            Self::GateDispatchStarted { .. } => "gate.dispatch.started",
            Self::GateCompleted { .. } => "gate.completed",
            Self::PromptAssembled { .. } => "prompt.assembled",
            Self::MergeBackendCompleted { .. } => "merge.backend.completed",
            Self::RetryDecision { .. } => "retry.decision",
            Self::BudgetExceeded { .. } => "budget.exceeded",
            Self::RunPaused { .. } => "run.paused",
            Self::RunResumed { .. } => "run.resumed",
            Self::BatchPause { .. } => "batch.pause",
            Self::BatchResume { .. } => "batch.resume",
            Self::PlanCancelled { .. } => "plan.cancelled",
            Self::ConductorIntervention { .. } => "conductor.intervention",
        }
    }

    pub const fn timestamp_ms(&self) -> u64 {
        match self {
            Self::ResumeMarker { timestamp_ms, .. }
            | Self::RunStarted { timestamp_ms, .. }
            | Self::RunCompleted { timestamp_ms, .. }
            | Self::PlanStarted { timestamp_ms, .. }
            | Self::PlanCompleted { timestamp_ms, .. }
            | Self::TaskAttemptStarted { timestamp_ms, .. }
            | Self::TaskAttemptCompleted { timestamp_ms, .. }
            | Self::TaskAttemptCancellationRequested { timestamp_ms, .. }
            | Self::TaskAttemptCancellationFailed { timestamp_ms, .. }
            | Self::TimeoutRecorded { timestamp_ms, .. }
            | Self::TimeoutSalvagedToGate { timestamp_ms, .. }
            | Self::AgentDispatchStarted { timestamp_ms, .. }
            | Self::AgentDispatchCompleted { timestamp_ms, .. }
            | Self::AgentCompleted { timestamp_ms, .. }
            | Self::GateDispatchStarted { timestamp_ms, .. }
            | Self::GateCompleted { timestamp_ms, .. }
            | Self::PromptAssembled { timestamp_ms, .. }
            | Self::MergeBackendCompleted { timestamp_ms, .. }
            | Self::RetryDecision { timestamp_ms, .. }
            | Self::BudgetExceeded { timestamp_ms, .. }
            | Self::RunPaused { timestamp_ms, .. }
            | Self::RunResumed { timestamp_ms, .. }
            | Self::BatchPause { timestamp_ms, .. }
            | Self::BatchResume { timestamp_ms, .. }
            | Self::PlanCancelled { timestamp_ms, .. }
            | Self::ConductorIntervention { timestamp_ms, .. } => *timestamp_ms,
        }
    }

    pub fn plan_id(&self) -> Option<&str> {
        match self {
            Self::PlanStarted { plan_id, .. } | Self::PlanCompleted { plan_id, .. } => {
                Some(plan_id)
            }
            Self::TaskAttemptStarted { attempt, .. }
            | Self::TaskAttemptCompleted { attempt, .. }
            | Self::TaskAttemptCancellationRequested { attempt, .. }
            | Self::TaskAttemptCancellationFailed { attempt, .. }
            | Self::AgentDispatchStarted { attempt, .. }
            | Self::AgentDispatchCompleted { attempt, .. }
            | Self::AgentCompleted { attempt, .. }
            | Self::GateDispatchStarted { attempt, .. }
            | Self::GateCompleted { attempt, .. }
            | Self::PromptAssembled { attempt, .. }
            | Self::MergeBackendCompleted { attempt, .. }
            | Self::RetryDecision { attempt, .. } => Some(&attempt.plan_id),
            Self::TimeoutSalvagedToGate { timeout, .. } => timeout
                .attempt
                .as_ref()
                .map(|attempt| attempt.plan_id.as_str()),
            Self::TimeoutRecorded { timeout, .. } => timeout
                .attempt
                .as_ref()
                .map(|attempt| attempt.plan_id.as_str()),
            Self::BudgetExceeded { plan_id, .. } | Self::PlanCancelled { plan_id, .. } => {
                Some(plan_id)
            }
            Self::ConductorIntervention { task_id, .. } => task_id.as_deref(),
            Self::ResumeMarker { .. }
            | Self::RunStarted { .. }
            | Self::RunCompleted { .. }
            | Self::RunPaused { .. }
            | Self::RunResumed { .. }
            | Self::BatchPause { .. }
            | Self::BatchResume { .. } => None,
        }
    }

    pub fn task_id(&self) -> Option<&str> {
        match self {
            Self::TaskAttemptStarted { attempt, .. }
            | Self::TaskAttemptCompleted { attempt, .. }
            | Self::TaskAttemptCancellationRequested { attempt, .. }
            | Self::TaskAttemptCancellationFailed { attempt, .. }
            | Self::AgentDispatchStarted { attempt, .. }
            | Self::AgentDispatchCompleted { attempt, .. }
            | Self::AgentCompleted { attempt, .. }
            | Self::GateDispatchStarted { attempt, .. }
            | Self::GateCompleted { attempt, .. }
            | Self::PromptAssembled { attempt, .. }
            | Self::MergeBackendCompleted { attempt, .. }
            | Self::RetryDecision { attempt, .. } => Some(&attempt.task_id),
            Self::TimeoutSalvagedToGate { timeout, .. } => timeout
                .attempt
                .as_ref()
                .map(|attempt| attempt.task_id.as_str()),
            Self::TimeoutRecorded { timeout, .. } => timeout
                .attempt
                .as_ref()
                .map(|attempt| attempt.task_id.as_str()),
            _ => None,
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::ResumeMarker { marker, .. } => marker
                .message
                .clone()
                .unwrap_or_else(|| format!("resume outcome: {:?}", marker.outcome)),
            Self::RunStarted { total_tasks, .. } => format!("run started with {total_tasks} tasks"),
            Self::RunCompleted { outcome, .. } => format!("run completed: {outcome:?}"),
            Self::PlanStarted { plan_id, .. } => format!("plan started: {plan_id}"),
            Self::PlanCompleted {
                outcome, reason, ..
            } => reason
                .clone()
                .unwrap_or_else(|| format!("plan completed: {outcome:?}")),
            Self::TaskAttemptStarted { attempt, .. } => {
                format!("task attempt {} started", attempt.attempt)
            }
            Self::TaskAttemptCompleted { outcome, .. } => {
                format!("task attempt completed: {outcome:?}")
            }
            Self::TaskAttemptCancellationRequested { .. } => {
                "task attempt cancellation requested".to_string()
            }
            Self::TaskAttemptCancellationFailed { reason, .. } => {
                format!("task attempt cancellation failed: {reason}")
            }
            Self::TimeoutRecorded { timeout, .. } => {
                format!("timeout recorded: {:?}", timeout.kind)
            }
            Self::TimeoutSalvagedToGate {
                timeout,
                changed_paths,
                ..
            } => format!(
                "timeout salvaged to gate: {:?}, changed_paths={changed_paths}",
                timeout.kind
            ),
            Self::AgentDispatchStarted {
                agent_id,
                requested_model,
                ..
            } => format!("agent dispatch started: {agent_id} ({requested_model})"),
            Self::AgentDispatchCompleted {
                outcome, message, ..
            } => message
                .clone()
                .unwrap_or_else(|| format!("agent dispatch completed: {outcome:?}")),
            Self::AgentCompleted {
                outcome, message, ..
            } => message
                .clone()
                .unwrap_or_else(|| format!("agent completed: {outcome:?}")),
            Self::GateDispatchStarted { kind, rung, .. } => {
                format!("gate dispatch started: {kind:?} rung {rung}")
            }
            Self::GateCompleted {
                passed,
                failure_kind,
                ..
            } => format!("gate completed: passed={passed} failure_kind={failure_kind:?}"),
            Self::PromptAssembled {
                estimated_tokens,
                included_sections,
                dropped_sections,
                ..
            } => format!(
                "prompt assembled: estimated_tokens={estimated_tokens} included={} dropped={}",
                included_sections.len(),
                dropped_sections.len()
            ),
            Self::MergeBackendCompleted {
                passed,
                failure_kind,
                conflict_paths,
                ..
            } => format!(
                "merge backend completed: passed={passed} failure_kind={failure_kind:?} conflicts={}",
                conflict_paths.len()
            ),
            Self::RetryDecision {
                action,
                failure_kind,
                reason,
                ..
            } => format!("retry decision: {action:?} after {failure_kind:?}: {reason}"),
            Self::BudgetExceeded {
                plan_id,
                spent_usd,
                limit_usd,
                ..
            } => format!("budget exceeded for plan {plan_id}: ${spent_usd:.2} >= ${limit_usd:.2}"),
            Self::RunPaused { reason, .. } => format!("run paused: {reason}"),
            Self::RunResumed { .. } => "run resumed".to_string(),
            Self::BatchPause {
                completed, total, ..
            } => format!("batch pause: {completed}/{total} plans completed"),
            Self::BatchResume { .. } => "batch resumed".to_string(),
            Self::PlanCancelled {
                plan_id, reason, ..
            } => format!("plan cancelled: {plan_id}: {reason}"),
            Self::ConductorIntervention {
                decision,
                watcher,
                reason,
                ..
            } => format!("conductor intervention: {decision} (watcher={watcher}): {reason}"),
        }
    }
}

/// Stable prompt assembly diagnostics persisted by `prompt.assembled`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PromptAssemblyDiagnostics {
    pub included_sections: Vec<String>,
    pub dropped_sections: Vec<String>,
    pub estimated_tokens: u32,
    pub knowledge_ids: Vec<String>,
    pub playbook_ids: Vec<String>,
    /// Attempt-keyed assignments without raw prompt content.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub experiment_assignments: Vec<crate::dispatch::PromptExperimentAssignmentDiagnostic>,
}

/// Aggregate counters used to emit `run.completed`.
#[derive(Debug, Clone, Copy)]
pub struct RunTotals {
    pub total_tasks: usize,
    pub tasks_completed: usize,
    pub tasks_failed: usize,
    pub tasks_blocked: usize,
    pub tasks_skipped: usize,
    pub tasks_active: usize,
    pub tasks_pending: usize,
    pub tasks_cancelled: usize,
    pub tasks_orphaned: usize,
    pub tasks_nonterminal: usize,
    pub total_agent_calls: usize,
    pub total_cost_usd: f64,
    pub duration_ms: u64,
}

/// Agent completion payload used by the runtime event constructors.
#[derive(Debug, Clone, Default)]
pub struct AgentCompletionSummary {
    pub session_id: Option<String>,
    pub total_cost_usd: Option<f64>,
    pub turns: Option<u32>,
    pub exit_code: Option<i32>,
    pub message: Option<String>,
}

pub(super) struct EventStamp {
    pub(super) timestamp: String,
    pub(super) timestamp_ms: u64,
}

impl EventStamp {
    pub(super) fn now() -> Self {
        let now = chrono::Utc::now();
        Self {
            timestamp: now.to_rfc3339(),
            timestamp_ms: now.timestamp_millis().max(0) as u64,
        }
    }
}

fn new_run_id() -> String {
    let now = chrono::Utc::now();
    format!("run-{}", now.timestamp_millis().max(0))
}

// ─── Run Config ─────────────────────────────────────────────────────────

/// Configuration for a runner v2 execution.
#[derive(Clone)]
pub struct RunConfig {
    /// Typed layout for `.roko/` paths under [`Self::workdir`].
    pub layout: RokoLayout,
    /// Working directory for the plan execution.
    pub workdir: PathBuf,
    /// Directory containing plan(s).
    pub plan_dir: PathBuf,
    /// Default model to use when task has no model_hint.
    pub model: String,
    /// Hard CLI model override. Beats task model hints and the cascade
    /// router when present.
    ///
    /// Set from the unified global `--model` flag (aliases: `--force-model`,
    /// `--force-backend`).
    ///
    /// The event loop copies this into `DispatchContext.force_backend`,
    /// which the model router reads as the highest-priority override.
    pub cli_model_override: Option<String>,
    /// Per-task timeout in seconds.
    pub timeout_secs: u64,
    /// Wall-clock timeout for the entire plan execution.
    pub plan_timeout_secs: u64,
    /// Maximum auto-fix retries per task.
    pub max_retries: u32,
    /// Maximum dispatch retry attempts for transient errors (429, 529,
    /// connection timeout). Sourced from `[runner].dispatch_max_retries`.
    pub dispatch_max_retries: u32,
    /// Maximum number of tasks that may execute concurrently within a plan.
    pub max_concurrent_tasks: usize,
    /// Maximum number of gate rungs that may run concurrently across all tasks.
    pub gate_concurrency: usize,
    /// Whether to require approval before each task.
    pub approval: bool,
    /// Whether to dangerously skip permissions in the agent.
    pub dangerously_skip_permissions: bool,
    /// When true, resume skips task-drift validation and reuses the snapshot state as-is.
    pub force_resume: bool,
    /// When `true`, skip the disk-space pre-check and proceed even if free disk
    /// is below `resources.min_free_disk_mb`. Use with caution: the plan may
    /// fail mid-run if disk space is exhausted. Set via `--force` CLI flag.
    pub force_disk_check: bool,
    /// Optional MCP config path.
    pub mcp_config: Option<PathBuf>,
    /// Optional session ID to resume from.
    pub resume_session: Option<String>,
    /// Maximum gate rung to run (0=compile, 1=clippy, 2=test, ...).
    pub max_gate_rung: u32,
    /// Default CLI binary path for legacy CLI-provider fallback.
    pub claude_program: PathBuf,
    /// Maximum USD spend per plan (0 = unlimited). From `[budget]`.
    pub max_plan_usd: f64,
    /// Maximum USD spend per single agent turn (0 = unlimited). From `[budget]`.
    pub max_turn_usd: f64,
    /// Maximum cumulative USD spend across all retry attempts for a single
    /// task (0 = unlimited). From `[budget].max_task_retry_usd`. When the
    /// sum of all previous attempts for a task exceeds this value, the retry
    /// is suppressed and the task is marked failed.
    pub max_task_retry_usd: f64,
    /// Maximum USD spend per calendar day across all plan runs (0 = unlimited).
    /// From `[budget].max_daily_usd`. Checked against the costs log before
    /// each dispatch. When the day's total exceeds this ceiling, new
    /// dispatches are blocked (or warned when `budget_override` is active).
    pub max_daily_usd: f64,
    /// When `true`, allows execution to continue past `BudgetAction::Block` with
    /// a warning. Derived from `--budget-override` / `--no-budget` CLI flags.
    /// Default: `false`.
    pub budget_override: bool,
    /// CLI-provided per-plan ceiling override in USD.
    ///
    /// `Some(amount)` replaces `max_plan_usd` (including `0.0` for unlimited).
    /// `None` means the config value is used unchanged.
    /// When set, `budget_override` is automatically `true` so the runner
    /// warns rather than hard-blocking when the new ceiling is reached.
    pub budget_ceiling_override: Option<f64>,
    /// When `true`, budget enforcement is disabled entirely for this run.
    ///
    /// Equivalent to `budget_ceiling_override = Some(0.0)`.  Set via
    /// `--no-budget` CLI flag.  When set, `max_plan_usd` is forced to
    /// `0.0` (unlimited) and `budget_override` is `true`.
    pub no_budget: bool,
    /// Whether clippy gate is enabled. From `[gates]` / gate config.
    pub clippy_enabled: bool,
    /// Whether to skip the test gate. From `[gates]` / gate config.
    pub skip_tests: bool,
    /// Effective project config used for provider/model dispatch resolution.
    pub roko_config: Option<Arc<RokoConfig>>,
    /// Extension chain for lifecycle hooks (init, pre/post inference, gate, error, shutdown).
    pub extension_chain: Option<Arc<tokio::sync::Mutex<roko_core::extension::ExtensionChain>>>,
    /// Learned model selection router (persists across runs).
    pub cascade_router: Option<Arc<roko_learn::cascade_router::CascadeRouter>>,
    /// Optional Daimon affect/somatic state used by runner v2 dispatch hooks.
    /// `None` preserves smoke-test/default behavior without affect modulation.
    pub daimon_state: Option<Arc<Mutex<roko_daimon::DaimonState>>>,
    /// MCP connector tracking registry.
    pub connector_registry: Option<Arc<std::sync::Mutex<roko_core::ConnectorRegistry>>>,
    /// Single feedback facade — receives every runner event and fans it
    /// out to the registered learning / knowledge / conductor / dream
    /// sinks. `None` means feedback is suppressed (tests, smoke runs).
    pub feedback_facade: Option<Arc<crate::runtime_feedback::FeedbackFacade>>,
    /// Projection facade — receives every runner / agent event and
    /// re-emits it as a normalized `ProjectionEvent` for TUI / HTTP / CLI
    /// subscribers. `None` means events are not mirrored.
    pub projection: Option<Arc<super::projection::Projection>>,
    /// Optional non-blocking HTTP sink for forwarding canonical RuntimeEvents
    /// to a running `roko serve` process.
    pub http_event_sink: Option<roko_runtime::HttpEventSink>,
    /// Output sink for streaming progress events. `StderrSink` renders
    /// rich inline output; `NoopSink` discards everything (quiet/json/serve).
    pub output_sink: Arc<dyn super::output_sink::RunOutputSink>,
    /// When `Some(n)`, pause execution after every `n` plan completions for
    /// operator review. `None` means run all plans without pausing.
    pub batch_size: Option<usize>,
    /// When true, run `cargo check --workspace` before the main event loop
    /// to warm the incremental cache. Makes subsequent compile gates fast.
    /// Default: true.
    pub warm_cache: bool,
    /// Optional metric registry for emitting gate verdict counters.
    /// Populated when running under `roko serve`.
    pub metrics: Option<std::sync::Arc<roko_core::obs::metrics::MetricRegistry>>,
    /// Safety layer for pre- and post-dispatch checks around CLI dispatch.
    /// Always present — `SafetyLayer::with_defaults()` provides a hardened
    /// fail-closed baseline. Safety checks are never skipped.
    pub safety_layer: SafetyLayer,
    /// Filesystem-backed observability sinks (traces + tool metrics).
    /// When `None`, the runner constructs sinks from `workdir` at startup.
    /// Set explicitly to share sinks across runs or inject test doubles.
    pub obs_sinks: Option<roko_fs::FsObservabilitySinks>,
    /// Conductor (watcher supervision) built from `[conductor.watchers.*]` in
    /// `roko.toml`. When `Some`, the event loop registers a
    /// [`super::conductor_adapter::ConductorRingSink`] onto the feedback facade
    /// so conductor watchers receive signals during plan execution.
    /// `None` means conductor supervision is off (default in tests / smoke runs).
    pub conductor: Option<Arc<roko_conductor::Conductor>>,
    /// Shared ring buffer populated by [`super::conductor_adapter::ConductorRingSink`]
    /// and consumed by [`self.conductor`] during periodic supervision ticks
    /// (E08-T04). Must be `Some` when `conductor` is `Some`.
    pub conductor_ring: Option<super::conductor_adapter::ConductorRing>,
    /// GitHub operations for the runner's GitHub workflow. Normal runs get
    /// the live adapter when `[github]` turns that workflow on (`auto_pr`,
    /// with the repository named and `GITHUB_TOKEN` set), and `None`
    /// otherwise. Tests inject a mock here.
    pub github_ops: Option<Arc<dyn GitHubOps>>,
    /// Structured JSONL logger for plan execution events.
    /// When set, every `RunnerEvent` is serialized and flushed to the file.
    pub structured_log: super::structured_log::StructuredLogger,
    /// When true, capture event-driven screenshots during execution.
    /// Screenshots are saved to `.roko/screenshots/run-<timestamp>/`.
    pub screenshots: bool,
    /// Maximum seconds between periodic all-tab captures.
    pub screenshot_interval_secs: u64,
    /// Exact output directory override for this run. Relative paths are
    /// resolved against [`Self::workdir`].
    pub screenshot_dir: Option<PathBuf>,
}

impl RunConfig {
    /// Load the default Daimon state for a workdir.
    #[must_use]
    pub fn daimon_state_for_workdir(
        workdir: impl AsRef<Path>,
    ) -> Arc<Mutex<roko_daimon::DaimonState>> {
        Arc::new(Mutex::new(roko_daimon::DaimonState::load_or_new(
            crate::config_helpers::daimon_state_path(workdir.as_ref()),
        )))
    }

    /// Load Daimon state and apply the configured strategy-space definition.
    #[must_use]
    pub fn daimon_state_with_strategy(
        workdir: impl AsRef<Path>,
        strategy_space: roko_daimon::StrategySpaceDefinition,
    ) -> Arc<Mutex<roko_daimon::DaimonState>> {
        let mut state = roko_daimon::DaimonState::load_or_new(
            crate::config_helpers::daimon_state_path(workdir.as_ref()),
        );
        let _ = state.configure_strategy_space(strategy_space);
        Arc::new(Mutex::new(state))
    }

    /// Build a runner-v2 config from the effective project config.
    #[must_use]
    pub fn from_roko_config(workdir: PathBuf, plan_dir: PathBuf, roko_config: RokoConfig) -> Self {
        let model = if roko_config.agent.default_model.trim().is_empty() {
            MODEL_FOCUSED.to_string()
        } else {
            roko_config.agent.default_model.clone()
        };

        let layout = RokoLayout::for_project(&workdir);
        let router_path = layout.cascade_router_path();
        // Use the API-level slugs (profile.slug, e.g. "gpt-oss-120b") rather
        // than config key names (e.g. "cerebras-gptoss") so that observations
        // recorded after dispatch — which carry the real API slug — are matched
        // correctly against the router's arm list. Config keys are stable for
        // cascade arm identity, but the observation path uses dispatch slugs.
        let mut model_slugs = roko_config.model_slugs_for_cascade();
        if model_slugs.is_empty() {
            model_slugs.push(model.clone());
        }
        model_slugs.sort();
        model_slugs.dedup();

        // The snapshot first takes what the learning WAL journaled for it:
        // the routing outcomes of a run that died before it saved them
        // (bug-dfb28f).
        let cascade_router = Arc::new(roko_learn::model_call_feedback::load_recovered_router(
            &router_path,
            model_slugs,
        ));
        let registry_base =
            super::extension_registry::registry_base_url(roko_config.relay.url.as_deref());
        let registry_failures = super::extension_registry::fetch_missing_registry_extensions(
            &workdir,
            &roko_config.agent.extensions,
            registry_base.as_deref(),
        )
        .into_iter()
        .map(
            |(extension, message)| super::extension_loader::ExtensionStartupFailure {
                extension,
                stage: "registry_fetch",
                message,
            },
        )
        .collect();
        let mut ext_chain = roko_core::extension::ExtensionChain::new();
        let ext_names = &roko_config.agent.extensions;
        let ext_report = super::extension_loader::load_extensions_for_startup(
            &workdir,
            ext_names,
            &[],
            &mut ext_chain,
            registry_failures,
        );
        let ext_count = ext_report.loaded;
        for failure in &ext_report.required_failures {
            tracing::error!(error = %failure, "required extension startup failure recorded");
        }
        if ext_count > 0 {
            tracing::info!(count = ext_count, "loaded plugin extensions into chain");
        }
        let extension_chain = Arc::new(tokio::sync::Mutex::new(ext_chain));
        let connector_registry =
            Arc::new(std::sync::Mutex::new(roko_core::ConnectorRegistry::new()));
        let max_concurrent_tasks = roko_config
            .runner
            .max_concurrent_tasks
            .unwrap_or(DEFAULT_RUNNER_MAX_CONCURRENT_TASKS)
            .max(1);
        let timeout_secs = roko_config.timeouts.agent_dispatch().as_secs().max(1);
        let plan_timeout_secs = effective_plan_timeout_secs(&roko_config);
        let daimon_state = Self::daimon_state_for_workdir(&workdir);
        let safety_layer = SafetyLayer::from_config(&roko_config);
        // The Graph plan runner files its failed tasks' issues through this
        // adapter (gap-cd51b7).
        let github_ops = live_github_ops(&roko_config.github);

        // Build the conductor from the project's [conductor.watchers.*] config so
        // that watcher thresholds are live at runtime (not dead config). A shared
        // ConductorRing is created here and later passed into the ConductorRingSink
        // registered on the feedback facade inside event_loop::run. `[conductor]
        // supervise = false` builds neither (1210); the stall watchdog needs
        // neither.
        let (conductor, conductor_ring) = if roko_config.conductor.supervise {
            let conductor = roko_conductor::Conductor::from_config(&roko_config.conductor);
            (
                Some(Arc::new(conductor)),
                Some(super::conductor_adapter::ConductorRing::new()),
            )
        } else {
            (None, None)
        };

        // Construct a MetricRegistry so standard metrics (gate verdicts, agent
        // duration, LLM tokens, etc.) are tracked even when not running under
        // `roko serve`. The registry is flushed to disk at run completion by
        // the event loop via FsObservabilitySinks.
        let metrics = Arc::new(roko_core::obs::metrics::MetricRegistry::new());
        roko_core::obs::metrics::register_standard_metrics(&metrics);

        Self {
            layout,
            workdir,
            plan_dir,
            model,
            cli_model_override: None,
            timeout_secs,
            plan_timeout_secs,
            max_retries: DEFAULT_RUNNER_CONFIG_MAX_RETRIES,
            dispatch_max_retries: roko_config.runner.dispatch_max_retries,
            max_concurrent_tasks,
            gate_concurrency: max_concurrent_tasks,
            approval: false,
            dangerously_skip_permissions: roko_config.runner.dangerously_skip_permissions,
            force_resume: false,
            force_disk_check: false,
            mcp_config: None,
            resume_session: None,
            max_gate_rung: if roko_config.gates.skip_tests {
                u32::from(roko_config.gates.clippy_enabled)
            } else {
                2
            },
            claude_program: roko_config
                .agent
                .command
                .clone()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("claude")),
            max_plan_usd: f64::from(roko_config.budget.max_plan_usd),
            max_turn_usd: f64::from(roko_config.budget.max_turn_usd),
            max_task_retry_usd: f64::from(roko_config.budget.max_task_retry_usd),
            max_daily_usd: f64::from(roko_config.budget.max_daily_usd),
            budget_override: false,
            budget_ceiling_override: None,
            no_budget: false,
            clippy_enabled: roko_config.gates.clippy_enabled,
            skip_tests: roko_config.gates.skip_tests,
            roko_config: Some(Arc::new(roko_config)),
            extension_chain: Some(extension_chain),
            cascade_router: Some(cascade_router),
            daimon_state: Some(daimon_state),
            connector_registry: Some(connector_registry),
            output_sink: Arc::new(super::output_sink::NoopSink),
            batch_size: None,
            warm_cache: true,
            // The runner constructs feedback / projection facades at run
            // start (`event_loop::run`) so they share their lifetime
            // with the run id. `None` here is the safe default for
            // callers that build a `RunConfig` directly without going
            // through the full runner setup (tests, integration shims).
            feedback_facade: None,
            projection: None,
            http_event_sink: None,
            metrics: Some(metrics),
            safety_layer,
            obs_sinks: None,
            conductor,
            conductor_ring,
            github_ops,
            structured_log: super::structured_log::StructuredLogger::noop(),
            screenshots: false,
            screenshot_interval_secs: 60,
            screenshot_dir: None,
        }
    }
}

/// The live GitHub adapter when `[github]` turns the runner's GitHub workflow
/// on (`auto_pr`), else `None`. A workflow that cannot start, because the
/// section names no repository or `GITHUB_TOKEN` is unset, is logged. The
/// adapter's blocking HTTP client must not be built on an async runtime's
/// thread (reqwest panics there in debug builds), so it is built on a thread
/// of its own.
fn live_github_ops(config: &roko_core::config::GitHubConfig) -> Option<Arc<dyn GitHubOps>> {
    if !config.auto_pr {
        return None;
    }
    let built = std::thread::scope(|scope| {
        scope
            .spawn(|| crate::github_ops_impl::LiveGitHubOps::from_config(config))
            .join()
    });
    match built {
        Ok(Ok(ops)) => Some(Arc::new(ops)),
        Ok(Err(reason)) => {
            tracing::warn!(%reason, "[github] auto_pr is on, but GitHub automation is off");
            None
        }
        Err(_) => {
            tracing::warn!("[github] auto_pr is on, but building the GitHub client panicked");
            None
        }
    }
}

impl Default for RunConfig {
    fn default() -> Self {
        let timeouts = TimeoutConfig::default();
        Self {
            layout: RokoLayout::for_project("."),
            workdir: PathBuf::from("."),
            plan_dir: PathBuf::from("plans"),
            model: MODEL_FOCUSED.to_string(),
            cli_model_override: None,
            timeout_secs: timeouts.agent_dispatch().as_secs(),
            plan_timeout_secs: timeouts.plan_total().as_secs(),
            max_retries: DEFAULT_MAX_AUTO_FIX_ITERATIONS,
            dispatch_max_retries: roko_core::defaults::DEFAULT_RATE_LIMIT_RETRY_ATTEMPTS,
            max_concurrent_tasks: DEFAULT_RUNNER_MAX_CONCURRENT_TASKS,
            gate_concurrency: DEFAULT_RUNNER_GATE_CONCURRENCY,
            approval: false,
            dangerously_skip_permissions: false,
            force_resume: false,
            force_disk_check: false,
            mcp_config: None,
            resume_session: None,
            max_gate_rung: 2,
            claude_program: PathBuf::from("claude"),
            max_plan_usd: 0.0,
            max_turn_usd: 0.0,
            max_task_retry_usd: 0.0,
            max_daily_usd: 0.0,
            budget_override: false,
            budget_ceiling_override: None,
            no_budget: false,
            clippy_enabled: true,
            skip_tests: false,
            roko_config: None,
            extension_chain: None,
            cascade_router: None,
            daimon_state: None,
            connector_registry: None,
            feedback_facade: None,
            projection: None,
            http_event_sink: None,
            output_sink: Arc::new(super::output_sink::NoopSink),
            batch_size: None,
            warm_cache: true,
            metrics: None,
            safety_layer: SafetyLayer::with_defaults(),
            obs_sinks: None,
            conductor: None,
            conductor_ring: None,
            github_ops: None,
            structured_log: super::structured_log::StructuredLogger::noop(),
            screenshots: false,
            screenshot_interval_secs: 60,
            screenshot_dir: None,
        }
    }
}

impl std::fmt::Debug for RunConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunConfig")
            .field("layout", &self.layout)
            .field("workdir", &self.workdir)
            .field("plan_dir", &self.plan_dir)
            .field("model", &self.model)
            .field(
                "cli_model_override",
                &self.cli_model_override.as_ref().map(|_| ".."),
            )
            .field("timeout_secs", &self.timeout_secs)
            .field("plan_timeout_secs", &self.plan_timeout_secs)
            .field("max_retries", &self.max_retries)
            .field("dispatch_max_retries", &self.dispatch_max_retries)
            .field("max_concurrent_tasks", &self.max_concurrent_tasks)
            .field("max_gate_rung", &self.max_gate_rung)
            .field("max_plan_usd", &self.max_plan_usd)
            .field("max_turn_usd", &self.max_turn_usd)
            .field("max_task_retry_usd", &self.max_task_retry_usd)
            .field("budget_override", &self.budget_override)
            .field("budget_ceiling_override", &self.budget_ceiling_override)
            .field("no_budget", &self.no_budget)
            .field("force_resume", &self.force_resume)
            .field("force_disk_check", &self.force_disk_check)
            .field("github_ops", &self.github_ops.as_ref().map(|_| ".."))
            .field(
                "extension_chain",
                &self.extension_chain.as_ref().map(|_| ".."),
            )
            .field(
                "cascade_router",
                &self.cascade_router.as_ref().map(|_| ".."),
            )
            .field("daimon_state", &self.daimon_state.as_ref().map(|_| ".."))
            .field(
                "connector_registry",
                &self.connector_registry.as_ref().map(|_| ".."),
            )
            .field(
                "http_event_sink",
                &self.http_event_sink.as_ref().map(|_| ".."),
            )
            .field("output_sink", &self.output_sink)
            .field("warm_cache", &self.warm_cache)
            .field("screenshots", &self.screenshots)
            .field("screenshot_interval_secs", &self.screenshot_interval_secs)
            .field("screenshot_dir", &self.screenshot_dir)
            .field("conductor", &self.conductor.as_ref().map(|_| ".."))
            .field(
                "conductor_ring",
                &self.conductor_ring.as_ref().map(|r| r.capacity()),
            )
            .finish()
    }
}

// ── Report types (moved from event_loop.rs during Runner-v2 deletion) ────

/// Per-run report produced by plan execution.
///
/// Previously returned by the Runner-v2 `run()` entry point. Retained so
/// callers that depended on the report type can still compile. The Graph
/// engine uses its own output types; these are kept for backward compatibility
/// with `serve_runtime.rs` and other consumers.
#[derive(Debug, Clone)]
pub struct RunReport {
    pub plans: Vec<PlanReport>,
    pub total_tasks: usize,
    pub tasks_completed: usize,
    pub tasks_failed: usize,
    pub tasks_blocked: usize,
    pub tasks_skipped: usize,
    pub tasks_active: usize,
    pub tasks_pending: usize,
    pub tasks_cancelled: usize,
    pub tasks_orphaned: usize,
    pub tasks_nonterminal: usize,
    pub total_cost_usd: f64,
    pub total_tokens_in: u64,
    pub total_tokens_out: u64,
    pub total_agent_calls: usize,
    pub duration: Duration,
    /// Per-task failure reasons keyed by "plan_id:task_id".
    pub failure_reasons: std::collections::HashMap<String, String>,
    /// Per-task cost breakdown.
    pub task_costs: Vec<TaskCostReport>,
    pub tasks: Vec<TaskRunSummary>,
    /// Whether the run was halted because cumulative cost exceeded the
    /// configured `max_plan_usd` budget ceiling.
    pub budget_exhausted: bool,
    /// Whether the run was halted because the daily cost ceiling
    /// (`max_daily_usd`) was exceeded.
    pub daily_budget_exhausted: bool,
}

/// Per-task cost report for the RunLedger.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TaskCostReport {
    pub plan_id: String,
    pub task_id: String,
    pub model: String,
    pub provider: String,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cost_usd: f64,
    pub budget_usd: f64,
    pub budget_exhausted: bool,
    pub agent_calls: u32,
    pub outcome: String,
}

/// A gate verdict recorded against a plan.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateResult {
    /// Which gate ran (e.g. `"compile"`, `"test"`, `"clippy"`).
    pub gate_name: String,
    /// The rung index within the gate ladder.
    pub rung: u32,
    /// Whether the gate passed.
    pub passed: bool,
    /// Human-readable summary of the result.
    pub summary: String,
    /// Wall-clock milliseconds.
    pub duration_ms: u64,
    /// Structured test counts when this result came from a test gate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_count: Option<roko_core::TestCount>,
}

/// Per-plan report.
#[derive(Debug, Clone)]
pub struct PlanReport {
    pub plan_id: String,
    pub completed: bool,
    pub tasks_total: usize,
    pub tasks_completed: usize,
    pub tasks_failed: usize,
    pub tasks_blocked: usize,
    pub tasks_skipped: usize,
    pub tasks_cancelled: usize,
    pub tasks_orphaned: usize,
    pub tasks_nonterminal: usize,
    pub tasks: Vec<TaskRunSummary>,
    pub gate_results: Vec<GateResult>,
}

impl RunReport {
    pub fn all_succeeded(&self) -> bool {
        !self.budget_exhausted
            && !self.daily_budget_exhausted
            && self.tasks_failed == 0
            && self.tasks_blocked == 0
            && self.tasks_cancelled == 0
            && self.tasks_orphaned == 0
            && self.tasks_nonterminal == 0
            && self.plans.iter().all(|plan| plan.completed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduler_milestones_exclude_agent_and_timeout_chatter() {
        let attempt = TaskAttemptRef::new("plan", "task", 1);
        assert!(RunnerEvent::plan_started("run", "plan").is_scheduler_milestone());
        assert!(RunnerEvent::gate_dispatch_started(
            "run",
            attempt.clone(),
            GateCompletionKind::Gate,
            1,
        )
        .is_scheduler_milestone());
        assert!(
            !RunnerEvent::agent_dispatch_started(
                "run",
                attempt.clone(),
                "agent",
                "implementer",
                "model",
            )
            .is_scheduler_milestone()
        );
        assert!(
            !RunnerEvent::timeout_recorded(
                "run",
                TimeoutEvent {
                    kind: TimeoutKind::SchedulerNoProgress,
                    attempt: None,
                    effect: None,
                    owner_effect: None,
                    limit_ms: 1,
                    monotonic_elapsed_ms: 1,
                    observed_at_ms: 1,
                },
            )
            .is_scheduler_milestone()
        );
    }

    #[test]
    fn agent_event_type_is_normalized() {
        let event = AgentEvent::Started {
            agent_id: "plan/task".to_string(),
            provider: "codex-cli".to_string(),
            model: "gpt-5".to_string(),
            pid: Some(42),
        };

        assert_eq!(event.event_type(), "agent.started");
    }

    #[test]
    fn stderr_severity_classifies_warning() {
        assert_eq!(
            StderrSeverity::from_message("warning: deprecated flag --foo"),
            StderrSeverity::Warning
        );
    }

    #[test]
    fn stderr_severity_classifies_error() {
        assert_eq!(
            StderrSeverity::from_message("thread 'main' panicked at 'bad'"),
            StderrSeverity::Error
        );
        assert_eq!(
            StderrSeverity::from_message("error: bad happened"),
            StderrSeverity::Error
        );
        assert_eq!(
            StderrSeverity::from_message("plain stderr line"),
            StderrSeverity::Error,
            "unannotated stderr should default to Error"
        );
    }

    #[test]
    fn stderr_severity_classifies_infra() {
        assert_eq!(
            StderrSeverity::from_message("INFO ready to dispatch"),
            StderrSeverity::Infra
        );
        assert_eq!(
            StderrSeverity::from_message(""),
            StderrSeverity::Infra,
            "empty stderr is infra"
        );
        // Info banner that *also* contains an error word is promoted to Error.
        assert_eq!(
            StderrSeverity::from_message("INFO error during retry"),
            StderrSeverity::Error
        );
    }

    #[test]
    fn event_category_runner_mapping() {
        let event = RunnerEvent::plan_started("run-1", "plan-a");
        assert_eq!(
            EventCategory::from_runner_event(&event),
            EventCategory::Plan
        );

        let event = RunnerEvent::resume_marker(
            "run-1",
            ResumeMarker {
                outcome: ResumeOutcome::Fresh,
                snapshot_path: String::new(),
                snapshot_plan_ids: Vec::new(),
                current_plan_ids: Vec::new(),
                message: None,
            },
        );
        assert_eq!(
            EventCategory::from_runner_event(&event),
            EventCategory::Resume
        );
    }

    #[test]
    fn event_category_agent_mapping() {
        let token = AgentEvent::TokenUsage {
            input_tokens: 1,
            output_tokens: 1,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
        };
        assert_eq!(
            EventCategory::from_agent_event(&token),
            EventCategory::Token
        );

        let tool = AgentEvent::ToolCall {
            id: "1".into(),
            name: "Read".into(),
        };
        assert_eq!(
            EventCategory::from_agent_event(&tool),
            EventCategory::AgentTool
        );
    }

    #[test]
    fn event_category_string_coercion() {
        let (cat, coerced) = EventCategory::from_event_type("agent.message_delta");
        assert_eq!(cat, EventCategory::AgentMessage);
        assert!(!coerced);

        let (cat, coerced) = EventCategory::from_event_type("custom.weird.thing");
        assert_eq!(cat, EventCategory::Other);
        assert!(coerced);
    }

    #[test]
    fn failure_kind_classifies_retry_policy() {
        let resource = RunnerFailureKind::from_output("fatal: out of memory");
        assert_eq!(resource, RunnerFailureKind::Resource);
        assert!(!resource.is_retryable());

        let transient = RunnerFailureKind::from_output("test timed out intermittently");
        assert_eq!(transient, RunnerFailureKind::Transient);
        assert!(transient.is_retryable());
        assert_eq!(transient.retry_cooldown_secs(), 2);

        let permanent = RunnerFailureKind::from_output("error[E0308]: mismatched types");
        assert_eq!(permanent, RunnerFailureKind::Permanent);
        assert!(!permanent.is_retryable());
    }

    #[test]
    fn run_config_uses_timeout_config_from_roko_toml() {
        let roko_config = RokoConfig::from_toml(
            r#"
            [timeouts]
            agent_dispatch_secs = 30
            plan_total_secs = 77
            "#,
        )
        .expect("parse roko.toml");

        let config = RunConfig::from_roko_config(
            PathBuf::from("/tmp/work"),
            PathBuf::from("/tmp/plan"),
            roko_config,
        );

        assert_eq!(config.timeout_secs, 30);
        assert_eq!(config.plan_timeout_secs, 77);
    }

    /// 1210: a plan run's conductor supervises by default (Will, 2026-10-02);
    /// `[conductor] supervise = false` builds neither it nor its ring.
    #[test]
    fn run_config_builds_a_conductor_unless_supervise_is_off() {
        let supervised = RunConfig::from_roko_config(
            PathBuf::from("/tmp/work"),
            PathBuf::from("/tmp/plan"),
            RokoConfig::default(),
        );
        assert!(supervised.conductor.is_some());
        assert!(supervised.conductor_ring.is_some());

        let roko_config =
            RokoConfig::from_toml("[conductor]\nsupervise = false\n").expect("parse roko.toml");
        let unsupervised = RunConfig::from_roko_config(
            PathBuf::from("/tmp/work"),
            PathBuf::from("/tmp/plan"),
            roko_config,
        );
        assert!(unsupervised.conductor.is_none());
        assert!(unsupervised.conductor_ring.is_none());
    }

    /// gap-cd51b7: a run gets the live GitHub adapter only when `[github]`
    /// turns `auto_pr` on, names its repository, and `GITHUB_TOKEN` is set.
    #[test]
    fn run_config_without_github_auto_pr_has_no_github_ops() {
        let config = RunConfig::from_roko_config(
            PathBuf::from("/tmp/work"),
            PathBuf::from("/tmp/plan"),
            RokoConfig::default(),
        );
        assert!(config.github_ops.is_none());

        let repository = roko_core::config::GitHubConfig {
            owner: Some("octo".to_string()),
            repo: Some("roko".to_string()),
            ..roko_core::config::GitHubConfig::default()
        };
        assert!(live_github_ops(&repository).is_none(), "auto_pr is off");
        let no_repo = roko_core::config::GitHubConfig {
            repo: None,
            auto_pr: true,
            ..repository
        };
        assert!(live_github_ops(&no_repo).is_none(), "no repository");
    }

    #[test]
    fn run_config_honors_legacy_runner_plan_timeout_when_timeouts_default() {
        let roko_config = RokoConfig::from_toml(
            r#"
            [runner]
            plan_timeout_secs = 14400
            "#,
        )
        .expect("parse roko.toml");

        let config = RunConfig::from_roko_config(
            PathBuf::from("/tmp/work"),
            PathBuf::from("/tmp/plan"),
            roko_config,
        );

        assert_eq!(config.plan_timeout_secs, 14_400);
    }

    #[test]
    fn run_config_from_roko_toml_all_timeout_fields() {
        let roko_config = RokoConfig::from_toml(
            r#"
            [timeouts]
            agent_dispatch_secs = 45
            plan_total_secs = 120
            gate_compile_secs = 200
            gate_clippy_secs = 100
            gate_test_secs = 400
            llm_call_secs = 60
            http_request_secs = 15
            health_check_secs = 2
            "#,
        )
        .expect("parse roko.toml with all timeout fields");

        let config = RunConfig::from_roko_config(
            PathBuf::from("/tmp/work"),
            PathBuf::from("/tmp/plan"),
            roko_config,
        );

        // Compatibility scalars derive from TimeoutConfig.
        assert_eq!(config.timeout_secs, 45);
        assert_eq!(config.plan_timeout_secs, 120);

        // The roko_config is threaded through so event_loop helpers can read it.
        let cfg = config
            .roko_config
            .as_ref()
            .expect("roko_config should be set");
        assert_eq!(cfg.timeouts.agent_dispatch_secs, 45);
        assert_eq!(cfg.timeouts.plan_total_secs, 120);
        assert_eq!(cfg.timeouts.gate_compile_secs, 200);
        assert_eq!(cfg.timeouts.gate_clippy_secs, 100);
        assert_eq!(cfg.timeouts.gate_test_secs, 400);
        assert_eq!(cfg.timeouts.llm_call_secs, 60);
        assert_eq!(cfg.timeouts.http_request_secs, 15);
        assert_eq!(cfg.timeouts.health_check_secs, 2);
    }

    // ─── #60: RunConfig.safety_layer non-optionality regression ─────

    #[test]
    fn run_config_default_has_active_safety_layer() {
        let config = RunConfig::default();
        // Compile-time proof: safety_layer is SafetyLayer, not Option<SafetyLayer>.
        let _safety: &SafetyLayer = &config.safety_layer;
        // The default layer should have Restrict sandbox level (not permissive).
        assert_eq!(
            config.safety_layer.sandbox_level,
            roko_agent::safety::SandboxLevel::Restrict,
            "default RunConfig must have a restrictive sandbox level"
        );
    }
}
