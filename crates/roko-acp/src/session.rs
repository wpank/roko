//! ACP session state management.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use chrono::{DateTime, Utc};
use roko_agent::rate_limit::{ProviderHealthChecker, ProviderRateLimiter};
use roko_compose::{PromptSurface, RoleSystemPromptSpec, TaskContext};
use roko_learn::{
    provider_health::ProviderHealthRegistry,
    spend_ceilings::{
        Ceiling, DailyCeiling, PlanCapScope, SessionCeiling, SpendGuard, SpendStop,
        plan_cap_scope_note, warn_plan_cap_scope_once,
    },
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::{Mutex, Notify};
use uuid::Uuid;

use crate::background::BackgroundWork;
use crate::mode::AcpMode;
use crate::types::{
    ClientCapabilities, CommandInput, ConfigOption, ConfigOptionType, ConfigOptionValue,
    McpServerConfig, ModeInfo, ModesInfo, ResolvedToolCapabilities, SESSION_NOT_FOUND,
    SessionBudgetStatus, SessionInfo, SessionListResult, SessionNewParams, SessionNewResult,
    SlashCommand,
};
use crate::workflow::WorkflowRun;

/// Shared handle to the active workflow run, updated by the runner in real time.
pub type SharedWorkflowRun = Arc<Mutex<Option<WorkflowRun>>>;

fn new_shared_run() -> SharedWorkflowRun {
    Arc::new(Mutex::new(None))
}

fn new_atomic_flag() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

fn new_notify() -> Arc<Notify> {
    Arc::new(Notify::new())
}

/// A lightweight cooperative cancellation token for ACP session work.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelToken {
    #[serde(skip, default = "new_atomic_flag")]
    cancelled: Arc<AtomicBool>,
    #[serde(skip, default = "new_notify")]
    notify: Arc<Notify>,
}

impl CancelToken {
    /// Creates a new uncancelled token.
    #[must_use]
    pub fn new() -> Self {
        Self {
            cancelled: new_atomic_flag(),
            notify: new_notify(),
        }
    }

    /// Marks the token as cancelled and wakes any waiters.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    /// Returns whether the token has been cancelled.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Waits until the token is cancelled.
    pub async fn cancelled(&self) {
        if self.is_cancelled() {
            return;
        }

        loop {
            let notified = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
            if self.is_cancelled() {
                return;
            }
        }
    }
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

/// Default provider for serde deserialization of old sessions missing the field.
fn default_provider() -> String {
    "anthropic".to_owned()
}

/// Maximum number of conversation turns to retain.
const MAX_HISTORY_TURNS: usize = 40;
/// Maximum total characters across all history turns.
const MAX_HISTORY_CHARS: usize = 64_000;
/// Maximum bytes per pinned file content (32 KiB).
const MAX_PINNED_FILE_BYTES: usize = 32 * 1024;

/// A file pinned into the session context, injected into every turn's system prompt.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinnedFile {
    /// URI identifying the pinned resource (e.g. file path or URL).
    pub uri: String,
    /// Content of the pinned file (truncated to 32 KiB).
    pub content: String,
    /// When this file was pinned.
    pub added_at: DateTime<Utc>,
}

/// A single turn in the conversation history.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationTurn {
    /// The role of this turn (user or assistant).
    pub role: TurnRole,
    /// The text content of this turn.
    pub content: String,
}

/// Role identifier for conversation turns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnRole {
    /// A user message.
    User,
    /// An assistant response.
    Assistant,
}

/// Session-scoped ACP configuration state.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionConfigState {
    /// Active agent interaction mode. A persisted session keeps its id.
    pub agent_mode: AcpMode,
    /// Selected provider key (maps to `[providers.*]` in roko.toml).
    #[serde(default = "default_provider")]
    pub provider: String,
    /// Selected model key (maps to `[models.*]` in roko.toml).
    pub model: String,
    /// Whether the provider or model was explicitly selected by the client.
    #[serde(default)]
    pub model_selection_explicit: bool,
    /// Effort level: low, medium, high, max.
    pub effort: String,
    /// Whether clippy gate is enabled.
    pub clippy_enabled: bool,
    /// Whether test gate is enabled.
    pub tests_enabled: bool,
    /// Workflow pipeline: none, express, standard, full, auto.
    pub workflow: String,
    /// Review strictness: none, quick, standard, thorough.
    pub review_strictness: String,
    /// Maximum pipeline retry iterations (1-3).
    pub max_iterations: u32,
}

impl Default for SessionConfigState {
    fn default() -> Self {
        Self {
            agent_mode: AcpMode::default(),
            provider: String::new(),
            model: String::new(),
            model_selection_explicit: false,
            effort: "medium".to_owned(),
            clippy_enabled: true,
            tests_enabled: true,
            workflow: "none".to_owned(),
            review_strictness: "none".to_owned(),
            max_iterations: 2,
        }
    }
}

impl SessionConfigState {
    /// Create config state from roko.toml values.
    pub fn from_roko_config(config: &roko_core::config::schema::RokoConfig) -> Self {
        Self::from_roko_config_with_warnings(config).0
    }

    /// Create config state and return non-fatal fallback warnings.
    pub fn from_roko_config_with_warnings(
        config: &roko_core::config::schema::RokoConfig,
    ) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let configured_default = config.agent.default_model.trim();
        let configured_model = (!configured_default.is_empty())
            .then(|| {
                config
                    .models
                    .get(configured_default)
                    .map(|profile| (configured_default, profile))
                    .or_else(|| {
                        let message = format!(
                            "agent.default_model '{}' is not declared in [models], using the first ready model",
                            configured_default
                        );
                        tracing::warn!("{message}");
                        warnings.push(message);
                        None
                    })
            })
            .flatten();

        let ready_configured = configured_model.and_then(|(key, profile)| {
            config
                .providers
                .get(&profile.provider)
                .filter(|provider| config.is_provider_available(provider))
                .map(|_| (key, profile))
                .or_else(|| {
                    let message = format!(
                        "agent.default_model '{}' uses provider '{}' which is not ready, using the first ready model",
                        key, profile.provider
                    );
                    tracing::warn!("{message}");
                    warnings.push(message);
                    None
                })
        });

        let selected_model = ready_configured
            .or_else(|| {
                config.models.iter().find_map(|(key, profile)| {
                    config
                        .providers
                        .get(&profile.provider)
                        .filter(|provider| config.is_provider_available(provider))
                        .map(|_| (key.as_str(), profile))
                })
            })
            .or_else(|| {
                config
                    .models
                    .iter()
                    .next()
                    .map(|(key, profile)| (key.as_str(), profile))
            });

        // Zero-config fallback: no [models] in config. Pick the first builtin
        // model whose provider API key is available in the environment.
        let (builtin_model_slug, builtin_provider_key) = if selected_model.is_none() {
            let providers = config.effective_providers();
            roko_core::config::model_registry::BUILTIN_MODELS
                .iter()
                .find_map(|builtin| {
                    providers
                        .values()
                        .any(|p| p.kind == builtin.provider_kind)
                        .then(|| {
                            warnings.push(format!(
                                "no [models] configured; using builtin '{}'",
                                builtin.slug
                            ));
                            let provider_key = providers
                                .iter()
                                .find(|(_, p)| p.kind == builtin.provider_kind)
                                .map(|(k, _)| k.clone())
                                .unwrap_or_else(|| builtin.provider_kind.label().to_owned());
                            (Some(builtin.slug.to_owned()), Some(provider_key))
                        })
                })
                .unwrap_or((None, None))
        } else {
            (None, None)
        };

        let default_model = selected_model
            .map(|(key, _)| key.to_owned())
            .or(builtin_model_slug)
            .unwrap_or_default();
        let default_provider = selected_model
            .map(|(_, profile)| profile.provider.clone())
            .or(builtin_provider_key)
            .or_else(|| config.providers.keys().next().cloned())
            .unwrap_or_default();
        let state = Self {
            agent_mode: AcpMode::default(),
            provider: default_provider,
            model: default_model,
            model_selection_explicit: false,
            effort: config.agent.default_effort.clone(),
            clippy_enabled: config.gates.clippy_enabled,
            tests_enabled: !config.gates.skip_tests,
            workflow: "none".to_owned(),
            review_strictness: "none".to_owned(),
            max_iterations: 2,
        };
        (state, warnings)
    }
}

/// ACP server-side session state.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpSession {
    /// Server-generated session identifier.
    pub session_id: String,
    /// Optional client-provided session name.
    pub session_name: Option<String>,
    /// Timestamp when the session was created.
    pub created_at: DateTime<Utc>,
    /// Session-scoped ACP configuration.
    pub config_state: SessionConfigState,
    /// Session-scoped client capabilities.
    pub client_capabilities: ClientCapabilities,
    /// Cooperative cancellation token for the active prompt.
    #[serde(default)]
    pub cancel_token: CancelToken,
    /// Whether a prompt is currently in flight for this session.
    #[serde(skip, default = "new_atomic_flag")]
    pub busy: Arc<AtomicBool>,
    /// Session-scoped MCP server attachments.
    pub mcp_servers: Vec<McpServerConfig>,
    /// Path to the `.mcp.json` config resolved during session creation.
    ///
    /// Populated by [`SessionManager::create_session`] via MCP auto-discovery
    /// so that prompt dispatch can pass a resolved path to the tool loop without
    /// re-scanning the filesystem on every turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_config_path: Option<PathBuf>,
    /// Current ACP configuration options.
    #[serde(default)]
    pub config_options: Vec<ConfigOption>,
    /// Non-fatal warnings from session creation or config fallback.
    #[serde(default)]
    pub warnings: Vec<String>,
    /// Multi-turn conversation history for context.
    #[serde(default)]
    pub conversation_history: Vec<ConversationTurn>,
    /// Active workflow run (if any pipeline is in progress or recently completed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_run: Option<WorkflowRun>,
    /// Shared handle to the live workflow run, updated by the runner in real time.
    /// Slash commands and status queries read from this handle.
    #[serde(skip, default = "new_shared_run")]
    pub shared_run: SharedWorkflowRun,
    /// Workspace CLAUDE.md content loaded once per session.
    #[serde(skip)]
    pub cached_conventions: Option<String>,
    /// Actions pre-granted via "always allow" for this session.
    /// Loaded from workspace trust at session creation; updated on "always allow" decisions.
    #[serde(skip, default)]
    pub always_allowed: HashSet<crate::types::PermissionAction>,
    /// Whether builtin tool definitions are sent to the model.
    #[serde(default = "default_true")]
    pub tools_enabled: bool,
    /// Files pinned into every turn's system prompt (session-scoped, not persisted to disk).
    #[serde(default)]
    pub pinned_context: Vec<PinnedFile>,
    /// Configured session cost ceiling in USD, `[budget] max_session_usd`;
    /// `None` means unlimited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_budget_usd: Option<f64>,
    /// Cost accumulated from completed ACP efficiency events.
    #[serde(default)]
    pub accumulated_cost_usd: f64,
    /// Prompts whose cost was never priced: the session's spend is then
    /// unknown, which refuses the next prompt under a cap (bug-6e4288).
    #[serde(default)]
    pub unpriced_prompts: usize,
    /// Runtime-scoped provider health shared by ACP sessions.
    #[serde(skip, default)]
    pub(crate) provider_health_registry: Option<Arc<ProviderHealthRegistry>>,
    /// Runtime-scoped configured RPM/TPM pool shared by ACP sessions.
    #[serde(skip, default)]
    pub(crate) provider_rate_limiter: Option<Arc<ProviderRateLimiter>>,
    /// Requests that arrived while a prompt ran. The server answers them, in
    /// arrival order, once the prompt finishes.
    #[serde(skip, default)]
    pub(crate) deferred_requests: Vec<crate::types::JsonRpcRequest>,
    /// Set while the server runs this session's prompt beside its request loop.
    /// That loop then reads stdin and routes the client's messages, so the
    /// prompt must not read it too.
    #[serde(skip, default)]
    pub(crate) inbound_routed: bool,
    /// Where the session's prompts put the work they start and do not wait
    /// for: the server's, under a [`SessionManager`], so the server can wait
    /// for it at shutdown.
    #[serde(skip, default)]
    pub(crate) background: BackgroundWork,
}

fn default_true() -> bool {
    true
}

/// The session cap `[budget] max_session_usd` sets, in USD; `None` when it
/// is off. A plan's ceiling caps plans alone (gap-027d52).
fn configured_session_budget(roko_config: &roko_core::config::schema::RokoConfig) -> Option<f64> {
    Ceiling::from_usd(roko_config.budget.max_session_usd).usd()
}

fn build_provider_rate_limiter(
    roko_config: &roko_core::config::schema::RokoConfig,
    health: &Arc<ProviderHealthRegistry>,
) -> Arc<ProviderRateLimiter> {
    let providers = roko_config.effective_providers();
    let health_checker: Arc<dyn ProviderHealthChecker> = Arc::clone(health) as Arc<_>;
    Arc::new(
        ProviderRateLimiter::from_provider_configs(
            roko_core::defaults::DEFAULT_PROVIDER_RPM,
            providers.iter(),
        )
        .with_health_registry(health_checker),
    )
}

impl AcpSession {
    /// Creates a new in-memory ACP session from client parameters and workspace config.
    #[must_use]
    pub fn new(params: SessionNewParams) -> Self {
        let config_state = SessionConfigState::default();
        let config_options = build_config_options(&config_state, &Default::default());
        Self {
            session_id: format!("sess_{}", Uuid::new_v4()),
            session_name: params.session_name,
            created_at: Utc::now(),
            config_state,
            client_capabilities: params.client_capabilities.unwrap_or_default(),
            cancel_token: CancelToken::new(),
            busy: new_atomic_flag(),
            mcp_servers: params.mcp_servers,
            mcp_config_path: None,
            config_options,
            warnings: Vec::new(),
            conversation_history: Vec::new(),
            active_run: None,
            shared_run: new_shared_run(),
            cached_conventions: None,
            always_allowed: HashSet::new(),
            tools_enabled: true,
            pinned_context: Vec::new(),
            cost_budget_usd: None,
            accumulated_cost_usd: 0.0,
            unpriced_prompts: 0,
            provider_health_registry: None,
            provider_rate_limiter: None,
            deferred_requests: Vec::new(),
            inbound_routed: false,
            background: BackgroundWork::new(),
        }
    }

    /// Creates a new session with config options derived from roko.toml.
    #[must_use]
    pub fn new_with_config(
        params: SessionNewParams,
        roko_config: &roko_core::config::schema::RokoConfig,
    ) -> Self {
        let SessionNewParams {
            session_name,
            client_capabilities,
            model,
            provider,
            effort,
            mcp_servers,
        } = params;
        let (mut config_state, mut warnings) =
            SessionConfigState::from_roko_config_with_warnings(roko_config);
        apply_session_new_overrides(
            &mut config_state,
            &mut warnings,
            roko_config,
            model.as_deref(),
            provider.as_deref(),
            effort.as_deref(),
        );
        validate_mcp_servers(&mcp_servers, &mut warnings);
        // A config that relied on the plan ceiling to cap its sessions is
        // told so once, here and in the log (gap-027d52).
        if let Some(note) = plan_cap_scope_note(&roko_config.budget, PlanCapScope::Session) {
            warn_plan_cap_scope_once(&roko_config.budget, PlanCapScope::Session);
            warnings.push(note);
        }
        let config_options = build_config_options(&config_state, roko_config);
        Self {
            session_id: format!("sess_{}", Uuid::new_v4()),
            session_name,
            created_at: Utc::now(),
            config_state,
            client_capabilities: client_capabilities.unwrap_or_default(),
            cancel_token: CancelToken::new(),
            busy: new_atomic_flag(),
            mcp_servers,
            mcp_config_path: None,
            config_options,
            warnings,
            conversation_history: Vec::new(),
            active_run: None,
            shared_run: new_shared_run(),
            cached_conventions: None,
            always_allowed: HashSet::new(),
            tools_enabled: true,
            pinned_context: Vec::new(),
            cost_budget_usd: configured_session_budget(roko_config),
            accumulated_cost_usd: 0.0,
            unpriced_prompts: 0,
            provider_health_registry: None,
            provider_rate_limiter: None,
            deferred_requests: Vec::new(),
            inbound_routed: false,
            background: BackgroundWork::new(),
        }
    }

    /// Load workspace CLAUDE.md content, truncated to 4096 characters.
    ///
    /// Returns `None` if the file does not exist or cannot be read.
    #[must_use]
    pub fn load_conventions(workdir: &std::path::Path) -> Option<String> {
        let claude_md = workdir.join("CLAUDE.md");
        std::fs::read_to_string(&claude_md)
            .ok()
            .map(|content| content.chars().take(4096).collect())
    }

    /// Check if an action has already been pre-granted for this session.
    #[must_use]
    pub fn is_pre_granted(&self, action: &crate::types::PermissionAction) -> bool {
        self.always_allowed.contains(action)
    }

    /// Record an "always allow" decision for this session.
    pub fn grant_always_allow(&mut self, action: crate::types::PermissionAction) {
        self.always_allowed.insert(action);
    }

    /// Load workspace-level trust from `.roko/trust/permissions.json`.
    #[must_use]
    pub fn load_workspace_trust(
        workdir: &std::path::Path,
    ) -> HashSet<crate::types::PermissionAction> {
        let path = roko_core::layout::RokoLayout::for_project(workdir).trust_permissions_path();
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|data| serde_json::from_str(&data).ok())
            .unwrap_or_default()
    }

    /// Persist workspace-level trust to `.roko/trust/permissions.json`.
    pub fn save_workspace_trust(
        workdir: &std::path::Path,
        trust: &HashSet<crate::types::PermissionAction>,
    ) -> Result<(), String> {
        let path = roko_core::layout::RokoLayout::for_project(workdir).trust_permissions_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                format!(
                    "failed to create trust directory {}: {error}",
                    parent.display()
                )
            })?;
        }
        let data = serde_json::to_string_pretty(trust)
            .map_err(|error| format!("failed to serialize workspace trust: {error}"))?;
        std::fs::write(&path, data).map_err(|error| {
            format!(
                "failed to write workspace trust {}: {error}",
                path.display()
            )
        })
    }

    /// Returns the session metadata used by `session/list`.
    #[must_use]
    pub fn info(&self) -> SessionInfo {
        SessionInfo {
            session_id: self.session_id.clone(),
            session_name: self.session_name.clone(),
            created_at: self.created_at.to_rfc3339(),
            budget_status: self.budget_status(),
        }
    }

    /// Returns the session payload used by `session/new` and `session/load`.
    #[must_use]
    pub fn new_result(&self) -> SessionNewResult {
        let options = if self.config_options.is_empty() {
            None
        } else {
            Some(self.config_options.clone())
        };
        // Compute the resolved tool capability flags so the client knows exactly
        // which tool types are active for this session without needing to
        // re-derive the server's intersection logic client-side.
        let perm = crate::bridge_events::cost::derive_acp_tool_capabilities(
            self.config_state.agent_mode,
            &self.client_capabilities,
            !self.mcp_servers.is_empty(),
            &self.always_allowed,
        );
        let resolved_tool_capabilities = ResolvedToolCapabilities {
            read: perm.read,
            write: perm.write,
            exec: perm.exec,
            git: perm.git,
            network: perm.network,
        };
        SessionNewResult {
            session_id: self.session_id.clone(),
            modes: Some(available_modes(self.config_state.agent_mode)),
            config_options: options,
            warnings: self.warnings.clone(),
            budget_status: self.budget_status(),
            resolved_tool_capabilities,
        }
    }

    /// Return the budget fields exposed on ACP session status surfaces. A
    /// session whose spend is unknown has nothing left.
    #[must_use]
    pub fn budget_status(&self) -> SessionBudgetStatus {
        let Some(limit) = self.cost_budget_usd else {
            return SessionBudgetStatus::default();
        };
        let spent = self.accumulated_cost_usd.max(0.0);
        let left = if self.unpriced_prompts > 0 {
            0.0
        } else {
            (limit - spent).max(0.0)
        };
        SessionBudgetStatus {
            cost_budget_usd: Some(limit),
            accumulated_cost_usd: Some(spent),
            budget_remaining_usd: Some(left),
        }
    }

    /// The session's spend so far under `[budget] max_session_usd`.
    fn session_ceiling(
        &self,
        roko_config: &roko_core::config::schema::RokoConfig,
    ) -> SessionCeiling {
        SessionCeiling::resumed(
            roko_config.budget.max_session_usd,
            self.accumulated_cost_usd.max(0.0),
            self.unpriced_prompts,
        )
    }

    /// Why the session admits no further prompt under `[budget]
    /// max_session_usd`, before the day's ceiling is read: its spend reached
    /// the cap, or is unknown.
    #[must_use]
    pub fn session_spend_stop(
        &self,
        roko_config: &roko_core::config::schema::RokoConfig,
    ) -> Option<SpendStop> {
        self.session_ceiling(roko_config).admit().err()
    }

    /// What one prompt's model calls are held to (bug-219ca7, bug-6e4288):
    /// the session's cap, with what it spent so far, and the workspace's
    /// daily ceiling.
    pub(crate) fn spend_guard(
        &mut self,
        workdir: &Path,
        roko_config: &roko_core::config::schema::RokoConfig,
    ) -> Arc<SpendGuard> {
        // The status the editor sees names the cap this prompt is held to.
        self.cost_budget_usd = configured_session_budget(roko_config);
        Arc::new(
            SpendGuard::new(DailyCeiling::for_workspace(workdir, &roko_config.budget))
                .with_session(Arc::new(self.session_ceiling(roko_config)))
                .with_turn_cap(roko_config.budget.max_turn_usd),
        )
    }

    /// Count a finished prompt's cost toward the session: `cost_usd`, or,
    /// unless `priced`, an unknown cost, which leaves the session's spend
    /// unknown (bug-6e4288).
    pub fn record_prompt_cost(&mut self, cost_usd: f64, priced: bool) {
        if priced && cost_usd.is_finite() && cost_usd >= 0.0 {
            self.accumulated_cost_usd += cost_usd;
        } else {
            self.unpriced_prompts = self.unpriced_prompts.saturating_add(1);
        }
    }

    /// Attach the runtime-scoped provider health and RPM/TPM state.
    pub(crate) fn attach_provider_runtime(
        &mut self,
        health: Arc<ProviderHealthRegistry>,
        limiter: Arc<ProviderRateLimiter>,
    ) {
        self.provider_health_registry = Some(health);
        self.provider_rate_limiter = Some(limiter);
    }

    /// Initialize canonical provider state for sessions constructed outside a
    /// [`SessionManager`] (principally embedded callers and tests).
    pub(crate) fn ensure_provider_runtime(
        &mut self,
        workdir: &Path,
        roko_config: &roko_core::config::schema::RokoConfig,
    ) {
        if self.provider_health_registry.is_some() && self.provider_rate_limiter.is_some() {
            return;
        }
        let health = Arc::new(ProviderHealthRegistry::load_or_new(
            &roko_core::layout::RokoLayout::for_project(workdir).provider_health_path(),
        ));
        let limiter = build_provider_rate_limiter(roko_config, &health);
        self.attach_provider_runtime(health, limiter);
    }

    /// The work the session's prompts started and did not wait for: their
    /// episodes' distillations and any dream. A caller that runs prompts
    /// itself, outside the server, can wait for it with
    /// [`BackgroundWork::finish`].
    #[must_use]
    pub fn background_work(&self) -> &BackgroundWork {
        &self.background
    }

    /// Returns the currently exposed ACP config options.
    #[must_use]
    pub fn config_options(&self) -> Vec<ConfigOption> {
        self.config_options.clone()
    }

    /// Marks the session prompt loop as cancelled.
    pub fn cancel(&mut self) {
        self.cancel_token.cancel();
        self.busy.store(false, Ordering::Release);
    }

    /// Marks the session prompt loop as running.
    pub fn begin_prompt(&mut self) {
        self.cancel_token = CancelToken::new();
        self.busy.store(true, Ordering::Release);
    }

    /// Atomically transition from idle to busy. Returns `false` if already busy.
    ///
    /// The `&mut self` receiver ensures exclusive access to the session from the
    /// sequential handler loop. The atomic CAS is still needed because `cancel()`
    /// can be called from a concurrent notification handler path.
    pub fn try_begin_prompt(&mut self) -> bool {
        if self
            .busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        self.cancel_token = CancelToken::new();
        true
    }

    /// Marks the session prompt loop as completed.
    pub fn finish_prompt(&mut self) {
        self.busy.store(false, Ordering::Release);
    }

    /// Returns whether the session currently has in-flight work.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    /// Pin a file into the session context. Content is truncated to 32 KiB.
    /// If a file with the same URI is already pinned, its content and timestamp are updated.
    pub fn pin_file(&mut self, uri: String, content: String) {
        let truncated: String = content.chars().take(MAX_PINNED_FILE_BYTES).collect();
        if let Some(existing) = self.pinned_context.iter_mut().find(|p| p.uri == uri) {
            existing.content = truncated;
            existing.added_at = Utc::now();
        } else {
            self.pinned_context.push(PinnedFile {
                uri,
                content: truncated,
                added_at: Utc::now(),
            });
        }
    }

    /// Remove a pinned file by URI. Returns `true` if the file was found and removed.
    pub fn unpin_file(&mut self, uri: &str) -> bool {
        let before = self.pinned_context.len();
        self.pinned_context.retain(|p| p.uri != uri);
        self.pinned_context.len() < before
    }

    /// Returns a snapshot of all currently pinned files.
    #[must_use]
    pub fn list_pinned(&self) -> &[PinnedFile] {
        &self.pinned_context
    }

    /// Switches the session to `mode`. A change of mode clears the
    /// conversation history.
    pub fn set_mode(&mut self, mode: AcpMode) {
        if self.config_state.agent_mode != mode {
            self.conversation_history.clear();
        }
        self.config_state.agent_mode = mode;
    }

    /// The session's system prompt, built like every roko system prompt
    /// through `RoleSystemPromptSpec`, for the editor surface: the editor
    /// identity of the role of the session's mode ([`AcpMode::role`]), the
    /// project conventions (`conventions`, else the cached ones), the working
    /// directory and session line as the domain layer, and the pinned files as
    /// the declared-files layer.
    #[must_use]
    pub fn build_system_prompt(
        &self,
        workdir: &std::path::Path,
        conventions: Option<&str>,
    ) -> String {
        let session_line = format!(
            "Working directory: {}\nSession: {} (mode: {}, model: {})",
            workdir.display(),
            self.session_id,
            self.config_state.agent_mode,
            self.config_state.model,
        );
        let mut task_context = TaskContext::new("").with_domain_notes(session_line);
        if !self.pinned_context.is_empty() {
            let pinned = self
                .pinned_context
                .iter()
                .map(|file| format!("### {}\n```\n{}\n```", file.uri, file.content))
                .collect::<Vec<_>>()
                .join("\n\n");
            task_context = task_context.with_file_context(pinned);
        }

        let mut spec =
            RoleSystemPromptSpec::new(self.config_state.agent_mode.role(), task_context, "")
                .with_surface(PromptSurface::Editor);
        let conventions = conventions
            .filter(|value| !value.trim().is_empty())
            .or_else(|| {
                self.cached_conventions
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
            });
        if let Some(conventions) = conventions {
            spec = spec.with_extra_conventions(conventions);
        }
        spec.build()
    }

    /// Records an answered prompt in the conversation history: the prompt as
    /// a user turn and its answer as an assistant turn, then trims.
    ///
    /// The history takes a prompt only with its answer, once it is answered,
    /// so the messages built for a prompt ([`Self::build_messages_array`])
    /// carry the earlier turns and then the prompt once (bug-33a513), and a
    /// prompt that was refused, failed or got no answer leaves no turn.
    pub fn push_exchange(&mut self, prompt: String, answer: String) {
        self.conversation_history.push(ConversationTurn {
            role: TurnRole::User,
            content: prompt,
        });
        self.conversation_history.push(ConversationTurn {
            role: TurnRole::Assistant,
            content: answer,
        });
        self.trim_history();
    }

    /// Trims conversation history to stay within turn count and character
    /// limits, oldest first, leaving a user turn at the front: an answer
    /// whose prompt was trimmed goes with it.
    fn trim_history(&mut self) {
        let total_chars =
            |history: &[ConversationTurn]| history.iter().map(|t| t.content.len()).sum::<usize>();
        while self.conversation_history.len() > MAX_HISTORY_TURNS
            || total_chars(&self.conversation_history) > MAX_HISTORY_CHARS
        {
            self.conversation_history.remove(0);
            while self
                .conversation_history
                .first()
                .is_some_and(|turn| turn.role == TurnRole::Assistant)
            {
                self.conversation_history.remove(0);
            }
        }
    }

    /// Builds a messages array for OpenAI-compatible APIs.
    #[must_use]
    pub fn build_messages_array(
        &self,
        system_prompt: &str,
        current_prompt: &str,
    ) -> Vec<serde_json::Value> {
        let mut messages = Vec::with_capacity(self.conversation_history.len() + 2);
        messages.push(serde_json::json!({
            "role": "system",
            "content": system_prompt
        }));
        for turn in &self.conversation_history {
            let role = match turn.role {
                TurnRole::User => "user",
                TurnRole::Assistant => "assistant",
            };
            messages.push(serde_json::json!({
                "role": role,
                "content": turn.content
            }));
        }
        messages.push(serde_json::json!({
            "role": "user",
            "content": current_prompt
        }));
        messages
    }

    /// Applies a config option update and refreshes the options list.
    pub fn update_config(
        &mut self,
        option_id: &str,
        new_value: &serde_json::Value,
        roko_config: &roko_core::config::schema::RokoConfig,
    ) -> Result<(), String> {
        match option_id {
            "provider" => {
                if let Some(s) = new_value.as_str() {
                    if !roko_config.providers.contains_key(s) {
                        self.config_options = build_config_options(&self.config_state, roko_config);
                        return Err(format!("unknown provider '{s}'"));
                    }
                    self.config_state.provider = s.to_owned();
                    self.config_state.model_selection_explicit = true;
                    // If the current model doesn't belong to the new provider,
                    // pick the first model for that provider.
                    let model_belongs = roko_config
                        .models
                        .get(&self.config_state.model)
                        .is_some_and(|p| p.provider == s);
                    if !model_belongs {
                        self.config_state.model =
                            first_model_for_provider(roko_config, s).unwrap_or_default();
                    }
                }
            }
            "model" => {
                if let Some(s) = new_value.as_str() {
                    let model_valid = roko_config
                        .models
                        .get(s)
                        .is_some_and(|profile| profile.provider == self.config_state.provider);
                    if !model_valid {
                        self.config_options = build_config_options(&self.config_state, roko_config);
                        return Err(format!(
                            "model '{}' is not declared for provider '{}'",
                            s, self.config_state.provider
                        ));
                    }
                    self.config_state.model = s.to_owned();
                    self.config_state.model_selection_explicit = true;
                }
            }
            "effort" => {
                if let Some(s) = new_value.as_str() {
                    if !matches!(s, "low" | "medium" | "high" | "max") {
                        self.config_options = build_config_options(&self.config_state, roko_config);
                        return Err(format!("invalid effort '{s}'"));
                    }
                    self.config_state.effort = s.to_owned();
                }
            }
            "clippy" => {
                if let Some(b) = new_value.as_bool() {
                    self.config_state.clippy_enabled = b;
                } else if let Some(s) = new_value.as_str() {
                    self.config_state.clippy_enabled = s == "on";
                }
            }
            "tests" => {
                if let Some(b) = new_value.as_bool() {
                    self.config_state.tests_enabled = b;
                } else if let Some(s) = new_value.as_str() {
                    self.config_state.tests_enabled = s == "on";
                }
            }
            "workflow" => {
                if let Some(s) = new_value.as_str() {
                    if !matches!(s, "none" | "express" | "standard" | "full" | "auto") {
                        self.config_options = build_config_options(&self.config_state, roko_config);
                        return Err(format!("invalid workflow '{s}'"));
                    }
                    self.config_state.workflow = s.to_owned();
                }
            }
            "review_strictness" => {
                if let Some(s) = new_value.as_str() {
                    self.config_state.review_strictness = s.to_owned();
                }
            }
            "max_iterations" => {
                if let Some(s) = new_value.as_str() {
                    if let Ok(n) = s.parse::<u32>() {
                        self.config_state.max_iterations = n.clamp(1, 3);
                    }
                } else if let Some(n) = new_value.as_u64() {
                    self.config_state.max_iterations = (n as u32).clamp(1, 3);
                }
            }
            _ => {
                self.config_options = build_config_options(&self.config_state, roko_config);
                return Err(format!("unknown config option '{option_id}'"));
            }
        }
        self.config_options = build_config_options(&self.config_state, roko_config);
        Ok(())
    }

    /// Reconcile persisted provider/model selections with the current config.
    pub fn revalidate_config_state(&mut self, roko_config: &roko_core::config::schema::RokoConfig) {
        self.cost_budget_usd = configured_session_budget(roko_config);
        let provider_valid = !self.config_state.provider.is_empty()
            && roko_config
                .providers
                .contains_key(&self.config_state.provider);
        if !provider_valid {
            let replacement = SessionConfigState::from_roko_config(roko_config);
            if self.config_state.provider != replacement.provider
                || self.config_state.model != replacement.model
            {
                tracing::info!(
                    old_provider = %self.config_state.provider,
                    old_model = %self.config_state.model,
                    new_provider = %replacement.provider,
                    new_model = %replacement.model,
                    "persisted ACP provider/model no longer valid, resetting to config defaults"
                );
            }
            self.config_state.provider = replacement.provider;
            self.config_state.model = replacement.model;
            self.config_state.model_selection_explicit = false;
            self.config_options = build_config_options(&self.config_state, roko_config);
            return;
        }

        let model_valid = roko_config
            .models
            .get(&self.config_state.model)
            .is_some_and(|profile| profile.provider == self.config_state.provider);
        if !model_valid {
            let replacement_model =
                first_model_for_provider(roko_config, &self.config_state.provider)
                    .unwrap_or_default();
            if self.config_state.model != replacement_model {
                tracing::info!(
                    provider = %self.config_state.provider,
                    old_model = %self.config_state.model,
                    new_model = %replacement_model,
                    "persisted ACP model no longer valid, resetting for provider"
                );
            }
            self.config_state.model = replacement_model;
            self.config_state.model_selection_explicit = false;
        }

        self.config_options = build_config_options(&self.config_state, roko_config);
    }
}

fn apply_session_new_overrides(
    state: &mut SessionConfigState,
    warnings: &mut Vec<String>,
    roko_config: &roko_core::config::schema::RokoConfig,
    model: Option<&str>,
    provider: Option<&str>,
    effort: Option<&str>,
) {
    if let Some(model_key) = model.map(str::trim).filter(|value| !value.is_empty()) {
        match roko_config.models.get(model_key) {
            Some(profile) => {
                state.model = model_key.to_owned();
                state.provider = profile.provider.clone();
                state.model_selection_explicit = true;
            }
            None => warnings.push(format!(
                "requested model '{}' is not declared in [models], using '{}'",
                model_key, state.model
            )),
        }
    }

    if let Some(provider_key) = provider.map(str::trim).filter(|value| !value.is_empty()) {
        if roko_config.providers.contains_key(provider_key) {
            state.provider = provider_key.to_owned();
            state.model_selection_explicit = true;
            let model_belongs = roko_config
                .models
                .get(&state.model)
                .is_some_and(|profile| profile.provider == provider_key);
            if !model_belongs {
                if let Some(model_key) = first_model_for_provider(roko_config, provider_key) {
                    if !state.model.is_empty() {
                        warnings.push(format!(
                            "requested provider '{}' does not serve model '{}', using '{}'",
                            provider_key, state.model, model_key
                        ));
                    }
                    state.model = model_key;
                } else {
                    warnings.push(format!(
                        "requested provider '{}' has no declared models",
                        provider_key
                    ));
                    state.model.clear();
                }
            }
        } else {
            warnings.push(format!(
                "requested provider '{}' is not declared in [providers], using '{}'",
                provider_key, state.provider
            ));
        }
    }

    if let Some(effort) = effort.map(str::trim).filter(|value| !value.is_empty()) {
        match effort {
            "low" | "medium" | "high" | "max" => state.effort = effort.to_owned(),
            _ => warnings.push(format!(
                "requested effort '{}' is invalid, using '{}'",
                effort, state.effort
            )),
        }
    }
}

/// Validate MCP server configurations at session creation time.
///
/// For stdio transports, checks that the command binary exists on `$PATH` or
/// as an absolute path. Pushes a warning for each server that will fail to
/// spawn so the IDE can surface the issue immediately rather than silently
/// dropping tools later.
fn validate_mcp_servers(servers: &[crate::types::McpServerConfig], warnings: &mut Vec<String>) {
    use crate::types::McpTransport;
    for server in servers {
        match &server.transport {
            McpTransport::Stdio { command, .. } => {
                let found = if command.contains('/') {
                    std::path::Path::new(command).exists()
                } else {
                    resolve_on_path(command)
                };
                if !found {
                    warnings.push(format!(
                        "MCP server '{}': command '{}' not found",
                        server.name, command,
                    ));
                }
            }
            McpTransport::Http { .. } => {}
        }
    }
}

/// Check whether `name` exists as an executable on `$PATH`.
fn resolve_on_path(name: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var)
        .map(|dir| dir.join(name))
        .any(|p| p.is_file())
}

fn first_model_for_provider(
    roko_config: &roko_core::config::schema::RokoConfig,
    provider_key: &str,
) -> Option<String> {
    roko_config
        .models
        .iter()
        .find(|(_, profile)| profile.provider == provider_key)
        .map(|(key, _)| key.clone())
}

/// Errors produced by [`SessionManager`].
#[derive(Debug, Error)]
pub enum SessionError {
    /// The requested ACP session is not present in memory.
    #[error("ACP session '{0}' was not found")]
    NotFound(String),
}

impl SessionError {
    fn _into_rpc_error(self) -> (i32, String) {
        match self {
            Self::NotFound(session_id) => (
                SESSION_NOT_FOUND,
                format!("ACP session '{session_id}' was not found"),
            ),
        }
    }
}

/// A session that a running prompt took out of the [`SessionManager`].
#[derive(Debug, Clone)]
struct TakenSession {
    /// The session as it was when taken, for listings.
    info: SessionInfo,
    /// The manager's config generation when it was taken.
    config_generation: u64,
}

/// In-memory store for ACP sessions.
///
/// The ACP stdio handler owns this manager on its request loop. A running
/// prompt owns its session: [`SessionManager::take_session`] hands it to the
/// prompt's task and [`SessionManager::insert_session`] puts it back.
#[derive(Debug, Clone)]
pub struct SessionManager {
    sessions: HashMap<String, AcpSession>,
    /// Sessions that a running prompt has taken out.
    taken: HashMap<String, TakenSession>,
    /// Counts config reloads, so that a session taken out during one catches up.
    config_generation: u64,
    /// Working directory inherited from AcpConfig.
    pub workdir: PathBuf,
    /// Loaded roko.toml configuration.
    pub roko_config: roko_core::config::schema::RokoConfig,
    /// Config source paths surfaced in the initialize response.
    pub config_sources: Vec<String>,
    /// Human-readable startup warnings surfaced in the initialize response.
    pub startup_warnings: Vec<String>,
    /// Canonical persisted provider circuit-breaker state shared by ACP sessions.
    pub provider_health_registry: Arc<ProviderHealthRegistry>,
    /// Canonical configured RPM/TPM pool shared by ACP sessions.
    pub provider_rate_limiter: Arc<ProviderRateLimiter>,
    /// The work every held session's prompts started and did not wait for,
    /// which the server waits for at shutdown.
    pub background: BackgroundWork,
}

impl SessionManager {
    /// Creates an empty session manager.
    #[must_use]
    pub fn new(workdir: PathBuf, roko_config: roko_core::config::schema::RokoConfig) -> Self {
        let provider_health_registry = Arc::new(ProviderHealthRegistry::load_or_new(
            &roko_core::layout::RokoLayout::for_project(&workdir).provider_health_path(),
        ));
        let provider_rate_limiter =
            build_provider_rate_limiter(&roko_config, &provider_health_registry);
        Self {
            sessions: HashMap::new(),
            taken: HashMap::new(),
            config_generation: 0,
            workdir,
            roko_config,
            config_sources: Vec::new(),
            startup_warnings: Vec::new(),
            provider_health_registry,
            provider_rate_limiter,
            background: BackgroundWork::new(),
        }
    }

    /// Replace the loaded config used for new sessions and prompt dispatch.
    pub fn replace_roko_config(&mut self, roko_config: roko_core::config::schema::RokoConfig) {
        let providers_changed = self.roko_config.providers != roko_config.providers;
        self.roko_config = roko_config;
        self.config_generation += 1;
        if providers_changed {
            self.provider_rate_limiter =
                build_provider_rate_limiter(&self.roko_config, &self.provider_health_registry);
        }
        for session in self.sessions.values_mut() {
            session.revalidate_config_state(&self.roko_config);
            session.attach_provider_runtime(
                Arc::clone(&self.provider_health_registry),
                Arc::clone(&self.provider_rate_limiter),
            );
        }
    }

    /// Re-validate all active sessions against the current roko config.
    ///
    /// Call this periodically or on config-change notification to bring all
    /// sessions in sync with the current config. This is the poll-on-request
    /// companion to the file-watcher push model (which will use an async
    /// channel in a follow-on task).
    pub fn revalidate_all_sessions(&mut self) {
        for session in self.sessions.values_mut() {
            session.revalidate_config_state(&self.roko_config);
            session.attach_provider_runtime(
                Arc::clone(&self.provider_health_registry),
                Arc::clone(&self.provider_rate_limiter),
            );
        }
    }

    /// Snapshot each active session's current config options for notification.
    ///
    /// Returns `(session_id, config_options)` pairs. Used by the handler to
    /// push `config_option_update` notifications after a live config reload.
    #[must_use]
    pub fn active_session_config_options(&self) -> Vec<(String, Vec<crate::types::ConfigOption>)> {
        self.sessions
            .iter()
            .map(|(id, session)| (id.clone(), session.config_options()))
            .collect()
    }

    /// Creates and stores a new ACP session.
    pub fn create_session(&mut self, params: SessionNewParams) -> SessionNewResult {
        let mut session = AcpSession::new_with_config(params, &self.roko_config);
        session.attach_provider_runtime(
            Arc::clone(&self.provider_health_registry),
            Arc::clone(&self.provider_rate_limiter),
        );
        session.cached_conventions = AcpSession::load_conventions(&self.workdir);
        session.always_allowed = AcpSession::load_workspace_trust(&self.workdir);
        session.mcp_config_path = self.resolve_mcp_config_path();
        session.background = self.background.clone();
        let result = session.new_result();
        self.sessions.insert(session.session_id.clone(), session);
        result
    }

    /// Resolve the MCP config path for a new session.
    ///
    /// Checks (in order):
    /// 1. `roko.toml` `[agent].mcp_config` explicit path
    /// 2. The workdir's own `.mcp.json`, never a file above it or in `$HOME`
    ///
    /// Returns `None` if no config is found. Errors during discovery are logged
    /// and treated as "not found" so session creation is never blocked.
    fn resolve_mcp_config_path(&self) -> Option<PathBuf> {
        // 1. Explicit path from roko.toml agent config.
        if let Some(explicit) = &self.roko_config.agent.mcp_config {
            return Some(explicit.clone());
        }
        // 2. The workspace's own config.
        match roko_agent::mcp::workspace_mcp_config(&self.workdir) {
            Some(Ok((path, _config))) => Some(path),
            Some(Err(err)) => {
                tracing::debug!("MCP config discovery failed: {err}");
                None
            }
            None => None,
        }
    }

    /// Returns an immutable reference to a known session.
    #[must_use]
    pub fn get_session(&self, id: &str) -> Option<&AcpSession> {
        self.sessions.get(id)
    }

    /// Removes a session, for a prompt to own while it runs. Listings show it
    /// as it was until [`SessionManager::insert_session`] puts it back.
    pub fn take_session(&mut self, id: &str) -> Option<AcpSession> {
        let session = self.sessions.remove(id)?;
        let taken = TakenSession {
            info: session.info(),
            config_generation: self.config_generation,
        };
        self.taken.insert(session.session_id.clone(), taken);
        Some(session)
    }

    /// Puts back a session that [`SessionManager::take_session`] removed.
    ///
    /// Returns `true` when the config was reloaded while the session was out:
    /// the reload then applies to it now, as
    /// [`SessionManager::replace_roko_config`] applied it to the others.
    pub fn insert_session(&mut self, mut session: AcpSession) -> bool {
        let reloaded = self
            .taken
            .remove(&session.session_id)
            .is_some_and(|taken| taken.config_generation != self.config_generation);
        if reloaded {
            session.revalidate_config_state(&self.roko_config);
            session.attach_provider_runtime(
                Arc::clone(&self.provider_health_registry),
                Arc::clone(&self.provider_rate_limiter),
            );
        }
        self.sessions.insert(session.session_id.clone(), session);
        reloaded
    }

    /// Forgets a session that [`SessionManager::take_session`] removed and that
    /// will not come back. Its last persisted copy can still be loaded.
    pub fn forget_taken_session(&mut self, id: &str) {
        self.taken.remove(id);
    }

    /// Takes the requests that arrived while a session's prompt ran, in arrival
    /// order.
    pub fn drain_deferred_requests(&mut self) -> Vec<crate::types::JsonRpcRequest> {
        self.sessions
            .values_mut()
            .flat_map(|session| std::mem::take(&mut session.deferred_requests))
            .collect()
    }

    /// Returns a mutable reference to a known session.
    pub fn get_session_mut(&mut self, id: &str) -> Option<&mut AcpSession> {
        self.sessions.get_mut(id)
    }

    /// Lists all known sessions.
    #[must_use]
    pub fn list_sessions(&self) -> SessionListResult {
        let mut sessions: Vec<_> = self.sessions.values().map(AcpSession::info).collect();
        sessions.extend(self.taken.values().map(|taken| taken.info.clone()));
        sessions.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.session_id.cmp(&right.session_id))
        });
        SessionListResult { sessions }
    }

    /// Loads an existing session into the `session/new` response shape.
    /// Falls back to disk if not in memory.
    pub fn load_session(&mut self, id: &str) -> Result<SessionNewResult, (i32, String)> {
        if let Some(session) = self.sessions.get(id) {
            return Ok(session.new_result());
        }
        // Try loading from disk.
        if let Some(session) = self.load_from_disk(id) {
            let result = session.new_result();
            self.sessions.insert(session.session_id.clone(), session);
            return Ok(result);
        }
        Err((
            SESSION_NOT_FOUND,
            format!("ACP session '{id}' was not found"),
        ))
    }

    /// Persists a session to `.roko/sessions/{id}.json`.
    pub fn persist_session(&self, session_id: &str) {
        let Some(session) = self.sessions.get(session_id) else {
            return;
        };
        let sessions_dir =
            roko_core::layout::RokoLayout::for_project(&self.workdir).chat_sessions_dir();
        if let Err(e) = std::fs::create_dir_all(&sessions_dir) {
            tracing::warn!(error = %e, "failed to create sessions directory");
            return;
        }
        let path = sessions_dir.join(format!("{session_id}.json"));
        match serde_json::to_string_pretty(session) {
            Ok(json) => {
                if let Err(e) = std::fs::write(&path, json) {
                    tracing::warn!(path = %path.display(), error = %e, "failed to persist session");
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "failed to serialize session for persistence");
            }
        }
    }

    /// Attempts to load a session from disk.
    fn load_from_disk(&self, session_id: &str) -> Option<AcpSession> {
        let path = roko_core::layout::RokoLayout::for_project(&self.workdir)
            .chat_sessions_dir()
            .join(format!("{session_id}.json"));
        let data = std::fs::read_to_string(&path).ok()?;
        // A session that does not parse, one with a mode no editor can name
        // included, is not loaded.
        let mut session: AcpSession = match serde_json::from_str(&data) {
            Ok(session) => session,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "persisted ACP session is unreadable");
                return None;
            }
        };
        session.revalidate_config_state(&self.roko_config);
        session.attach_provider_runtime(
            Arc::clone(&self.provider_health_registry),
            Arc::clone(&self.provider_rate_limiter),
        );
        session.cached_conventions = AcpSession::load_conventions(&self.workdir);
        session.always_allowed = AcpSession::load_workspace_trust(&self.workdir);
        session.background = self.background.clone();
        Some(session)
    }

    /// Lists session IDs discovered on disk (not already in memory).
    fn discover_persisted_sessions(&self) -> Vec<AcpSession> {
        let sessions_dir =
            roko_core::layout::RokoLayout::for_project(&self.workdir).chat_sessions_dir();
        let entries = match std::fs::read_dir(&sessions_dir) {
            Ok(entries) => entries,
            Err(_) => return Vec::new(),
        };
        let mut discovered = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "json")
                && let Ok(data) = std::fs::read_to_string(&path)
                && let Ok(session) = serde_json::from_str::<AcpSession>(&data)
                && !self.sessions.contains_key(&session.session_id)
                && !self.taken.contains_key(&session.session_id)
            {
                discovered.push(session);
            }
        }
        discovered
    }

    /// Lists all known sessions (in-memory + persisted on disk).
    #[must_use]
    pub fn list_sessions_with_persisted(&self) -> SessionListResult {
        let mut sessions: Vec<_> = self.sessions.values().map(AcpSession::info).collect();
        sessions.extend(self.taken.values().map(|taken| taken.info.clone()));
        // Include persisted sessions not in memory.
        for session in self.discover_persisted_sessions() {
            sessions.push(session.info());
        }
        sessions.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.session_id.cmp(&right.session_id))
        });
        SessionListResult { sessions }
    }

    /// Closes a session: cancels any active work, persists, and removes from memory.
    pub fn close_session(&mut self, session_id: &str) {
        if let Some(session) = self.sessions.get_mut(session_id) {
            session.cancel();
        }
        self.persist_session(session_id);
        self.sessions.remove(session_id);
    }

    /// Removes persisted sessions older than `max_age`.
    pub fn gc_old_sessions(&self, max_age: chrono::Duration) {
        let sessions_dir =
            roko_core::layout::RokoLayout::for_project(&self.workdir).chat_sessions_dir();
        let entries = match std::fs::read_dir(&sessions_dir) {
            Ok(entries) => entries,
            Err(_) => return,
        };
        let cutoff = Utc::now() - max_age;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "json")
                && let Ok(data) = std::fs::read_to_string(&path)
                && let Ok(session) = serde_json::from_str::<AcpSession>(&data)
                && session.created_at < cutoff
            {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

/// Capitalize a model key for display: split on `-`, capitalize each segment, join with space.
/// Numbers are kept as-is. `"gemini-2-5-pro"` → `"Gemini 2 5 Pro"`.
fn capitalize_model_key(key: &str) -> String {
    key.split('-')
        .map(|seg| {
            let mut chars = seg.chars();
            match chars.next() {
                Some(c) if c.is_ascii_alphabetic() => {
                    let mut s = c.to_uppercase().to_string();
                    s.extend(chars);
                    s
                }
                _ => seg.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn provider_option_description(
    roko_config: &roko_core::config::schema::RokoConfig,
    provider: &roko_core::config::schema::ProviderConfig,
) -> Option<String> {
    if roko_config.is_provider_available(provider) {
        return Some("Ready".to_owned());
    }

    match provider.api_key_env.as_deref().map(str::trim) {
        Some(env_name) if !env_name.is_empty() => {
            Some(format!("API key env {env_name} is not set"))
        }
        None => Some("API key env is not configured".to_owned()),
        Some(_) => Some("Unavailable".to_owned()),
    }
}

fn build_config_options(
    state: &SessionConfigState,
    roko_config: &roko_core::config::schema::RokoConfig,
) -> Vec<ConfigOption> {
    // ── Provider options from [providers.*] in roko.toml, with availability status ──
    let mut provider_options: Vec<ConfigOptionValue> = roko_config
        .providers
        .iter()
        .map(|(key, provider)| ConfigOptionValue {
            value: key.clone(),
            name: capitalize_model_key(key),
            description: provider_option_description(roko_config, provider),
            ready: roko_config.is_provider_available(provider),
        })
        .collect();
    provider_options.sort_by(|a, b| a.value.cmp(&b.value));

    // ── Model options filtered by selected provider ──
    // Build full list first, then filter out unavailable models.
    // If ALL would be filtered, keep them all but marked as unavailable.
    let mut all_model_options: Vec<ConfigOptionValue> = roko_config
        .models
        .iter()
        .filter(|(_, profile)| profile.provider == state.provider)
        .map(|(key, profile)| {
            let provider_available = roko_config
                .providers
                .get(&profile.provider)
                .is_some_and(|provider| roko_config.is_provider_available(provider));
            ConfigOptionValue {
                value: key.clone(),
                name: capitalize_model_key(key),
                description: Some(format!(
                    "{} (max output: {})",
                    profile.slug,
                    profile.effective_max_output()
                )),
                ready: provider_available,
            }
        })
        .collect();
    all_model_options.sort_by(|a, b| a.value.cmp(&b.value));

    let available_model_options: Vec<ConfigOptionValue> = all_model_options
        .iter()
        .filter(|opt| opt.ready)
        .cloned()
        .collect();

    // If at least one model is available, show only available ones;
    // otherwise keep all (marked unavailable) so the dropdown isn't empty.
    let model_options = if available_model_options.is_empty() {
        all_model_options
    } else {
        available_model_options
    };

    vec![
        // 1. Provider
        ConfigOption {
            id: "provider".to_owned(),
            name: "Provider".to_owned(),
            option_type: ConfigOptionType::Select,
            category: "model".to_owned(),
            current_value: serde_json::Value::String(state.provider.clone()),
            description: Some("LLM provider".to_owned()),
            options: Some(provider_options),
        },
        // 2. Model (filtered by provider)
        ConfigOption {
            id: "model".to_owned(),
            name: "Model".to_owned(),
            option_type: ConfigOptionType::Select,
            category: "model".to_owned(),
            current_value: serde_json::Value::String(state.model.clone()),
            description: Some("Language model".to_owned()),
            options: Some(model_options),
        },
        // 3. Thinking (effort)
        ConfigOption {
            id: "effort".to_owned(),
            name: "Thinking".to_owned(),
            option_type: ConfigOptionType::Select,
            category: "thought_level".to_owned(),
            current_value: serde_json::Value::String(state.effort.clone()),
            description: Some("Reasoning depth".to_owned()),
            options: Some(vec![
                ConfigOptionValue {
                    value: "low".to_owned(),
                    name: "Quick".to_owned(),
                    description: Some("Minimal reasoning".to_owned()),
                    ready: true,
                },
                ConfigOptionValue {
                    value: "medium".to_owned(),
                    name: "Standard".to_owned(),
                    description: Some("Balanced reasoning".to_owned()),
                    ready: true,
                },
                ConfigOptionValue {
                    value: "high".to_owned(),
                    name: "Deep".to_owned(),
                    description: Some("Extended reasoning".to_owned()),
                    ready: true,
                },
                ConfigOptionValue {
                    value: "max".to_owned(),
                    name: "Max".to_owned(),
                    description: Some("Full reasoning depth".to_owned()),
                    ready: true,
                },
            ]),
        },
        // 4. Workflow
        ConfigOption {
            id: "workflow".to_owned(),
            name: "Workflow".to_owned(),
            option_type: ConfigOptionType::Select,
            category: "workflow".to_owned(),
            current_value: serde_json::Value::String(state.workflow.clone()),
            description: Some("Pipeline workflow for prompts".to_owned()),
            options: Some(vec![
                ConfigOptionValue {
                    value: "none".to_owned(),
                    name: "None".to_owned(),
                    description: Some("Single agent, no pipeline".to_owned()),
                    ready: true,
                },
                ConfigOptionValue {
                    value: "express".to_owned(),
                    name: "Express".to_owned(),
                    description: Some("Implement → gate → commit (fastest)".to_owned()),
                    ready: true,
                },
                ConfigOptionValue {
                    value: "standard".to_owned(),
                    name: "Standard".to_owned(),
                    description: Some("Implement → gate → review → commit".to_owned()),
                    ready: true,
                },
                ConfigOptionValue {
                    value: "full".to_owned(),
                    name: "Full".to_owned(),
                    description: Some(
                        "Strategy → implement → gate → multi-review → commit".to_owned(),
                    ),
                    ready: true,
                },
                ConfigOptionValue {
                    value: "auto".to_owned(),
                    name: "Auto".to_owned(),
                    description: Some("Select pipeline based on complexity".to_owned()),
                    ready: true,
                },
            ]),
        },
        // 5. Clippy
        ConfigOption {
            id: "clippy".to_owned(),
            name: "Clippy".to_owned(),
            option_type: ConfigOptionType::Select,
            category: "gates".to_owned(),
            current_value: serde_json::Value::String(
                if state.clippy_enabled { "on" } else { "off" }.to_owned(),
            ),
            description: Some("Run clippy gate after changes".to_owned()),
            options: Some(vec![
                ConfigOptionValue {
                    value: "on".to_owned(),
                    name: "On".to_owned(),
                    description: Some("Clippy validation enabled".to_owned()),
                    ready: true,
                },
                ConfigOptionValue {
                    value: "off".to_owned(),
                    name: "Off".to_owned(),
                    description: Some("Skip clippy".to_owned()),
                    ready: true,
                },
            ]),
        },
        // 6. Tests
        ConfigOption {
            id: "tests".to_owned(),
            name: "Tests".to_owned(),
            option_type: ConfigOptionType::Select,
            category: "gates".to_owned(),
            current_value: serde_json::Value::String(
                if state.tests_enabled { "on" } else { "off" }.to_owned(),
            ),
            description: Some("Run test gate after changes".to_owned()),
            options: Some(vec![
                ConfigOptionValue {
                    value: "on".to_owned(),
                    name: "On".to_owned(),
                    description: Some("Test validation enabled".to_owned()),
                    ready: true,
                },
                ConfigOptionValue {
                    value: "off".to_owned(),
                    name: "Off".to_owned(),
                    description: Some("Skip tests".to_owned()),
                    ready: true,
                },
            ]),
        },
    ]
}

fn slash_command(
    name: &str,
    description: &str,
    category: &str,
    hint: Option<&str>,
) -> SlashCommand {
    SlashCommand {
        name: name.to_owned(),
        description: description.to_owned(),
        category: Some(category.to_owned()),
        input: hint.map(|hint| CommandInput {
            hint: Some(hint.to_owned()),
        }),
    }
}

const BARE_MODE_COMMANDS: &[&str] = &[
    "status", "doctor", "config", "help", "research", "search", "analyze",
];

/// Auto-detect bare mode from workspace state.
///
/// - If `config_override` is `Some(true)` or `Some(false)`, use that value directly
///   (explicit `bare_mode = true/false` in config overrides auto-detect).
/// - Otherwise, auto-detect: if `.roko/` directory exists in `workdir` with workspace
///   state (signals, episodes, etc.) → full mode (`false`); if no meaningful `.roko/`
///   → bare mode (`true`), limiting commands to those appropriate for non-roko projects.
pub fn resolve_bare_mode(config_override: Option<bool>, workdir: &Path) -> bool {
    if let Some(explicit) = config_override {
        return explicit;
    }
    // Auto-detect from workspace state:
    // A roko workspace has `.roko/` with state content, or `roko.toml` at root.
    let layout = roko_core::layout::RokoLayout::for_project(workdir);
    let has_roko_dir = layout.root().is_dir()
        && (layout.state_dir().is_dir()
            || layout.signals_path().exists()
            || layout.engrams_path().exists() // legacy name
            || layout.episodes_path().exists());
    let has_config = workdir.join("roko.toml").is_file();

    // Full mode if this looks like a roko workspace, bare mode otherwise.
    !(has_roko_dir || has_config)
}

fn bare_mode_allows_command(name: &str) -> bool {
    BARE_MODE_COMMANDS.contains(&name)
}

/// Build the list of available slash commands.
///
/// In bare mode, commands that depend on Roko workspace state such as plans,
/// knowledge, dreams, and learning stores are hidden from IDE clients.
pub fn build_slash_commands(bare_mode: bool) -> Vec<SlashCommand> {
    let commands = vec![
        slash_command(
            "status",
            "Workspace status: signals, agents, runs, knowledge",
            "system",
            None,
        ),
        slash_command(
            "doctor",
            "Diagnose workspace bootstrap state",
            "system",
            None,
        ),
        slash_command("config", "Show roko.toml configuration", "system", None),
        slash_command(
            "models",
            "List available models with their status",
            "system",
            None,
        ),
        slash_command(
            "learn",
            "Learning state: episodes, routing, experiments, efficiency",
            "learning",
            None,
        ),
        slash_command(
            "research",
            "Deep research a topic with citations (Perplexity)",
            "research",
            Some("topic to research"),
        ),
        slash_command(
            "search",
            "Quick web search",
            "research",
            Some("search query"),
        ),
        slash_command("analyze", "Analyze execution data", "research", None),
        slash_command(
            "plan-list",
            "List all plans in the workspace",
            "planning",
            None,
        ),
        slash_command(
            "plan-show",
            "Show a specific plan",
            "planning",
            Some("plan name"),
        ),
        slash_command(
            "plan-generate",
            "Generate a plan from a prompt",
            "planning",
            Some("describe what to build..."),
        ),
        slash_command(
            "enhance-plan",
            "Improve a plan with research-backed task decomposition",
            "planning",
            Some("plan name under plans/"),
        ),
        slash_command(
            "plan-validate",
            "Lint tasks.toml without executing",
            "planning",
            Some("path to plan dir"),
        ),
        slash_command(
            "plan-run",
            "Execute a plan (orchestrate agents, gates, persistence)",
            "planning",
            Some("path to plan dir"),
        ),
        slash_command(
            "plan-resume",
            "Resume an interrupted plan run",
            "planning",
            Some("path to executor state"),
        ),
        slash_command(
            "run",
            "Run a prompt: one checked task, or a plan written first and then run",
            "implementation",
            Some("describe the task..."),
        ),
        slash_command(
            "agents",
            "List agents and their status",
            "implementation",
            None,
        ),
        slash_command(
            "agent-chat",
            "Interactive chat REPL with a specific agent",
            "implementation",
            Some("agent name"),
        ),
        slash_command(
            "agent-start",
            "Start a named agent",
            "implementation",
            Some("agent name"),
        ),
        slash_command(
            "agent-stop",
            "Stop a running agent",
            "implementation",
            Some("agent name"),
        ),
        slash_command(
            "review",
            "Review recent changes (git diff)",
            "verification",
            Some("focus area or 'all'"),
        ),
        slash_command("build", "cargo build --workspace", "verification", None),
        slash_command("test", "cargo test --workspace", "verification", None),
        slash_command(
            "clippy",
            "cargo clippy --workspace --no-deps -- -D warnings",
            "verification",
            None,
        ),
        slash_command(
            "fmt",
            "cargo +nightly fmt --all --check",
            "verification",
            None,
        ),
        slash_command(
            "gate",
            "Run full gate pipeline (compile + test + clippy + diff)",
            "verification",
            None,
        ),
        slash_command(
            "knowledge",
            "Query the durable knowledge store",
            "knowledge",
            Some("topic to search"),
        ),
        slash_command(
            "knowledge-stats",
            "Knowledge store statistics and health",
            "knowledge",
            None,
        ),
        slash_command(
            "knowledge-gc",
            "Garbage collect knowledge store",
            "knowledge",
            None,
        ),
        slash_command(
            "knowledge-backup",
            "Backup knowledge store",
            "knowledge",
            None,
        ),
        slash_command(
            "affect",
            "Show current Daimon affect state (PAD vector, behavioral state, confidence)",
            "knowledge",
            None,
        ),
        slash_command(
            "dream",
            "Run dream consolidation cycle (NREM -> REM -> integration)",
            "knowledge",
            None,
        ),
        slash_command(
            "dream-status",
            "Show latest dream consolidation report (insights, knowledge written, playbooks)",
            "knowledge",
            None,
        ),
        slash_command(
            "index",
            "Build or search code intelligence index",
            "implementation",
            Some("build | search <query> | stats"),
        ),
        slash_command(
            "explain",
            "Explain a codebase concept at 3 depth levels",
            "research",
            Some("topic"),
        ),
        slash_command(
            "replay",
            "Walk signal DAG by hash (episode replay)",
            "knowledge",
            Some("signal hash"),
        ),
        slash_command(
            "learn-router",
            "Inspect cascade router state and model routing",
            "learning",
            None,
        ),
        slash_command(
            "learn-episodes",
            "Recent episode log (agent turns + gate results)",
            "learning",
            None,
        ),
        slash_command(
            "learn-tune",
            "Tune adaptive thresholds (gates, routing, budget)",
            "learning",
            Some("gates | routing | budget"),
        ),
        slash_command("audit", "Plugin security audit", "system", None),
        slash_command(
            "workflow",
            "Workflow management: list/status/cancel/resume",
            "workflow",
            Some("list | status | cancel | resume"),
        ),
        slash_command(
            "express",
            "Run express pipeline: implement -> gate -> commit",
            "workflow",
            Some("prompt text"),
        ),
        slash_command(
            "full",
            "Run full pipeline: strategy -> implement -> gate -> multi-review -> commit",
            "workflow",
            Some("prompt text"),
        ),
        slash_command(
            "review-this",
            "Run review pipeline on current uncommitted changes",
            "workflow",
            None,
        ),
        slash_command(
            "pipeline",
            "Run a named workflow pipeline",
            "workflow",
            Some("pipeline name"),
        ),
        slash_command(
            "note",
            "Append a note to .roko/notes/ (capture ideas without leaving editor)",
            "system",
            Some("note text"),
        ),
        slash_command("help", "List all available commands", "help", None),
    ];

    if bare_mode {
        commands
            .into_iter()
            .filter(|command| bare_mode_allows_command(&command.name))
            .collect()
    } else {
        commands
    }
}

/// The modes `session/new` offers, with `current` selected.
fn available_modes(current: AcpMode) -> ModesInfo {
    ModesInfo {
        current_mode_id: current.id().to_owned(),
        available_modes: AcpMode::ALL
            .into_iter()
            .map(|mode| ModeInfo {
                id: mode.id().to_owned(),
                name: mode.name().to_owned(),
                description: mode.description().to_owned(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session_params(name: &str) -> SessionNewParams {
        SessionNewParams {
            session_name: Some(name.to_owned()),
            client_capabilities: None,
            model: None,
            provider: None,
            effort: None,
            mcp_servers: Vec::new(),
        }
    }

    fn option_values(options: &[ConfigOption], id: &str) -> Vec<String> {
        options
            .iter()
            .find(|option| option.id == id)
            .and_then(|option| option.options.as_ref())
            .map(|values| values.iter().map(|value| value.value.clone()).collect())
            .unwrap_or_default()
    }

    fn option_description(options: &[ConfigOption], id: &str, value: &str) -> Option<String> {
        options
            .iter()
            .find(|option| option.id == id)
            .and_then(|option| option.options.as_ref())
            .and_then(|values| values.iter().find(|item| item.value == value))
            .and_then(|item| item.description.clone())
    }

    fn config_with_provider_model(
        provider_key: &str,
        model_key: &str,
    ) -> roko_core::config::schema::RokoConfig {
        roko_core::config::schema::RokoConfig::from_toml(&format!(
            r#"
config_version = 2
schema_version = 2

[providers.{provider_key}]
kind = "openai_compat"
base_url = "https://example.test/v1"
api_key_env = ""

[models.{model_key}]
provider = "{provider_key}"
slug = "{model_key}-slug"
context_window = 8192
"#
        ))
        .expect("test config should parse")
    }

    fn config_with_missing_key_provider() -> roko_core::config::schema::RokoConfig {
        roko_core::config::schema::RokoConfig::from_toml(
            r#"
config_version = 2
schema_version = 2

[providers.missing-key-provider]
kind = "openai_compat"
base_url = "https://example.test/v1"
api_key_env = "ROKO_ACP_TEST_UNSET_PROVIDER_KEY"

[models.missing-key-model]
provider = "missing-key-provider"
slug = "missing-key-model-slug"
context_window = 8192
"#,
        )
        .expect("test config should parse")
    }

    fn config_with_two_providers() -> roko_core::config::schema::RokoConfig {
        roko_core::config::schema::RokoConfig::from_toml(
            r#"
config_version = 2
schema_version = 2

[agent]
default_model = "model-a"

[providers.provider-a]
kind = "openai_compat"
base_url = "https://a.example.test/v1"
api_key_env = ""

[providers.provider-b]
kind = "openai_compat"
base_url = "https://b.example.test/v1"
api_key_env = ""

[models.model-a]
provider = "provider-a"
slug = "model-a-slug"
context_window = 8192

[models.model-b]
provider = "provider-b"
slug = "model-b-slug"
context_window = 8192
"#,
        )
        .expect("test config should parse")
    }

    #[test]
    fn cost_budget_status_persists_and_blocks_when_exhausted() {
        let tmp = tempfile::tempdir().expect("create tempdir");
        let config =
            roko_core::config::schema::RokoConfig::from_toml("[budget]\nmax_session_usd = 1.25\n")
                .expect("parse budget config");
        let mut sessions = SessionManager::new(tmp.path().to_path_buf(), config.clone());
        let created = sessions.create_session(session_params("budgeted"));
        assert_eq!(created.budget_status.cost_budget_usd, Some(1.25));
        assert_eq!(created.budget_status.accumulated_cost_usd, Some(0.0));
        assert_eq!(created.budget_status.budget_remaining_usd, Some(1.25));

        let session_id = created.session_id;
        let session = sessions
            .get_session_mut(&session_id)
            .expect("created session");
        session.record_prompt_cost(0.40, true);
        assert_eq!(session.session_spend_stop(&config), None);
        assert!((session.budget_status().budget_remaining_usd.unwrap() - 0.85).abs() < 1e-9);
        sessions.persist_session(&session_id);
        drop(sessions);

        let mut resumed = SessionManager::new(tmp.path().to_path_buf(), config.clone());
        resumed
            .load_session(&session_id)
            .expect("load persisted session");
        let session = resumed
            .get_session_mut(&session_id)
            .expect("resumed session");
        assert!((session.accumulated_cost_usd - 0.40).abs() < 1e-9);
        session.record_prompt_cost(0.85, true);
        assert!(session.session_spend_stop(&config).is_some());
        assert_eq!(session.budget_status().budget_remaining_usd, Some(0.0));
        resumed.persist_session(&session_id);
        drop(resumed);

        let mut reloaded = SessionManager::new(tmp.path().to_path_buf(), config.clone());
        let result = reloaded
            .load_session(&session_id)
            .expect("reload exhausted session");
        assert!(
            (result
                .budget_status
                .accumulated_cost_usd
                .expect("configured accumulated cost")
                - 1.25)
                .abs()
                < 1e-9
        );
        assert_eq!(result.budget_status.budget_remaining_usd, Some(0.0));
        assert!(
            reloaded
                .get_session(&session_id)
                .expect("reloaded session")
                .session_spend_stop(&config)
                .is_some()
        );
    }

    /// bug-6e4288: a prompt whose cost was never priced leaves the session's
    /// spend unknown, which refuses the next prompt under a cap, and the
    /// unknown survives a resume. Without a cap it refuses nothing.
    #[test]
    fn an_unpriced_prompt_leaves_a_capped_session_unknown() {
        let tmp = tempfile::tempdir().expect("create tempdir");
        let config =
            roko_core::config::schema::RokoConfig::from_toml("[budget]\nmax_session_usd = 5.0\n")
                .expect("parse budget config");
        let mut sessions = SessionManager::new(tmp.path().to_path_buf(), config.clone());
        let session_id = sessions
            .create_session(session_params("unpriced"))
            .session_id;
        let session = sessions
            .get_session_mut(&session_id)
            .expect("created session");
        session.record_prompt_cost(0.0, false);
        let stop = session
            .session_spend_stop(&config)
            .expect("the session's spend is unknown");
        assert!(
            stop.to_string().contains("budget.max_session_usd"),
            "{stop}"
        );
        assert_eq!(session.budget_status().budget_remaining_usd, Some(0.0));
        sessions.persist_session(&session_id);
        drop(sessions);

        let mut resumed = SessionManager::new(tmp.path().to_path_buf(), config);
        resumed.load_session(&session_id).expect("load");
        let session = resumed.get_session(&session_id).expect("resumed session");
        let unlimited = roko_core::config::schema::RokoConfig::default();
        assert!(session.session_spend_stop(&unlimited).is_none());
    }

    #[test]
    fn cost_budget_unconfigured_is_unlimited_and_omitted() {
        let config = roko_core::config::schema::RokoConfig::default();
        let session = AcpSession::new_with_config(session_params("unlimited"), &config);
        assert!(session.session_spend_stop(&config).is_none());
        let value = serde_json::to_value(session.new_result()).expect("serialize session result");
        assert!(value.get("costBudgetUsd").is_none());
        assert!(value.get("accumulatedCostUsd").is_none());
        assert!(value.get("budgetRemainingUsd").is_none());
    }

    #[test]
    fn provider_runtime_state_is_shared_across_acp_sessions() {
        let tmp = tempfile::tempdir().expect("create tempdir");
        let mut sessions = SessionManager::new(
            tmp.path().to_path_buf(),
            roko_core::config::schema::RokoConfig::default(),
        );
        let first = sessions.create_session(session_params("first")).session_id;
        let second = sessions.create_session(session_params("second")).session_id;
        let first_health = sessions
            .get_session(&first)
            .and_then(|session| session.provider_health_registry.as_ref())
            .expect("first health");
        let second_health = sessions
            .get_session(&second)
            .and_then(|session| session.provider_health_registry.as_ref())
            .expect("second health");
        let first_limiter = sessions
            .get_session(&first)
            .and_then(|session| session.provider_rate_limiter.as_ref())
            .expect("first limiter");
        let second_limiter = sessions
            .get_session(&second)
            .and_then(|session| session.provider_rate_limiter.as_ref())
            .expect("second limiter");

        assert!(Arc::ptr_eq(first_health, second_health));
        assert!(Arc::ptr_eq(first_limiter, second_limiter));
        assert!(Arc::ptr_eq(
            first_health,
            &sessions.provider_health_registry
        ));
        assert!(Arc::ptr_eq(first_limiter, &sessions.provider_rate_limiter));
    }

    fn write_persisted_session(workdir: &std::path::Path, session: &AcpSession) {
        let sessions_dir = workdir.join(".roko").join("sessions");
        std::fs::create_dir_all(&sessions_dir).expect("create sessions dir");
        let path = sessions_dir.join(format!("{}.json", session.session_id));
        let json = serde_json::to_string_pretty(session).expect("serialize session");
        std::fs::write(path, json).expect("write session");
    }

    #[test]
    fn empty_config_does_not_offer_static_provider_or_model() {
        let session =
            AcpSession::new_with_config(session_params("empty-config"), &Default::default());
        let options = session.config_options();

        assert!(session.config_state.provider.is_empty());
        assert!(session.config_state.model.is_empty());
        assert!(option_values(&options, "provider").is_empty());
        assert!(option_values(&options, "model").is_empty());
        assert!(
            !options.iter().any(|option| {
                option
                    .options
                    .as_ref()
                    .is_some_and(|values| values.iter().any(|value| value.value == "anthropic"))
            }),
            "empty config must not invent an Anthropic provider"
        );
        assert!(
            !options.iter().any(|option| {
                option
                    .options
                    .as_ref()
                    .is_some_and(|values| values.iter().any(|value| value.value == "sonnet"))
            }),
            "empty config must not invent a Sonnet model"
        );
    }

    #[test]
    fn legacy_new_session_does_not_offer_static_provider_or_model() {
        let session = AcpSession::new(session_params("legacy-empty-config"));
        let options = session.config_options();

        assert!(session.config_state.provider.is_empty());
        assert!(session.config_state.model.is_empty());
        assert!(!session.config_state.model_selection_explicit);
        assert!(option_values(&options, "provider").is_empty());
        assert!(option_values(&options, "model").is_empty());
    }

    #[test]
    fn model_selection_explicit_defaults_false_for_older_serialized_state() {
        let mut serialized =
            serde_json::to_value(SessionConfigState::default()).expect("serialize config state");
        serialized
            .as_object_mut()
            .expect("config state should serialize as an object")
            .remove("modelSelectionExplicit");

        let restored: SessionConfigState =
            serde_json::from_value(serialized).expect("deserialize older config state");

        assert!(!restored.model_selection_explicit);
    }

    #[test]
    fn config_options_include_unavailable_configured_providers_with_status() {
        let config = config_with_missing_key_provider();
        let session = AcpSession::new_with_config(session_params("missing-key-provider"), &config);
        let options = session.config_options();

        assert_eq!(
            option_values(&options, "provider"),
            vec!["missing-key-provider".to_owned()]
        );
        assert_eq!(
            option_description(&options, "provider", "missing-key-provider").as_deref(),
            Some("API key env ROKO_ACP_TEST_UNSET_PROVIDER_KEY is not set")
        );
        assert_eq!(
            option_values(&options, "model"),
            vec!["missing-key-model".to_owned()]
        );
    }

    #[test]
    fn session_creation_tracks_only_valid_explicit_model_or_provider_selection() {
        let config = config_with_two_providers();

        let mut model_params = session_params("explicit-model");
        model_params.model = Some("model-b".to_owned());
        let model_session = AcpSession::new_with_config(model_params, &config);
        assert!(model_session.config_state.model_selection_explicit);
        assert_eq!(model_session.config_state.provider, "provider-b");
        assert_eq!(model_session.config_state.model, "model-b");

        let mut provider_params = session_params("explicit-provider");
        provider_params.provider = Some("provider-b".to_owned());
        let provider_session = AcpSession::new_with_config(provider_params, &config);
        assert!(provider_session.config_state.model_selection_explicit);
        assert_eq!(provider_session.config_state.provider, "provider-b");
        assert_eq!(provider_session.config_state.model, "model-b");

        let mut invalid_params = session_params("invalid-selection");
        invalid_params.model = Some("missing-model".to_owned());
        invalid_params.provider = Some("missing-provider".to_owned());
        let invalid_session = AcpSession::new_with_config(invalid_params, &config);
        assert!(!invalid_session.config_state.model_selection_explicit);
        assert_eq!(invalid_session.config_state.provider, "provider-a");
        assert_eq!(invalid_session.config_state.model, "model-a");
    }

    #[test]
    fn update_config_arms_explicit_selection_only_after_valid_updates() {
        let config = config_with_two_providers();
        let mut session = AcpSession::new_with_config(session_params("explicit-update"), &config);
        assert!(!session.config_state.model_selection_explicit);

        session
            .update_config(
                "provider",
                &serde_json::Value::String("missing-provider".to_owned()),
                &config,
            )
            .unwrap_err();
        assert!(!session.config_state.model_selection_explicit);

        session
            .update_config(
                "model",
                &serde_json::Value::String("missing-model".to_owned()),
                &config,
            )
            .unwrap_err();
        assert!(!session.config_state.model_selection_explicit);

        session
            .update_config(
                "model",
                &serde_json::Value::String("model-a".to_owned()),
                &config,
            )
            .expect("current model is a valid explicit selection");
        assert!(session.config_state.model_selection_explicit);

        session
            .update_config(
                "provider",
                &serde_json::Value::String("missing-provider".to_owned()),
                &config,
            )
            .unwrap_err();
        assert!(session.config_state.model_selection_explicit);

        let mut provider_session =
            AcpSession::new_with_config(session_params("explicit-provider-update"), &config);
        provider_session
            .update_config(
                "provider",
                &serde_json::Value::String("provider-b".to_owned()),
                &config,
            )
            .expect("configured provider is a valid explicit selection");
        assert!(provider_session.config_state.model_selection_explicit);
        assert_eq!(provider_session.config_state.provider, "provider-b");
        assert_eq!(provider_session.config_state.model, "model-b");
    }

    #[test]
    fn update_config_rejects_unknown_provider_selection() {
        let config = config_with_two_providers();
        let mut session = AcpSession::new_with_config(session_params("provider-update"), &config);

        let err = session
            .update_config(
                "provider",
                &serde_json::Value::String("missing-provider".to_owned()),
                &config,
            )
            .unwrap_err();

        assert!(err.contains("unknown provider"));
        assert_eq!(session.config_state.provider, "provider-a");
        assert_eq!(session.config_state.model, "model-a");
    }

    #[test]
    fn update_config_rejects_unknown_or_cross_provider_model_selection() {
        let config = config_with_two_providers();
        let mut session = AcpSession::new_with_config(session_params("model-update"), &config);

        let err = session
            .update_config(
                "model",
                &serde_json::Value::String("missing-model".to_owned()),
                &config,
            )
            .unwrap_err();
        assert!(err.contains("model 'missing-model'"));
        assert_eq!(session.config_state.model, "model-a");

        let err = session
            .update_config(
                "model",
                &serde_json::Value::String("model-b".to_owned()),
                &config,
            )
            .unwrap_err();
        assert!(err.contains("provider 'provider-a'"));
        assert_eq!(session.config_state.provider, "provider-a");
        assert_eq!(session.config_state.model, "model-a");
    }

    #[test]
    fn load_session_resets_stale_persisted_provider_and_model() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let current_config = config_with_provider_model("current-provider", "current-model");
        let mut stale_session = AcpSession::new(session_params("stale-provider"));
        stale_session.session_id = "sess_stale_provider".to_owned();
        stale_session.config_state.provider = "removed-provider".to_owned();
        stale_session.config_state.model = "removed-model".to_owned();
        stale_session.config_state.model_selection_explicit = true;
        write_persisted_session(tmp.path(), &stale_session);

        let mut manager = SessionManager::new(tmp.path().to_path_buf(), current_config);
        manager
            .load_session("sess_stale_provider")
            .expect("session should load");
        let loaded = manager
            .get_session("sess_stale_provider")
            .expect("session should be in memory");

        assert_eq!(loaded.config_state.provider, "current-provider");
        assert_eq!(loaded.config_state.model, "current-model");
        assert!(!loaded.config_state.model_selection_explicit);
        assert_eq!(
            option_values(&loaded.config_options(), "provider"),
            vec!["current-provider".to_owned()]
        );
        assert_eq!(
            option_values(&loaded.config_options(), "model"),
            vec!["current-model".to_owned()]
        );
    }

    #[test]
    fn load_session_resets_stale_persisted_model_for_valid_provider() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let current_config = config_with_provider_model("current-provider", "current-model");
        let mut stale_session = AcpSession::new(session_params("stale-model"));
        stale_session.session_id = "sess_stale_model".to_owned();
        stale_session.config_state.provider = "current-provider".to_owned();
        stale_session.config_state.model = "removed-model".to_owned();
        stale_session.config_state.model_selection_explicit = true;
        write_persisted_session(tmp.path(), &stale_session);

        let mut manager = SessionManager::new(tmp.path().to_path_buf(), current_config);
        manager
            .load_session("sess_stale_model")
            .expect("session should load");
        let loaded = manager
            .get_session("sess_stale_model")
            .expect("session should be in memory");

        assert_eq!(loaded.config_state.provider, "current-provider");
        assert_eq!(loaded.config_state.model, "current-model");
        assert!(!loaded.config_state.model_selection_explicit);
    }

    #[test]
    fn create_session_uses_prefixed_uuid_identifier() {
        let mut manager = SessionManager::new(PathBuf::from("."), Default::default());
        let result = manager.create_session(session_params("alpha"));

        assert!(result.session_id.starts_with("sess_"));
        let uuid_part = &result.session_id["sess_".len()..];
        let parsed = Uuid::parse_str(uuid_part).expect("session id should contain a valid UUID");
        assert_eq!(parsed.to_string(), uuid_part);
    }

    #[test]
    fn session_manager_remains_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<SessionManager>();
    }

    #[test]
    fn list_sessions_returns_expected_count() {
        let mut manager = SessionManager::new(PathBuf::from("."), Default::default());
        manager.create_session(session_params("alpha"));
        manager.create_session(session_params("beta"));

        let sessions = manager.list_sessions();
        assert_eq!(sessions.sessions.len(), 2);
    }

    #[test]
    fn bridge_under_load_taken_session_stays_listed_and_catches_up_with_a_reload() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut manager = SessionManager::new(
            tmp.path().to_path_buf(),
            config_with_provider_model("old-provider", "old-model"),
        );
        let id = manager.create_session(session_params("alpha")).session_id;
        manager.persist_session(&id);

        // A session out for a prompt is listed once, beside its copy on disk.
        let session = manager.take_session(&id).expect("session");
        let listed = manager.list_sessions_with_persisted().sessions;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].session_id, id);
        assert!(!manager.insert_session(session));

        // A config reload while it is out applies once it is back.
        let session = manager.take_session(&id).expect("session");
        manager.replace_roko_config(config_with_provider_model("new-provider", "new-model"));
        assert!(manager.insert_session(session));
        let session = manager.get_session(&id).expect("session is back");
        assert_eq!(session.config_state.provider, "new-provider");
        assert_eq!(session.config_state.model, "new-model");
        assert_eq!(manager.list_sessions().sessions.len(), 1);
    }

    #[test]
    fn missing_session_lookup_returns_none() {
        let manager = SessionManager::new(PathBuf::from("."), Default::default());
        assert!(manager.get_session("sess_missing").is_none());
    }

    #[tokio::test]
    async fn cancel_token_wakes_waiters() {
        let token = CancelToken::new();
        let waiter = token.clone();

        let handle = tokio::spawn(async move {
            waiter.cancelled().await;
            waiter.is_cancelled()
        });

        tokio::task::yield_now().await;
        token.cancel();

        assert!(handle.await.expect("waiter should complete"));
    }

    #[test]
    fn conversation_history_push_and_trim() {
        let mut session = AcpSession::new(session_params("history"));
        session.push_exchange("hello".into(), "hi there".into());
        assert_eq!(session.conversation_history.len(), 2);
        assert_eq!(session.conversation_history[0].role, TurnRole::User);
        assert_eq!(session.conversation_history[1].role, TurnRole::Assistant);
    }

    #[test]
    fn conversation_history_trims_by_count() {
        let mut session = AcpSession::new(session_params("trim"));
        for i in 0..50 {
            session.push_exchange(format!("msg {i}"), format!("answer {i}"));
        }
        assert!(session.conversation_history.len() <= MAX_HISTORY_TURNS);
        assert_eq!(session.conversation_history[0].role, TurnRole::User);
        assert_eq!(
            session
                .conversation_history
                .last()
                .map(|turn| &turn.content),
            Some(&"answer 49".to_string())
        );
    }

    /// Trimming by size keeps a user turn at the front: an answer whose
    /// prompt was trimmed goes with it.
    #[test]
    fn conversation_history_trims_by_chars() {
        let mut session = AcpSession::new(session_params("trim-chars"));
        for _ in 0..5 {
            session.push_exchange("x".repeat(20_000), "ok".into());
        }
        let total: usize = session
            .conversation_history
            .iter()
            .map(|t| t.content.len())
            .sum();
        assert!(total <= MAX_HISTORY_CHARS);
        assert_eq!(session.conversation_history[0].role, TurnRole::User);
        assert_eq!(session.conversation_history.len() % 2, 0);
    }

    #[test]
    fn mode_change_clears_history() {
        let mut session = AcpSession::new(session_params("mode"));
        session.push_exchange("hello".into(), "hi".into());
        assert_eq!(session.conversation_history.len(), 2);

        session.set_mode(AcpMode::Plan);
        assert!(session.conversation_history.is_empty());
    }

    #[test]
    fn build_system_prompt_uses_mode_specific_role_identity() {
        let tmp = tempfile::tempdir().expect("create tmpdir");
        let workdir = tmp.path();

        let session = AcpSession::new(session_params("prompts"));
        let code_prompt = session.build_system_prompt(workdir, None);
        assert!(code_prompt.contains("expert code implementer"));

        let mut plan_session = session.clone();
        plan_session.set_mode(AcpMode::Plan);
        let plan_prompt = plan_session.build_system_prompt(workdir, None);
        assert!(plan_prompt.contains("software architect and strategist"));

        let mut research_session = session;
        research_session.set_mode(AcpMode::Research);
        let research_prompt = research_session.build_system_prompt(workdir, None);
        assert!(research_prompt.contains("technical researcher"));

        assert_ne!(code_prompt, plan_prompt);
        assert_ne!(plan_prompt, research_prompt);
    }

    /// Pinned files are a layer of their own: pinning one keeps the working
    /// directory and session line beside it.
    #[test]
    fn build_system_prompt_keeps_the_workdir_when_a_file_is_pinned() {
        let tmp = tempfile::tempdir().expect("create tmpdir");
        let workdir = tmp.path();
        let mut session = AcpSession::new(session_params("prompts"));
        session.pin_file(
            "file:///repo/src/lib.rs".into(),
            "pub fn pinned() {}".into(),
        );

        let prompt = session.build_system_prompt(workdir, None);

        assert!(prompt.contains("Working directory:"), "{prompt}");
        assert!(prompt.contains("Session:"), "{prompt}");
        assert!(prompt.contains("file:///repo/src/lib.rs"), "{prompt}");
        assert!(prompt.contains("pub fn pinned() {}"), "{prompt}");
    }

    #[test]
    fn build_system_prompt_includes_conventions_and_the_session_line() {
        let tmp = tempfile::tempdir().expect("create tmpdir");
        let workdir = tmp.path();
        let mut session = AcpSession::new(session_params("prompts"));
        session.cached_conventions = Some("Use snake_case.\nKeep changes minimal.".to_string());

        let prompt = session.build_system_prompt(workdir, None);

        assert!(prompt.contains("## Project Conventions"));
        assert!(prompt.contains("Use snake_case."));
        assert!(prompt.contains("Working directory:"));
        assert!(prompt.contains("Session:"));
    }

    #[test]
    fn load_conventions_truncates_to_4096_characters() {
        let tmp = tempfile::tempdir().expect("create tmpdir");
        let workdir = tmp.path();
        std::fs::write(workdir.join("CLAUDE.md"), "a".repeat(5_000)).expect("write claude");

        let conventions = AcpSession::load_conventions(workdir).expect("load conventions");
        assert_eq!(conventions.len(), 4_096);
        assert!(conventions.chars().all(|c| c == 'a'));
    }

    #[test]
    fn create_session_loads_cached_conventions() {
        let tmp = tempfile::tempdir().expect("create tmpdir");
        let workdir = tmp.path().to_path_buf();
        std::fs::write(workdir.join("CLAUDE.md"), "Use snake_case.").expect("write claude");

        let mut manager = SessionManager::new(workdir, Default::default());
        let result = manager.create_session(session_params("alpha"));
        let session = manager
            .get_session(&result.session_id)
            .expect("session should exist");

        assert_eq!(
            session.cached_conventions.as_deref(),
            Some("Use snake_case.")
        );
    }

    #[test]
    fn create_session_loads_workspace_trust() {
        let tmp = tempfile::tempdir().expect("create tmpdir");
        let workdir = tmp.path().to_path_buf();
        let mut trust = HashSet::new();
        trust.insert(crate::types::PermissionAction::FileEdit);
        trust.insert(crate::types::PermissionAction::GitOperation);

        AcpSession::save_workspace_trust(&workdir, &trust).expect("save workspace trust");
        assert!(workdir.join(".roko/trust/permissions.json").exists());

        let mut manager = SessionManager::new(workdir, Default::default());
        let result = manager.create_session(session_params("workspace-trust"));
        let session = manager
            .get_session(&result.session_id)
            .expect("session should exist");

        assert!(
            session
                .always_allowed
                .contains(&crate::types::PermissionAction::FileEdit)
        );
        assert!(
            session
                .always_allowed
                .contains(&crate::types::PermissionAction::GitOperation)
        );
    }

    #[test]
    fn load_workspace_trust_defaults_to_empty_when_missing() {
        let tmp = tempfile::tempdir().expect("create tmpdir");
        let trust = AcpSession::load_workspace_trust(tmp.path());
        assert!(trust.is_empty());
    }

    #[test]
    fn build_messages_array_includes_history() {
        let mut session = AcpSession::new(session_params("messages"));
        session.push_exchange("first".into(), "response".into());

        let messages = session.build_messages_array("system text", "current prompt");
        // system + 2 history turns + current user
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[1]["role"], "user");
        assert_eq!(messages[1]["content"], "first");
        assert_eq!(messages[2]["role"], "assistant");
        assert_eq!(messages[3]["role"], "user");
        assert_eq!(messages[3]["content"], "current prompt");
    }

    #[test]
    fn persist_and_load_session_round_trips() {
        let tmp = tempfile::tempdir().expect("create tmpdir");
        let workdir = tmp.path().to_path_buf();

        let mut manager = SessionManager::new(workdir, Default::default());
        let result = manager.create_session(session_params("persist-test"));
        let session_id = result.session_id.clone();

        // Add some history.
        {
            let session = manager.get_session_mut(&session_id).unwrap();
            session.push_exchange("hello".into(), "hi there".into());
        }

        manager.persist_session(&session_id);

        // Create a fresh manager to verify disk loading.
        let mut manager2 = SessionManager::new(tmp.path().to_path_buf(), Default::default());
        let loaded = manager2.load_session(&session_id);
        assert!(loaded.is_ok(), "should load from disk");

        // Verify the session is now in memory with history.
        let loaded_session = manager2.get_session(&session_id).unwrap();
        assert_eq!(loaded_session.conversation_history.len(), 2);
    }

    #[test]
    fn list_sessions_includes_persisted() {
        let tmp = tempfile::tempdir().expect("create tmpdir");
        let workdir = tmp.path().to_path_buf();

        let mut manager = SessionManager::new(workdir.clone(), Default::default());
        let result = manager.create_session(session_params("in-memory"));

        // Persist it, then create a new manager without that session.
        manager.persist_session(&result.session_id);
        let manager2 = SessionManager::new(workdir, Default::default());
        let list = manager2.list_sessions_with_persisted();
        assert!(
            list.sessions
                .iter()
                .any(|s| s.session_id == result.session_id),
            "persisted session should appear in list"
        );
    }

    #[test]
    fn slash_commands_include_new_commands() {
        let commands = build_slash_commands(false);
        let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
        for expected in [
            "plan-show",
            "plan-resume",
            "analyze",
            "review",
            "agent-start",
            "agent-stop",
            "knowledge-gc",
            "knowledge-backup",
            "audit",
            "enhance-plan",
        ] {
            assert!(
                names.contains(&expected),
                "missing slash command: {expected}"
            );
        }
    }

    #[test]
    fn slash_commands_leave_out_the_removed_prd_and_do_commands() {
        let commands = build_slash_commands(false);
        for removed in [
            "do",
            "develop",
            "enhance-prd",
            "prd-idea",
            "prd-draft",
            "prd-list",
            "prd-status",
            "prd-plan",
            "prd-consolidate",
        ] {
            assert!(
                commands.iter().all(|c| c.name != removed),
                "removed slash command still offered: {removed}"
            );
        }
    }
}
