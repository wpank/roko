//! The agent session behind the chat, interactive and one-shot: its model,
//! effort, system prompt, tools, MCP config and Claude session, and the turns
//! it sends.
//!
//! A Claude CLI turn runs through roko-agent's [`ClaudeCliAgent`], as every
//! Claude CLI run does, so the chat gets that adapter's isolation, settings
//! and PreToolUse guard, credential scrub, MCP config in Claude Code's shape
//! and fallback model, and the command its provider names
//! ([`ChatAgentSession::build_agent`]). A streaming turn reads the run's
//! stream as it comes ([`ClaudeCliAgent::run_with_runtime_events`]) and keeps
//! the Claude session's id, which the next turn resumes. An API provider's
//! turn goes through [`ModelCallService`], with the conversation kept here.
//!
//! Every turn is held to the workspace's daily ceiling (`[budget]
//! max_daily_usd`) and the session's cap (`[budget] max_session_usd`) before
//! its model is called ([`ChatSpend`], bug-219ca7, gap-027d52). A turn is one
//! model call to roko: a Claude CLI turn's own calls are its CLI's, which it
//! keeps to the smallest of what the turn (`[budget] max_turn_usd`), the
//! session and the day have left, as its own `--max-budget-usd` (SL-04); with
//! no cap set it gets none. Its cost counts toward both once it ends, and
//! reaches `.roko/learn/costs.jsonl`, where the daily ceiling reads it.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use futures::StreamExt;
use roko_agent::AgentRuntimeEvent;
use roko_agent::agent::{Agent, AgentResult};
use roko_agent::claude_cli_agent::ClaudeCliAgent;
use roko_agent::mcp::workspace_mcp_config;
use roko_agent::model_call_service::ModelCallService;
use roko_agent::process::config_file_env_names;
use roko_agent::safety::contract::AgentContract;
use roko_compose::{
    ProjectConventions, PromptSurface, RoleSystemPromptSpec, TaskContext, TokenCounter,
    detect_conventions,
};
use roko_core::agent::ProviderKind;
use roko_core::child_env::CredentialScrub;
use roko_core::config::DEFAULT_TTFT_TIMEOUT_MS;
use roko_core::config::schema::{ModelProfile, ProviderConfig, RokoConfig};
use roko_core::defaults::DEFAULT_REQUEST_TIMEOUT_MS;
use roko_core::foundation::{
    CachePolicy, ChatMessage, FeedbackSink, MessageRole, ModelCallRequest, ModelCaller,
    ModelStreamEvent, TokenUsage, caller,
};
use roko_core::{AgentRole, Body, Context, Kind, Signal};
use roko_learn::feedback_service::FeedbackService;
use roko_learn::spend_ceilings::{DailyCeiling, SessionCeiling, SpendGuard, SpendLeft, SpendStop};
use thiserror::Error;
use tokio::signal;
use tokio::sync::mpsc;

use crate::config::Config;
use crate::learning_helpers::{provider_id_for_model, record_persisted_provider_outcome};
use crate::model_selection::EffectiveModelSelection;

const CHAT_SYSTEM_PROMPT_TOKEN_BUDGET: usize = 4_000;
/// The `ROKO_AGENT_ID` a chat turn's Claude CLI runs with (gap-31e8a7): a
/// chat session has no agent id, so its role names it.
const CHAT_AGENT_ID: &str = "chat";
/// The Claude CLI a session runs when its provider names no `command`.
const CLAUDE_COMMAND: &str = "claude";
const MAX_WORKSPACE_SAMPLE_BYTES: usize = 16_384;
const MAX_WORKSPACE_SAMPLE_FILES: usize = 8;
const MAX_WORKSPACE_SCAN_DEPTH: usize = 5;
const SKIP_DIR_NAMES: [&str; 12] = [
    ".git",
    ".next",
    ".roko",
    ".turbo",
    ".venv",
    "__pycache__",
    "build",
    "coverage",
    "dist",
    "node_modules",
    "target",
    "venv",
];

/// A chat turn's model-call feedback: its efficiency row and its cost row,
/// through [`FeedbackService`]. A chat turn is a capture, so it trains
/// nothing: the cascade router learns from settled verdicts on Graph runs
/// (find-e6f156). Provider health is recorded apart
/// (`record_chat_provider_health`).
struct ChatFeedbackRuntime {
    sink: Arc<dyn FeedbackSink>,
}

impl ChatFeedbackRuntime {
    fn new(workdir: &Path) -> Self {
        // Nothing else costs a chat turn's model call (bug-724982).
        let feedback_service =
            FeedbackService::from_roko_dir(roko_fs::RokoLayout::for_project(workdir).root())
                .with_cost_records();
        Self {
            sink: Arc::new(feedback_service),
        }
    }

    async fn flush(&self, context: &str) {
        if let Err(error) = self.sink.flush().await {
            tracing::warn!(
                error = %error,
                context,
                "failed to flush chat model-call feedback"
            );
        }
    }
}

/// What a chat session's turns are held to: the workspace's daily ceiling
/// and the session's cap (see the module doc). Every copy of a session that
/// a turn runs on shares them, so the session's spend survives the copy.
#[derive(Debug, Clone)]
pub struct ChatSpend {
    day: Arc<DailyCeiling>,
    session: Arc<SessionCeiling>,
    max_turn_usd: f32,
}

impl ChatSpend {
    /// The ceilings `budget` sets for a session in `workdir`.
    #[must_use]
    pub fn for_workspace(workdir: &Path, budget: &roko_core::config::BudgetConfig) -> Self {
        Self {
            day: DailyCeiling::for_workspace(workdir, budget),
            session: Arc::new(SessionCeiling::new(budget.max_session_usd)),
            max_turn_usd: budget.max_turn_usd,
        }
    }

    /// No ceiling.
    #[must_use]
    pub fn off() -> Self {
        Self {
            day: Arc::new(DailyCeiling::off()),
            session: Arc::new(SessionCeiling::new(0.0)),
            max_turn_usd: 0.0,
        }
    }

    /// Admit one more turn: the guard that records what it costs, and what
    /// the turn, the session and the day have left.
    async fn admit(&self) -> std::result::Result<(Arc<SpendGuard>, SpendLeft), SessionError> {
        let guard = Arc::new(
            SpendGuard::new(Arc::clone(&self.day))
                .with_session(Arc::clone(&self.session))
                .with_turn_cap(self.max_turn_usd),
        );
        let left = guard.admit_async().await.map_err(SessionError::Spend)?;
        Ok((guard, left))
    }
}

/// Errors returned by `ChatAgentSession` send operations.
#[derive(Debug, Error)]
pub enum SessionError {
    /// The day's spend reached `[budget] max_daily_usd`, or the session's
    /// reached `[budget] max_session_usd`, or one of them is unknown: no
    /// further turn starts.
    #[error("{0}")]
    Spend(SpendStop),

    /// The configured model resolves to a non-CLI provider that is not yet
    /// supported in the chat session path.
    ///
    /// # Suggestions
    ///
    /// - Switch to a Claude CLI model: `/model claude-sonnet-4-6-20250514`
    /// - Use `roko run "prompt"` for API provider dispatch
    #[error(
        "API provider chat not yet implemented for provider '{provider}' (model: '{model}'). \
         Switch to Claude CLI with `/model claude-sonnet-4-6-20250514`, \
         or use `roko run \"{model}\"` for API provider dispatch."
    )]
    ApiProviderNotImplemented {
        /// Provider kind string (for example `anthropic_api`).
        provider: String,
        /// Model slug that was requested.
        model: String,
    },

    /// No API key could be resolved for the configured provider.
    ///
    /// The key is looked up from the environment variable named
    /// `<PROVIDER>_API_KEY` (e.g. `ANTHROPIC_API_KEY`).  Set the variable
    /// or add the provider to `roko.toml` before retrying.
    #[error("no API key for provider '{provider}': set {env_var} or configure it in roko.toml")]
    ApiKeyMissing {
        /// Provider kind label (for example `anthropic_api`).
        provider: String,
        /// Environment variable name that was checked.
        env_var: String,
    },

    /// HTTP/network error communicating with the provider.
    #[error("network error talking to provider '{provider}': {message}")]
    NetworkError {
        /// Provider kind label.
        provider: String,
        /// Error detail from the transport layer.
        message: String,
    },

    /// Authentication failure (HTTP 401 or 403) from the provider.
    #[error("authentication failed for provider '{provider}' (HTTP {status}): check your API key")]
    AuthError {
        /// Provider kind label.
        provider: String,
        /// HTTP status code (401 or 403).
        status: u16,
    },

    /// Rate limit hit (HTTP 429) from the provider.
    #[error(
        "rate limited by provider '{provider}' (HTTP 429)\
         {retry_after}"
    )]
    RateLimited {
        /// Provider kind label.
        provider: String,
        /// Formatted `retry_after` hint, or empty string when not provided.
        retry_after: String,
    },

    /// Any other error (I/O, config, network, etc.).
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// Update the stored session id after a turn completes.
///
/// Empty session ids are ignored so a missing result event does not erase a
/// previously captured `SystemInit` session.
fn apply_session_id(session_id: &mut Option<String>, new_id: Option<String>) {
    if let Some(ref sid) = new_id {
        if !sid.is_empty() {
            *session_id = new_id;
        }
    }
}

/// Summary of a tool call captured during a turn.
#[derive(Debug, Clone)]
pub struct ToolCallSummary {
    /// Tool name (for example `Read`, `Bash`, or `Edit`).
    pub name: String,
    /// Abbreviated tool output, capped at the first 200 characters.
    pub input_abbrev: String,
    /// Whether the tool call succeeded.
    pub success: bool,
}

/// Update the streaming tool-call accumulator with one runtime event.
///
/// The streaming turn path calls this for every `AgentRuntimeEvent` so the
/// caller can render tool usage after the turn completes. Non-streaming
/// `send_turn` does not call this because structured tool data is not
/// available from `ClaudeCliAgent::run`.
pub fn accumulate_tool_event(
    tool_calls: &mut Vec<ToolCallSummary>,
    pending_ids: &mut Vec<(String, usize)>,
    event: &AgentRuntimeEvent,
) {
    match event {
        AgentRuntimeEvent::ToolCall { id, name } => {
            let idx = tool_calls.len();
            tool_calls.push(ToolCallSummary {
                name: name.clone(),
                input_abbrev: String::new(),
                success: true,
            });
            pending_ids.push((id.clone(), idx));
        }
        AgentRuntimeEvent::ToolOutput { id, output } => {
            if let Some(pos) = pending_ids
                .iter()
                .position(|(tool_use_id, _)| tool_use_id == id)
            {
                let (_, idx) = pending_ids.remove(pos);
                if let Some(tool_call) = tool_calls.get_mut(idx) {
                    tool_call.input_abbrev = preview_text(output, 200);
                    tool_call.success = true;
                }
            }
        }
        _ => {}
    }
}

/// Start a new paragraph in a text delta that follows a tool event.
///
/// Claude's stream-json output gives each assistant message's text as one
/// `MessageDelta` with no message boundary, and tool calls are what separate
/// the messages of a turn. Without a separator, the text written before and
/// after a tool call runs together ("…the repository.No `Cargo.toml`…").
/// `streamed` is the turn's text so far, and `after_tool` records a tool
/// event since the last text delta. The streaming turn rewrites each event
/// before it keeps or forwards it, so the reply, the terminal and the live
/// view show the same text.
fn separate_assistant_messages(
    event: &mut AgentRuntimeEvent,
    streamed: &str,
    after_tool: &mut bool,
) {
    match event {
        AgentRuntimeEvent::ToolCall { .. } | AgentRuntimeEvent::ToolOutput { .. } => {
            *after_tool = true;
        }
        AgentRuntimeEvent::MessageDelta { text } if !text.is_empty() => {
            if std::mem::take(after_tool) && !streamed.is_empty() {
                let separator = if streamed.ends_with("\n\n") {
                    ""
                } else if streamed.ends_with('\n') {
                    "\n"
                } else {
                    "\n\n"
                };
                text.insert_str(0, separator);
            }
        }
        _ => {}
    }
}

/// Result of a single agent turn.
#[derive(Debug, Clone)]
pub struct TurnResult {
    /// The model's text response.
    pub text: String,
    /// Which model responded.
    pub model: String,
    /// Input tokens consumed during the turn.
    pub input_tokens: u64,
    /// Output tokens produced during the turn.
    pub output_tokens: u64,
    /// Tool calls executed during the turn.
    pub tool_calls: Vec<ToolCallSummary>,
    /// The Claude session the turn ran in, which the next turn resumes
    /// (`--resume`): a streaming turn reads it from the stream; `send_turn`
    /// leaves it `None`.
    pub session_id: Option<String>,
    /// Wall-clock duration of the turn.
    pub duration: Duration,
    /// Whether the turn was cancelled by the user.
    pub cancelled: bool,
}

impl TurnResult {
    /// Create a cancelled result with no text content.
    ///
    /// Used when a turn is interrupted by Ctrl-C or timeout.
    /// The session loop should display a "[cancelled]" indicator and
    /// continue accepting input.
    pub fn cancelled(duration: Duration) -> Self {
        Self {
            text: String::new(),
            model: String::new(),
            input_tokens: 0,
            output_tokens: 0,
            tool_calls: Vec::new(),
            session_id: None,
            duration,
            cancelled: true,
        }
    }
}

/// The agent session behind a chat, interactive or one-shot (see the
/// module doc).
#[derive(Debug, Clone)]
pub struct ChatAgentSession {
    /// Working directory for the agent.
    pub workdir: PathBuf,
    /// Mutable model string used by slash commands and future turns.
    pub model: String,
    /// Resolved model identity (provider + slug + source).
    pub model_selection: EffectiveModelSelection,
    /// Reasoning effort level: `"low"`, `"medium"`, `"high"`, `"max"`.
    pub effort: String,
    /// System prompt built by `SystemPromptBuilder`.
    pub system_prompt: String,
    /// Tool allowlist as comma-separated names for `--tools`.
    pub allowed_tools_csv: String,
    /// Path to MCP config file, if discovered.
    pub mcp_config: Option<PathBuf>,
    /// Session ID from previous turn, reused via `--resume`.
    pub session_id: Option<String>,
    /// API message history for non-CLI providers.
    pub api_history: Vec<ChatMessage>,
    /// Path to Claude CLI settings JSON file.
    pub settings_json: Option<PathBuf>,
    /// Per-turn timeout.
    pub timeout: Option<Duration>,
    /// Base URL for the model's provider API (e.g. `https://api.anthropic.com`).
    pub provider_base_url: Option<String>,
    /// Env var name for the provider's API key (e.g. `ANTHROPIC_API_KEY`).
    pub provider_api_key_env: Option<String>,
    /// The Claude CLI the session runs: its provider's `command`
    /// (`[providers.<key>] command`, a wrapper or a pinned path), or
    /// `claude` from `PATH` when it names none.
    pub claude_command: Option<String>,
    /// `[agent] env_passthrough`: variables the chat's Claude CLI keeps
    /// although roko loaded them from a `.env` file (`AWS_*`).
    pub env_passthrough: Vec<String>,
    /// Run Claude with `--dangerously-skip-permissions`. Mirrors the
    /// workspace's `runner.dangerously_skip_permissions`, which is off by
    /// default, so skipping Claude's permission checks is an explicit opt-in.
    pub dangerously_skip_permissions: bool,
    /// The daily ceiling and the session cap its turns are held to.
    pub spend: ChatSpend,
}

impl ChatAgentSession {
    /// Create a new session from CLI config and working directory.
    ///
    /// Resolves system prompt via `SystemPromptBuilder`, tool policy from
    /// safety contracts, and MCP config from discovery paths. Creates one
    /// shared `reqwest::Client`.
    #[must_use]
    pub fn new(
        config: &Config,
        workdir: PathBuf,
        model_selection: EffectiveModelSelection,
    ) -> Result<Self> {
        let system_prompt = build_chat_system_prompt(&workdir, config);
        let allowed_tools_csv = resolve_tool_policy(&workdir);
        let mcp_config = resolve_mcp_config(&workdir, config);
        let effort = config.agent.effort.clone();
        let timeout =
            (config.agent.timeout_ms > 0).then(|| Duration::from_millis(config.agent.timeout_ms));
        let model = model_selection.effective_model_key.clone();

        let provider_cfg = config.providers.get(&model_selection.provider_key);
        let provider_base_url = provider_cfg.and_then(|p| p.base_url.clone());
        let provider_api_key_env = provider_cfg.and_then(|p| p.api_key_env.clone());
        let claude_command = provider_cfg
            .and_then(|p| p.command.clone())
            .filter(|command| !command.trim().is_empty());

        Ok(Self {
            model,
            model_selection,
            effort,
            system_prompt,
            allowed_tools_csv,
            mcp_config,
            session_id: None,
            api_history: Vec::new(),
            settings_json: None,
            timeout,
            provider_base_url,
            provider_api_key_env,
            claude_command,
            env_passthrough: config.agent.env_passthrough.clone(),
            dangerously_skip_permissions: config.runner.dangerously_skip_permissions,
            spend: ChatSpend::for_workspace(&workdir, &config.budget.core()),
            workdir,
        })
    }

    /// Which inherited credentials the chat's Claude CLI loses: those of
    /// [`CredentialScrub::for_kind`], except the provider's `api_key_env`,
    /// `[agent] env_passthrough` and the variables the MCP config refers to,
    /// as for the provider CLIs of plan runs.
    fn credential_scrub(&self) -> CredentialScrub {
        CredentialScrub::for_kind(ProviderKind::ClaudeCli)
            .keep_all(self.provider_api_key_env.iter().cloned())
            .keep_all(self.env_passthrough.iter().cloned())
            .keep_all(
                self.mcp_config
                    .as_deref()
                    .map(config_file_env_names)
                    .unwrap_or_default(),
            )
    }

    /// Returns `true` if the current model resolves to Claude CLI.
    ///
    /// Non-CLI providers are rejected until the API chat path is wired.
    fn is_cli_provider(&self) -> bool {
        self.model_selection.provider_kind == ProviderKind::ClaudeCli.label()
    }

    /// Build the typed error used when an unsupported provider is requested.
    #[allow(dead_code)] // error builder for future API-provider chat paths
    fn api_provider_not_implemented_error(&self) -> SessionError {
        let provider = self.model_selection.provider_kind.clone();
        let model = self.model.clone();
        tracing::warn!(
            provider = %provider,
            model = %model,
            "ChatAgentSession: API provider requested but not yet supported in chat path"
        );
        SessionError::ApiProviderNotImplemented { provider, model }
    }

    /// Derive the canonical environment variable name for the current provider's
    /// API key.
    ///
    /// Convention: `<PROVIDER_KIND_UPPER>_API_KEY`, e.g.
    /// - `anthropic_api` → `ANTHROPIC_API_KEY`
    /// - `openai_compat` → `OPENAI_COMPAT_API_KEY`  (fallback; most callers
    ///   set a provider-specific variable via `roko.toml`)
    fn api_key_env_var(&self) -> String {
        let kind = self.model_selection.provider_kind.to_uppercase();
        // Strip trailing `_API` suffix that would otherwise produce
        // `ANTHROPIC_API_API_KEY` — the label is already `anthropic_api`.
        let base = kind.trim_end_matches("_API").to_string();
        format!("{base}_API_KEY")
    }

    /// Resolve the API key for the current non-CLI provider.
    ///
    /// Checks the canonical environment variable (`<PROVIDER>_API_KEY`) and
    /// returns a typed [`SessionError::ApiKeyMissing`] when the variable is
    /// absent or empty.
    fn resolve_api_key(&self) -> std::result::Result<String, SessionError> {
        if matches!(
            self.api_provider_kind(),
            ProviderKind::ClaudeCli | ProviderKind::CursorAcp
        ) {
            return Ok(String::new());
        }

        // Check provider-specific env var from config first, then fall back to convention.
        if let Some(env_name) = &self.provider_api_key_env {
            if let Ok(key) = std::env::var(env_name) {
                if !key.trim().is_empty() {
                    return Ok(key);
                }
            }
        }
        let env_var = self.api_key_env_var();
        let key = std::env::var(&env_var).unwrap_or_default();
        if key.trim().is_empty() {
            return Err(SessionError::ApiKeyMissing {
                provider: self.model_selection.provider_kind.clone(),
                env_var,
            });
        }
        Ok(key)
    }

    /// Classify an HTTP status code into a [`SessionError`].
    ///
    /// Called by `send_turn_api` after receiving a non-success response from
    /// the provider.  Maps the well-known error categories (auth, rate-limit,
    /// network) to typed variants so callers can distinguish them without
    /// parsing error messages.
    #[allow(dead_code)] // used only in tests
    fn classify_http_error(&self, status: u16, body: &str) -> SessionError {
        let provider = self.model_selection.provider_kind.clone();
        match status {
            401 | 403 => SessionError::AuthError { provider, status },
            429 => {
                // Best-effort: surface a `retry_after` hint when the body
                // contains `retry_after` (Anthropic format).
                let retry_hint = serde_json::from_str::<serde_json::Value>(body)
                    .ok()
                    .and_then(|v| {
                        v.pointer("/error/retry_after")
                            .or_else(|| v.pointer("/retry_after"))
                            .and_then(serde_json::Value::as_u64)
                    })
                    .map(|secs| format!("; retry after {secs}s"))
                    .unwrap_or_default();
                SessionError::RateLimited {
                    provider,
                    retry_after: retry_hint,
                }
            }
            _ => SessionError::NetworkError {
                provider,
                message: format!("HTTP {status}: {body}"),
            },
        }
    }

    fn api_provider_kind(&self) -> ProviderKind {
        match self.model_selection.provider_kind.as_str() {
            "anthropic_api" => ProviderKind::AnthropicApi,
            "claude_cli" => ProviderKind::ClaudeCli,
            "cursor_acp" => ProviderKind::CursorAcp,
            "perplexity_api" => ProviderKind::PerplexityApi,
            "gemini_api" => ProviderKind::GeminiApi,
            "gemini_cli" => ProviderKind::GeminiCli,
            "cerebras_api" => ProviderKind::CerebrasApi,
            "openai_compat" => ProviderKind::OpenAiCompat,
            "cursor_cli" => ProviderKind::CursorCli,
            "hermes" => ProviderKind::Hermes,
            "openclaw" => ProviderKind::OpenClaw,
            _ => ProviderKind::OpenAiCompat,
        }
    }

    fn api_provider_key(&self) -> String {
        let key = self.model_selection.provider_key.trim();
        if key.is_empty() {
            self.api_provider_kind().label().to_string()
        } else {
            key.to_string()
        }
    }

    fn api_timeout_ms(&self) -> Option<u64> {
        self.timeout
            .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
            .or(Some(DEFAULT_REQUEST_TIMEOUT_MS))
    }

    fn model_call_model_key(&self) -> String {
        let key = self.model_selection.effective_model_key.trim();
        if key.is_empty() {
            self.model_selection.backend_slug.clone()
        } else {
            key.to_string()
        }
    }

    fn model_call_slug(&self) -> String {
        let slug = self.model_selection.backend_slug.trim();
        if slug.is_empty() {
            self.model_call_model_key()
        } else {
            slug.to_string()
        }
    }

    fn model_call_config(&self) -> RokoConfig {
        let mut config = roko_core::config::loader::load_config_unified(&self.workdir)
            .map_err(|e| anyhow::anyhow!("{e}"))
            .unwrap_or_else(|err| {
                tracing::warn!(
                    workdir = %self.workdir.display(),
                    error = %err,
                    "failed to load roko.toml for chat model call; using session provider selection"
                );
                RokoConfig::default()
            });

        let provider_key = self.api_provider_key();
        let provider_kind = self.api_provider_kind();
        config
            .providers
            .entry(provider_key.clone())
            .or_insert_with(|| ProviderConfig {
                kind: provider_kind,
                base_url: self.provider_base_url.clone(),
                api_key_env: self
                    .provider_api_key_env
                    .clone()
                    .or_else(|| Some(self.api_key_env_var())),
                command: None,
                args: None,
                timeout_ms: self.api_timeout_ms(),
                ttft_timeout_ms: Some(DEFAULT_TTFT_TIMEOUT_MS),
                connect_timeout_ms: Some(5_000),
                extra_headers: None,
                max_concurrent: None,
                limits: None,
                require_confirmation: false,
                stream_usage: None,
                billing: None,
            });

        let model_key = self.model_call_model_key();
        let model_slug = self.model_call_slug();
        config
            .models
            .entry(model_key)
            .or_insert_with(|| ModelProfile {
                provider: provider_key,
                slug: model_slug,
                max_output: Some(4096),
                supports_tools: false,
                ..Default::default()
            });

        config
    }

    fn model_call_request(&self, prompt: &str) -> ModelCallRequest {
        let mut messages = self.api_history.clone();
        messages.push(ChatMessage {
            role: MessageRole::User,
            content: prompt.to_string(),
        });

        ModelCallRequest {
            model: self.model_call_model_key(),
            system: (!self.system_prompt.is_empty()).then(|| self.system_prompt.clone()),
            messages,
            input_messages: Vec::new(),
            max_tokens: Some(4096),
            temperature: None,
            role: Some("chat".to_string()),
            caller: Some(caller::CLI.to_string()),
            run_id: None,
            prompt_section_ids: Vec::new(),
            knowledge_ids: Vec::new(),
            budget: None,
            budget_remaining: None,
            routing_hints: Vec::new(),
            cache_policy: CachePolicy::Bypass,
            tools: Vec::new(),
            generation_settings: None,
            mcp_config: None,
            thinking: None,
        }
    }

    /// Send a single turn through a direct API provider (non-CLI path).
    ///
    /// This method owns the full conversation lifecycle for non-CLI providers:
    ///
    /// 1. Resolve the API key before mutating history, preserving the previous
    ///    missing-key behaviour.
    /// 2. Build a shared [`ModelCallRequest`] from system prompt and history.
    /// 3. Append the user message to `api_history` before dispatching so
    ///    cancellations do not silently drop it.
    /// 4. Dispatch through [`ModelCallService::stream`] instead of duplicating
    ///    provider HTTP logic in the chat session.
    /// 5. Push an `Assistant` message onto `api_history`.
    /// 6. Return a [`TurnResult`] with text, usage, and elapsed time.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError::ApiKeyMissing`] when no key is found and
    /// [`SessionError::NetworkError`] for provider dispatch failures.
    pub async fn send_turn_api(
        &mut self,
        prompt: &str,
    ) -> std::result::Result<TurnResult, SessionError> {
        let started = Instant::now();
        let provider_kind = self.model_selection.provider_kind.clone();
        let model_slug = self.model_call_slug();
        let (spend, _) = self.spend.admit().await?;

        // Resolve the key before mutating history so missing-key failures keep
        // the same session semantics as the previous API path.
        let _api_key = self.resolve_api_key()?;
        let request = self.model_call_request(prompt);

        self.api_history.push(ChatMessage {
            role: MessageRole::User,
            content: prompt.to_string(),
        });

        let config = self.model_call_config();
        let feedback = ChatFeedbackRuntime::new(&self.workdir);
        let mut caller = ModelCallService::new(model_slug.clone())
            .with_config(config.clone())
            .with_working_dir(&self.workdir)
            .with_immune_root(&self.workdir)
            .with_feedback_sink(Arc::clone(&feedback.sink));
        if let Some(mcp_config) = self.mcp_config.clone() {
            caller = caller.with_mcp_config(mcp_config);
        }
        let stream_result = caller.stream(request).await;
        let mut stream = match stream_result {
            Ok(stream) => stream,
            Err(error) => {
                let message = error.to_string();
                self.record_chat_provider_health(&config, &model_slug, Some(&message));
                feedback.flush("chat stream setup failure").await;
                return Err(SessionError::NetworkError {
                    provider: provider_kind.clone(),
                    message,
                });
            }
        };

        let mut response_text = String::new();
        let mut usage = TokenUsage::default();
        let mut response_model = model_slug;

        while let Some(event) = stream.next().await {
            match event {
                ModelStreamEvent::Started { model } => {
                    response_model = model;
                }
                ModelStreamEvent::ContentDelta { text } => {
                    response_text.push_str(&text);
                }
                ModelStreamEvent::Usage {
                    usage: observed_usage,
                } => {
                    usage = observed_usage;
                }
                ModelStreamEvent::Completed { .. } => {}
                ModelStreamEvent::Cancelled => {
                    feedback.flush("chat model-call cancelled").await;
                    return Ok(TurnResult::cancelled(started.elapsed()));
                }
                ModelStreamEvent::Failed { error } => {
                    self.record_chat_provider_health(&config, &response_model, Some(&error));
                    feedback.flush("chat model-call failed").await;
                    return Err(SessionError::NetworkError {
                        provider: provider_kind,
                        message: error,
                    });
                }
                ModelStreamEvent::AttemptFailed { model, error } => {
                    tracing::warn!(
                        provider = %provider_kind,
                        model = %model,
                        error = %error,
                        "chat model-call attempt failed before fallback"
                    );
                }
            }
        }

        self.api_history.push(ChatMessage {
            role: MessageRole::Assistant,
            content: response_text.clone(),
        });

        // The call's cost row is written already; the session counts it.
        let tokens = usage.input_tokens.saturating_add(usage.output_tokens);
        spend.record_call(usage.cost_usd, usage.cost_usd > 0.0 || tokens == 0);
        self.record_chat_provider_health(&config, &response_model, None);
        feedback.flush("chat model-call completed").await;

        Ok(TurnResult {
            text: response_text,
            model: response_model,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            tool_calls: Vec::new(),
            session_id: None,
            duration: started.elapsed(),
            cancelled: false,
        })
    }

    /// Persist the provider health of a chat model call: a success when
    /// `failure` is `None`, else a failure classified from its text
    /// (bug-9ca6d7).
    fn record_chat_provider_health(&self, config: &RokoConfig, model: &str, failure: Option<&str>) {
        let success = failure.is_none();
        let Some(provider) = provider_id_for_model(config, model) else {
            tracing::debug!(
                model,
                success,
                "chat model-call provider health skipped because model has no configured provider"
            );
            return;
        };

        if let Err(error) = record_persisted_provider_outcome(&self.workdir, &provider, failure) {
            tracing::warn!(
                provider = %provider,
                model,
                success,
                error = %error,
                "failed to persist chat model-call provider health"
            );
        }
    }

    /// The [`ClaudeCliAgent`] a Claude CLI turn runs: the session's Claude
    /// command, model, effort, system prompt (appended to Claude Code's
    /// own), tools, MCP config, resume id and timeout, marked as the chat's
    /// (`ROKO_AGENT_ID=chat`). Everything else is the adapter's own, as for
    /// every Claude CLI run.
    pub fn build_agent(&self) -> Result<ClaudeCliAgent> {
        let mut agent = ClaudeCliAgent::new(
            self.claude_command.as_deref().unwrap_or(CLAUDE_COMMAND),
            self.workdir.clone(),
            self.model_selection.backend_slug.clone(),
        )
        .with_name(CHAT_AGENT_ID)
        .with_effort(&self.effort)
        .with_bare_mode(false)
        .with_credential_scrub(self.credential_scrub())
        .with_dangerously_skip_permissions(self.dangerously_skip_permissions);

        if !self.system_prompt.is_empty() {
            agent = agent.with_system_prompt(&self.system_prompt);
        }

        if !self.allowed_tools_csv.is_empty() {
            agent = agent.with_tools(&self.allowed_tools_csv);
        }

        if let Some(ref mcp_path) = self.mcp_config {
            agent = agent.with_mcp_config(mcp_path.clone());
        }

        if let Some(ref sid) = self.session_id {
            agent = agent.with_resume(sid.clone());
        }

        if let Some(timeout) = self.timeout {
            agent = agent.with_timeout_ms(timeout.as_millis() as u64);
        }

        Ok(agent)
    }

    /// The agent of one Claude CLI turn: [`Self::build_agent`], keeping the
    /// smallest cap `left` of the turn's, the session's and the day's as its
    /// own spend limit (`--max-budget-usd`, SL-04), which the CLI stops its
    /// agent loop at. With no cap set it gets none.
    fn turn_agent(&self, left: &SpendLeft) -> Result<ClaudeCliAgent> {
        let agent = self.build_agent()?;
        Ok(match left.tightest_usd() {
            Some(usd) => agent.with_max_budget_usd(usd),
            None => agent,
        })
    }

    /// Build the input signal for a user prompt.
    pub fn build_signal(&self, prompt: &str) -> Signal {
        Signal::builder(Kind::Prompt)
            .body(Body::text(prompt))
            .build()
    }

    /// Convert an `AgentResult` into a `TurnResult`.
    ///
    /// Extracts text from the output `Signal` and token counts from `Usage`.
    /// `session_id` is always `None` for the non-streaming path.
    fn process_result(&self, result: AgentResult, start: Instant) -> TurnResult {
        let text = result
            .output
            .body
            .as_text()
            .ok()
            .map(str::to_string)
            .unwrap_or_default();

        // ClaudeCliAgent only sets wall_ms; input/output tokens are 0.
        // The streaming path populates tokens from the result event.
        let input_tokens = u64::from(result.usage.input_tokens);
        let output_tokens = u64::from(result.usage.output_tokens);

        TurnResult {
            text,
            model: self.model_selection.backend_slug.clone(),
            input_tokens,
            output_tokens,
            tool_calls: Vec::new(),
            session_id: None,
            duration: start.elapsed(),
            cancelled: false,
        }
    }

    /// Count a finished Claude CLI turn toward the session's cap (`spend`)
    /// and the day: its cost row goes to `.roko/learn/costs.jsonl`, where
    /// the daily ceiling reads it. Best-effort: a row that is not written is
    /// logged. A cancelled turn reports no cost, so it counts nothing.
    async fn record_cli_turn(&self, spend: &SpendGuard, result: &AgentResult, started: Instant) {
        let usage = result.usage;
        let priced = usage.has_known_cost();
        spend.record_call(f64::from(usage.cost_usd), priced);
        let record = roko_learn::costs_db::CostRecord {
            timestamp: chrono::Utc::now().to_rfc3339(),
            model: self.model_selection.backend_slug.clone(),
            provider: self.model_selection.provider_key.clone(),
            role: CHAT_AGENT_ID.to_string(),
            plan_id: String::new(),
            task_id: String::new(),
            complexity_band: "standard".to_string(),
            input_tokens: u64::from(usage.input_tokens),
            output_tokens: u64::from(usage.output_tokens),
            cached_tokens: u64::from(usage.cache_read_tokens),
            cost_usd: f64::from(usage.cost_usd),
            duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            success: result.success,
            session_id: self.session_id.clone().unwrap_or_default(),
            cost_source: roko_learn::telemetry::CostSource::CliUsage,
            priced: Some(priced),
            api_equiv_usd: None,
            price_snapshot_id: None,
            priced_as: None,
        };
        let costs = roko_learn::costs_log::CostsLog::at(
            roko_fs::RokoLayout::for_project(&self.workdir).costs_path(),
        );
        if let Err(error) = costs.append(&record).await {
            tracing::warn!(
                path = %costs.path().display(),
                %error,
                "a chat turn's cost row was not written (best-effort)"
            );
        }
    }

    /// Send a single turn through the configured agent.
    ///
    /// Dispatches to the appropriate backend:
    /// - **Claude CLI** (provider_kind = `"claude_cli"`): spawns the `claude`
    ///   subprocess via [`ClaudeCliAgent`], preserves `session_id` across turns.
    /// - **API providers** (`"anthropic_api"`, `"openai_compat"`, …): delegates
    ///   to [`send_turn_api`], which manages `api_history` and calls the
    ///   provider's HTTP endpoint.
    pub async fn send_turn(
        &mut self,
        prompt: &str,
    ) -> std::result::Result<TurnResult, SessionError> {
        if !self.is_cli_provider() {
            return self.send_turn_api(prompt).await;
        }

        let started = Instant::now();
        let (spend, left) = self.spend.admit().await?;
        let agent = self.turn_agent(&left)?;
        let input = self.build_signal(prompt);
        let ctx = Context::default();
        let timeout_duration = self.timeout.unwrap_or(Duration::from_secs(300));

        let agent_result = tokio::select! {
            // Branch 1: Normal completion.
            result = agent.run(&input, &ctx) => result,

            // Branch 2: Session-level timeout fires before the agent's internal timeout.
            // ClaudeCliAgent has its own 120s internal timeout; this is the session's
            // configurable outer bound (default 300s).
            _ = tokio::time::sleep(timeout_duration) => {
                tracing::warn!(
                    timeout_secs = timeout_duration.as_secs(),
                    "turn timed out at session level"
                );
                return Ok(TurnResult::cancelled(started.elapsed()));
            }

            // Branch 3: Ctrl-C pressed by user.
            // The subprocess is killed via kill_on_drop when the agent future is dropped.
            _ = signal::ctrl_c() => {
                tracing::info!("turn cancelled by Ctrl-C");
                return Ok(TurnResult::cancelled(started.elapsed()));
            }
        };
        self.record_cli_turn(&spend, &agent_result, started).await;

        if !agent_result.success {
            let error_text = agent_result
                .output
                .body
                .as_text()
                .ok()
                .map(str::to_string)
                .unwrap_or_else(|| "agent failed".to_string());
            return Ok(TurnResult {
                text: error_text,
                model: self.model_selection.backend_slug.clone(),
                input_tokens: 0,
                output_tokens: 0,
                tool_calls: Vec::new(),
                session_id: None,
                duration: started.elapsed(),
                cancelled: false,
            });
        }

        Ok(self.process_result(agent_result, started))
    }

    /// Send a single turn in one-shot mode.
    ///
    /// One-shot mode explicitly suppresses `--resume` so each call starts
    /// a fresh conversation regardless of any stored session_id.
    /// The session_id is NOT updated after this call - one-shot turns
    /// are completely isolated from each other.
    ///
    /// For API providers (`!is_cli_provider()`) this clears `api_history`
    /// before dispatching and restores it afterward, mirroring the CLI
    /// behaviour where `--resume` is omitted.
    pub async fn send_turn_oneshot(
        &mut self,
        prompt: &str,
    ) -> std::result::Result<TurnResult, SessionError> {
        if !self.is_cli_provider() {
            // API path: save and clear history so the call is stateless.
            let saved_history = std::mem::take(&mut self.api_history);
            let result = self.send_turn_api(prompt).await;
            // Restore history regardless of success or failure.
            self.api_history = saved_history;
            return result;
        }

        // Temporarily clear session_id so build_agent() omits --resume.
        let saved_session_id = self.session_id.take();

        let result = self.send_turn(prompt).await;

        // Restore the previous session_id (one-shot does not accumulate state).
        // If the caller wants to discard state permanently, use /reset instead.
        self.session_id = saved_session_id;

        result
    }

    /// Send a turn and forward its live events into `tx` as they come: each
    /// assistant message's text, set apart from the message before it, tool
    /// calls and their results, usage, and the Claude session's id.
    ///
    /// A Claude CLI turn runs the session's agent ([`Self::build_agent`])
    /// and keeps the stream's session id as the session's, which the next
    /// turn resumes. An API provider's turn runs through
    /// [`Self::send_turn_api`], its reply sent as one delta. The session's
    /// timeout, or Ctrl-C, ends the turn as cancelled, stops the CLI and the
    /// tools it started, and leaves the session as it was.
    ///
    /// # Errors
    ///
    /// The turn failed with no reply: the Claude CLI did not start, or ended
    /// in failure before it said anything (the failure is also sent as an
    /// `Error` event), or the API call failed.
    pub async fn send_turn_streaming(
        &mut self,
        prompt: &str,
        tx: mpsc::Sender<AgentRuntimeEvent>,
    ) -> std::result::Result<TurnResult, SessionError> {
        if !self.is_cli_provider() {
            // The same shape of events as a Claude CLI turn's.
            let result = self.send_turn_api(prompt).await?;
            let _ = tx
                .send(AgentRuntimeEvent::MessageDelta {
                    text: result.text.clone(),
                })
                .await;
            let _ = tx
                .send(AgentRuntimeEvent::TokenUsage {
                    input_tokens: result.input_tokens,
                    output_tokens: result.output_tokens,
                    cache_read_tokens: 0,
                    cache_write_tokens: 0,
                    reasoning_tokens: 0,
                })
                .await;
            let _ = tx
                .send(AgentRuntimeEvent::TurnCompleted {
                    session_id: result.session_id.clone(),
                    total_cost_usd: None,
                    num_turns: Some(1),
                    is_error: false,
                })
                .await;
            let _ = tx.send(AgentRuntimeEvent::Exited { exit_code: None }).await;
            return Ok(result);
        }

        let started = Instant::now();
        let (spend, left) = self.spend.admit().await?;
        let timeout_duration = self.timeout.unwrap_or(Duration::from_secs(300));
        let agent = self.turn_agent(&left)?;
        let input = self.build_signal(prompt);
        let (run_tx, mut run_rx) = mpsc::channel::<AgentRuntimeEvent>(256);
        let mut turn = StreamedTurn::default();
        let mut run = Box::pin(agent.run_with_runtime_events(&input, run_tx));
        let deadline = tokio::time::sleep(timeout_duration);
        tokio::pin!(deadline);
        let ctrl_c = signal::ctrl_c();
        tokio::pin!(ctrl_c);
        let finished = loop {
            tokio::select! {
                result = &mut run => break Some(result),
                Some(event) = run_rx.recv() => turn.forward(event, &tx).await,
                () = &mut deadline => {
                    tracing::warn!(
                        timeout_secs = timeout_duration.as_secs(),
                        "turn timed out at session level"
                    );
                    break None;
                }
                _ = &mut ctrl_c => {
                    tracing::info!("turn cancelled by Ctrl-C");
                    break None;
                }
            }
        };
        let Some(result) = finished else {
            // Dropping the run stops the CLI and the tools it started.
            drop(run);
            let _ = tx.send(AgentRuntimeEvent::Exited { exit_code: None }).await;
            return Ok(TurnResult::cancelled(started.elapsed()));
        };
        // The run's output reader has finished: what it sent is waiting.
        while let Ok(event) = run_rx.try_recv() {
            turn.forward(event, &tx).await;
        }

        apply_session_id(&mut self.session_id, turn.session_id.clone());
        self.record_cli_turn(&spend, &result, started).await;
        let exited = AgentRuntimeEvent::Exited {
            exit_code: result.success.then_some(0),
        };
        if !result.success {
            let reason = result
                .output
                .body
                .as_text()
                .ok()
                .filter(|text| !text.trim().is_empty())
                .unwrap_or("agent failed")
                .to_string();
            tracing::warn!(reason = %reason, "Claude CLI turn failed");
            if turn.text.trim().is_empty() {
                let _ = tx
                    .send(AgentRuntimeEvent::Error {
                        message: reason.clone(),
                    })
                    .await;
                let _ = tx.send(exited).await;
                return Err(anyhow::anyhow!(reason).into());
            }
        }
        let _ = tx.send(exited).await;
        Ok(TurnResult {
            text: turn.text,
            model: self.model_selection.backend_slug.clone(),
            input_tokens: turn.input_tokens,
            output_tokens: turn.output_tokens,
            tool_calls: turn.tool_calls,
            session_id: turn.session_id,
            duration: started.elapsed(),
            cancelled: false,
        })
    }
}

/// What a streaming turn has seen of its run: the reply as streamed, its
/// tool calls, the Claude session it ran in and its latest usage.
#[derive(Default)]
struct StreamedTurn {
    text: String,
    /// A tool event came since the last text.
    after_tool: bool,
    tool_calls: Vec<ToolCallSummary>,
    pending_tool_ids: Vec<(String, usize)>,
    session_id: Option<String>,
    input_tokens: u64,
    output_tokens: u64,
}

impl StreamedTurn {
    /// Take in one event of the run and forward it to `tx`, an assistant
    /// message's text set apart from the message before it
    /// ([`separate_assistant_messages`]), so that the reply, the terminal and
    /// the live view show the same text. The session's id is the `system`
    /// event's until the `result` event names one.
    async fn forward(
        &mut self,
        mut event: AgentRuntimeEvent,
        tx: &mpsc::Sender<AgentRuntimeEvent>,
    ) {
        separate_assistant_messages(&mut event, &self.text, &mut self.after_tool);
        accumulate_tool_event(&mut self.tool_calls, &mut self.pending_tool_ids, &event);
        match &event {
            AgentRuntimeEvent::MessageDelta { text } => self.text.push_str(text),
            AgentRuntimeEvent::SystemInit { session_id, .. }
                if !session_id.is_empty() && self.session_id.is_none() =>
            {
                self.session_id = Some(session_id.clone());
            }
            AgentRuntimeEvent::TurnCompleted {
                session_id,
                is_error,
                ..
            } => {
                if let Some(session_id) = session_id.as_ref().filter(|id| !id.is_empty()) {
                    self.session_id = Some(session_id.clone());
                }
                if *is_error {
                    tracing::warn!("Claude CLI reported is_error=true in result event");
                }
            }
            AgentRuntimeEvent::TokenUsage {
                input_tokens,
                output_tokens,
                ..
            } => {
                self.input_tokens = *input_tokens;
                self.output_tokens = *output_tokens;
            }
            _ => {}
        }
        let _ = tx.send(event).await;
    }
}

/// The system prompt for interactive and one-shot chat, built like every
/// roko system prompt through `RoleSystemPromptSpec`, for the chat surface:
/// the chat identity, the workspace's conventions, the working directory and
/// project as the domain layer, and the git branch and language hints as the
/// context layer, fitted to the chat token budget.
///
/// If the composed prompt ends up empty for any reason, it falls back to the
/// chat identity alone.
fn build_chat_system_prompt(workdir: &Path, config: &Config) -> String {
    let mut task_context = TaskContext::new("").with_domain_notes(format!(
        "Working directory: {}\nProject: {}",
        workdir.display(),
        project_name_for(workdir)
    ));
    if let Ok(context) = gather_workspace_context(workdir)
        && !context.trim().is_empty()
    {
        task_context = task_context.with_context(context);
    }

    let mut spec = RoleSystemPromptSpec::new(AgentRole::Implementer, task_context, "")
        .with_surface(PromptSurface::Chat);
    if let Some(conventions) = gather_workspace_conventions(workdir) {
        spec = spec.with_extra_conventions(conventions);
    }

    let token_budget = config
        .prompt
        .token_budget
        .clamp(1, CHAT_SYSTEM_PROMPT_TOKEN_BUDGET);
    let prompt = spec.build_with_token_budget(
        token_budget,
        &TokenCounter::Heuristic {
            chars_per_token: 4.0,
        },
    );

    if prompt.trim().is_empty() {
        roko_compose::role_identity::CHAT.to_string()
    } else {
        prompt
    }
}

/// Gather lightweight workspace context: git branch and language hints.
///
/// The result is best-effort. Missing git metadata or workspace markers are
/// treated as empty context instead of a hard error.
fn gather_workspace_context(workdir: &Path) -> Result<String> {
    let mut parts = Vec::new();

    if let Some(branch) = capture_git_branch(workdir) {
        if !branch.is_empty() {
            parts.push(format!("Git branch: {branch}"));
        }
    }

    let language_hints = language_hints_for(workdir);
    if !language_hints.is_empty() {
        parts.push(format!("Language hints: {}", language_hints.join(", ")));
    }

    Ok(parts.join("\n"))
}

/// Default tools for interactive chat when no safety contract is found.
const DEFAULT_CHAT_TOOLS: &str = "Read,Glob,Grep,Bash,Edit,Write,NotebookEdit";

/// Resolve tool allowlist from safety contracts.
///
/// Looks for an `AgentContract` for the "chat" role at `.roko/safety/chat.yaml`.
/// If found, uses its `allowed_tools` field. If not found, falls back to a
/// read-oriented default set and logs a debug message.
fn resolve_tool_policy(workdir: &Path) -> String {
    let contract_path = roko_fs::RokoLayout::for_project(workdir).chat_contract_path();
    match std::fs::read_to_string(&contract_path) {
        Ok(content) => match serde_yaml_ng::from_str::<AgentContract>(&content) {
            Ok(contract) => {
                if let Some(ref allowlist) = contract.allowed_tools {
                    if !allowlist.is_empty() {
                        let tools = allowlist.join(",");
                        tracing::debug!("chat tool policy from contract: {}", tools);
                        return tools;
                    }
                }
                tracing::debug!("chat contract has no allowed_tools, using defaults");
                DEFAULT_CHAT_TOOLS.to_string()
            }
            Err(e) => {
                tracing::warn!(
                    "failed to parse chat contract at {}: {e}",
                    contract_path.display()
                );
                DEFAULT_CHAT_TOOLS.to_string()
            }
        },
        Err(_) => {
            tracing::debug!(
                "no chat safety contract at {}, using default tools",
                contract_path.display()
            );
            DEFAULT_CHAT_TOOLS.to_string()
        }
    }
}

fn gather_workspace_conventions(workdir: &Path) -> Option<String> {
    let cargo_toml = read_text_snippet(&workdir.join("Cargo.toml")).unwrap_or_default();
    let (source_samples, file_listing) = collect_workspace_samples(workdir);

    if cargo_toml.is_empty() && source_samples.is_empty() && file_listing.is_empty() {
        return None;
    }

    let source_refs = source_samples
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let file_refs = file_listing.iter().map(String::as_str).collect::<Vec<_>>();
    let conventions = detect_conventions(&cargo_toml, &source_refs, &file_refs);

    if conventions == ProjectConventions::default() {
        return None;
    }

    let fragment = conventions.to_prompt_fragment();
    if fragment.trim().is_empty() {
        None
    } else {
        Some(fragment)
    }
}

fn collect_workspace_samples(workdir: &Path) -> (Vec<String>, Vec<String>) {
    let mut source_samples = Vec::new();
    let mut file_listing = Vec::new();
    collect_workspace_samples_from_dir(workdir, workdir, 0, &mut source_samples, &mut file_listing);
    (source_samples, file_listing)
}

fn collect_workspace_samples_from_dir(
    dir: &Path,
    root: &Path,
    depth: usize,
    source_samples: &mut Vec<String>,
    file_listing: &mut Vec<String>,
) {
    if depth > MAX_WORKSPACE_SCAN_DEPTH || source_samples.len() >= MAX_WORKSPACE_SAMPLE_FILES {
        return;
    }

    let mut entries = match fs::read_dir(dir) {
        Ok(entries) => entries.filter_map(|entry| entry.ok()).collect::<Vec<_>>(),
        Err(_) => return,
    };
    entries.sort_by(|left, right| left.path().cmp(&right.path()));

    for entry in entries {
        if source_samples.len() >= MAX_WORKSPACE_SAMPLE_FILES {
            break;
        }

        let path = entry.path();
        let file_name = path.file_name().and_then(|name| name.to_str());
        if path.is_dir() {
            if file_name.map_or(false, is_skipped_dir_name) {
                continue;
            }
            collect_workspace_samples_from_dir(
                &path,
                root,
                depth + 1,
                source_samples,
                file_listing,
            );
            continue;
        }

        if !path.is_file() || !is_workspace_source_file(&path) {
            continue;
        }

        let relative = path
            .strip_prefix(root)
            .ok()
            .and_then(|relative| relative.to_str())
            .map(|relative| relative.to_string())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        file_listing.push(relative);

        if let Some(sample) = read_text_snippet(&path) {
            if !sample.trim().is_empty() {
                source_samples.push(sample);
            }
        }
    }
}

fn read_text_snippet(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut limited = file.take(MAX_WORKSPACE_SAMPLE_BYTES as u64);
    let mut bytes = Vec::new();
    limited.read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn capture_git_branch(workdir: &Path) -> Option<String> {
    let output = StdCommand::new("git")
        .args(["branch", "--show-current"])
        .current_dir(workdir)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let branch = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if branch.is_empty() {
        None
    } else {
        Some(branch)
    }
}

fn language_hints_for(workdir: &Path) -> Vec<String> {
    let mut hints = Vec::new();

    if workdir.join("Cargo.toml").is_file() || workdir.join("rust-toolchain.toml").is_file() {
        push_unique_hint(&mut hints, "Rust");
    }
    if workdir.join("package.json").is_file()
        || workdir.join("tsconfig.json").is_file()
        || workdir.join("deno.json").is_file()
        || workdir.join("deno.jsonc").is_file()
    {
        push_unique_hint(&mut hints, "TypeScript/JavaScript");
    }
    if workdir.join("pyproject.toml").is_file()
        || workdir.join("requirements.txt").is_file()
        || workdir.join("uv.lock").is_file()
    {
        push_unique_hint(&mut hints, "Python");
    }
    if workdir.join("go.mod").is_file() {
        push_unique_hint(&mut hints, "Go");
    }
    if workdir.join("pom.xml").is_file()
        || workdir.join("build.gradle").is_file()
        || workdir.join("build.gradle.kts").is_file()
    {
        push_unique_hint(&mut hints, "Java/Kotlin");
    }

    hints
}

fn push_unique_hint(hints: &mut Vec<String>, hint: &str) {
    if !hints.iter().any(|existing| existing == hint) {
        hints.push(hint.to_string());
    }
}

fn project_name_for(workdir: &Path) -> String {
    workdir
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("unknown")
        .to_string()
}

fn is_workspace_source_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some(
            "rs" | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "py"
                | "go"
                | "java"
                | "kt"
                | "swift"
                | "rb"
                | "c"
                | "h"
                | "cpp"
                | "hpp"
                | "cs"
                | "lua"
                | "sh"
        )
    )
}

fn is_skipped_dir_name(name: &str) -> bool {
    SKIP_DIR_NAMES.contains(&name)
}

/// Discover MCP config file using the standard resolution order.
///
/// Priority:
/// 1. Explicit path in `config.agent.mcp_config`
/// 2. Workspace `.roko/mcp.json`
/// 3. The workspace's own `.mcp.json`, as agent runs use
///    ([`workspace_mcp_config`])
///
/// Nothing from the user's Claude home: its MCP servers, and the tokens in
/// their environment, are the user's, and chat sessions run isolated from
/// them. Returns `None` if no MCP config is found.
fn resolve_mcp_config(workdir: &Path, config: &Config) -> Option<PathBuf> {
    if let Some(ref path) = config.agent.mcp_config {
        let resolved = if path.is_absolute() {
            path.clone()
        } else {
            workdir.join(path)
        };
        if resolved.exists() {
            tracing::debug!("MCP config from roko.toml: {}", resolved.display());
            return Some(resolved);
        }
        tracing::debug!(
            "MCP config in roko.toml does not exist: {}",
            resolved.display()
        );
    }

    let workspace_mcp = roko_fs::RokoLayout::for_project(workdir).mcp_config_path();
    if workspace_mcp.exists() {
        tracing::debug!("MCP config from workspace: {}", workspace_mcp.display());
        return Some(workspace_mcp);
    }

    match workspace_mcp_config(workdir) {
        Some(Ok((path, _))) => {
            tracing::debug!(
                "MCP config from the workspace's .mcp.json: {}",
                path.display()
            );
            Some(path)
        }
        Some(Err(err)) => {
            tracing::warn!("ignoring invalid MCP config: {err}");
            None
        }
        None => {
            tracing::debug!("no MCP config found");
            None
        }
    }
}

fn preview_text(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let mut preview: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        preview.push_str("...");
    }
    preview
}

#[cfg(test)]
mod tests {
    use super::*;

    use roko_core::foundation::ChatMessage;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use tempfile::tempdir;

    fn test_model_selection() -> EffectiveModelSelection {
        EffectiveModelSelection {
            requested_model: Some("claude-sonnet-4-6".to_string()),
            effective_model_key: "claude-sonnet-4-6".to_string(),
            provider_key: "claude_cli".to_string(),
            provider_kind: "claude_cli".to_string(),
            backend_slug: "claude-sonnet-4-6".to_string(),
            source: crate::model_selection::SelectionSource::ProjectDefault,
            reason: "test selection".to_string(),
        }
    }

    /// bug-a9a251: a chat session takes the workspace's MCP config or roko's
    /// own, never the user's Claude one. HOME is process-wide, so the check
    /// runs in a child test whose HOME holds that config.
    #[test]
    fn chat_mcp_config_ignores_the_users_claude_home() {
        let root = tempdir().unwrap();
        let claude_home = root.path().join("home").join(".claude");
        std::fs::create_dir_all(&claude_home).unwrap();
        std::fs::write(claude_home.join("mcp-config.json"), r#"{"mcpServers":{}}"#).unwrap();
        let workdir = root.path().join("project");
        std::fs::create_dir_all(&workdir).unwrap();

        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "chat_session::tests::chat_mcp_config_child"])
            .arg("--nocapture")
            .env("HOME", root.path().join("home"))
            .env("ROKO_CHAT_MCP_CHILD_WORKDIR", &workdir)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stdout}\n{stderr}");
        assert!(
            stdout.contains("1 passed"),
            "the child test did not run: {stdout}"
        );
    }

    #[test]
    fn chat_mcp_config_child() {
        let Some(workdir) = std::env::var_os("ROKO_CHAT_MCP_CHILD_WORKDIR") else {
            return;
        };
        let workdir = PathBuf::from(workdir);
        let config = Config::default();
        assert_eq!(resolve_mcp_config(&workdir, &config), None);

        let project = workdir.join(".mcp.json");
        std::fs::write(&project, r#"{"servers":[]}"#).unwrap();
        assert_eq!(resolve_mcp_config(&workdir, &config), Some(project));
    }

    /// Construct a minimal session for testing `build_agent()` and slash commands.
    fn test_session() -> ChatAgentSession {
        let model_selection = test_model_selection();
        let model = model_selection.effective_model_key.clone();
        ChatAgentSession {
            workdir: PathBuf::from("/tmp/test"),
            model,
            model_selection,
            effort: "medium".to_string(),
            system_prompt: "Test system prompt".to_string(),
            allowed_tools_csv: DEFAULT_CHAT_TOOLS.to_string(),
            mcp_config: None,
            session_id: None,
            api_history: Vec::new(),
            settings_json: None,
            timeout: Some(Duration::from_secs(30)),
            provider_base_url: None,
            provider_api_key_env: None,
            claude_command: None,
            env_passthrough: Vec::new(),
            dangerously_skip_permissions: false,
            spend: ChatSpend::off(),
        }
    }

    fn streaming_test_session(workdir: PathBuf) -> ChatAgentSession {
        let model_selection = test_model_selection();
        let model = model_selection.effective_model_key.clone();
        ChatAgentSession {
            workdir,
            model,
            model_selection,
            effort: "medium".to_string(),
            system_prompt: "Test system prompt".to_string(),
            allowed_tools_csv: DEFAULT_CHAT_TOOLS.to_string(),
            mcp_config: None,
            session_id: None,
            api_history: Vec::new(),
            settings_json: None,
            timeout: Some(Duration::from_secs(5)),
            provider_base_url: None,
            provider_api_key_env: None,
            claude_command: None,
            env_passthrough: Vec::new(),
            dangerously_skip_permissions: false,
            spend: ChatSpend::off(),
        }
    }

    /// bug-76dc76: `[agent] env_passthrough` keeps a `.env`-loaded variable
    /// in the chat's Claude CLI, as in the provider CLIs of plan runs.
    #[test]
    fn chat_credential_scrub_keeps_agent_env_passthrough() {
        let mut core = RokoConfig::default();
        core.agent.env_passthrough = vec!["AWS_*".to_string()];
        let config = Config::from_roko_config(&core).expect("convert config");
        assert_eq!(config.agent.env_passthrough, ["AWS_*"]);

        // The process-wide startup record is write-once, so build one here.
        let mut dotenv = roko_core::child_env::DotenvNames::new();
        dotenv.insert("AWS_PROFILE", true);
        dotenv.insert("OPENAI_API_KEY", true);

        let mut session = test_session();
        assert!(
            session
                .credential_scrub()
                .strips("AWS_PROFILE", "dev", &dotenv)
        );
        session.env_passthrough = config.agent.env_passthrough;
        let scrub = session.credential_scrub();
        assert!(!scrub.strips("AWS_PROFILE", "dev", &dotenv));
        assert!(scrub.strips("OPENAI_API_KEY", "sk-test-not-real", &dotenv));
    }

    fn write_fake_claude_script(tmp: &tempfile::TempDir, body: &str) -> PathBuf {
        let script = tmp.path().join("claude-fake.sh");
        std::fs::write(&script, body).expect("write fake claude script");
        #[cfg(unix)]
        {
            let mut perms = std::fs::metadata(&script).expect("metadata").permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script, perms).expect("chmod");
        }
        script
    }

    fn agent_debug(session: &ChatAgentSession) -> String {
        format!("{:?}", session.build_agent().expect("build agent"))
    }

    /// The values `env` gives `name`, in order.
    fn env_values<'a>(env: &'a [(String, String)], name: &str) -> Vec<&'a str> {
        env.iter()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
            .collect()
    }

    /// A fake `claude` that keeps, in `dir`, the arguments it was given (one
    /// per line, `args`), its environment (`env`) and the MCP config it was
    /// passed (`mcp.json`), then streams a reply, "ok".
    fn write_capturing_claude(tmp: &tempfile::TempDir, dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).expect("capture dir");
        let dir = dir.display();
        write_fake_claude_script(
            tmp,
            &format!(
                r#"#!/bin/sh
cat >/dev/null
printf '%s\n' "$@" > '{dir}/args'
env > '{dir}/env'
while [ $# -gt 0 ]; do
  if [ "$1" = "--mcp-config" ]; then cp "$2" '{dir}/mcp.json'; fi
  shift
done
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"sess-cap","model":"claude-sonnet-4-6","tools":[]}}'
printf '%s\n' '{{"type":"assistant","subtype":"message","message":{{"content":[{{"type":"text","text":"ok"}}]}}}}'
printf '%s\n' '{{"type":"result","session_id":"sess-cap","is_error":false}}'
"#
            ),
        )
    }

    /// The arguments and environment a capturing `claude` was run with.
    fn captured_run(dir: &Path) -> (Vec<String>, Vec<(String, String)>) {
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).expect("captured");
        let args = read("args").lines().map(str::to_string).collect();
        let env = read("env")
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        (args, env)
    }

    /// The value after `flag` in `args`.
    fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        let at = args.iter().position(|arg| arg == flag)?;
        args.get(at + 1).map(String::as_str)
    }

    /// find-5304cc: `roko chat`'s streaming turn is a `ClaudeCliAgent` run:
    /// the same isolation, roko's settings with the PreToolUse guard, roko's
    /// fast model as the fallback, and the chat's agent id (gap-31e8a7).
    #[tokio::test]
    async fn a_chat_turn_runs_as_every_claude_cli_run() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let workdir = tmp.path().join("work");
        std::fs::create_dir_all(&workdir).expect("workdir");
        let captured = tmp.path().join("captured");
        let script = write_capturing_claude(&tmp, &captured);

        let mut session = streaming_test_session(workdir.clone());
        session.claude_command = Some(script.display().to_string());
        let (tx, _rx) = tokio::sync::mpsc::channel(64);
        let result = session
            .send_turn_streaming("hi", tx)
            .await
            .expect("streaming turn");
        assert_eq!(result.text, "ok");
        assert_eq!(session.session_id.as_deref(), Some("sess-cap"));

        let (args, env) = captured_run(&captured);
        let isolation = roko_agent::claude_cli_agent::ClaudeIsolation::new(&workdir).args();
        let start = args
            .iter()
            .position(|arg| arg == "--add-dir")
            .unwrap_or_else(|| panic!("no isolation flags in {args:?}"));
        assert_eq!(
            args.get(start..start + isolation.len()),
            Some(&isolation[..])
        );
        let strict = args
            .iter()
            .filter(|arg| *arg == "--strict-mcp-config")
            .count();
        assert_eq!(strict, 1, "{args:?}");
        assert_eq!(
            flag_value(&args, "--fallback-model"),
            Some(roko_core::defaults::MODEL_FAST)
        );
        assert!(
            flag_value(&args, "--settings").is_some_and(|settings| settings.contains("PreToolUse")),
            "{args:?}"
        );
        assert_eq!(
            flag_value(&args, "--append-system-prompt"),
            Some("Test system prompt")
        );
        assert_eq!(flag_value(&args, "--tools"), Some(DEFAULT_CHAT_TOOLS));
        assert_eq!(env_values(&env, "CLAUDE_CODE_DISABLE_AUTO_MEMORY"), ["1"]);
        let workdir_claude_md = "CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD";
        assert_eq!(env_values(&env, workdir_claude_md), ["1"]);
        assert_eq!(
            env_values(&env, roko_core::child_env::AGENT_ID_ENV),
            [CHAT_AGENT_ID]
        );

        // The next turn resumes the session the stream named.
        let (tx, _rx) = tokio::sync::mpsc::channel(64);
        session
            .send_turn_streaming("again", tx)
            .await
            .expect("second turn");
        let (args, _) = captured_run(&captured);
        assert_eq!(flag_value(&args, "--resume"), Some("sess-cap"));
    }

    /// SL-04: a Claude CLI chat turn keeps a spend limit of its own,
    /// `--max-budget-usd`, at the smallest cap left of the turn's
    /// (`max_turn_usd`), the session's (`max_session_usd`) and the day's
    /// (`max_daily_usd`). With none set, the default, it gets no flag.
    #[tokio::test]
    async fn a_chat_turn_gets_the_smallest_cap_left_as_its_spend_limit() {
        let turn_limit = |budget: Option<roko_core::config::BudgetConfig>| async move {
            let tmp = tempfile::tempdir().expect("tempdir");
            let workdir = tmp.path().join("work");
            std::fs::create_dir_all(&workdir).expect("workdir");
            let captured = tmp.path().join("captured");
            let script = write_capturing_claude(&tmp, &captured);
            let mut session = streaming_test_session(workdir.clone());
            session.claude_command = Some(script.display().to_string());
            if let Some(budget) = budget {
                session.spend = ChatSpend::for_workspace(&workdir, &budget);
            }
            let (tx, _rx) = tokio::sync::mpsc::channel(64);
            session
                .send_turn_streaming("hi", tx)
                .await
                .expect("streaming turn");
            let (args, _) = captured_run(&captured);
            flag_value(&args, "--max-budget-usd").map(str::to_string)
        };
        let budget = |turn: f32, session: f32, day: f32| roko_core::config::BudgetConfig {
            max_turn_usd: turn,
            max_session_usd: session,
            max_daily_usd: day,
            ..roko_core::config::BudgetConfig::default()
        };
        let cases = [
            (budget(0.5, 2.0, 0.0), Some("0.500000")),
            (budget(0.5, 0.25, 0.0), Some("0.250000")),
            (budget(0.0, 0.0, 0.125), Some("0.125000")),
            (budget(0.0, 0.0, 0.0), None),
        ];
        for (budget, limit) in cases {
            let passed = turn_limit(Some(budget.clone())).await;
            assert_eq!(passed.as_deref(), limit, "{budget:?}");
        }
        assert_eq!(turn_limit(None).await, None, "a session with no ceiling");
    }

    /// bug-ca30d6: a chat turn given roko's MCP config (`{"servers": [...]}`)
    /// hands Claude Code a file in its own shape (`mcpServers`), as every
    /// Claude CLI run gets (bug-33c4f8).
    #[tokio::test]
    async fn a_chat_turn_gets_an_mcp_servers_file() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let workdir = tmp.path().join("work");
        std::fs::create_dir_all(&workdir).expect("workdir");
        let roko_mcp = workdir.join(".mcp.json");
        std::fs::write(
            &roko_mcp,
            r#"{"servers": [{"name": "github", "command": "roko-mcp-github", "args": ["--stdio"]}]}"#,
        )
        .expect("write .mcp.json");
        let captured = tmp.path().join("captured");
        let script = write_capturing_claude(&tmp, &captured);

        let mut session = streaming_test_session(workdir.clone());
        session.claude_command = Some(script.display().to_string());
        session.mcp_config = Some(roko_mcp.clone());
        let (tx, _rx) = tokio::sync::mpsc::channel(64);
        session
            .send_turn_streaming("hi", tx)
            .await
            .expect("streaming turn");

        let (args, _) = captured_run(&captured);
        let passed = flag_value(&args, "--mcp-config").expect("an MCP config flag");
        assert_ne!(
            Path::new(passed),
            roko_mcp,
            "Claude Code got roko's own file"
        );
        let file: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(captured.join("mcp.json")).expect("the passed MCP config"),
        )
        .expect("MCP config JSON");
        assert_eq!(
            file,
            serde_json::json!({"mcpServers": {"github": {
                "type": "stdio",
                "command": "roko-mcp-github",
                "args": ["--stdio"],
                "env": {}
            }}})
        );
    }

    /// find-5304cc: a session runs the Claude CLI its provider names
    /// (`[providers.<key>] command`), not whatever `claude` is on `PATH`.
    #[test]
    fn a_chat_session_runs_its_providers_claude_command() {
        let core: RokoConfig = toml::from_str(
            r#"
[providers.claude-wrapped]
kind = "claude_cli"
command = "/opt/roko/claude-wrapper"
"#,
        )
        .expect("roko.toml");
        let config = Config::from_roko_config(&core).expect("convert config");
        let mut selection = test_model_selection();
        selection.provider_key = "claude-wrapped".to_string();
        let session =
            ChatAgentSession::new(&config, PathBuf::from("/tmp/test"), selection).expect("session");
        assert_eq!(
            session.claude_command.as_deref(),
            Some("/opt/roko/claude-wrapper")
        );
        let debug = agent_debug(&session);
        assert!(
            debug.contains("program: \"/opt/roko/claude-wrapper\""),
            "{debug}"
        );

        let unnamed = ChatAgentSession::new(
            &Config::default(),
            PathBuf::from("/tmp/test"),
            test_model_selection(),
        )
        .expect("session");
        assert!(agent_debug(&unnamed).contains("program: \"claude\""));
    }

    /// `roko chat` skips Claude's permission checks only when the workspace
    /// opts in with `runner.dangerously_skip_permissions`.
    #[tokio::test]
    async fn chat_skips_permissions_only_when_configured() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let captured = tmp.path().join("captured");
        let script = write_capturing_claude(&tmp, &captured);
        let mut session = streaming_test_session(tmp.path().to_path_buf());
        session.claude_command = Some(script.display().to_string());
        for enabled in [false, true] {
            session.dangerously_skip_permissions = enabled;
            let (tx, _rx) = tokio::sync::mpsc::channel(64);
            session
                .send_turn_streaming("hi", tx)
                .await
                .expect("streaming turn");
            let (args, _) = captured_run(&captured);
            let skips = args
                .iter()
                .any(|arg| arg == "--dangerously-skip-permissions");
            assert_eq!(skips, enabled, "streaming turn");
            let debug = agent_debug(&session);
            assert!(
                debug.contains(&format!("dangerously_skip_permissions: {enabled}")),
                "{debug}"
            );
        }
    }

    #[test]
    fn first_turn_build_agent_has_no_resume() {
        let session = test_session();
        assert!(session.session_id.is_none());

        let debug = agent_debug(&session);
        assert!(debug.contains("model: \"claude-sonnet-4-6\""), "{debug}");
        assert!(debug.contains("effort: \"medium\""), "{debug}");
        assert!(
            debug.contains("system_prompt: Some(\"Test system prompt\")"),
            "{debug}"
        );
        assert!(
            debug.contains("allowed_tools: Some(\"Read,Glob,Grep,Bash,Edit,Write,NotebookEdit\")"),
            "{debug}"
        );
        assert!(debug.contains("resume: None"), "{debug}");
        assert!(debug.contains("timeout_ms: 30000"), "{debug}");
    }

    #[test]
    fn second_turn_build_agent_uses_resume() {
        let mut session = test_session();
        apply_session_id(&mut session.session_id, Some("sess-abc-123".to_string()));

        assert_eq!(session.session_id.as_deref(), Some("sess-abc-123"));

        let debug = agent_debug(&session);
        assert!(debug.contains("resume: Some(\"sess-abc-123\")"), "{debug}");
        assert_eq!(session.session_id.as_deref(), Some("sess-abc-123"));
    }

    #[tokio::test]
    async fn send_turn_routes_to_api_path_for_non_cli_provider() {
        // Without an API key in the environment the call must fail at the key
        // resolution step, NOT at the entry guard.  This proves that send_turn
        // routes through send_turn_api instead of returning
        // ApiProviderNotImplemented immediately.
        let mut session = test_session();
        session.model_selection.provider_kind = "anthropic_api".to_string();
        session.model_selection.backend_slug = "claude-sonnet-4-6".to_string();
        session.model = "claude-sonnet-4-6".to_string();

        // Make sure the key is absent so we get a clean ApiKeyMissing error.
        let env_var = "ANTHROPIC_API_KEY";
        if std::env::var(env_var).is_ok() {
            return; // key present — would attempt real HTTP call; skip.
        }

        let error = session.send_turn("hello").await.unwrap_err();
        match error {
            SessionError::ApiKeyMissing {
                provider,
                env_var: checked_var,
            } => {
                assert_eq!(provider, "anthropic_api");
                assert_eq!(checked_var, env_var);
            }
            other => panic!("expected ApiKeyMissing, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn send_turn_oneshot_api_path_preserves_history_on_error() {
        // send_turn_oneshot for an API provider saves + restores api_history
        // even when the call fails (e.g. missing key).
        let mut session = test_session();
        session.model_selection.provider_kind = "openai_compat".to_string();
        session.model_selection.backend_slug = "gpt-4.1-nano".to_string();
        session.model = "gpt-4.1-nano".to_string();
        session.session_id = Some("sess-keep".to_string());

        // Pre-populate history to verify it is restored.
        use roko_core::foundation::MessageRole;
        session.api_history.push(ChatMessage {
            role: MessageRole::User,
            content: "prior turn".to_string(),
        });

        let env_var = "OPENAI_COMPAT_API_KEY";
        if std::env::var(env_var).is_ok() {
            return; // key present — would attempt real HTTP call; skip.
        }

        let error = session.send_turn_oneshot("hello").await.unwrap_err();
        match error {
            SessionError::ApiKeyMissing { provider, .. } => {
                assert_eq!(provider, "openai_compat");
            }
            other => panic!("expected ApiKeyMissing, got {other:?}"),
        }

        // History must be unchanged after a one-shot failure.
        assert_eq!(session.api_history.len(), 1);
        assert_eq!(session.api_history[0].content, "prior turn");

        // CLI session_id is unrelated and must be untouched.
        assert_eq!(session.session_id.as_deref(), Some("sess-keep"));
    }

    #[test]
    fn api_key_env_var_anthropic() {
        let mut session = test_session();
        session.model_selection.provider_kind = "anthropic_api".to_string();
        assert_eq!(session.api_key_env_var(), "ANTHROPIC_API_KEY");
    }

    #[test]
    fn api_key_env_var_openai_compat() {
        let mut session = test_session();
        session.model_selection.provider_kind = "openai_compat".to_string();
        assert_eq!(session.api_key_env_var(), "OPENAI_COMPAT_API_KEY");
    }

    #[test]
    fn api_key_env_var_gemini() {
        let mut session = test_session();
        session.model_selection.provider_kind = "gemini_api".to_string();
        assert_eq!(session.api_key_env_var(), "GEMINI_API_KEY");
    }

    #[test]
    fn resolve_api_key_returns_missing_when_env_absent() {
        let mut session = test_session();
        session.model_selection.provider_kind = "anthropic_api".to_string();
        // Ensure the variable is absent for this test.
        let var = session.api_key_env_var();
        let was_set = std::env::var(&var).is_ok();
        if was_set {
            // Key is present in environment — skip test rather than removing it.
            return;
        }
        let err = session.resolve_api_key().unwrap_err();
        match err {
            SessionError::ApiKeyMissing { provider, env_var } => {
                assert_eq!(provider, "anthropic_api");
                assert_eq!(env_var, "ANTHROPIC_API_KEY");
            }
            other => panic!("expected ApiKeyMissing, got {other:?}"),
        }
    }

    #[test]
    fn classify_http_error_401_is_auth_error() {
        let session = test_session();
        let err = session.classify_http_error(401, "unauthorized");
        assert!(
            matches!(err, SessionError::AuthError { status: 401, .. }),
            "{err:?}"
        );
    }

    #[test]
    fn classify_http_error_429_is_rate_limited() {
        let session = test_session();
        let err = session.classify_http_error(429, "{}");
        assert!(matches!(err, SessionError::RateLimited { .. }), "{err:?}");
    }

    #[test]
    fn classify_http_error_429_with_retry_after() {
        let session = test_session();
        let body = r#"{"error":{"retry_after":30}}"#;
        let err = session.classify_http_error(429, body);
        match err {
            SessionError::RateLimited { retry_after, .. } => {
                assert!(retry_after.contains("30"), "{retry_after}");
            }
            other => panic!("expected RateLimited, got {other:?}"),
        }
    }

    #[test]
    fn classify_http_error_500_is_network_error() {
        let session = test_session();
        let err = session.classify_http_error(500, "internal error");
        assert!(matches!(err, SessionError::NetworkError { .. }), "{err:?}");
    }

    #[tokio::test]
    async fn send_turn_api_does_not_mutate_history_on_key_missing() {
        // When the API key is missing, resolve_api_key() returns early before
        // the user message is pushed to api_history.  History must be unchanged.
        let mut session = test_session();
        session.model_selection.provider_kind = "anthropic_api".to_string();
        session.model_selection.backend_slug = "claude-sonnet-4-6".to_string();

        let var = session.api_key_env_var();
        if std::env::var(&var).is_ok() {
            return; // key present — would attempt real HTTP call; skip.
        }

        let err = session.send_turn_api("first message").await.unwrap_err();
        assert!(matches!(err, SessionError::ApiKeyMissing { .. }), "{err:?}");

        // Key resolution happens before history mutation, so history is empty.
        assert!(
            session.api_history.is_empty(),
            "history should be empty when key check fails early"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn send_turn_api_records_chat_feedback_and_provider_health() {
        let tmp = tempdir().expect("tempdir");
        let script = write_fake_claude_script(
            &tmp,
            r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"chat feedback ok"}}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}'
"#,
        );
        std::fs::write(
            tmp.path().join("roko.toml"),
            format!(
                r#"
[providers.mock]
kind = "claude_cli"
command = "{}"

[models.mock-chat]
provider = "mock"
slug = "mock-chat"
max_output = 4096
"#,
                script.display()
            ),
        )
        .expect("write roko.toml");

        let mut session = test_session();
        session.workdir = tmp.path().to_path_buf();
        session.model = "mock-chat".to_string();
        session.model_selection.requested_model = Some("mock-chat".to_string());
        session.model_selection.effective_model_key = "mock-chat".to_string();
        session.model_selection.provider_key = "mock".to_string();
        session.model_selection.provider_kind = "claude_cli".to_string();
        session.model_selection.backend_slug = "mock-chat".to_string();

        let result = session
            .send_turn_api("hello from chat")
            .await
            .expect("mock chat turn");

        assert_eq!(result.model, "mock-chat");
        assert!(!result.text.trim().is_empty());
        assert_eq!(session.api_history.len(), 2);

        let learn_dir = tmp.path().join(".roko").join("learn");
        let efficiency =
            std::fs::read_to_string(learn_dir.join("efficiency.jsonl")).expect("efficiency log");
        assert!(
            efficiency.contains(r#""kind":"model_call""#),
            "{efficiency}"
        );
        assert!(efficiency.contains(r#""role":"chat""#), "{efficiency}");
        assert!(efficiency.contains(r#""provider":"mock""#), "{efficiency}");

        let health =
            std::fs::read_to_string(learn_dir.join("provider-health.json")).expect("health log");
        let health_json: serde_json::Value = serde_json::from_str(&health).expect("health json");
        assert_eq!(
            health_json
                .pointer("/providers/mock/total_requests")
                .and_then(serde_json::Value::as_u64),
            Some(1),
            "{health}"
        );

        // A chat turn is a capture: it trains no router (find-e6f156).
        assert!(
            !learn_dir.join("cascade-router.json").exists(),
            "a chat turn wrote the router"
        );
    }

    /// bug-724982: a chat turn whose model call reported usage writes one
    /// cost row, where `roko status` and the daily budget read spend.
    #[tokio::test(flavor = "current_thread")]
    async fn chat_calls_write_cost_rows() {
        let tmp = tempdir().expect("tempdir");
        let script = write_fake_claude_script(
            &tmp,
            r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"chat cost ok"}}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.002,"usage":{"input_tokens":12,"output_tokens":5}}'
"#,
        );
        std::fs::write(
            tmp.path().join("roko.toml"),
            format!(
                r#"
[providers.mock]
kind = "claude_cli"
command = "{}"

[models.mock-chat]
provider = "mock"
slug = "mock-chat"
max_output = 4096
"#,
                script.display()
            ),
        )
        .expect("write roko.toml");

        let mut session = test_session();
        session.workdir = tmp.path().to_path_buf();
        session.model = "mock-chat".to_string();
        session.model_selection.requested_model = Some("mock-chat".to_string());
        session.model_selection.effective_model_key = "mock-chat".to_string();
        session.model_selection.provider_key = "mock".to_string();
        session.model_selection.provider_kind = "claude_cli".to_string();
        session.model_selection.backend_slug = "mock-chat".to_string();

        session
            .send_turn_api("hello from chat")
            .await
            .expect("mock chat turn");

        let costs = std::fs::read_to_string(tmp.path().join(".roko/learn/costs.jsonl"))
            .expect("the chat turn's cost row");
        let rows: Vec<serde_json::Value> = costs
            .lines()
            .map(|line| serde_json::from_str(line).expect("cost row"))
            .collect();
        assert_eq!(rows.len(), 1, "{costs}");
        assert_eq!(rows[0]["role"], "chat", "{costs}");
        assert_eq!(rows[0]["provider"], "mock", "{costs}");
        assert_eq!(rows[0]["input_tokens"], 12, "{costs}");
        assert_eq!(rows[0]["output_tokens"], 5, "{costs}");
    }

    /// gap-b8291a: a chat turn on a model roko has no price for, whose
    /// provider reports no cost, counts at the fallback rate, the price
    /// snapshot's priciest model's, as a plan run's call does: the session's
    /// cap binds on it and admits the next turn, where the turn's cost was
    /// unknown and the next was refused. Its cost row names the model whose
    /// rates estimated it.
    #[tokio::test(flavor = "current_thread")]
    async fn a_chat_api_turn_on_an_unpriced_model_counts_at_the_fallback_rate() {
        let tmp = tempdir().expect("tempdir");
        let script = write_fake_claude_script(
            &tmp,
            r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"unpriced ok"}}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0,"usage":{"input_tokens":1000,"output_tokens":500}}'
"#,
        );
        std::fs::write(
            tmp.path().join("roko.toml"),
            format!(
                r#"
[providers.mock]
kind = "claude_cli"
command = "{}"

[models.mock-chat]
provider = "mock"
slug = "mock-chat"
max_output = 4096
"#,
                script.display()
            ),
        )
        .expect("write roko.toml");

        let mut session = test_session();
        session.workdir = tmp.path().to_path_buf();
        session.model = "mock-chat".to_string();
        session.model_selection.requested_model = Some("mock-chat".to_string());
        session.model_selection.effective_model_key = "mock-chat".to_string();
        session.model_selection.provider_key = "mock".to_string();
        session.model_selection.provider_kind = "claude_cli".to_string();
        session.model_selection.backend_slug = "mock-chat".to_string();
        let budget = roko_core::config::BudgetConfig {
            max_session_usd: 1.0,
            ..roko_core::config::BudgetConfig::default()
        };
        session.spend = ChatSpend::for_workspace(tmp.path(), &budget);

        session
            .send_turn_api("hello from chat")
            .await
            .expect("the unpriced chat turn");

        let fable = roko_core::pricing_snapshot::PriceSnapshot::builtin()
            .expect("the built-in snapshot")
            .fallback_row()
            .cloned()
            .expect("its priciest row");
        let estimate = (1_000.0 * fable.input + 500.0 * fable.output) / 1e6;
        let spent = session.spend.session.spent();
        assert_eq!(spent.unpriced_calls, 0, "{spent:?}");
        assert!(
            (spent.usd() - estimate).abs() < 1e-6,
            "{spent:?} for {estimate}"
        );
        session
            .spend
            .admit()
            .await
            .expect("the session's cap admits the next turn");

        let costs = std::fs::read_to_string(tmp.path().join(".roko/learn/costs.jsonl"))
            .expect("the chat turn's cost row");
        let row: serde_json::Value =
            serde_json::from_str(costs.lines().next().expect("a row")).expect("a cost row");
        assert_eq!(row["priced_as"], fable.slug.as_str(), "{row}");
        assert_eq!(row["priced"], true, "{row}");
        let counted = row["cost_usd"].as_f64().expect("cost_usd");
        assert!((counted - estimate).abs() < 1e-9, "{row}");
    }

    #[test]
    fn cancelled_turn_result_has_empty_payload() {
        let duration = Duration::from_secs(7);
        let result = TurnResult::cancelled(duration);

        assert!(result.cancelled);
        assert_eq!(result.duration, duration);
        assert!(result.text.is_empty());
        assert!(result.model.is_empty());
        assert_eq!(result.input_tokens, 0);
        assert_eq!(result.output_tokens, 0);
        assert!(result.tool_calls.is_empty());
        assert!(result.session_id.is_none());
    }

    #[tokio::test]
    async fn streaming_turn_captures_final_session_and_latest_usage() {
        let tmp = tempdir().expect("tempdir");
        let script = write_fake_claude_script(
            &tmp,
            r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"system","subtype":"init","session_id":"sess-init","model":"claude-sonnet-4-6","tools":[]}'
printf '%s\n' '{"type":"assistant","subtype":"message","message":{"content":[{"type":"text","text":"hello "},{"type":"text","text":"world"},{"type":"tool_use","id":"tool-1","name":"Read","input":{"path":"foo"}}],"usage":{"input_tokens":7,"output_tokens":8,"cache_creation_input_tokens":1,"cache_read_input_tokens":2}}}'
printf '%s\n' '{"type":"tool","subtype":"result","tool_name":"Read","tool_use_id":"tool-1","content":"tool output"}'
printf '%s\n' '{"type":"result","session_id":"sess-final","model":"claude-sonnet-4-6","total_cost_usd":0.25,"is_error":false,"usage":{"input_tokens":11,"output_tokens":22,"cache_creation_input_tokens":33,"cache_read_input_tokens":44}}'
"#,
        );

        let mut session = streaming_test_session(tmp.path().to_path_buf());
        let (tx, mut rx) = tokio::sync::mpsc::channel(32);
        session.claude_command = Some(script.display().to_string());
        let result = session
            .send_turn_streaming("hi", tx)
            .await
            .expect("streaming turn");

        let mut events = Vec::new();
        while let Some(event) = rx.recv().await {
            events.push(event);
        }

        assert_eq!(session.session_id.as_deref(), Some("sess-final"));
        assert_eq!(result.session_id.as_deref(), Some("sess-final"));
        assert_eq!(result.model, "claude-sonnet-4-6");
        assert_eq!(result.text, "hello world");
        assert_eq!(result.input_tokens, 11);
        assert_eq!(result.output_tokens, 22);
        assert_eq!(result.tool_calls.len(), 1);
        assert_eq!(result.tool_calls[0].name, "Read");
        assert_eq!(result.tool_calls[0].input_abbrev, "tool output");

        assert!(events.iter().any(|event| matches!(
            event,
            AgentRuntimeEvent::SystemInit {
                session_id,
                ..
            } if session_id == "sess-init"
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            AgentRuntimeEvent::TurnCompleted {
                session_id: Some(session_id),
                ..
            } if session_id == "sess-final"
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            AgentRuntimeEvent::TokenUsage {
                input_tokens: 11,
                output_tokens: 22,
                ..
            }
        )));
    }

    #[tokio::test]
    async fn streaming_turn_keeps_system_session_when_result_is_empty() {
        let tmp = tempdir().expect("tempdir");
        let script = write_fake_claude_script(
            &tmp,
            r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"system","subtype":"init","session_id":"sess-init-only","model":"claude-sonnet-4-6","tools":[]}'
printf '%s\n' '{"type":"assistant","subtype":"message","message":{"content":[{"type":"text","text":"partial"}],"usage":{"input_tokens":3,"output_tokens":4,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}}}'
printf '%s\n' '{"type":"result","session_id":"","model":"claude-sonnet-4-6","total_cost_usd":0.10,"is_error":false,"usage":{"input_tokens":9,"output_tokens":10,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}}'
"#,
        );

        let mut session = streaming_test_session(tmp.path().to_path_buf());
        let (tx, _rx) = tokio::sync::mpsc::channel(32);
        session.claude_command = Some(script.display().to_string());
        let result = session
            .send_turn_streaming("hi", tx)
            .await
            .expect("streaming turn");

        assert_eq!(session.session_id.as_deref(), Some("sess-init-only"));
        assert_eq!(result.session_id.as_deref(), Some("sess-init-only"));
        assert_eq!(result.input_tokens, 9);
        assert_eq!(result.output_tokens, 10);
        assert_eq!(result.text, "partial");
    }

    /// bug-6ae24e: the text of assistant messages split by tool calls does
    /// not run together, in the reply or in the forwarded deltas.
    #[tokio::test]
    async fn streaming_turn_separates_assistant_messages() {
        let tmp = tempdir().expect("tempdir");
        let script = write_fake_claude_script(
            &tmp,
            r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"system","subtype":"init","session_id":"sess-split","model":"claude-sonnet-4-6","tools":[]}'
printf '%s\n' '{"type":"assistant","subtype":"message","message":{"content":[{"type":"text","text":"Looking at the repository."},{"type":"tool_use","id":"tool-1","name":"Glob","input":{"pattern":"Cargo.toml"}}]}}'
printf '%s\n' '{"type":"tool","subtype":"result","tool_name":"Glob","tool_use_id":"tool-1","content":"no matches"}'
printf '%s\n' '{"type":"assistant","subtype":"message","message":{"content":[{"type":"text","text":"No Cargo.toml exists yet.\n"},{"type":"tool_use","id":"tool-2","name":"Read","input":{"path":"README.md"}}]}}'
printf '%s\n' '{"type":"tool","subtype":"result","tool_name":"Read","tool_use_id":"tool-2","content":"readme"}'
printf '%s\n' '{"type":"assistant","subtype":"message","message":{"content":[{"type":"text","text":"Done."}]}}'
printf '%s\n' '{"type":"result","session_id":"sess-split","model":"claude-sonnet-4-6","total_cost_usd":0.01,"is_error":false}'
"#,
        );

        let mut session = streaming_test_session(tmp.path().to_path_buf());
        let (tx, mut rx) = tokio::sync::mpsc::channel(32);
        session.claude_command = Some(script.display().to_string());
        let result = session
            .send_turn_streaming("hi", tx)
            .await
            .expect("streaming turn");

        let mut streamed = String::new();
        while let Some(event) = rx.recv().await {
            if let AgentRuntimeEvent::MessageDelta { text } = event {
                streamed.push_str(&text);
            }
        }

        assert_eq!(
            result.text,
            "Looking at the repository.\n\nNo Cargo.toml exists yet.\n\nDone."
        );
        assert_eq!(streamed, result.text);
        assert_eq!(result.tool_calls.len(), 2);
    }

    #[tokio::test]
    async fn streaming_turn_timeout_returns_cancelled_without_persisting_partial_state() {
        let tmp = tempdir().expect("tempdir");
        let script = write_fake_claude_script(
            &tmp,
            r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"system","subtype":"init","session_id":"sess-timeout","model":"claude-sonnet-4-6","tools":[]}'
sleep 5
"#,
        );

        let mut session = streaming_test_session(tmp.path().to_path_buf());
        session.timeout = Some(Duration::from_millis(250));
        let (tx, _rx) = tokio::sync::mpsc::channel(32);
        session.claude_command = Some(script.display().to_string());
        let result = session
            .send_turn_streaming("hi", tx)
            .await
            .expect("streaming turn");

        assert!(result.cancelled);
        assert!(result.session_id.is_none());
        assert_eq!(result.input_tokens, 0);
        assert_eq!(result.output_tokens, 0);
        assert!(session.session_id.is_none());
    }

    #[test]
    fn chat_system_prompt_is_the_chat_surface_of_the_role_prompt() {
        let workdir = tempfile::tempdir().expect("tempdir");
        let prompt = build_chat_system_prompt(workdir.path(), &Config::default());
        assert!(
            prompt.starts_with(roko_compose::role_identity::CHAT),
            "{prompt}"
        );
        assert!(prompt.contains("Working directory:"), "{prompt}");
        assert!(prompt.contains("## Project Conventions"), "{prompt}");
        assert!(!prompt.contains("tool allowlist"), "{prompt}");
    }

    #[test]
    fn accumulate_tool_event_links_output_by_id() {
        let mut tool_calls = Vec::new();
        let mut pending_ids = Vec::new();

        accumulate_tool_event(
            &mut tool_calls,
            &mut pending_ids,
            &AgentRuntimeEvent::ToolCall {
                id: "tool-1".to_string(),
                name: "Read".to_string(),
            },
        );
        accumulate_tool_event(
            &mut tool_calls,
            &mut pending_ids,
            &AgentRuntimeEvent::ToolOutput {
                id: "tool-1".to_string(),
                output: "é".repeat(201),
            },
        );

        assert_eq!(tool_calls.len(), 1);
        assert_eq!(tool_calls[0].name, "Read");
        assert!(tool_calls[0].success);
        assert_eq!(tool_calls[0].input_abbrev.chars().count(), 203);
        assert!(tool_calls[0].input_abbrev.ends_with("..."));
        assert!(pending_ids.is_empty());
    }

    #[test]
    fn accumulate_tool_event_ignores_unmatched_output() {
        let mut tool_calls = Vec::new();
        let mut pending_ids = Vec::new();

        accumulate_tool_event(
            &mut tool_calls,
            &mut pending_ids,
            &AgentRuntimeEvent::ToolOutput {
                id: "missing".to_string(),
                output: "orphan".to_string(),
            },
        );

        assert!(tool_calls.is_empty());
        assert!(pending_ids.is_empty());
    }

    mod streaming_tests {
        use super::{ToolCallSummary, accumulate_tool_event};
        use roko_agent::provider::claude_cli::parse_stream_line;
        use roko_agent::runtime_events::AgentRuntimeEvent;

        /// Mock Claude CLI `stream-json` output used to prove the full
        /// parser -> accumulator -> renderer path without any subprocesses.
        const MOCK_STREAM: &str = concat!(
            r#"{"type":"system","subtype":"init","session_id":"sess-test-123","model":"claude-sonnet-4-6","tools":[]}"#,
            "\n",
            r#"{"type":"assistant","subtype":"message","message":{"content":[{"type":"text","text":"Hello, "}],"usage":null}}"#,
            "\n",
            r#"{"type":"assistant","subtype":"message","message":{"content":[{"type":"text","text":"world!"}],"usage":null}}"#,
            "\n",
            r#"{"type":"assistant","subtype":"message","message":{"content":[{"type":"tool_use","id":"tu_1","name":"Read","input":{"path":"foo"}}],"usage":null}}"#,
            "\n",
            r#"{"type":"tool","subtype":"result","tool_name":"Read","tool_use_id":"tu_1","content":"file contents here"}"#,
            "\n",
            r#"{"type":"result","session_id":"sess-test-123","total_cost_usd":0.01,"num_turns":1,"is_error":false,"usage":{"input_tokens":150,"output_tokens":42,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}}"#,
            "\n",
        );

        fn parsed_mock_stream_events() -> Vec<AgentRuntimeEvent> {
            MOCK_STREAM.lines().flat_map(parse_stream_line).collect()
        }

        #[test]
        fn parse_text_deltas_incrementally() {
            let text_deltas: Vec<String> = parsed_mock_stream_events()
                .into_iter()
                .filter_map(|event| match event {
                    AgentRuntimeEvent::MessageDelta { text } => Some(text),
                    _ => None,
                })
                .collect();

            assert_eq!(
                text_deltas,
                vec!["Hello, ".to_string(), "world!".to_string()]
            );
        }

        #[test]
        fn parse_session_id_from_system_event() {
            let events = parsed_mock_stream_events();
            let system_event = events
                .iter()
                .find(|event| matches!(event, AgentRuntimeEvent::SystemInit { .. }));

            assert!(system_event.is_some(), "should have SystemInit event");

            if let Some(AgentRuntimeEvent::SystemInit { session_id, model }) = system_event {
                assert_eq!(session_id, "sess-test-123");
                assert_eq!(model, "claude-sonnet-4-6");
            }
        }

        #[test]
        fn parse_session_id_from_result_event() {
            let events = parsed_mock_stream_events();
            let turn_completed = events
                .iter()
                .find(|event| matches!(event, AgentRuntimeEvent::TurnCompleted { .. }));

            assert!(turn_completed.is_some(), "should have TurnCompleted event");

            if let Some(AgentRuntimeEvent::TurnCompleted {
                session_id,
                is_error,
                ..
            }) = turn_completed
            {
                assert_eq!(session_id.as_deref(), Some("sess-test-123"));
                assert!(!is_error);
            }
        }

        #[test]
        fn parse_token_usage_from_result() {
            let events = parsed_mock_stream_events();
            let usage_events: Vec<_> = events
                .iter()
                .filter(|event| matches!(event, AgentRuntimeEvent::TokenUsage { .. }))
                .collect();

            assert_eq!(usage_events.len(), 1, "expected one TokenUsage event");

            if let AgentRuntimeEvent::TokenUsage {
                input_tokens,
                output_tokens,
                ..
            } = usage_events[0]
            {
                assert_eq!(*input_tokens, 150);
                assert_eq!(*output_tokens, 42);
            }
        }

        #[test]
        fn parse_tool_events() {
            let events = parsed_mock_stream_events();
            let tool_calls: Vec<_> = events
                .iter()
                .filter(|event| matches!(event, AgentRuntimeEvent::ToolCall { .. }))
                .collect();
            let tool_outputs: Vec<_> = events
                .iter()
                .filter(|event| matches!(event, AgentRuntimeEvent::ToolOutput { .. }))
                .collect();

            assert_eq!(tool_calls.len(), 1, "expected 1 ToolCall");
            assert_eq!(tool_outputs.len(), 1, "expected 1 ToolOutput");

            if let AgentRuntimeEvent::ToolCall { id, name } = &tool_calls[0] {
                assert_eq!(id, "tu_1");
                assert_eq!(name, "Read");
            }
            if let AgentRuntimeEvent::ToolOutput { id, output } = &tool_outputs[0] {
                assert_eq!(id, "tu_1");
                assert_eq!(output, "file contents here");
            }
        }

        #[test]
        fn empty_lines_produce_no_events() {
            assert!(parse_stream_line("").is_empty());
            assert!(parse_stream_line("   ").is_empty());
            assert!(parse_stream_line("{not json}").is_empty());
        }

        #[test]
        fn error_event_parsed() {
            let events = parse_stream_line(r#"{"type":"error","message":"rate limited"}"#);
            assert_eq!(events.len(), 1, "expected 1 Error event");
            if let AgentRuntimeEvent::Error { message } = &events[0] {
                assert!(message.contains("rate limited"));
            } else {
                panic!("expected AgentRuntimeEvent::Error");
            }
        }

        #[tokio::test]
        async fn streaming_channel_receives_events() {
            let expected = parsed_mock_stream_events();
            let (tx, mut rx) = tokio::sync::mpsc::channel::<AgentRuntimeEvent>(100);

            let tx_clone = tx.clone();
            let handle = tokio::spawn(async move {
                for line in MOCK_STREAM.lines() {
                    for event in parse_stream_line(line) {
                        let _ = tx_clone.send(event).await;
                    }
                }
            });

            drop(tx);
            let _ = handle.await;

            let mut received = Vec::new();
            while let Some(event) = rx.recv().await {
                received.push(event);
            }

            assert_eq!(received, expected);
        }

        #[test]
        fn accumulate_tool_event_matches_by_id() {
            let mut tool_calls: Vec<ToolCallSummary> = Vec::new();
            let mut pending_ids: Vec<(String, usize)> = Vec::new();

            for event in parsed_mock_stream_events() {
                accumulate_tool_event(&mut tool_calls, &mut pending_ids, &event);
            }

            assert_eq!(tool_calls.len(), 1);
            assert_eq!(tool_calls[0].name, "Read");
            assert_eq!(tool_calls[0].input_abbrev, "file contents here");
            assert!(tool_calls[0].success);
            assert!(pending_ids.is_empty());
        }

        #[test]
        fn tool_output_truncated_at_200_chars() {
            let mut tool_calls: Vec<ToolCallSummary> = Vec::new();
            let mut pending_ids: Vec<(String, usize)> = Vec::new();

            accumulate_tool_event(
                &mut tool_calls,
                &mut pending_ids,
                &AgentRuntimeEvent::ToolCall {
                    id: "tu_x".to_string(),
                    name: "Read".to_string(),
                },
            );
            let long_output = "a".repeat(300);
            accumulate_tool_event(
                &mut tool_calls,
                &mut pending_ids,
                &AgentRuntimeEvent::ToolOutput {
                    id: "tu_x".to_string(),
                    output: long_output,
                },
            );

            assert_eq!(tool_calls[0].input_abbrev.len(), 203);
            assert!(tool_calls[0].input_abbrev.ends_with("..."));
        }
    }
}
