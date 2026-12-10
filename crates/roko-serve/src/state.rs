//! Shared application state for the HTTP server.
//!
//! [`AppState`] is wrapped in `Arc` and injected into every axum handler via
//! the [`axum::extract::State`] extractor. It holds the working directory,
//! layout, configuration, runtime services, and tracking maps for active
//! runs, plans, and operations.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(feature = "relay")]
use anyhow::Context as _;
use arc_swap::ArcSwap;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, OnceCell, RwLock};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::service_factory::{ServiceConfig, ServiceFactory};
use crate::showcase::after;
use roko_agent::ModelCallService;
use roko_core::config::schema::RokoConfig;
use roko_core::config::serve::LiveAgentOutput;
use roko_core::obs::LogScrubber;
use roko_core::trigger::TriggerBinding;
use roko_core::{
    EpisodeOutcomeFeed, EpisodeOutcomeFeedConfig, FeedAccess, FeedBusBridge, FeedInfo, FeedKind,
    FileWatchFeed, LensScope, ObservableEvent, ProviderHealthFeed, ProviderHealthSample,
    RuntimeRegistry, Signal, SignalStatus, Store,
};
use roko_daimon::{DaimonState, StrategySpaceDefinition};
use roko_learn::cascade_router::CascadeRouter;
use roko_learn::latency::LatencyRegistry;
use roko_learn::model_call_feedback::{ModelCallJournal, load_recovered_router};
use roko_learn::provider_health::{ProviderHealthRegistry, ProviderHealthTracker};
use roko_runtime::cancel::CancelToken;
use roko_runtime::process::{ProcessId, ProcessSupervisor};

use crate::deploy::{DeployBackend, Deployment};
use crate::dispatch::SubscriptionRegistry;
use crate::event_bus::EventBus;
use crate::runtime::CliRuntime;
use crate::runtime::RunResult;
#[cfg(feature = "chain")]
use roko_chain::ChainClient;
#[cfg(feature = "alloy-backend")]
use roko_chain::alloy_impl::{AlloyChainClient, AlloyChainWallet};
use roko_core::obs::metrics::MetricRegistry;
use roko_fs::FileSubstrate;
use roko_fs::layout::RokoLayout;

use crate::events::ServerEvent;
use crate::templates::TemplateRegistry;

fn affect_state_path(layout_root: &Path) -> PathBuf {
    layout_root.join("daimon").join("affect.json")
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Re-export the shared endpoint type from roko-core.
pub use roko_core::AgentEndpoints;

/// Agent discovery entry used by the serve-side aggregator.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiscoveredAgent {
    /// Stable agent identifier.
    pub agent_id: String,
    /// Optional process label from the supervisor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Optional local process id when the agent is supervised here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_id: Option<u64>,
    /// Optional owner identity.
    #[serde(default)]
    pub owner: String,
    /// Registration timestamp.
    #[serde(default)]
    pub registered_at: u64,
    /// Last refresh timestamp.
    #[serde(default)]
    pub last_seen_at: u64,
    /// Known endpoint set.
    #[serde(default)]
    pub endpoints: AgentEndpoints,
    /// Optional ERC-8004 card URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_uri: Option<String>,
    /// Advertised capabilities.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Domain tags.
    #[serde(default)]
    pub domain_tags: Vec<String>,
    /// Agent tier (e.g. "Unverified", "Verified", "Trusted", "Expert", "Pioneer").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    /// Model override used by this agent, when it differs from the global default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Agent reputation score (0–100).
    #[serde(default)]
    pub reputation: u32,
    /// Skill tags for matchmaking.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    /// Number of previously completed jobs.
    #[serde(default)]
    pub past_jobs_completed: u32,
    /// Maximum concurrent jobs this agent accepts.
    #[serde(default)]
    pub max_concurrent_jobs: u32,
    /// Token hash used by the agent server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_hash: Option<String>,
    /// Token expiry timestamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_expires_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Coarse liveness label.
    #[serde(default = "default_agent_status")]
    pub status: String,
    /// Ephemeral plaintext token retained only for active proxy fan-out.
    #[serde(skip)]
    pub proxy_token: Option<String>,
}

fn default_agent_status() -> String {
    "discovered".to_string()
}

/// Upsert payload for the discovery registry.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentRegistrationRecord {
    /// Stable agent identifier.
    pub agent_id: String,
    /// Optional process label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Optional local process id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_id: Option<u64>,
    /// Optional owner.
    #[serde(default)]
    pub owner: String,
    /// Endpoints advertised by the agent.
    #[serde(default)]
    pub endpoints: AgentEndpoints,
    /// Optional ERC-8004 card URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_uri: Option<String>,
    /// Capability list.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Domain tags.
    #[serde(default)]
    pub domain_tags: Vec<String>,
    /// Agent tier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    /// Optional per-agent model override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Agent reputation score.
    #[serde(default)]
    pub reputation: u32,
    /// Skill tags.
    #[serde(default)]
    pub skills: Vec<String>,
    /// Number of previously completed jobs.
    #[serde(default)]
    pub past_jobs_completed: u32,
    /// Maximum concurrent jobs.
    #[serde(default)]
    pub max_concurrent_jobs: u32,
}

/// Returned when a new token is issued or rotated.
#[derive(Debug, Clone, Serialize)]
pub struct IssuedAgentToken {
    /// Agent identifier.
    pub agent_id: String,
    /// Plaintext token returned once to the caller.
    pub token: String,
    /// Token expiry timestamp.
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

/// Public status payload for an agent token.
#[derive(Debug, Clone, Serialize)]
pub struct AgentTokenStatus {
    /// Agent identifier.
    pub agent_id: String,
    /// Whether a token exists.
    pub exists: bool,
    /// Token expiry timestamp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// Cached JSON payload stored for short-lived aggregator responses.
#[derive(Debug, Clone)]
pub struct CachedJsonValue {
    expires_at: Instant,
    value: serde_json::Value,
}

// ---------------------------------------------------------------------------
// Handle types for tracked async work
// ---------------------------------------------------------------------------

/// A tracked one-shot `roko run` invocation.
pub struct RunHandle {
    /// Unique identifier for this run.
    pub id: String,
    /// The prompt that was submitted.
    pub prompt: String,
    /// Current execution status.
    pub status: OperationStatus,
    /// Final result payload once the run has completed.
    pub result: Option<RunResult>,
    /// The run's verdict once it has completed: a gated run's own, or the
    /// one its result gives (G42).
    pub verdict: Option<RunState>,
    /// Stops a gated run (`run_cancel`, 9115); an answer has none.
    pub cancel: Option<CancelToken>,
    /// Background task driving the run.
    pub handle: JoinHandle<()>,
}

/// A tracked plan execution.
pub struct PlanHandle {
    /// Unique identifier for this plan run.
    pub id: String,
    /// Directory containing the plan files.
    pub plan_dir: PathBuf,
    /// The plan ids this run executes, in order.
    ///
    /// Single-plan executions contain exactly one entry (`[plan_id]`).
    /// Multi-plan executions (future) would list every member plan id so that
    /// `active_run_for` can resolve the entry from any member's id.
    pub members: Vec<String>,
    /// Current execution status: `running` until the run's task records how
    /// the run ended (G43).
    pub status: PlanRunStatus,
    /// Background task driving the plan runner.
    pub handle: JoinHandle<()>,
    /// Cancel token for pausing / stopping the execution.
    pub cancel: CancelToken,
    /// What the run may spend, in USD: the cap its request set (9116), which
    /// nothing else records, so a host can show spend against it
    /// (gap-acfe4b). `None` when the request set none.
    pub max_usd: Option<f64>,
    /// When the run started: roko accepted it and its task began
    /// (gap-c1726f). A host counts the run's time from it, as the run's own
    /// `run_completed.duration_ms` does.
    pub started_at: chrono::DateTime<chrono::Utc>,
}

impl PlanHandle {
    /// Whether the run is still going: its task has not ended and it has not
    /// recorded how the run ended.
    #[must_use]
    pub fn is_live(&self) -> bool {
        !self.handle.is_finished() && !self.status.state.is_terminal()
    }

    /// The state the run reports. A task that ended without recording how
    /// the run ended, because it panicked or was aborted, reports `failed`.
    #[must_use]
    pub fn state(&self) -> RunState {
        if self.handle.is_finished() && !self.status.state.is_terminal() {
            RunState::Failed
        } else {
            self.status.state
        }
    }
}

/// How a plan run stands. The run's task records the terminal state when the
/// run ends, so `GET /api/plans/{id}/status` still answers for a run that is
/// over (G43).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRunStatus {
    /// `running` until the run ends; then `succeeded`, `failed`,
    /// `unverified` or `cancelled`.
    pub state: RunState,
    /// Why a failed run failed.
    pub error: Option<String>,
    /// When the run ended.
    pub finished_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl PlanRunStatus {
    /// A run that is executing.
    #[must_use]
    pub const fn running() -> Self {
        Self {
            state: RunState::Running,
            error: None,
            finished_at: None,
        }
    }

    /// A run that ended now in `state`, with the error of a failed run.
    #[must_use]
    pub fn ended(state: RunState, error: Option<String>) -> Self {
        Self {
            state,
            error,
            finished_at: Some(chrono::Utc::now()),
        }
    }
}

/// A tracked generic operation (plan generation, research, etc.).
pub struct OperationHandle {
    /// Unique identifier for this operation.
    pub id: String,
    /// Operation kind (e.g. `"plan_generate:<slug>"`, `"research"`).
    pub kind: String,
    /// Current execution status.
    pub status: OperationStatus,
    /// Background task driving the operation.
    pub handle: JoinHandle<()>,
    /// When the operation started: a running one reports how long it has
    /// run (gap-11d870).
    pub started: Instant,
    /// What the operation is doing, for a producer that reports it as it
    /// moves on (plan generation, gap-11d870): its latest JSON object.
    pub progress: Option<tokio::sync::watch::Receiver<serde_json::Value>>,
    /// A plan write's own parts, which other operations don't have
    /// (bug-36ce72).
    pub write: Option<PlanWrite>,
}

/// What a plan write has beside its operation (bug-36ce72).
pub struct PlanWrite {
    /// The plan it writes.
    pub plan_id: String,
    /// What its row in the plan list calls it (gap-6774b5): the title it was
    /// given, else its request's first line.
    pub title: String,
    /// The most its planner calls may cost together, in USD; `None` sets no
    /// cap.
    pub max_usd: Option<f64>,
    /// Stops the write while its planner works. Once the plan is being
    /// saved, the write ends as it would have, so a plan is never half
    /// written.
    pub cancel: tokio_util::sync::CancellationToken,
}

/// Status of an async operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum OperationStatus {
    /// The operation is still executing.
    Running,
    /// The operation finished successfully.
    Completed {
        /// Optional result payload.
        result: Option<String>,
    },
    /// The operation failed.
    Failed {
        /// Error description.
        error: String,
    },
    /// The operation was stopped before it ended: a plan write that
    /// `run_cancel` or `POST /api/plans/{id}/cancel` stopped (bug-36ce72).
    Cancelled,
}

/// The state of a run, in the words every run route reports.
///
/// Those routes are `GET /api/run/{id}/status`, `GET /api/plans/{id}/status`
/// and `GET /api/runs/{run_id}/summary`. A run that has ended is `succeeded`,
/// `failed`, `unverified`, `cancelled` or `interrupted`, and only `succeeded`
/// is a success.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    /// Accepted, and waiting for the active run to end.
    Queued,
    /// Executing.
    Running,
    /// Ended, and the gates that checked its work passed it.
    Succeeded,
    /// Ended in an error, or a gate rejected its work.
    Failed,
    /// Ended, but no gate checked its work (G42), so it is not a success.
    Unverified,
    /// Cancelled before it ended.
    Cancelled,
    /// The roko process running it stopped before it ended, a machine restart
    /// or a crash; it is no longer running (bug-dceafd).
    Interrupted,
}

impl RunState {
    /// The state's word, as the run routes report it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Unverified => "unverified",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    /// Whether the run has ended.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        !matches!(self, Self::Queued | Self::Running)
    }

    /// The state of a run that has ended, from whether it was cancelled,
    /// whether it reported success, and the classes of the outcomes its
    /// tasks ended with. The plan-run handle and the run summary both use it,
    /// so the two never disagree: `cancelled` for a cancelled run, `failed`
    /// when a task failed, `unverified` when a task ended unverified and none
    /// failed, which is never a success (G42), and otherwise `succeeded` if
    /// the run reported success, else `failed`.
    #[must_use]
    pub fn of_ended_run(
        cancelled: bool,
        succeeded: bool,
        tasks: impl IntoIterator<Item = roko_core::dashboard_snapshot::TaskOutcomeClass>,
    ) -> Self {
        use roko_core::dashboard_snapshot::TaskOutcomeClass;

        if cancelled {
            return Self::Cancelled;
        }
        let mut unverified = false;
        for class in tasks {
            match class {
                TaskOutcomeClass::Failed => return Self::Failed,
                TaskOutcomeClass::Unverified => unverified = true,
                _ => {}
            }
        }
        if unverified {
            Self::Unverified
        } else if succeeded {
            Self::Succeeded
        } else {
            Self::Failed
        }
    }
}

/// How long the handle of a plan run that ended stays in
/// `AppState::active_plans`, answering `GET /api/plans/{id}/status`, before
/// the handle GC drops it (G43).
pub const FINISHED_PLAN_RUN_RETENTION_SECS: i64 = 60 * 60;

/// How many plan runs may wait behind the live one. A run past this is
/// refused with 409.
pub const PLAN_RUN_QUEUE_CAPACITY: usize = 8;

/// What starts a plan run: `POST /api/plans/{id}/execute` and `POST
/// /api/plans/execute` start one at once, or queue it behind the live run
/// (decision 9105).
#[derive(Debug, Clone)]
pub struct PlanRunSpec {
    /// The id the route's 202 returned; the run takes it.
    pub run_id: String,
    /// The run's key in `active_plans`: the plan id of a single-plan run, the
    /// run id of a plan-set run.
    pub key: String,
    /// The plan ids the run executes, in order.
    pub members: Vec<String>,
    /// The plan directory, or the plan-set directory, the run executes.
    pub plan_dir: PathBuf,
    /// Resume from the last checkpoint instead of starting fresh.
    pub resume: bool,
    /// A plan-set run's own options; `None` for a single-plan run.
    pub plan_set: Option<PlanSetSpec>,
    /// Where the run's request came from (9116).
    pub origin: crate::runtime::RunOrigin,
    /// The run's budget ceiling in USD, when its caller set one (9116).
    pub max_usd: Option<f64>,
}

/// The options of a plan-set run.
#[derive(Debug, Clone)]
pub struct PlanSetSpec {
    /// Run only these plan ids; `None` runs every plan under the target.
    pub only_plans: Option<Vec<String>>,
    /// How many independent plans may run at once.
    pub max_parallel_plans: usize,
}

/// A plan run waiting for the live run to end. Queued runs start one at a
/// time, oldest first (decision 9105).
#[derive(Debug, Clone)]
pub struct QueuedPlanRun {
    /// What starts the run.
    pub spec: PlanRunSpec,
    /// When it was queued.
    pub queued_at: chrono::DateTime<chrono::Utc>,
}

/// A gated prompt run waiting for the live run to end (gap-9a8d66).
///
/// Prompt runs and plan runs share the workspace's one plan executor (9113)
/// and one queue order: the oldest waiting run of either kind starts next
/// (decision 9105).
#[derive(Debug, Clone)]
pub struct QueuedPromptRun {
    /// The id the run was given when it was queued; it runs under it.
    pub run_id: String,
    /// What the run is asked to do.
    pub prompt: String,
    /// The directory it runs in, when not the server's workspace.
    pub workdir: Option<PathBuf>,
    /// How it runs.
    pub options: crate::runtime::PromptPlanOptions,
    /// When it was queued.
    pub queued_at: chrono::DateTime<chrono::Utc>,
}

/// The oldest waiting run, taken off its queue by [`AppState::pop_queued_run`].
#[derive(Debug)]
pub enum QueuedRun {
    /// A plan run.
    Plan(QueuedPlanRun),
    /// A gated prompt run.
    Prompt(QueuedPromptRun),
}

/// A recorded template run outcome used by the metrics summary endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateRunRecord {
    /// When the run completed.
    pub timestamp: chrono::DateTime<chrono::Utc>,
    /// What triggered the run (e.g. `template_deploy`, `worker_callback`).
    #[serde(default)]
    pub trigger_kind: String,
    /// Whether the run succeeded.
    pub success: bool,
}

// ---------------------------------------------------------------------------
// Gateway token & cost counters (B1)
// ---------------------------------------------------------------------------

/// Atomic per-model token and cost counters accumulated across inference
/// requests and surfaced by the `GET /api/gateway/stats` endpoint.
pub struct GatewayModelCounters {
    /// Estimated input tokens dispatched to this model.
    pub tokens_in: AtomicU64,
    /// Estimated output tokens received from this model.
    pub tokens_out: AtomicU64,
    /// Cost in USD * 1e9 (nano-dollars) for atomic accumulation.
    pub cost_nano_usd: AtomicU64,
}

impl GatewayModelCounters {
    /// Create a fresh zeroed counter set.
    #[must_use]
    pub fn new() -> Self {
        Self {
            tokens_in: AtomicU64::new(0),
            tokens_out: AtomicU64::new(0),
            cost_nano_usd: AtomicU64::new(0),
        }
    }

    /// Record one completion's token + cost figures.
    pub fn record(&self, input_tokens: u64, output_tokens: u64, cost_usd: f64) {
        self.tokens_in.fetch_add(input_tokens, Ordering::Relaxed);
        self.tokens_out.fetch_add(output_tokens, Ordering::Relaxed);
        let nano = (cost_usd * 1_000_000_000.0) as u64;
        self.cost_nano_usd.fetch_add(nano, Ordering::Relaxed);
    }

    /// Read the current accumulated cost as USD.
    #[must_use]
    pub fn cost_usd(&self) -> f64 {
        self.cost_nano_usd.load(Ordering::Relaxed) as f64 / 1_000_000_000.0
    }
}

impl Default for GatewayModelCounters {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Batch progress tracker (B3)
// ---------------------------------------------------------------------------

/// Shared progress state for a running inference batch, allowing the status
/// endpoint to report incremental completion counts.
pub struct BatchProgress {
    /// Number of items that have finished processing (success or failure).
    pub completed: Arc<std::sync::atomic::AtomicUsize>,
    /// Total number of items in the batch.
    pub total: usize,
}

/// A feed agent entry in the catalog.
#[derive(Debug, Clone, Serialize)]
pub struct FeedCatalogAgent {
    pub agent_id: String,
    pub name: String,
    pub capabilities: Vec<String>,
    pub feed_count: usize,
    pub online: bool,
}

/// A feed descriptor entry in the catalog.
#[derive(Debug, Clone, Serialize)]
pub struct FeedCatalogEntry {
    pub feed_id: String,
    pub topic: String,
    pub name: String,
    pub description: String,
    pub kind: String,
    pub rate: String,
    pub agent_id: String,
}

/// Aggregated catalog of active feed agents and their feeds.
///
/// Updated by [`crate::feed_agents::spawn_all`] when agents come online,
/// and periodically by the agent-monitor feed agent.
#[derive(Debug, Clone, Default)]
pub struct FeedAgentCatalog {
    /// Connected feed agents.
    pub agents: Vec<FeedCatalogAgent>,
    /// Registered feed descriptors from all agents.
    pub feeds: Vec<FeedCatalogEntry>,
    /// Estimated aggregate messages per second.
    pub messages_per_sec: f64,
}

// ---------------------------------------------------------------------------
// LocalAccess
// ---------------------------------------------------------------------------

/// What a new browser session may do, and how long it lives (S11 §4.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionGrant {
    /// The scope the session authenticates with.
    pub scope: String,
    /// Absolute lifetime in seconds; `None` lives as long as the server.
    pub ttl_secs: Option<u64>,
    /// Idle lifetime in seconds, slid by each use; `None` never idles out.
    pub idle_ttl_secs: Option<u64>,
    /// The passphrase generation that minted the session; `None` for a credential exchange.
    pub generation: Option<String>,
    /// Most live sessions of this scope; the oldest go first.
    pub max_sessions: Option<usize>,
}

impl SessionGrant {
    /// An `admin` session for as long as the server runs: the launch token's exchange.
    #[must_use]
    pub fn admin() -> Self {
        Self::exchange("admin")
    }

    /// A credential exchange (`POST /api/auth/session`): the credential's own `scope`, for as
    /// long as the server runs. A scoped key yields a session of that scope, never `admin`
    /// (bug-856656).
    #[must_use]
    pub fn exchange(scope: &str) -> Self {
        Self {
            scope: scope.to_string(),
            ttl_secs: None,
            idle_ttl_secs: None,
            generation: None,
            max_sessions: None,
        }
    }

    /// A passphrase login (S11 §4.3): `showcase`, under the passphrase `generation`.
    ///
    /// Its lifetimes and the session cap come from `[showcase.session]`.
    #[must_use]
    pub fn showcase(
        session: &roko_core::config::showcase::ShowcaseSessionConfig,
        generation: Option<String>,
    ) -> Self {
        Self {
            scope: crate::showcase::SHOWCASE_SCOPE.to_string(),
            ttl_secs: Some(session.ttl_secs),
            idle_ttl_secs: Some(session.idle_ttl_secs),
            generation,
            max_sessions: Some(session.max_sessions as usize),
        }
    }
}

/// One live browser session. The map that holds it is keyed by the hash of its id.
#[derive(Debug, Clone)]
struct SessionRecord {
    scope: String,
    created_at: chrono::DateTime<chrono::Utc>,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
    idle_ttl_secs: Option<u64>,
    idle_expires_at: Option<chrono::DateTime<chrono::Utc>>,
    generation: Option<String>,
}

impl SessionRecord {
    /// Whether neither lifetime has run out at `now`.
    fn live_at(&self, now: chrono::DateTime<chrono::Utc>) -> bool {
        self.expires_at.is_none_or(|at| now < at) && self.idle_expires_at.is_none_or(|at| now < at)
    }
}

/// What a session cookie names, as [`LocalAccess::authenticate_session`] finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionLookup {
    /// A live session, with its scope and absolute expiry.
    Live {
        scope: String,
        expires_at: Option<chrono::DateTime<chrono::Utc>>,
    },
    /// A session minted under a passphrase that has since rotated; its record is gone now.
    Rotated,
    /// No live session: unknown, ended or expired.
    Missing,
}

/// Ephemeral local-access state for this server process.
///
/// Holds an optional launch token (never persisted), the live sessions and the showcase
/// passphrase hash. Session IDs are stored as SHA-256 hashes via
/// [`crate::routes::middleware::hash_api_key`] so raw IDs are never retained in memory or logs.
/// Each session carries a scope, its lifetimes and the passphrase generation that minted it
/// (S11 §4.3); sessions do not survive a restart.
///
/// The launch token comparison uses
/// [`crate::routes::middleware::constant_time_eq`] to resist timing attacks.
pub struct LocalAccess {
    /// SHA-256 hash of the optional launch token (never the raw token).
    launch_token_hash: Option<String>,
    /// Live sessions by the SHA-256 hash of their id.
    sessions: std::sync::Mutex<HashMap<String, SessionRecord>>,
    /// The showcase passphrase's Argon2id PHC string (`ROKO_SHOWCASE_PASSPHRASE_HASH`).
    passphrase_hash: std::sync::RwLock<Option<String>>,
    /// Passphrase verification behind a bounded queue, made on the first login (9323).
    login: std::sync::OnceLock<crate::showcase::auth::PassphraseVerifier>,
    /// Failed passphrase logins, per client address and in total (9325).
    lockout: crate::showcase::lockout::LoginLockout,
}

impl LocalAccess {
    /// Create a new `LocalAccess`, storing only the hash of the launch token.
    ///
    /// Passing `None` creates an instance with no launch token configured.
    #[must_use]
    pub fn new(launch_token: Option<String>) -> Self {
        Self {
            launch_token_hash: launch_token.map(|t| crate::routes::middleware::hash_api_key(&t)),
            sessions: std::sync::Mutex::new(HashMap::new()),
            passphrase_hash: std::sync::RwLock::new(None),
            login: std::sync::OnceLock::new(),
            lockout: crate::showcase::lockout::LoginLockout::default(),
        }
    }

    /// Compare `candidate` against the stored launch token in constant time.
    ///
    /// Both sides are hashed before comparison so the comparison length is
    /// always fixed (64 bytes). Returns `false` when no launch token was
    /// configured.
    pub fn launch_token_matches(&self, candidate: &str) -> bool {
        let Some(ref stored_hash) = self.launch_token_hash else {
            return false;
        };
        let candidate_hash = crate::routes::middleware::hash_api_key(candidate);
        crate::routes::middleware::constant_time_eq(
            stored_hash.as_bytes(),
            candidate_hash.as_bytes(),
        )
    }

    /// Install the showcase passphrase's PHC string; an empty one counts as none.
    ///
    /// Sessions minted under another hash stop authenticating: rotating the secret revokes them.
    pub fn set_passphrase_hash(&self, hash: Option<String>) {
        let hash = hash.filter(|hash| !hash.trim().is_empty());
        *self
            .passphrase_hash
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = hash;
    }

    /// The showcase passphrase's PHC string, when one is installed.
    pub fn passphrase_hash(&self) -> Option<String> {
        self.passphrase_hash
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The passphrase verifier, made on first use with `concurrency` slots (S11 §4.3).
    pub fn login_verifier(&self, concurrency: u32) -> &crate::showcase::auth::PassphraseVerifier {
        self.login
            .get_or_init(|| crate::showcase::auth::PassphraseVerifier::new(concurrency as usize))
    }

    /// The failed-login counters that block bursts of wrong passphrases (S11 §4.3).
    pub fn login_lockout(&self) -> &crate::showcase::lockout::LoginLockout {
        &self.lockout
    }

    /// `hex(sha256(PHC))[..16]` of the installed passphrase hash (S11 §4.3).
    pub fn passphrase_generation(&self) -> Option<String> {
        let hash = self.passphrase_hash()?;
        let mut generation = crate::routes::middleware::hash_api_key(&hash);
        generation.truncate(16);
        Some(generation)
    }

    /// Create an `admin` session that lives as long as the server, and return its raw
    /// 64-hex-character ID: the launch token's exchange. A key's exchange uses the key's own
    /// scope ([`SessionGrant::exchange`]).
    ///
    /// The raw ID is returned to the caller exactly once and is not stored;
    /// only its SHA-256 hash is retained so a dump of server state cannot
    /// replay sessions.
    pub fn create_session(&self) -> String {
        self.create_scoped_session(&SessionGrant::admin(), chrono::Utc::now())
    }

    /// Create a session with `grant`'s scope, lifetimes and generation at `now`, and return its
    /// raw ID.
    ///
    /// Expired sessions are dropped first; when the grant caps its scope, the oldest sessions of
    /// that scope make room.
    pub fn create_scoped_session(
        &self,
        grant: &SessionGrant,
        now: chrono::DateTime<chrono::Utc>,
    ) -> String {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        // {:032x} pads to exactly 32 hex chars per UUID = 64 chars total = 32 bytes.
        let id = format!("{:032x}{:032x}", a.as_u128(), b.as_u128());
        let record = SessionRecord {
            scope: grant.scope.clone(),
            created_at: now,
            expires_at: grant.ttl_secs.and_then(|secs| after(now, secs)),
            idle_ttl_secs: grant.idle_ttl_secs,
            idle_expires_at: grant.idle_ttl_secs.and_then(|secs| after(now, secs)),
            generation: grant.generation.clone(),
        };
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        sessions.retain(|_, session| session.live_at(now));
        if let Some(cap) = grant.max_sessions {
            let mut same_scope: Vec<(chrono::DateTime<chrono::Utc>, String)> = sessions
                .iter()
                .filter(|(_, session)| session.scope == grant.scope)
                .map(|(hash, session)| (session.created_at, hash.clone()))
                .collect();
            same_scope.sort_unstable();
            let excess = (same_scope.len() + 1).saturating_sub(cap.max(1));
            for (_, hash) in same_scope.into_iter().take(excess) {
                sessions.remove(&hash);
            }
        }
        sessions.insert(crate::routes::middleware::hash_api_key(&id), record);
        id
    }

    /// Look up the session `session_id` names at `now`, sliding its idle expiry when it is live.
    ///
    /// A session minted under a passphrase generation other than the installed one is removed
    /// and reported as [`SessionLookup::Rotated`].
    pub fn authenticate_session(
        &self,
        session_id: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> SessionLookup {
        let generation = self.passphrase_generation();
        let hash = crate::routes::middleware::hash_api_key(session_id);
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(session) = sessions.get_mut(&hash) else {
            return SessionLookup::Missing;
        };
        if !session.live_at(now) {
            sessions.remove(&hash);
            return SessionLookup::Missing;
        }
        if session.generation.is_some() && session.generation != generation {
            sessions.remove(&hash);
            return SessionLookup::Rotated;
        }
        session.idle_expires_at = session.idle_ttl_secs.and_then(|secs| after(now, secs));
        SessionLookup::Live {
            scope: session.scope.clone(),
            expires_at: session.expires_at,
        }
    }

    /// Return `true` when `session_id` matches a live session.
    pub fn session_valid(&self, session_id: &str) -> bool {
        matches!(
            self.authenticate_session(session_id, chrono::Utc::now()),
            SessionLookup::Live { .. }
        )
    }

    /// End the session for `session_id`.
    ///
    /// Returns `true` when the session existed and was removed, `false` when
    /// the session was not found (making repeated calls idempotent).
    pub fn end_session(&self, session_id: &str) -> bool {
        let hash = crate::routes::middleware::hash_api_key(session_id);
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&hash)
            .is_some()
    }
}

// ---------------------------------------------------------------------------
// AppState
// ---------------------------------------------------------------------------

/// Settings `roko serve` takes from its command line instead of from
/// `roko.toml`: `--bind`, `--port` and `--enable-terminal`.
///
/// They hold for the server's life: a reload of the file keeps them, so it
/// neither reports them as changed, which would ask for a restart that
/// changes nothing, nor stores the file's values over the ones the server
/// runs with (bug-3eec27).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigOverrides {
    /// `--bind`: the address the listener is bound to.
    pub bind: Option<String>,
    /// `--port`: the port the listener is bound to.
    pub port: Option<u16>,
    /// `--enable-terminal`: the terminal routes are on whatever `[serve]`
    /// says.
    pub terminal_enabled: bool,
}

impl ConfigOverrides {
    /// Put these settings in `config` in place of the file's.
    pub fn apply(&self, config: &mut RokoConfig) {
        if let Some(bind) = &self.bind {
            config.server.bind.clone_from(bind);
        }
        if let Some(port) = self.port {
            config.server.port = port;
        }
        if self.terminal_enabled {
            config.serve.terminal_enabled = true;
        }
    }
}

const LISTENER_PROTECTED_BY_LOOPBACK: u8 = 1;
const LISTENER_PROTECTED_BY_AUTH: u8 = 2;

struct ListenerSecurity {
    protections: AtomicU8,
}

impl ListenerSecurity {
    fn new(bind: &str, auth_enabled: bool) -> Self {
        Self {
            protections: AtomicU8::new(Self::protection_mask(bind, auth_enabled)),
        }
    }

    fn configure(&self, bind: &str, auth_enabled: bool) {
        self.protections
            .store(Self::protection_mask(bind, auth_enabled), Ordering::Release);
    }

    fn observability_allowed(&self) -> bool {
        self.protections.load(Ordering::Acquire) != 0
    }

    fn bound_to_loopback(&self) -> bool {
        (self.protections.load(Ordering::Acquire) & LISTENER_PROTECTED_BY_LOOPBACK) != 0
    }

    fn protection_mask(bind: &str, auth_enabled: bool) -> u8 {
        (u8::from(crate::routes::bind_is_loopback(bind)) * LISTENER_PROTECTED_BY_LOOPBACK)
            | (u8::from(auth_enabled) * LISTENER_PROTECTED_BY_AUTH)
    }
}

/// What runs a loop's canary trace (S03 §4.7) for the admin canary route (5133).
///
/// It is roko-cli's canary writers and dry-run planner, which `roko serve`
/// injects into [`AppState::loop_canary`], since roko-serve cannot depend on
/// roko-cli.
pub trait LoopCanaryRunner: Send + Sync {
    /// Trace `loop_id`'s canary, dry, and append its `loop.canary` row to the
    /// loop-audit ledger; the row.
    ///
    /// # Errors
    ///
    /// Why the loop has no canary here, or why the trace could not run.
    fn run(&self, loop_id: &str) -> Result<roko_learn::loop_audit::ledger::CanaryRow, String>;
}

/// Shared server state, wrapped in `Arc` for handler access.
pub struct AppState {
    /// Project working directory.
    pub workdir: PathBuf,
    /// `.roko/` directory layout helper.
    pub layout: RokoLayout,
    /// Lazily initialized `.roko/signals.jsonl` writer.
    pub signal_store: SignalStore,
    /// Cancellation token for graceful shutdown.
    pub cancel: CancelToken,
    /// Monotonic timestamp when the server state was created.
    pub started_at: Instant,
    /// Prometheus-compatible metric registry. Populated by task 096 emission call sites
    /// in provider dispatch, gate pipeline, and tool dispatch. Call
    /// `state.metrics.get_counter(name, labels)` from any handler or middleware.
    pub metrics: Arc<MetricRegistry>,
    /// Process lifecycle manager.
    pub supervisor: Arc<ProcessSupervisor>,
    /// Affect engine used to stamp PAD vectors onto persisted episodes.
    pub affect_engine: Mutex<DaimonState>,
    /// Event bus for streaming server events to clients.
    pub event_bus: EventBus<ServerEvent>,
    /// Universal Pulse Bus used by trigger subscriptions and lifecycle events.
    pub pulse_bus: Arc<roko_runtime::pulse_bus::PulseBus>,
    /// Unified state hub for dashboard snapshot + event streaming.
    pub state_hub: roko_runtime::SharedStateHub,
    /// RuntimeEvent SSE adapter for workflow event streaming.
    pub sse_adapter: Arc<crate::adapters::SseAdapter>,
    /// Durable RuntimeEvent logger for externally ingested events.
    pub runtime_event_logger: Arc<roko_runtime::JsonlLogger>,
    /// Event subscriptions loaded at startup.
    pub subscriptions: SubscriptionRegistry,
    /// Restart-safe relay subscription cursor, dispatch journal, and status.
    #[cfg(feature = "relay")]
    pub(crate) subscription_relay: Arc<crate::subscription_relay::SubscriptionRelayRuntime>,
    /// Runtime bridge to CLI operations (run_once, status, dashboard).
    pub runtime: Arc<dyn CliRuntime>,
    /// Shared model-call gateway service used by HTTP inference adapters.
    pub model_call_service: Arc<ModelCallService>,
    /// E26 nine-stage provider-neutral inference pipeline and batch queue.
    pub gateway_http: roko_gateway::GatewayHttpState,
    /// Full `roko.toml` schema configuration with lock-free reads.
    pub roko_config: ArcSwap<RokoConfig>,
    /// The settings serve took from its command line, which every config it
    /// loads again from disk keeps ([`ConfigOverrides`]).
    config_overrides: ArcSwap<ConfigOverrides>,
    /// Startup-owned listener/auth facts used by routes that expose private run
    /// evidence. Config reloads must not reclassify an already-bound listener
    /// or claim authentication middleware was installed after router creation.
    listener_security: ListenerSecurity,
    /// Restart-safe API-key and agent-token registry.
    pub(crate) auth_registry: Arc<crate::routes::auth::AuthRegistry>,
    /// Shared append-only auth audit writer. Missing only when the audit file
    /// could not be opened; authentication remains available in that case.
    pub auth_audit: Option<Arc<crate::auth_audit::AuthAuditLog>>,
    /// Persisted provider-health registry shared with live model dispatch.
    pub provider_health_registry: Arc<ProviderHealthRegistry>,
    /// Compatibility view of the canonical registry exposed via serve APIs.
    pub provider_health: ProviderHealthTracker,
    /// In-memory provider latency stats exposed via serve APIs.
    pub latency_registry: LatencyRegistry,
    // -- Lock acquisition order (acquire outer before inner) ---------------
    //
    //  1. active_runs          7. discovered_agents     13. cascade_router
    //  2. active_plans         8. aggregator_cache      14. gateway_model_counters
    //  3. operations           9. heartbeats            15. batch_progress
    //  4. templates           10. connectors            16. active_bench_runs
    //  5. deployments         11. feeds                 17. active_matrix_runs
    //  6. template_runs       12. ephemeral_workspaces
    //
    // Handlers that need multiple locks MUST acquire them in this order.
    // Read-heavy maps (discovered_agents, aggregator_cache, heartbeats)
    // are candidates for DashMap conversion in a future wave.
    // ------------------------------------------------------------------
    /// Active one-shot runs.
    pub active_runs: RwLock<HashMap<String, RunHandle>>,
    /// Active plan executions.
    pub active_plans: RwLock<HashMap<String, PlanHandle>>,
    /// Plan runs waiting for the live one to end, oldest first (decision
    /// 9105). Changed only under the `active_runs` and `active_plans` write
    /// locks, so starting or queueing a run is one step; locked after
    /// `active_plans`.
    pub plan_queue: std::sync::Mutex<VecDeque<QueuedPlanRun>>,
    /// Gated prompt runs waiting for the live run to end, oldest first
    /// (gap-9a8d66). Changed under the same locks as `plan_queue`, and locked
    /// after it.
    pub prompt_queue: std::sync::Mutex<VecDeque<QueuedPromptRun>>,
    /// Active generic operations.
    pub operations: RwLock<HashMap<String, OperationHandle>>,
    /// Agent template registry.
    pub templates: RwLock<TemplateRegistry>,
    /// Cloud deploy backend (Railway, CLI, manual).
    pub deploy_backend: Arc<dyn DeployBackend>,
    /// Active cloud deployments.
    pub deployments: RwLock<HashMap<String, Deployment>>,
    /// Recent template run outcomes keyed by template name.
    pub template_runs: RwLock<HashMap<String, Vec<TemplateRunRecord>>>,
    /// Secret scrubber for redacting API-key / token patterns from responses.
    pub scrubber: Arc<LogScrubber>,
    /// Shared HTTP client for aggregator fan-out.
    pub http_client: reqwest::Client,
    /// Discovery registry for local and chain-discovered agents.
    pub discovered_agents: RwLock<HashMap<String, DiscoveredAgent>>,
    /// Short-lived aggregator cache keyed by route + query signature.
    pub aggregator_cache: RwLock<HashMap<String, CachedJsonValue>>,
    /// Ring buffer of recent heartbeat payloads.
    pub heartbeats: RwLock<VecDeque<roko_core::HeartbeatPayload>>,
    /// Monotonic agent lifecycle observations committed before Lens delivery.
    pub agent_lifecycle: crate::agent_lifecycle::AgentLifecycleStore,
    /// Optional backend-neutral client used by registries and arenas.
    #[cfg(feature = "chain")]
    pub chain_client: Option<Arc<dyn ChainClient>>,
    /// Optional concrete Alloy client for provider-specific routes/watchers.
    #[cfg(feature = "alloy-backend")]
    pub alloy_chain_client: Option<Arc<AlloyChainClient>>,
    /// Optional alloy wallet for on-chain writes (feature: alloy-backend).
    #[cfg(feature = "alloy-backend")]
    pub chain_wallet: Option<Arc<AlloyChainWallet>>,
    /// Restart-safe local registry lifecycle plus optional read-only chain indexer.
    #[cfg(feature = "chain")]
    pub(crate) registries: crate::routes::registries::RegistryRuntime,
    /// Restart-safe authorized arena lifecycle and external settlement service.
    #[cfg(feature = "chain")]
    pub(crate) arenas: crate::routes::arenas::ArenaRuntime,
    /// Restart-safe bounded meta-agent lineage and activation service.
    pub(crate) meta_agents: crate::routes::meta::MetaAgentRuntime,
    /// Atomic counter of active agents (used by relay workspace heartbeat).
    pub agent_count: Arc<std::sync::atomic::AtomicU32>,
    /// Shared relay health state, updated by the heartbeat circuit breaker.
    pub relay_health: Arc<parking_lot::RwLock<crate::relay::RelayHealth>>,
    /// JWKS cache for Privy JWT verification.
    pub jwks_cache: Arc<crate::jwks::JwksCache>,
    /// Canonical connector descriptor and health registry.
    pub connectors: roko_runtime::SharedConnectorRegistry,
    /// Concrete connector transports and their bounded supervisors.
    pub connector_runtime: Arc<roko_runtime::ConnectorRuntime>,
    /// In-memory feed registry.
    pub feeds: RwLock<roko_core::FeedRegistry>,

    // -- Gateway audit fixes (D1, B1, B3) --
    /// Cached [`CascadeRouter`] so model routing avoids per-request disk I/O.
    ///
    /// It is the one router every serve surface shares (bug-012303): the
    /// model-call service routes with it and records its feedback and
    /// override outcomes into it, the inference gateway routes with it and
    /// observes into it, and template dispatch observes into it. Save it with
    /// [`AppState::save_cascade_router`].
    pub cascade_router: RwLock<Option<Arc<CascadeRouter>>>,
    /// Journal of the observations recorded into `cascade_router`
    /// (find-0dc1d5); every save of that router goes through it.
    pub cascade_journal: Arc<ModelCallJournal>,
    /// Per-model token + cost counters accumulated across inference requests.
    pub gateway_model_counters: RwLock<HashMap<String, Arc<GatewayModelCounters>>>,
    /// Per-batch progress counters keyed by batch id.
    pub batch_progress: RwLock<HashMap<String, Arc<BatchProgress>>>,

    /// PTY-backed terminal sessions for the web UI.
    pub terminal_sessions: crate::terminal::SessionManager,

    /// Active bench runs (keyed by run_id).
    pub active_bench_runs: RwLock<HashMap<String, BenchRunHandle>>,
    /// Active matrix (multi-lane) bench runs (keyed by matrix_id).
    pub active_matrix_runs: RwLock<HashMap<String, MatrixRunHandle>>,
    /// Ephemeral workspaces created via the API (keyed by workspace id).
    pub ephemeral_workspaces: RwLock<HashMap<String, WorkspaceInfo>>,

    /// In-memory trigger binding registry keyed by binding name.
    pub trigger_bindings: RwLock<HashMap<String, TriggerBinding>>,
    /// Long-lived trigger coordinator, initialized once server tasks are allowed.
    pub trigger_runtime: OnceCell<crate::trigger_runtime::TriggerRuntimeHandle>,
    /// Runs a loop's canary for `POST /api/learn/loops/{id}/canary`; `roko
    /// serve` sets it, and the route answers 503 without it (5133).
    pub loop_canary: std::sync::OnceLock<Arc<dyn LoopCanaryRunner>>,

    /// Upstream mirage JSON-RPC URL for reverse proxy (`ROKO_MIRAGE_URL`).
    pub mirage_url: Option<String>,
    /// Upstream agent-relay URL for reverse proxy (`ROKO_AGENT_RELAY_URL`).
    pub agent_relay_url: Option<String>,

    /// Aggregated feed agent catalog snapshot updated by feed_agents module.
    pub feed_agent_catalog: RwLock<FeedAgentCatalog>,

    /// Shared chain watcher state exposed via REST and SSE.
    #[cfg(feature = "chain")]
    pub chain: Arc<roko_chain::chain_state::ChainState>,

    /// Runtime feed instances started at serve-time and queryable via
    /// `GET /api/feeds/runtime` and `GET /api/feeds/runtime/{id}`.
    pub runtime_feeds: Arc<RuntimeRegistry>,
    /// Routes runtime feed output into the existing universal Pulse Bus.
    pub feed_bus_bridge: FeedBusBridge<roko_runtime::pulse_bus::PulseBus>,
    /// Persistent multi-agent group coordination runtime.
    #[cfg(feature = "groups")]
    pub groups: crate::group_runtime::GroupRuntime,

    /// Optional shared secret that workers must present as the
    /// `X-Roko-Worker-Token` header when posting to
    /// `POST /api/deployments/:id/callback`. Populated at startup from the
    /// `ROKO_WORKER_CALLBACK_TOKEN` environment variable and validated by the
    /// `receive_callback` handler. This is a fallback for externally deployed
    /// workers; route-created deployments use their own scoped token verifier.
    /// When neither verifier is available, callbacks fail closed.
    pub worker_callback_token: Option<String>,

    /// Effective live-agent-output level resolved at startup from the config
    /// and the listener bind address.  `false` = `ToolSteps` (the default),
    /// `true` = `Trusted`.  Set once by [`Self::configure_live_agent_output`];
    /// read by plan run handlers to forward the setting into each run.
    pub(crate) live_agent_output: AtomicBool,

    /// Ephemeral local-access state: the optional launch token hash, the live
    /// sessions with their scopes and lifetimes, and the showcase passphrase hash.
    /// Never persisted; reset on every server start.
    pub local_access: LocalAccess,

    /// The showcase bundles the loader checked, loaded on first use and on an admin reload
    /// (S10 §4.5).
    pub(crate) showcase_bundles: crate::routes::showcase::bundles::BundleCache,

    /// When the last request arrived, and what keeps a showcase serve, or one
    /// started with `--idle-exit`, from its idle exit (S11 §4.6, G10,
    /// gap-fb1594).
    pub showcase_idle: crate::showcase::idle::IdleTracker,

    /// Who this server is and where it listens, set once the listener is
    /// bound: what `serve.json` records and `/health` reports on a loopback
    /// bind (gap-fb1594).
    endpoint: std::sync::OnceLock<crate::endpoint::ServeEndpoint>,

    /// Job execution service shared by `POST /api/jobs/{id}/cancel` and the
    /// job runner, so a cancel reaches the run it targets (gap-2a9ed7).
    pub job_execution: roko_core::JobExecutionService,
}

/// A tracked bench run with its background task handle.
pub struct BenchRunHandle {
    /// Run identifier.
    pub id: String,
    /// Background task driving the bench execution.
    pub handle: JoinHandle<()>,
}

/// A tracked matrix (multi-lane) bench run.
pub struct MatrixRunHandle {
    /// Matrix run identifier.
    pub id: String,
    /// Per-lane task handles.
    pub lane_handles: Vec<JoinHandle<()>>,
}

/// Status of an ephemeral workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkspaceStatus {
    /// Workspace directory exists on disk.
    Active,
    /// Workspace directory is missing or inaccessible.
    Stale,
}

/// Metadata for an ephemeral workspace created via the API.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceInfo {
    /// Unique workspace identifier (prefix + timestamp).
    pub id: String,
    /// Absolute path to the workspace directory.
    pub path: PathBuf,
    /// Unix timestamp (seconds) when the workspace was created.
    pub created_at: u64,
    /// Unix timestamp (seconds) when the workspace was last accessed.
    #[serde(default)]
    pub last_accessed_at: u64,
    /// Current status of the workspace on disk.
    #[serde(default = "default_workspace_status")]
    pub status: WorkspaceStatus,
}

fn default_workspace_status() -> WorkspaceStatus {
    WorkspaceStatus::Active
}

/// Persisted workspace registry (serialized to `.roko/workspaces.json`).
#[derive(Debug, Serialize, Deserialize)]
pub struct WorkspaceRegistry {
    pub workspaces: BTreeMap<String, WorkspaceInfo>,
}

/// Return the path to the workspace registry file for a given workdir.
pub fn workspace_registry_path_for(workdir: &Path) -> PathBuf {
    workdir.join(".roko").join("workspaces.json")
}

/// Load the workspace registry from disk. Returns an empty map if the file
/// does not exist or is corrupt (in which case a warning is logged).
pub fn load_workspace_registry(workdir: &Path) -> HashMap<String, WorkspaceInfo> {
    let path = workspace_registry_path_for(workdir);
    let data = match std::fs::read_to_string(&path) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return HashMap::new(),
        Err(e) => {
            tracing::warn!(
                path = %path.display(),
                error = %e,
                "failed to read workspace registry, starting with empty map"
            );
            return HashMap::new();
        }
    };

    let registry: WorkspaceRegistry = match serde_json::from_str(&data) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(
                path = %path.display(),
                error = %e,
                "workspace registry is corrupt, starting with empty map"
            );
            return HashMap::new();
        }
    };

    // Validate each entry: mark Active if path exists, Stale if not.
    let mut map = HashMap::with_capacity(registry.workspaces.len());
    for (id, mut entry) in registry.workspaces {
        if entry.path.exists() {
            entry.status = WorkspaceStatus::Active;
        } else {
            entry.status = WorkspaceStatus::Stale;
        }
        map.insert(id, entry);
    }
    map
}

/// Register the additional observability metric families that task 096 will
/// emit into. Registered at `AppState` construction so they appear in
/// `GET /metrics` output even before any observations are recorded.
pub(crate) fn register_observability_foundation_metrics(registry: &MetricRegistry) {
    use roko_core::obs::histograms::LLM_LATENCY_BUCKETS;
    use roko_core::obs::metrics::LabelSet;

    // HTTP request metrics
    registry.register_counter(
        "roko_requests_total",
        "Total HTTP requests by route and method",
        LabelSet::new(),
    );
    registry.register_histogram(
        "roko_request_duration_seconds",
        "HTTP request latency in seconds",
        LabelSet::new(),
        LLM_LATENCY_BUCKETS.to_vec(),
    );

    // Agent metrics
    registry.register_gauge(
        "roko_active_agents",
        "Number of currently active agents",
        LabelSet::new(),
    );

    // Gate metrics (separate from the standard roko_gate_verdicts_total which
    // is already registered by register_standard_metrics)
    // -- no additional gate counter needed; the standard one covers it.

    // Conductor evaluations and provider failures (gap-a95898): a hosted run's
    // conductor and the provider health registry count into these.
    for descriptor in [
        roko_core::obs::schema::ROKO_CONDUCTOR_EVALUATIONS_TOTAL_DESCRIPTOR,
        roko_core::obs::schema::ROKO_PROVIDER_FAILURES_TOTAL_DESCRIPTOR,
    ] {
        registry.register_counter(descriptor.name, descriptor.help, LabelSet::new());
    }

    // LLM provider metrics
    registry.register_counter(
        "roko_llm_calls_total",
        "LLM calls by provider and model",
        LabelSet::new(),
    );
    registry.register_histogram(
        "roko_llm_ttft_seconds",
        "Time to first token in seconds by provider and model",
        LabelSet::new(),
        LLM_LATENCY_BUCKETS.to_vec(),
    );
    registry.register_counter(
        "roko_llm_errors_total",
        "LLM errors by provider, model, and error_type",
        LabelSet::new(),
    );

    // Context utilization gauge
    registry.register_gauge(
        "roko_context_utilization",
        "Context window fraction used by model",
        LabelSet::new(),
    );
}

impl AppState {
    /// Build the shared hub used by AppState and in-process CLI runtimes.
    #[must_use]
    pub fn state_hub_for_workdir(workdir: &Path) -> roko_runtime::SharedStateHub {
        let config =
            roko_core::config::loader::load_config_unified(workdir).unwrap_or_else(|error| {
                tracing::warn!(%error, "failed to load StateHub retention config; using defaults");
                RokoConfig::default()
            });
        Self::state_hub_for_workdir_with_config(workdir, &config)
    }

    /// Build a shared hub using an already-resolved runtime configuration.
    #[must_use]
    pub fn state_hub_for_workdir_with_config(
        workdir: &Path,
        config: &RokoConfig,
    ) -> roko_runtime::SharedStateHub {
        let layout = RokoLayout::for_project(workdir);
        let event_log_path = layout.root().join("events.jsonl");
        let retention = config
            .statehub
            .history_retention_duration()
            .unwrap_or_else(|error| {
                tracing::warn!(
                    %error,
                    configured = %config.statehub.history_retention,
                    "invalid StateHub history retention; using seven-day default"
                );
                roko_runtime::DEFAULT_PROJECTION_HISTORY_RETENTION
            });
        roko_runtime::SharedStateHub::new(
            roko_runtime::StateHub::with_event_log_and_projection_retention(
                1024,
                &event_log_path,
                retention,
            ),
        )
    }

    /// Construct a new `AppState` from the working directory and loaded configs.
    ///
    /// # Errors
    ///
    /// Returns an error if the shared service bundle cannot be constructed (e.g.
    /// because the model configuration is missing or invalid).
    pub fn new(
        workdir: PathBuf,
        runtime: Arc<dyn CliRuntime>,
        roko_config: RokoConfig,
        deploy_backend: Arc<dyn DeployBackend>,
    ) -> anyhow::Result<Self> {
        Self::new_with_daimon_strategy(
            workdir,
            runtime,
            roko_config,
            deploy_backend,
            StrategySpaceDefinition::default(),
        )
    }

    /// Construct a new `AppState` with a prebuilt shared hub.
    ///
    /// # Errors
    ///
    /// Returns an error if the shared service bundle cannot be constructed (e.g.
    /// because the model configuration is missing or invalid).
    pub fn new_with_state_hub(
        workdir: PathBuf,
        runtime: Arc<dyn CliRuntime>,
        roko_config: RokoConfig,
        deploy_backend: Arc<dyn DeployBackend>,
        state_hub: roko_runtime::SharedStateHub,
    ) -> anyhow::Result<Self> {
        Self::new_with_daimon_strategy_and_state_hub(
            workdir,
            runtime,
            roko_config,
            deploy_backend,
            StrategySpaceDefinition::default(),
            Some(state_hub),
        )
    }

    /// Construct a new `AppState` with an explicit Daimon strategy-space definition.
    ///
    /// # Errors
    ///
    /// Returns an error if the shared service bundle cannot be constructed (e.g.
    /// because the model configuration is missing or invalid).
    pub fn new_with_daimon_strategy(
        workdir: PathBuf,
        runtime: Arc<dyn CliRuntime>,
        roko_config: RokoConfig,
        deploy_backend: Arc<dyn DeployBackend>,
        strategy_space: StrategySpaceDefinition,
    ) -> anyhow::Result<Self> {
        Self::new_with_daimon_strategy_and_state_hub(
            workdir,
            runtime,
            roko_config,
            deploy_backend,
            strategy_space,
            None,
        )
    }

    /// Construct a new `AppState` with an explicit Daimon strategy and optional shared hub.
    ///
    /// # Errors
    ///
    /// Returns an error if the shared service bundle cannot be constructed (e.g.
    /// because the model configuration is missing or invalid).
    pub fn new_with_daimon_strategy_and_state_hub(
        workdir: PathBuf,
        runtime: Arc<dyn CliRuntime>,
        roko_config: RokoConfig,
        deploy_backend: Arc<dyn DeployBackend>,
        strategy_space: StrategySpaceDefinition,
        state_hub: Option<roko_runtime::SharedStateHub>,
    ) -> anyhow::Result<Self> {
        let layout = RokoLayout::for_project(&workdir);
        let layout_root = layout.root().to_path_buf();
        let signal_root = layout_root.clone();
        let affect_path = affect_state_path(&layout_root);
        let cancel = CancelToken::new();
        let supervisor = Arc::new(ProcessSupervisor::new(cancel.child()));
        let subscriptions = SubscriptionRegistry::load_from_project(&workdir, &roko_config);
        // The bridge connects when a relay URL is configured (9220).
        #[cfg(feature = "relay")]
        let subscription_relay = Arc::new(
            crate::subscription_relay::SubscriptionRelayRuntime::open(
                &workdir,
                roko_config.relay.url.is_some(),
            )
            .context("open relay subscription journal")?,
        );
        let mut affect_engine = DaimonState::load_or_new(&affect_path);
        let _ = affect_engine.configure_strategy_space(strategy_space);

        let mut template_registry = TemplateRegistry::new(workdir.clone());
        template_registry.scan();

        let state_hub = state_hub
            .unwrap_or_else(|| Self::state_hub_for_workdir_with_config(&workdir, &roko_config));

        // Initialize the real RPC backend only in builds that explicitly opt
        // into it. Local chain registries remain available in lean builds.
        #[cfg(feature = "alloy-backend")]
        let (alloy_chain_client, chain_wallet) = Self::init_chain(&roko_config);
        #[cfg(feature = "alloy-backend")]
        let chain_client: Option<Arc<dyn ChainClient>> = alloy_chain_client
            .as_ref()
            .map(|client| Arc::clone(client) as Arc<dyn ChainClient>);
        #[cfg(not(feature = "alloy-backend"))]
        if roko_config.chain.enabled && roko_config.chain.rpc_url.is_some() {
            tracing::warn!(
                "[chain] RPC configuration ignored: rebuild roko with \
                 `--features alloy-backend` to enable real chain access"
            );
        }
        #[cfg(all(feature = "chain", not(feature = "alloy-backend")))]
        let chain_client: Option<Arc<dyn ChainClient>> = None;
        #[cfg(feature = "chain")]
        let registries = crate::routes::registries::RegistryRuntime::open(
            &workdir,
            &roko_config,
            chain_client.clone(),
        );
        #[cfg(feature = "chain")]
        let arenas = crate::routes::arenas::ArenaRuntime::open(&workdir);
        let meta_agents = crate::routes::meta::MetaAgentRuntime::open(&workdir);
        let http_client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .unwrap_or_default();
        let metrics = Arc::new(MetricRegistry::new());
        roko_core::obs::metrics::register_standard_metrics(&metrics);
        let mut service_config = ServiceConfig::production(workdir.clone(), roko_config.clone());
        service_config.metrics = Some(Arc::clone(&metrics));
        let service_bundle = ServiceFactory::build(service_config)
            .map_err(|e| anyhow::anyhow!("build shared service bundle: {e}"))?;
        let model_call_service = service_bundle.model_call_service;
        let provider_health_registry = service_bundle.provider_health_registry;
        // Provider failures count on `/metrics` too (gap-a95898).
        provider_health_registry.attach_metrics(Arc::clone(&metrics));
        let cascade_journal = service_bundle.cascade_journal;
        let effective_models = roko_config.effective_models();
        // One cascade router for every surface (bug-012303), saved by
        // `save_cascade_router`. With cascade learning off, the gateway still
        // routes with the persisted snapshot.
        let cascade_router = service_bundle.cascade_router.unwrap_or_else(|| {
            let mut gateway_models = effective_models
                .values()
                .map(|model| model.slug.clone())
                .collect::<Vec<_>>();
            if gateway_models.is_empty() {
                gateway_models.push("configured".to_string());
            }
            Arc::new(
                load_recovered_router(cascade_journal.snapshot_path(), gateway_models)
                    .with_model_tiers(&effective_models),
            )
        });
        let gateway_caller: Arc<dyn roko_core::ModelCaller> = model_call_service.clone();
        // The gateway calls through the model-call service, whose feedback
        // observes every attempt on this router already, so the gateway only
        // routes with it: each call is observed once (bug-8b0d0a).
        let gateway_config = roko_gateway::GatewayConfig::from_model_caller(
            Arc::clone(&cascade_router),
            gateway_caller,
            roko_learn::cost_table::CostTable::from_config(&roko_config.billed_models())
                .with_defaults(),
        )
        .with_event_writer(Arc::new(roko_agent::GatewayEventWriter::for_workdir(
            &workdir,
        )))
        .without_outcome_observation();
        let gateway_http = roko_gateway::GatewayHttpState::new(Arc::new(
            roko_gateway::InferenceGateway::new(gateway_config),
        ));
        let terminal_workdir = workdir.clone();
        let terminal_sessions = crate::terminal::SessionManager::new(terminal_workdir);
        terminal_sessions.configure_server_env_from_config(&roko_config);
        terminal_sessions.configure_limits_from_config(&roko_config);

        let runtime_event_logger =
            Arc::new(roko_runtime::JsonlLogger::from_roko_dir(layout.root()));

        let ephemeral_workspaces = RwLock::new(load_workspace_registry(&workdir));
        let trigger_bindings = TriggerBinding::load_all(&layout.triggers_dir())?
            .into_iter()
            .map(|binding| (binding.name.clone(), binding))
            .collect();

        let provider_health =
            ProviderHealthTracker::from_registry(Arc::clone(&provider_health_registry));
        let runtime_feeds = Arc::new(RuntimeRegistry::default());
        let roko_dir = workdir.join(".roko");
        let file_watch_dir = roko_dir.clone();
        runtime_feeds.register(
            FeedInfo {
                id: "file-watch-roko-dir".to_string(),
                cell_id: "file-watch-roko-dir".to_string(),
                name: "Roko file changes".to_string(),
                kind: FeedKind::Raw,
                access: FeedAccess::Private,
                agent_id: "system".to_string(),
                description: "Debounced changes below .roko, excluding partial writes".to_string(),
                schema: Some(serde_json::json!({"topic": "fs.changed"})),
                pricing: None,
                created_at: chrono::Utc::now(),
            },
            move || FileWatchFeed::build(file_watch_dir.clone()),
        );
        let health_registry = Arc::clone(&provider_health_registry);
        let health_snapshot: roko_core::ProviderHealthSnapshot = Arc::new(move || {
            health_registry
                .snapshot()
                .into_values()
                .map(|health| ProviderHealthSample {
                    provider: health.provider_id,
                    healthy: health.state == roko_learn::provider_health::CircuitState::Closed,
                    latency_ms: None,
                    error: (health.state != roko_learn::provider_health::CircuitState::Closed)
                        .then(|| format!("provider circuit is {:?}", health.state)),
                })
                .collect()
        });
        let provider_factory = Arc::clone(&health_snapshot);
        runtime_feeds.register(
            FeedInfo {
                id: "provider-health-feed".to_string(),
                cell_id: "provider-health-feed".to_string(),
                name: "Provider health".to_string(),
                kind: FeedKind::Meta,
                access: FeedAccess::Private,
                agent_id: "system".to_string(),
                description: "Canonical model provider circuit health".to_string(),
                schema: Some(serde_json::json!({"topic": "provider.health"})),
                pricing: None,
                created_at: chrono::Utc::now(),
            },
            move || {
                ProviderHealthFeed::build(Arc::clone(&provider_factory), Duration::from_secs(30))
            },
        );
        let episode_path = layout.episodes_path();
        runtime_feeds.register(
            FeedInfo {
                id: "episode-outcome-feed".to_string(),
                cell_id: "episode-outcome-feed".to_string(),
                name: "Episode outcomes".to_string(),
                kind: FeedKind::Raw,
                access: FeedAccess::Private,
                agent_id: "system".to_string(),
                description: "New append-only agent episode outcomes".to_string(),
                schema: Some(serde_json::json!({"topic": "episode.outcome"})),
                pricing: None,
                created_at: chrono::Utc::now(),
            },
            move || {
                EpisodeOutcomeFeed::build(EpisodeOutcomeFeedConfig {
                    path: episode_path.clone(),
                    polling_interval: Duration::from_secs(60),
                })
            },
        );
        let pulse_bus = Arc::new(roko_runtime::pulse_bus::PulseBus::new(16_384));
        let feed_bus_bridge = FeedBusBridge::new(Arc::clone(&pulse_bus));
        #[cfg(feature = "groups")]
        let groups = crate::group_runtime::GroupRuntime::open(&workdir, &roko_config.groups)
            .map_err(|error| anyhow::anyhow!("open group runtime: {error}"))?;
        let jwks_providers = crate::jwks::jwks_providers_for(&roko_config.serve.auth);
        let auth_registry = Arc::new(crate::routes::auth::AuthRegistry::load(
            &workdir,
            &roko_config.serve.auth.api_keys,
        )?);
        let auth_audit = match crate::auth_audit::open_audit_log(&workdir) {
            Ok(log) => Some(Arc::new(log)),
            Err(error) => {
                tracing::warn!(error = %error, "auth_audit: could not open shared audit log");
                None
            }
        };

        let signal_store = SignalStore::new(signal_root, state_hub.sender());
        let agent_lifecycle = crate::agent_lifecycle::AgentLifecycleStore::open(
            layout_root.join("agent-lifecycle.json"),
            state_hub.sender(),
        );
        let connectors = Arc::new(RwLock::new(roko_core::ConnectorRegistry::new()));
        let connector_runtime =
            Arc::new(roko_runtime::ConnectorRuntime::new(Arc::clone(&connectors)));
        let jobs_root = workdir.join(".roko").join("jobs");
        let job_execution = roko_core::JobExecutionService::new(jobs_root);

        Ok(Self {
            workdir,
            layout,
            signal_store,
            cancel,
            started_at: Instant::now(),
            metrics: {
                register_observability_foundation_metrics(&metrics);
                metrics
            },
            supervisor,
            affect_engine: Mutex::new(affect_engine),
            event_bus: EventBus::new(16_384),
            pulse_bus,
            state_hub,
            sse_adapter: Arc::new(crate::adapters::SseAdapter::new(256)),
            runtime_event_logger,
            subscriptions,
            #[cfg(feature = "relay")]
            subscription_relay,
            runtime,
            model_call_service,
            gateway_http,
            roko_config: ArcSwap::from_pointee(roko_config.clone()),
            config_overrides: ArcSwap::from_pointee(ConfigOverrides::default()),
            listener_security: ListenerSecurity::new(
                &roko_config.server.bind,
                roko_config.serve.auth.enabled,
            ),
            auth_registry,
            auth_audit,
            provider_health_registry,
            provider_health,
            latency_registry: LatencyRegistry::new(),
            active_runs: RwLock::new(HashMap::new()),
            active_plans: RwLock::new(HashMap::new()),
            plan_queue: std::sync::Mutex::new(VecDeque::new()),
            prompt_queue: std::sync::Mutex::new(VecDeque::new()),
            operations: RwLock::new(HashMap::new()),
            templates: RwLock::new(template_registry),
            deploy_backend,
            deployments: RwLock::new(HashMap::new()),
            template_runs: RwLock::new(HashMap::new()),
            scrubber: Arc::new(LogScrubber::new()),
            jwks_cache: crate::jwks::new_jwks_cache_with_providers(
                http_client.clone(),
                jwks_providers,
                roko_config.timeouts.http_request(),
            ),
            http_client,
            discovered_agents: RwLock::new(HashMap::new()),
            aggregator_cache: RwLock::new(HashMap::new()),
            heartbeats: RwLock::new(VecDeque::new()),
            agent_lifecycle,
            #[cfg(feature = "chain")]
            chain_client,
            #[cfg(feature = "alloy-backend")]
            alloy_chain_client,
            #[cfg(feature = "alloy-backend")]
            chain_wallet,
            #[cfg(feature = "chain")]
            registries,
            #[cfg(feature = "chain")]
            arenas,
            meta_agents,
            agent_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
            relay_health: Arc::new(parking_lot::RwLock::new(
                crate::relay::RelayHealth::default(),
            )),
            connectors,
            connector_runtime,
            feeds: RwLock::new(roko_core::FeedRegistry::new()),
            cascade_router: RwLock::new(Some(cascade_router)),
            cascade_journal,
            gateway_model_counters: RwLock::new(HashMap::new()),
            batch_progress: RwLock::new(HashMap::new()),
            terminal_sessions,
            active_bench_runs: RwLock::new(HashMap::new()),
            active_matrix_runs: RwLock::new(HashMap::new()),
            ephemeral_workspaces,
            trigger_bindings: RwLock::new(trigger_bindings),
            trigger_runtime: OnceCell::new(),
            loop_canary: std::sync::OnceLock::new(),
            mirage_url: std::env::var("ROKO_MIRAGE_URL")
                .ok()
                .filter(|s| !s.is_empty()),
            agent_relay_url: std::env::var("ROKO_AGENT_RELAY_URL")
                .ok()
                .filter(|s| !s.is_empty())
                .or_else(|| roko_config.relay.url.clone()),
            feed_agent_catalog: RwLock::new(FeedAgentCatalog::default()),
            #[cfg(feature = "chain")]
            chain: Arc::new(roko_chain::chain_state::ChainState::default()),
            runtime_feeds,
            feed_bus_bridge,
            #[cfg(feature = "groups")]
            groups,
            worker_callback_token: std::env::var("ROKO_WORKER_CALLBACK_TOKEN")
                .ok()
                .filter(|s| !s.is_empty()),
            live_agent_output: AtomicBool::new(false),
            local_access: LocalAccess::new(None),
            showcase_bundles: crate::routes::showcase::bundles::BundleCache::default(),
            showcase_idle: crate::showcase::idle::IdleTracker::new(chrono::Utc::now()),
            endpoint: std::sync::OnceLock::new(),
            job_execution,
        })
    }

    /// Build chain client + wallet from the `[chain]` config section.
    /// Returns `(None, None)` when chain is disabled or `chain.rpc_url` is not set.
    #[cfg(feature = "alloy-backend")]
    fn init_chain(
        config: &RokoConfig,
    ) -> (Option<Arc<AlloyChainClient>>, Option<Arc<AlloyChainWallet>>) {
        if !config.chain.enabled {
            tracing::info!("chain subsystem disabled via config");
            return (None, None);
        }

        let rpc_url = match config.chain.rpc_url.as_deref() {
            Some(url) if !url.is_empty() => url,
            _ => return (None, None),
        };

        let client = match AlloyChainClient::http(rpc_url) {
            Ok(c) => {
                tracing::info!(rpc_url, "chain client connected");
                Some(Arc::new(c))
            }
            Err(e) => {
                tracing::warn!(rpc_url, error = %e, "failed to create chain client");
                None
            }
        };

        let wallet = config
            .chain
            .wallet_key
            .as_deref()
            .filter(|k| !k.is_empty())
            .and_then(|key| {
                let chain_id = config.chain.chain_id.unwrap_or(31337);
                match AlloyChainWallet::from_hex_key(rpc_url, key, chain_id) {
                    Ok(w) => {
                        tracing::info!(address = %w.address_typed(), "chain wallet loaded");
                        Some(Arc::new(w))
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "failed to create chain wallet");
                        None
                    }
                }
            });

        (client, wallet)
    }

    /// Return a cloneable `Arc<MetricRegistry>` for passing into dispatch helpers
    /// that do not hold a full `AppState` reference.
    #[must_use]
    pub fn metrics_sink(&self) -> Arc<MetricRegistry> {
        Arc::clone(&self.metrics)
    }

    /// Load the current config snapshot.
    #[must_use]
    pub fn load_roko_config(&self) -> Arc<RokoConfig> {
        self.roko_config.load_full()
    }

    /// Atomically swap in a new config snapshot.
    pub fn store_roko_config(&self, roko_config: RokoConfig) {
        self.roko_config.store(Arc::new(roko_config));
    }

    /// Record the settings serve took from its command line, which every
    /// config it loads again from disk keeps (bug-3eec27).
    pub fn set_config_overrides(&self, overrides: ConfigOverrides) {
        self.config_overrides.store(Arc::new(overrides));
    }

    /// The settings serve took from its command line ([`ConfigOverrides`]).
    #[must_use]
    pub fn config_overrides(&self) -> Arc<ConfigOverrides> {
        self.config_overrides.load_full()
    }

    /// Record the listener and authentication boundary selected during server
    /// startup. This state is intentionally independent from hot-reloaded
    /// configuration because neither the bound socket nor installed middleware
    /// changes when `roko.toml` is reloaded.
    pub fn configure_listener_security(&self, bind: &str, auth_enabled: bool) {
        self.listener_security.configure(bind, auth_enabled);
    }

    /// Whether the listener is bound to a loopback address, as recorded at startup.
    pub fn listener_is_loopback(&self) -> bool {
        self.listener_security.bound_to_loopback()
    }

    /// Record who this server is once its listener is bound (gap-fb1594).
    /// The first record wins.
    pub fn set_endpoint(&self, endpoint: crate::endpoint::ServeEndpoint) {
        let _ = self.endpoint.set(endpoint);
    }

    /// Who this server is and where it listens; `None` before its listener
    /// is bound, and for a server started without the builder.
    pub fn endpoint(&self) -> Option<&crate::endpoint::ServeEndpoint> {
        self.endpoint.get()
    }

    /// Record the effective live-agent-output level chosen at startup.
    ///
    /// Called once from `ServerBuilder::start_background` after the bind
    /// address is resolved and the trust rule applied.
    pub fn configure_live_agent_output(&self, setting: LiveAgentOutput) {
        self.live_agent_output.store(
            matches!(setting, LiveAgentOutput::Trusted),
            Ordering::Release,
        );
    }

    /// Return the effective live-agent-output level for this server instance.
    pub fn effective_live_agent_output(&self) -> LiveAgentOutput {
        if self.live_agent_output.load(Ordering::Acquire) {
            LiveAgentOutput::Trusted
        } else {
            LiveAgentOutput::ToolSteps
        }
    }

    /// Whether private run-observability routes are protected by loopback
    /// binding or authentication middleware installed at router construction.
    pub(crate) fn run_observability_allowed(&self) -> bool {
        self.listener_security.observability_allowed()
    }

    /// Return a reference-counted handle to the per-model gateway counters,
    /// creating a fresh entry when the model is seen for the first time.
    pub async fn gateway_counters_for(&self, model_slug: &str) -> Arc<GatewayModelCounters> {
        {
            let map = self.gateway_model_counters.read().await;
            if let Some(c) = map.get(model_slug) {
                return Arc::clone(c);
            }
        }
        let mut map = self.gateway_model_counters.write().await;
        Arc::clone(
            map.entry(model_slug.to_owned())
                .or_insert_with(|| Arc::new(GatewayModelCounters::new())),
        )
    }

    /// Publish the current job list to the StateHub so dashboard consumers
    /// (TUI, REST, SSE) see an up-to-date marketplace view after any mutation.
    pub fn refresh_jobs_in_state_hub(&self) {
        let jobs = crate::scan_marketplace_jobs(&self.workdir);
        self.state_hub
            .publish(roko_core::DashboardEvent::MarketplaceJobsUpdated { jobs });
    }

    /// Initiate graceful shutdown: cancel all work and stop supervised processes.
    pub async fn shutdown(&self) {
        tracing::info!("server shutdown initiated");
        self.connector_runtime.shutdown().await;
        match self.save_cascade_router().await {
            Ok(true) => tracing::info!(
                path = %self.layout.cascade_router_path().display(),
                "CascadeRouter saved on shutdown"
            ),
            Ok(false) => {}
            Err(err) => tracing::warn!(error = %err, "failed to save CascadeRouter on shutdown"),
        }
        if let Err(err) = self.save_snapshot().await {
            tracing::warn!(error = %err, "failed to save server state on shutdown");
        }
        self.cancel.cancel();
        self.supervisor.shutdown_all().await;
        self.event_bus.publish(ServerEvent::ServerShutdown);
    }

    fn snapshot_path(&self) -> PathBuf {
        self.workdir
            .join(".roko")
            .join("state")
            .join("server-state.json")
    }

    /// Save the shared cascade router through its journal: a merge into
    /// `cascade-router.json` that keeps what other processes saved
    /// (bug-9c88ac) and folds the journaled observations it now holds.
    ///
    /// Returns `false` when no router is loaded.
    pub async fn save_cascade_router(&self) -> Result<bool, roko_learn::LearnError> {
        let Some(router) = self.cascade_router.read().await.clone() else {
            return Ok(false);
        };
        self.cascade_journal.save(&router)?;
        Ok(true)
    }

    /// Persist discovered agents and template run records to disk (atomic write).
    pub async fn save_snapshot(&self) -> anyhow::Result<()> {
        let agents: HashMap<String, DiscoveredAgent> = self.discovered_agents.read().await.clone();
        let runs: HashMap<String, Vec<TemplateRunRecord>> = self.template_runs.read().await.clone();
        let snapshot = ServerStateSnapshot {
            discovered_agents: agents,
            template_runs: runs,
        };
        let json = serde_json::to_string_pretty(&snapshot)?;
        let target = self.snapshot_path();
        let parent = target
            .parent()
            .ok_or_else(|| anyhow::anyhow!("invalid snapshot path"))?;
        tokio::fs::create_dir_all(parent).await?;
        let tmp = target.with_extension("json.tmp");
        tokio::fs::write(&tmp, json).await?;
        tokio::fs::rename(&tmp, &target).await?;
        tracing::debug!(path = %target.display(), "server state snapshot saved");
        Ok(())
    }

    /// Restore discovered agents and template run records from disk.
    pub async fn restore_snapshot(&self) -> anyhow::Result<()> {
        let path = self.snapshot_path();
        let data = match tokio::fs::read_to_string(&path).await {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tracing::debug!("no server state snapshot found; starting fresh");
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        };
        let snapshot: ServerStateSnapshot = serde_json::from_str(&data)?;
        {
            let mut agents = self.discovered_agents.write().await;
            for (id, agent) in snapshot.discovered_agents {
                agents.entry(id).or_insert(agent);
            }
        }
        {
            let mut runs = self.template_runs.write().await;
            for (name, records) in snapshot.template_runs {
                runs.entry(name).or_insert(records);
            }
        }
        tracing::info!(path = %path.display(), "restored server state from snapshot");
        Ok(())
    }

    /// Persist the current workspace registry to `.roko/workspaces.json`.
    ///
    /// Takes a brief read-lock snapshot of the map, then writes outside the lock.
    pub async fn persist_workspace_registry(&self) -> anyhow::Result<()> {
        let snapshot: BTreeMap<String, WorkspaceInfo> = {
            let map = self.ephemeral_workspaces.read().await;
            map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
        };
        let registry = WorkspaceRegistry {
            workspaces: snapshot,
        };
        let json = serde_json::to_string_pretty(&registry)
            .map_err(|e| anyhow::anyhow!("serialize workspace registry: {e}"))?;
        let path = workspace_registry_path_for(&self.workdir);
        roko_core::io::atomic_write_bytes_async(&path, json.as_bytes())
            .await
            .map_err(|e| anyhow::anyhow!("write workspace registry: {e}"))?;
        Ok(())
    }

    /// Insert a workspace into the in-memory map and persist to disk.
    ///
    /// On persistence failure the entry is removed from the map and an error
    /// is returned so the caller can clean up the directory.
    pub async fn insert_workspace(&self, info: WorkspaceInfo) -> anyhow::Result<()> {
        let id = info.id.clone();
        {
            let mut map = self.ephemeral_workspaces.write().await;
            map.insert(id.clone(), info);
        }
        if let Err(e) = self.persist_workspace_registry().await {
            // Rollback: remove the entry we just inserted.
            let mut map = self.ephemeral_workspaces.write().await;
            map.remove(&id);
            return Err(e);
        }
        Ok(())
    }

    /// Remove a workspace from the in-memory map and persist to disk.
    ///
    /// Returns the removed entry on success. On persistence failure the entry
    /// is reinserted and an error is returned.
    pub async fn remove_workspace(&self, id: &str) -> anyhow::Result<Option<WorkspaceInfo>> {
        let removed = {
            let mut map = self.ephemeral_workspaces.write().await;
            map.remove(id)
        };
        if removed.is_some() {
            if let Err(e) = self.persist_workspace_registry().await {
                // Rollback: reinsert the removed entry.
                if let Some(ref info) = removed {
                    let mut map = self.ephemeral_workspaces.write().await;
                    map.insert(id.to_owned(), info.clone());
                }
                return Err(e);
            }
        }
        Ok(removed)
    }

    /// Look up a workspace by ID.
    pub async fn get_workspace_info(&self, id: &str) -> Option<WorkspaceInfo> {
        let map = self.ephemeral_workspaces.read().await;
        map.get(id).cloned()
    }

    /// Update `last_accessed_at` for a workspace and persist.
    ///
    /// Returns `None` if the workspace does not exist.
    pub async fn touch_workspace(&self, id: &str) -> anyhow::Result<Option<WorkspaceInfo>> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let updated = {
            let mut map = self.ephemeral_workspaces.write().await;
            match map.get_mut(id) {
                Some(ws) => {
                    ws.last_accessed_at = now;
                    Some(ws.clone())
                }
                None => None,
            }
        };
        if updated.is_some() {
            // Best-effort persist; don't fail the request over a touch.
            let _ = self.persist_workspace_registry().await;
        }
        Ok(updated)
    }

    /// Insert or update a discovery entry and return the stored snapshot.
    pub async fn upsert_discovered_agent(
        &self,
        registration: AgentRegistrationRecord,
    ) -> DiscoveredAgent {
        let now = now_unix_secs();
        let stored = {
            let mut agents = self.discovered_agents.write().await;
            let entry = agents
                .entry(registration.agent_id.clone())
                .or_insert_with(|| DiscoveredAgent {
                    agent_id: registration.agent_id.clone(),
                    label: registration.label.clone(),
                    process_id: registration.process_id,
                    owner: registration.owner.clone(),
                    registered_at: now,
                    last_seen_at: now,
                    endpoints: registration.endpoints.clone(),
                    card_uri: registration.card_uri.clone(),
                    capabilities: registration.capabilities.clone(),
                    domain_tags: registration.domain_tags.clone(),
                    tier: registration.tier.clone(),
                    model: registration.model.clone(),
                    reputation: registration.reputation,
                    skills: registration.skills.clone(),
                    past_jobs_completed: registration.past_jobs_completed,
                    max_concurrent_jobs: registration.max_concurrent_jobs,
                    token_hash: None,
                    token_expires_at: None,
                    status: "registered".to_string(),
                    proxy_token: None,
                });

            entry.label = registration.label.or_else(|| entry.label.clone());
            entry.process_id = registration.process_id.or(entry.process_id);
            if !registration.owner.is_empty() {
                entry.owner = registration.owner;
            }
            if registration.endpoints.rest.is_some() {
                entry.endpoints.rest = registration.endpoints.rest;
            }
            if registration.endpoints.websocket.is_some() {
                entry.endpoints.websocket = registration.endpoints.websocket;
            }
            if registration.endpoints.a2a.is_some() {
                entry.endpoints.a2a = registration.endpoints.a2a;
            }
            if registration.endpoints.mcp.is_some() {
                entry.endpoints.mcp = registration.endpoints.mcp;
            }
            if registration.card_uri.is_some() {
                entry.card_uri = registration.card_uri;
            }
            if !registration.capabilities.is_empty() {
                entry.capabilities = registration.capabilities;
            }
            if !registration.domain_tags.is_empty() {
                entry.domain_tags = registration.domain_tags;
            }
            if registration.tier.is_some() {
                entry.tier = registration.tier;
            }
            if registration.model.is_some() {
                entry.model = registration.model;
            }
            if registration.reputation > 0 {
                entry.reputation = registration.reputation;
            }
            if !registration.skills.is_empty() {
                entry.skills = registration.skills;
            }
            if registration.past_jobs_completed > 0 {
                entry.past_jobs_completed = registration.past_jobs_completed;
            }
            if registration.max_concurrent_jobs > 0 {
                entry.max_concurrent_jobs = registration.max_concurrent_jobs;
            }
            entry.last_seen_at = now;
            entry.status = "registered".to_string();
            entry.clone()
        };
        self.invalidate_aggregator_cache().await;
        // Publish agent registration to StateHub so the TUI sees it immediately.
        self.state_hub
            .publish(roko_core::DashboardEvent::AgentSpawned {
                agent_id: stored.agent_id.clone(),
                plan_id: String::new(),
                task_id: String::new(),
                attempt: 0,
                role: stored
                    .label
                    .clone()
                    .unwrap_or_else(|| stored.agent_id.clone()),
                model: stored.model.clone().unwrap_or_default(),
                provider: String::new(),
            });
        stored
    }

    /// List all known discovery entries.
    pub async fn list_discovered_agents(&self) -> Vec<DiscoveredAgent> {
        self.discovered_agents
            .read()
            .await
            .values()
            .cloned()
            .collect()
    }

    /// Fetch one discovery entry.
    pub async fn discovered_agent(&self, agent_id: &str) -> Option<DiscoveredAgent> {
        self.discovered_agents.read().await.get(agent_id).cloned()
    }

    /// Store a refreshed discovery entry.
    pub async fn store_discovered_agent(&self, agent: DiscoveredAgent) {
        {
            self.discovered_agents
                .write()
                .await
                .insert(agent.agent_id.clone(), agent);
        }
        self.invalidate_aggregator_cache().await;
    }

    /// Return a public token status snapshot for an agent.
    pub async fn agent_token_status(&self, agent_id: &str) -> Option<AgentTokenStatus> {
        self.discovered_agent(agent_id)
            .await
            .map(|agent| AgentTokenStatus {
                agent_id: agent.agent_id,
                exists: agent.token_hash.is_some(),
                expires_at: agent.token_expires_at,
            })
    }

    /// Issue or rotate the bearer token for an agent.
    pub async fn rotate_agent_token(&self, agent_id: &str) -> Option<IssuedAgentToken> {
        let mut agents = self.discovered_agents.write().await;
        let agent = agents.get_mut(agent_id)?;

        let raw = format!("{}{}", Uuid::new_v4(), Uuid::new_v4());
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw.as_bytes());
        let mut hasher = Sha256::new();
        hasher.update(token.as_bytes());
        let digest = hasher.finalize();
        let expires_at = chrono::Utc::now() + chrono::Duration::hours(24);

        agent.token_hash = Some(base64::engine::general_purpose::STANDARD_NO_PAD.encode(digest));
        agent.token_expires_at = Some(expires_at);
        agent.proxy_token = Some(token.clone());

        Some(IssuedAgentToken {
            agent_id: agent_id.to_string(),
            token,
            expires_at,
        })
    }

    /// Fetch a cached JSON payload when it is still fresh.
    pub async fn cached_json(&self, key: &str) -> Option<serde_json::Value> {
        let cache = self.aggregator_cache.read().await;
        let entry = cache.get(key)?;
        if entry.expires_at > Instant::now() {
            Some(entry.value.clone())
        } else {
            None
        }
    }

    /// Store a cached JSON payload with a time-to-live.
    pub async fn put_cached_json(
        &self,
        key: impl Into<String>,
        ttl: Duration,
        value: serde_json::Value,
    ) {
        self.aggregator_cache.write().await.insert(
            key.into(),
            CachedJsonValue {
                expires_at: Instant::now() + ttl,
                value,
            },
        );
    }

    /// Find a supervised process by its label (agent_id).
    ///
    /// Returns `(ProcessId, os_pid, uptime)` if a matching handle is found.
    pub async fn find_process_by_label(
        &self,
        label: &str,
    ) -> Option<(ProcessId, Option<u32>, Duration)> {
        let entries = self.supervisor.list().await;
        let pid = entries
            .iter()
            .find(|(_, l)| l == label)
            .map(|(pid, _)| *pid)?;

        let active_pids = self.supervisor.active_pids().await;
        let os_pid = active_pids
            .iter()
            .find(|(_, l)| l == label)
            .map(|(p, _)| *p);

        // Approximate uptime from server start — the supervisor tracks per-handle
        // uptime internally but we don't expose it through the list API.
        let uptime = self.started_at.elapsed();
        Some((pid, os_pid, uptime))
    }

    /// Clear short-lived aggregator projections after discovery changes.
    pub async fn invalidate_aggregator_cache(&self) {
        self.aggregator_cache
            .write()
            .await
            .retain(|key, _| !key.starts_with("aggregator:"));
    }

    /// Remove completed/failed handles from active collections (§15.6).
    ///
    /// Should be called periodically (e.g. from a background interval task)
    /// to prevent unbounded memory growth from accumulated handles. A
    /// finished operation's status stays readable after its handle goes:
    /// the kept record of finished operations holds it (bug-a0f01e).
    pub async fn gc_completed_handles(&self) {
        self.active_runs
            .write()
            .await
            .retain(|_, handle| !handle.handle.is_finished());
        // A plan run that ended keeps its handle for a while, so its status
        // route still reports how it ended (G43).
        let now = chrono::Utc::now();
        self.active_plans.write().await.retain(|_, handle| {
            handle.is_live()
                || handle.status.finished_at.is_some_and(|finished_at| {
                    now.signed_duration_since(finished_at).num_seconds()
                        < FINISHED_PLAN_RUN_RETENTION_SECS
                })
        });
        self.operations
            .write()
            .await
            .retain(|_, handle| !handle.handle.is_finished());
    }

    /// How many runs wait in the queues, plan and prompt runs together.
    pub fn queued_runs(&self) -> usize {
        let plans = self
            .plan_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len();
        let prompts = self
            .prompt_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len();
        plans + prompts
    }

    /// Run `run_id`'s place in the queue, 1 being next: plan and prompt runs
    /// wait in one order, oldest first (decision 9105, gap-9a8d66). `None`
    /// when no queued run has that id.
    pub fn queue_position(&self, run_id: &str) -> Option<usize> {
        let plans = self
            .plan_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let prompts = self
            .prompt_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (mut plan, mut prompt) = (plans.iter().peekable(), prompts.iter().peekable());
        let mut position = 0;
        loop {
            // Each queue keeps its own order; between them the older run goes first.
            let next = match (plan.peek(), prompt.peek()) {
                (Some(p), Some(q)) if p.queued_at <= q.queued_at => {
                    plan.next().map(|p| p.spec.run_id.as_str())
                }
                (Some(_), Some(_)) | (None, Some(_)) => prompt.next().map(|q| q.run_id.as_str()),
                (Some(_), None) => plan.next().map(|p| p.spec.run_id.as_str()),
                (None, None) => return None,
            };
            position += 1;
            if next == Some(run_id) {
                return Some(position);
            }
        }
    }

    /// Take the oldest waiting run, of either kind, off its queue.
    pub fn pop_queued_run(&self) -> Option<QueuedRun> {
        let mut plans = self
            .plan_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut prompts = self
            .prompt_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let plan_first = match (plans.front(), prompts.front()) {
            (Some(plan), Some(prompt)) => plan.queued_at <= prompt.queued_at,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => return None,
        };
        if plan_first {
            plans.pop_front().map(QueuedRun::Plan)
        } else {
            prompts.pop_front().map(QueuedRun::Prompt)
        }
    }

    /// The number of plan runs still going. The handle of a run that ended
    /// stays in `active_plans` for a while (G43) and is not counted.
    pub async fn live_plan_runs(&self) -> usize {
        self.active_plans
            .read()
            .await
            .values()
            .filter(|handle| handle.is_live())
            .count()
    }
}

/// Serializable snapshot of server state that survives restarts.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ServerStateSnapshot {
    /// Discovery registry entries.
    #[serde(default)]
    pub discovered_agents: HashMap<String, DiscoveredAgent>,
    /// Template run outcome records.
    #[serde(default)]
    pub template_runs: HashMap<String, Vec<TemplateRunRecord>>,
}

/// Shared `.roko/signals.jsonl` persistence path.
pub struct SignalStore {
    root: PathBuf,
    substrate: OnceCell<Arc<FileSubstrate>>,
    telemetry: roko_runtime::StateHubSender,
    mutations: Mutex<()>,
}

impl SignalStore {
    /// Create a new store rooted at the `.roko/` directory.
    #[must_use]
    pub fn new(root: PathBuf, telemetry: roko_runtime::StateHubSender) -> Self {
        Self {
            root,
            substrate: OnceCell::new(),
            telemetry,
            mutations: Mutex::new(()),
        }
    }

    async fn substrate(&self) -> anyhow::Result<Arc<FileSubstrate>> {
        let substrate = self
            .substrate
            .get_or_try_init(|| async {
                FileSubstrate::open(self.root.clone()).await.map(Arc::new)
            })
            .await?;
        Ok(Arc::clone(substrate))
    }

    /// Persist a signal through the normal file-backed substrate path.
    /// Returns the canonical stored content hash and whether this call created it.
    ///
    /// # Errors
    ///
    /// Returns an error if the backing [`FileSubstrate`] cannot be opened or
    /// if the signal cannot be appended to the `.roko/signals.jsonl` store.
    pub async fn put(&self, signal: Signal) -> anyhow::Result<(roko_core::ContentHash, bool)> {
        let _mutation = self.mutations.lock().await;
        let substrate = self.substrate().await?;
        let (signal, created) = substrate.put_if_absent(signal).await?;
        let signal_ref = signal.id;
        if !created {
            return Ok((signal_ref, false));
        }
        let signal_id = signal_ref.to_hex();
        let tier = signal_tier(signal.status);
        self.emit_telemetry(ObservableEvent::SignalCreated(signal));
        self.emit_telemetry(ObservableEvent::MemoryStored {
            signal: signal_id,
            tier: tier.to_string(),
        });
        Ok((signal_ref, true))
    }

    /// Promote one existing Signal through an exact monotonic tier transition.
    ///
    /// Returns `Ok(None)` when the Signal is absent. Successful mutations are
    /// durably appended before `SignalPromoted` is emitted; invalid or repeated
    /// transitions return an error and emit nothing.
    pub async fn promote(
        &self,
        signal_id: &roko_core::ContentHash,
        target: SignalStatus,
        min_score: f32,
        min_age_secs: u64,
        min_accesses: u32,
    ) -> anyhow::Result<Option<Signal>> {
        let _mutation = self.mutations.lock().await;
        let substrate = self.substrate().await?;
        let Some(mut signal) = substrate.get(signal_id).await? else {
            return Ok(None);
        };
        let old = signal.status;
        match target {
            SignalStatus::Transient => anyhow::bail!("signals cannot be promoted to transient"),
            SignalStatus::Working => signal.promote_to_working(min_score)?,
            SignalStatus::Consolidated => signal.promote_to_consolidated()?,
            SignalStatus::Persistent => {
                signal.promote_to_persistent(min_age_secs, min_accesses)?;
            }
        }
        if !substrate.replace_existing(signal.clone()).await? {
            anyhow::bail!(
                "signal disappeared during promotion: {}",
                signal_id.to_hex()
            );
        }
        self.emit_telemetry(ObservableEvent::SignalPromoted(
            signal_id.to_hex(),
            signal_tier(old).to_string(),
            signal_tier(signal.status).to_string(),
        ));
        Ok(Some(signal))
    }

    /// Permanently prune one non-persistent Signal from hot storage.
    ///
    /// Returns `false` for an absent Signal, making retries idempotent. The
    /// event is emitted only after durable compaction succeeds.
    pub async fn prune(&self, signal_id: &roko_core::ContentHash) -> anyhow::Result<bool> {
        let _mutation = self.mutations.lock().await;
        let substrate = self.substrate().await?;
        if substrate
            .get(signal_id)
            .await?
            .is_some_and(|signal| signal.status == SignalStatus::Persistent)
        {
            anyhow::bail!("persistent signals cannot be pruned");
        }
        let removed = substrate.remove_ids_and_compact(&[*signal_id]).await?;
        if removed.is_empty() {
            return Ok(false);
        }
        self.emit_telemetry(ObservableEvent::SignalPruned(signal_id.to_hex()));
        Ok(true)
    }

    /// Archive aged non-persistent Signals, then prune their hot-store copies.
    ///
    /// Each `SignalPruned` event corresponds to an exact ID removed after the
    /// cold archive write has succeeded.
    pub async fn archive_aged(&self, max_age_ms: i64, batch_size: usize) -> anyhow::Result<usize> {
        use roko_core::{ColdStore, Context, Query};

        let _mutation = self.mutations.lock().await;
        let substrate = self.substrate().await?;
        let cutoff_ms = chrono::Utc::now().timestamp_millis() - max_age_ms;
        let candidates = substrate
            .query(&Query::all().until(cutoff_ms), &Context::now())
            .await?
            .into_iter()
            .filter(|signal| signal.status != SignalStatus::Persistent)
            .take(batch_size)
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return Ok(0);
        }
        let candidate_ids = candidates
            .iter()
            .map(|signal| signal.id)
            .collect::<Vec<_>>();
        let cold = roko_fs::ArchiveColdSubstrate::open(self.root.join("cold")).await?;
        cold.archive_batch(candidates).await?;
        let removed = substrate.remove_ids_and_compact(&candidate_ids).await?;
        for signal in &removed {
            self.emit_telemetry(ObservableEvent::SignalPruned(signal.id.to_hex()));
        }
        Ok(removed.len())
    }

    fn emit_telemetry(&self, event: ObservableEvent) {
        for error in self.telemetry.emit_observable(&event, &[LensScope::Global]) {
            tracing::warn!(%error, "signal-store telemetry delivery failed");
        }
    }
}

const fn signal_tier(status: SignalStatus) -> &'static str {
    match status {
        SignalStatus::Transient => "transient",
        SignalStatus::Working => "working",
        SignalStatus::Consolidated => "consolidated",
        SignalStatus::Persistent => "persistent",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::BTreeMap;

    // ── LocalAccess unit tests ────────────────────────────────────────────────

    #[test]
    fn launch_token_matches_correct_token() {
        let access = LocalAccess::new(Some("secret-launch-token".to_string()));
        assert!(access.launch_token_matches("secret-launch-token"));
        assert!(!access.launch_token_matches("wrong-token"));
        assert!(!access.launch_token_matches(""));
    }

    #[test]
    fn launch_token_matches_returns_false_when_no_token_configured() {
        let access = LocalAccess::new(None);
        assert!(!access.launch_token_matches("any-token"));
        assert!(!access.launch_token_matches(""));
    }

    #[test]
    fn session_create_validate_end_lifecycle() {
        let access = LocalAccess::new(None);

        let id = access.create_session();
        assert_eq!(id.len(), 64, "session ID must be 64 hex chars (32 bytes)");
        assert!(
            id.chars().all(|c| c.is_ascii_hexdigit()),
            "session ID must be lowercase hex"
        );

        assert!(
            access.session_valid(&id),
            "newly created session must be valid"
        );

        let removed = access.end_session(&id);
        assert!(removed, "end_session must return true for a live session");
        assert!(
            !access.session_valid(&id),
            "ended session must no longer be valid"
        );
    }

    #[test]
    fn end_session_returns_false_for_unknown_session() {
        let access = LocalAccess::new(None);
        assert!(
            !access.end_session("0000000000000000000000000000000000000000000000000000000000000000"),
            "end_session must return false when session does not exist"
        );
    }

    #[test]
    fn multiple_sessions_are_independent() {
        let access = LocalAccess::new(None);
        let id1 = access.create_session();
        let id2 = access.create_session();

        assert_ne!(id1, id2, "two sessions must have different IDs");
        assert!(access.session_valid(&id1));
        assert!(access.session_valid(&id2));

        access.end_session(&id1);
        assert!(!access.session_valid(&id1), "first session should be gone");
        assert!(
            access.session_valid(&id2),
            "second session must be unaffected"
        );
    }

    /// 9322: a session expires after its idle TTL unless used, and after its absolute TTL however
    /// often it is used; each use slides the idle expiry.
    #[test]
    fn session_expires_after_idle_ttl() {
        let access = LocalAccess::new(None);
        let grant = SessionGrant {
            scope: "showcase".to_string(),
            ttl_secs: Some(100),
            idle_ttl_secs: Some(10),
            generation: None,
            max_sessions: None,
        };
        let start = chrono::Utc::now();
        let at = |secs| start + chrono::TimeDelta::seconds(secs);
        let live = |id: &str, secs| {
            matches!(
                access.authenticate_session(id, at(secs)),
                SessionLookup::Live { .. }
            )
        };

        let idle = access.create_scoped_session(&grant, start);
        assert!(live(&idle, 9));
        // The use at 9 s slid the idle expiry to 19 s.
        assert!(live(&idle, 18));
        assert!(!live(&idle, 29));

        let busy = access.create_scoped_session(&grant, start);
        for secs in (5..100).step_by(5) {
            assert!(live(&busy, secs), "{secs}");
        }
        assert_eq!(
            access.authenticate_session(&busy, at(100)),
            SessionLookup::Missing
        );
    }

    /// A capped scope drops its oldest session to make room; other scopes keep theirs.
    #[test]
    fn session_cap_drops_the_oldest_of_its_scope() {
        let access = LocalAccess::new(None);
        let grant = SessionGrant {
            max_sessions: Some(2),
            ..SessionGrant::showcase(
                &roko_core::config::showcase::ShowcaseSessionConfig::default(),
                None,
            )
        };
        let start = chrono::Utc::now();
        let admin = access.create_session();
        let first = access.create_scoped_session(&grant, start);
        let second = access.create_scoped_session(&grant, start + chrono::TimeDelta::seconds(1));
        let third = access.create_scoped_session(&grant, start + chrono::TimeDelta::seconds(2));

        assert!(!access.session_valid(&first));
        assert!(access.session_valid(&second));
        assert!(access.session_valid(&third));
        assert!(access.session_valid(&admin));
    }

    // ── (existing tests continue below) ─────────────────────────────────────

    use roko_core::{Body, Kind, LensConfig, LensRegistry, ObservableEventKind, TelemetryObserve};
    use roko_runtime::{LensExecutor, LensQueueConfig};
    use tempfile::tempdir;
    use tokio::task::JoinSet;

    use crate::deploy::manual::ManualBackend;
    use crate::runtime::NoOpRuntime;

    struct RecordingSignalLens {
        seen: Arc<std::sync::Mutex<Vec<ObservableEvent>>>,
    }

    #[async_trait::async_trait]
    impl TelemetryObserve for RecordingSignalLens {
        async fn observe(&self, event: &ObservableEvent) -> roko_core::Result<Vec<Signal>> {
            self.seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(event.clone());
            Ok(Vec::new())
        }

        fn observes(&self) -> &[ObservableEventKind] {
            const OBSERVES: &[ObservableEventKind] = &[ObservableEventKind::SignalLifecycle];
            OBSERVES
        }

        fn scope(&self) -> LensScope {
            LensScope::Global
        }
    }

    #[tokio::test]
    async fn arcswap_config_supports_concurrent_reads_during_swap() {
        let tempdir = tempdir().expect("tempdir");
        let mut initial = RokoConfig::default();
        initial.server.port = 4000;

        let state = Arc::new(
            AppState::new(
                tempdir.path().to_path_buf(),
                Arc::new(NoOpRuntime),
                initial,
                Arc::new(ManualBackend::default()),
            )
            .expect("AppState::new"),
        );

        let mut readers = JoinSet::new();
        for _ in 0..8 {
            let state = Arc::clone(&state);
            readers.spawn(async move {
                for _ in 0..256 {
                    let config = state.load_roko_config();
                    let port = config.server.port;
                    assert!(port == 4000 || port == 5000);
                    tokio::task::yield_now().await;
                }
            });
        }

        let mut updated = state.load_roko_config().as_ref().clone();
        updated.server.port = 5000;
        state.store_roko_config(updated);

        while let Some(result) = readers.join_next().await {
            result.expect("reader task");
        }

        assert_eq!(state.load_roko_config().server.port, 5000);
    }

    #[test]
    fn listener_security_is_not_reclassified_by_config_reload_snapshots() {
        let tempdir = tempdir().expect("tempdir");
        let mut initial = RokoConfig::default();
        initial.server.bind = "0.0.0.0".to_string();
        initial.serve.auth.enabled = false;
        let state = AppState::new(
            tempdir.path().to_path_buf(),
            Arc::new(NoOpRuntime),
            initial,
            Arc::new(ManualBackend::default()),
        )
        .expect("AppState::new");

        state.configure_listener_security("0.0.0.0", false);
        assert!(!state.run_observability_allowed());

        let mut reloaded = state.load_roko_config().as_ref().clone();
        reloaded.server.bind = "127.0.0.1".to_string();
        reloaded.serve.auth.enabled = true;
        state.store_roko_config(reloaded);
        assert!(
            !state.run_observability_allowed(),
            "reload cannot claim a public listener became loopback or gained middleware"
        );

        state.configure_listener_security("127.0.0.1", false);
        assert!(state.run_observability_allowed());
        let mut reloaded = state.load_roko_config().as_ref().clone();
        reloaded.server.bind = "0.0.0.0".to_string();
        state.store_roko_config(reloaded);
        assert!(
            state.run_observability_allowed(),
            "reload cannot claim an existing loopback listener became public"
        );
    }

    #[test]
    fn state_hub_construction_applies_resolved_history_retention() {
        let tempdir = tempdir().expect("tempdir");
        let mut config = RokoConfig::default();
        config.statehub.history_retention = "2h".to_string();

        let hub = AppState::state_hub_for_workdir_with_config(tempdir.path(), &config);

        assert_eq!(
            hub.projection_history_retention(),
            std::time::Duration::from_secs(2 * 60 * 60)
        );
    }

    #[tokio::test]
    async fn signal_store_emits_created_and_memory_stored_to_live_lens_runtime() {
        let tempdir = tempdir().expect("tempdir");
        let hub = roko_runtime::StateHub::default_capacity();
        let mut registry = LensRegistry::new();
        registry
            .register(LensConfig {
                name: "memory-drift".to_string(),
                block: "roko:drift-lens@1".to_string(),
                scope: "global".to_string(),
                params: BTreeMap::new(),
            })
            .expect("register DriftLens");
        let queue = LensExecutor::from_registry(&registry, hub.sender())
            .expect("construct Lens runtime")
            .into_queued("signal-store-test", LensQueueConfig::default())
            .expect("queue Lens runtime");
        let store = SignalStore::new(tempdir.path().to_path_buf(), hub.sender());
        let signal = Signal::builder(Kind::Task)
            .body(Body::text("persist me"))
            .build();

        store.put(signal).await.expect("persist signal");

        assert!(queue.wait_idle(Duration::from_secs(2)).await);
        let snapshot = queue.snapshot();
        assert_eq!(snapshot.queue.enqueued, 2);
        assert_eq!(snapshot.queue.processed, 2);
        assert_eq!(snapshot.queue.failed_dispatches, 0);
        assert!(hub.get_projection("knowledge_health").is_some());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn signal_store_emits_exact_mutations_without_duplicate_lifecycle_events() {
        let tempdir = tempdir().expect("tempdir");
        let hub = roko_runtime::StateHub::default_capacity();
        let mut registry = LensRegistry::new();
        registry
            .register_with_observes(
                LensConfig {
                    name: "signal-lifecycle-recorder".to_string(),
                    block: "test:signal-lifecycle-recorder".to_string(),
                    scope: "global".to_string(),
                    params: BTreeMap::new(),
                },
                vec![ObservableEventKind::SignalLifecycle],
            )
            .expect("register signal recorder");
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut executor = LensExecutor::new(registry)
            .expect("construct Lens runtime")
            .with_projection(hub.sender());
        executor
            .register(
                "signal-lifecycle-recorder",
                Arc::new(RecordingSignalLens {
                    seen: Arc::clone(&seen),
                }),
            )
            .expect("attach signal recorder");
        let queue = executor
            .into_queued("signal-lifecycle-test", LensQueueConfig::default())
            .expect("queue Lens runtime");
        let store = SignalStore::new(tempdir.path().to_path_buf(), hub.sender());
        let signal = Signal::builder(Kind::Task)
            .body(Body::text("mutate me once"))
            .build();

        let (signal_ref, created) = store.put(signal.clone()).await.expect("create signal");
        assert!(created);
        let (duplicate_ref, duplicate_created) =
            store.put(signal.clone()).await.expect("deduplicate create");
        assert_eq!(duplicate_ref, signal_ref);
        assert!(!duplicate_created);
        let promoted = store
            .promote(&signal_ref, SignalStatus::Working, 0.1, 0, 0)
            .await
            .expect("promote signal")
            .expect("signal exists");
        assert_eq!(promoted.status, SignalStatus::Working);
        assert!(
            store
                .promote(&signal_ref, SignalStatus::Working, 0.1, 0, 0)
                .await
                .is_err(),
            "a repeated tier transition must not emit"
        );
        assert!(store.prune(&signal_ref).await.expect("prune signal"));
        assert!(!store.prune(&signal_ref).await.expect("deduplicate prune"));

        assert!(queue.wait_idle(Duration::from_secs(2)).await);
        let observations = seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert_eq!(observations.len(), 3);
        assert!(
            matches!(&observations[0], ObservableEvent::SignalCreated(created) if created.id == signal_ref)
        );
        assert!(matches!(
            &observations[1],
            ObservableEvent::SignalPromoted(id, old, new)
                if id == &signal_ref.to_hex() && old == "transient" && new == "working"
        ));
        assert!(matches!(
            &observations[2],
            ObservableEvent::SignalPruned(id) if id == &signal_ref.to_hex()
        ));
    }
}
