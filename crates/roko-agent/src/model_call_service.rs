//! ModelCallService -- concrete implementation of `ModelCaller`.
//!
//! Wraps the existing provider dispatch (`create_agent_for_model`) with model
//! resolution, cost tracking, event emission, and feedback recording.

use crate::cost_table::CostTable;
use crate::multimodal::contains_images;
use crate::observer::InferenceObserver;
use crate::provider::{
    AgentCreationError, AgentOptions, LocalToolRuntime, create_agent_for_model_async,
    web_search_refusal,
};
use crate::rate_limit::ProviderRateLimiter;
use crate::safety::contract::AgentContract;
use crate::safety::role_network;
use async_trait::async_trait;
use roko_core::config::schema::RokoConfig;
use roko_core::foundation::{
    CachePolicy, ChatMessage, FeedbackEvent, FeedbackSink, GatewayError, MessageRole,
    ModelCallRequest, ModelCallResponse, ModelCaller, ModelInputBlock, ModelInputMessage,
    TokenUsage, validate_model_input_messages, with_event_persist_publish_order,
};
use roko_core::pricing_snapshot::PriceSnapshot;
use roko_core::{
    Body, Context, EventConsumer, Kind, Result, RokoError, RuntimeEvent, Signal, ToolCallSummary,
    Usage,
};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use parking_lot::{Mutex, RwLock};

type ModelRouter = dyn Fn(Option<&str>) -> String + Send + Sync;
/// Re-export: callers that previously supplied a closure adapter can now
/// implement `roko_core::KnowledgeQuery` directly or wrap a closure with
/// `ClosureKnowledgeQuery`.
use roko_core::foundation::KnowledgeQuery;

/// Records explicit model override outcomes when no routing context is available.
pub trait ForceBackendOverrideRecorder: Send + Sync {
    /// Record the outcome of a call to a forced model slug, with what it cost
    /// and how long it took.
    fn record_override_outcome(
        &self,
        model_slug: &str,
        success: bool,
        cost_usd: f64,
        latency_ms: u64,
    ) -> bool;
}

/// Records real LLM provider outcomes (success / failure) into the shared
/// circuit-breaker registry.
///
/// This trait is the dependency-safe bridge between `roko-agent` (which
/// executes provider calls) and `roko-learn` (which owns
/// `ProviderHealthRegistry`). Implementing it in `roko-learn` avoids a
/// production `roko-agent` → `roko-learn` dependency edge.
pub trait ProviderOutcomeRecorder: Send + Sync {
    /// Record that a live LLM request to `provider_id` succeeded.
    fn record_provider_success(&self, provider_id: &str);

    /// Record that a live LLM request to `provider_id` failed.
    ///
    /// `error_kind` is a short lowercase label (e.g. `"rate_limit"`,
    /// `"timeout"`, `"server_error"`, `"unknown"`) that the registry uses to
    /// choose a cooldown duration.
    fn record_provider_failure(&self, provider_id: &str, error_kind: &str);
}

/// Predicted cost for a model call before it is executed.
#[derive(Debug, Clone)]
pub struct CostEstimate {
    /// Model that would be used.
    pub model: String,
    /// Estimated input token count (prompt length heuristic: 4 chars/token).
    pub estimated_input_tokens: u64,
    /// Worst-case output tokens (from max_tokens, or a default of 2048).
    pub max_output_tokens: u64,
    /// Predicted cost in USD, or 0.0 if the model has no pricing entry.
    pub predicted_cost_usd: f64,
}

/// Service that calls LLM models via the existing provider infrastructure.
///
/// This is the canonical way to call models in the workflow engine. It:
/// - Resolves a request model, falling back to the configured default model
/// - Tracks token usage and cost
/// - Emits RuntimeEvents for observability
/// - Records feedback for learning when a feedback sink is configured
///
/// It holds a call to no spend ceiling of its own beyond a request's
/// `TokenBudget` limits: a caller that keeps to the day's or a session's
/// ceiling asks roko-learn's `spend_ceilings` before each call, as chat, ACP,
/// distillation and serve's one-shot prompts (`run_once`, `roko bench demo`)
/// do.
pub struct ModelCallService {
    /// Default model to use when request doesn't specify one.
    default_model: String,
    /// Provider/model configuration used by `create_agent_for_model`.
    config: Arc<RokoConfig>,
    /// Pricing table for calculating cost from raw token usage: the
    /// config's `[models.*]` rates and the built-in ones, unless the caller
    /// set one ([`Self::with_cost_table`]). Each call is priced by
    /// [`CostTable::price`], with the workspace's price snapshot
    /// ([`Self::price_snapshot`]): a model with no rate counts at the
    /// snapshot's fallback rate, as on a plan run (gap-b8291a).
    cost_table: CostTable,
    /// Whether the caller set `cost_table`; until it does, the table
    /// follows [`Self::with_config`] (bug-4e5731).
    cost_table_set: bool,
    /// Optional event consumers for runtime observability.
    event_consumers: Vec<Arc<dyn EventConsumer>>,
    /// Optional observer for backend inference lifecycle events.
    inference_observer: Option<Arc<dyn InferenceObserver>>,
    /// Optional sink for model-call feedback.
    feedback_sink: Option<Arc<dyn FeedbackSink>>,
    /// Optional knowledge store for knowledge-informed model routing.
    ///
    /// Uses the canonical `roko_core::KnowledgeQuery` trait object, which any
    /// `NeuroStore` backend can implement via the blanket impl in
    /// `roko-compose`.
    knowledge_store: Option<Arc<dyn KnowledgeQuery>>,
    /// Optional model router used when requests omit an explicit model.
    model_router: Option<Arc<ModelRouter>>,
    /// Optional cascade router callback for recording forced model observations.
    ///
    /// This is trait-typed to avoid adding a production `roko-agent` ->
    /// `roko-learn` dependency edge; `CascadeRouter` implements the trait in
    /// `roko-learn`.
    cascade_router: Option<Arc<dyn ForceBackendOverrideRecorder>>,
    /// Optional provider-health outcome recorder for the shared circuit-breaker
    /// registry (`ProviderHealthRegistry` in `roko-learn` implements this).
    ///
    /// Every live LLM provider call records success or failure here so the
    /// circuit breaker can deprioritize unhealthy providers in future routing
    /// decisions.
    provider_outcome_recorder: Option<Arc<dyn ProviderOutcomeRecorder>>,
    /// Ordered fallback model slugs derived from workspace model config.
    fallback_models: Vec<String>,
    /// Service-scoped environment entries passed into provider construction.
    env: Vec<(String, String)>,
    /// Explicit MCP config path threaded into provider options.
    mcp_config: Option<PathBuf>,
    /// Stable effect directory for provider/tool execution.
    working_dir: Option<PathBuf>,
    /// Canonical workspace root for durable immune authority state.
    immune_root: Option<PathBuf>,
    /// Local executable tool definitions retained for provider tool loops.
    local_tool_runtime: Option<Arc<LocalToolRuntime>>,
    /// L1 exact-match response cache.
    cache: CacheCell,
    /// Optional Prometheus-compatible metric registry for emitting LLM call,
    /// error, token, cost, context utilization, and throughput metrics.
    metrics: Option<Arc<roko_core::obs::metrics::MetricRegistry>>,
    /// Caps reasoning-token budgets for thinking-capable models.
    thinking_cap: ThinkingCapCell,
    /// Detects repeated near-identical agent outputs for a run/role.
    convergence: ConvergenceDetectionCell,
    /// Run id used for emitted events and feedback when the request has none.
    run_id: String,
    /// Per-service sequence for gateway request ids.
    request_seq: AtomicU64,
    /// Shared per-provider rate limiter acquired before every live LLM request.
    ///
    /// A single `Arc<ProviderRateLimiter>` is shared across all concurrent
    /// agent dispatches that use this service, enforcing configured RPM/TPM
    /// budgets at the provider I/O boundary.  When `None`, the
    /// `OpenAiCompatLlmBackend` falls back to its own process-global limiter.
    rate_limiter: Option<Arc<ProviderRateLimiter>>,
    /// When `true`, agent subprocesses are launched with
    /// `--dangerously-skip-permissions` so they can write files without
    /// interactive permission prompts.  Mirrors
    /// `runner.dangerously_skip_permissions` in `roko.toml`.
    dangerously_skip_permissions: bool,
    /// The contract of the role the service's calls run under, for the
    /// network alone ([`Self::with_role_network`]); `None` for a caller with
    /// no role.
    role_contract: Option<AgentContract>,
}

impl ModelCallService {
    /// Create a new ModelCallService with the given default model.
    #[must_use]
    pub fn new(default_model: String) -> Self {
        Self {
            default_model,
            config: Arc::new(RokoConfig::default()),
            cost_table: CostTable::default(),
            cost_table_set: false,
            event_consumers: Vec::new(),
            inference_observer: None,
            feedback_sink: None,
            knowledge_store: None,
            model_router: None,
            cascade_router: None,
            provider_outcome_recorder: None,
            fallback_models: Vec::new(),
            env: Vec::new(),
            mcp_config: None,
            working_dir: None,
            immune_root: None,
            local_tool_runtime: None,
            metrics: None,
            cache: CacheCell::new(128),
            thinking_cap: ThinkingCapCell::new(16_384),
            convergence: ConvergenceDetectionCell::new(5, 0.85, 3),
            run_id: "model-call-service".to_string(),
            request_seq: AtomicU64::new(1),
            rate_limiter: None,
            dangerously_skip_permissions: false,
            role_contract: None,
        }
    }

    /// Hold every call the service makes, its fallback models' too, to the
    /// network of `contract`'s role ([`role_network`]: the researcher's
    /// alone) for what a model does on its provider's side (gap-0bf6c2): a
    /// model that searches the web there ([`crate::provider::searches_the_web`])
    /// is refused before any request, as the agent factory refuses it for a
    /// contract (a fallback model is passed over), and Gemini is asked for no
    /// Google Search grounding. Only the network: the service's agents run
    /// under no contract otherwise. ACP's sessions, which run under a role,
    /// set it; a caller with no role (chat, serve's prompts, helper calls)
    /// keeps each model's own search and grounding (Will's decision of
    /// 2026-12-29).
    #[must_use]
    pub fn with_role_network(mut self, contract: AgentContract) -> Self {
        self.role_contract = Some(contract);
        self
    }

    /// Use an explicit Roko configuration for provider dispatch. Unless the
    /// caller sets a pricing table, calls are priced at the config's
    /// `[models.*]` rates as their providers bill them (bug-dc1273), then the
    /// built-in ones (bug-4e5731).
    #[must_use]
    pub fn with_config(mut self, config: RokoConfig) -> Self {
        self.fallback_models = configured_fallback_models(&config, &self.default_model);
        if !self.cost_table_set {
            self.cost_table = CostTable::from_config_with_defaults(&config.billed_models());
        }
        self.config = Arc::new(config);
        self
    }

    /// Set the service's provider/tool execution directory.
    #[must_use]
    pub fn with_working_dir(mut self, working_dir: impl Into<PathBuf>) -> Self {
        self.working_dir = Some(working_dir.into());
        self
    }

    /// Set the canonical workspace root for durable immune state.
    #[must_use]
    pub fn with_immune_root(mut self, immune_root: impl Into<PathBuf>) -> Self {
        let immune_root = immune_root.into();
        self.immune_root = Some(
            immune_root
                .canonicalize()
                .unwrap_or_else(|_| immune_root.clone()),
        );
        self
    }

    /// Use an explicit pricing table for cost calculation.
    #[must_use]
    pub fn with_cost_table(mut self, cost_table: CostTable) -> Self {
        self.cost_table = cost_table;
        self.cost_table_set = true;
        self
    }

    /// Attach a runtime event consumer.
    #[must_use]
    pub fn with_event_consumer(mut self, consumer: Arc<dyn EventConsumer>) -> Self {
        self.event_consumers.push(consumer);
        self
    }

    /// Attach an inference observer for backend call lifecycle events.
    #[must_use]
    pub fn with_inference_observer(mut self, observer: Arc<dyn InferenceObserver>) -> Self {
        self.inference_observer = Some(observer);
        self
    }

    /// Attach a feedback sink.
    #[must_use]
    pub fn with_feedback_sink(mut self, feedback_sink: Arc<dyn FeedbackSink>) -> Self {
        self.feedback_sink = Some(feedback_sink);
        self
    }

    /// Attach a knowledge store for knowledge-informed model routing.
    ///
    /// Accepts any `KnowledgeQuery` implementation. `NeuroStore` backends
    /// satisfy this via the blanket impl in `roko-compose`.
    #[must_use]
    pub fn with_knowledge_store(mut self, store: Arc<dyn KnowledgeQuery>) -> Self {
        self.knowledge_store = Some(store);
        self
    }

    /// Attach a model-selection callback used when requests omit an explicit model.
    #[must_use]
    pub fn with_model_router<F>(mut self, router_fn: F) -> Self
    where
        F: Fn(Option<&str>) -> String + Send + Sync + 'static,
    {
        self.model_router = Some(Arc::new(router_fn));
        self
    }

    /// Attach a CascadeRouter for force_backend learning (UX34).
    #[must_use]
    pub fn with_cascade_router<R>(mut self, router: Arc<R>) -> Self
    where
        R: ForceBackendOverrideRecorder + 'static,
    {
        self.cascade_router = Some(router);
        self
    }

    /// Attach a provider-health outcome recorder.
    ///
    /// Every live LLM call records success or failure so the circuit breaker
    /// can deprioritize unhealthy providers in future routing decisions.
    /// `roko_learn::provider_health::ProviderHealthRegistry` implements this
    /// trait.
    #[must_use]
    pub fn with_provider_outcome_recorder<R>(mut self, recorder: Arc<R>) -> Self
    where
        R: ProviderOutcomeRecorder + 'static,
    {
        self.provider_outcome_recorder = Some(recorder);
        self
    }

    /// Attach a shared provider rate limiter.
    ///
    /// The limiter is acquired for the resolved provider before every live LLM
    /// request, enforcing the configured RPM/TPM budgets across all concurrent
    /// agent dispatches that share this service.
    ///
    /// Build from live `ProviderConfig` entries via
    /// [`ProviderRateLimiter::from_provider_configs`] at runtime construction,
    /// then pass the same `Arc` to every `ModelCallService` in the process.
    #[must_use]
    pub fn with_rate_limiter(mut self, limiter: Arc<ProviderRateLimiter>) -> Self {
        self.rate_limiter = Some(limiter);
        self
    }

    /// Return live rolling utilization for every configured provider.
    #[must_use]
    pub fn rate_limit_snapshot(&self) -> Vec<crate::rate_limit::ProviderRateLimitSnapshot> {
        self.rate_limiter
            .as_ref()
            .map_or_else(Vec::new, |limiter| limiter.snapshot())
    }

    /// The sink model-call outcomes are recorded into, if one is attached.
    #[must_use]
    pub fn feedback_sink(&self) -> Option<&Arc<dyn FeedbackSink>> {
        self.feedback_sink.as_ref()
    }

    /// Provide an Anthropic API key for service-created agents.
    #[must_use]
    pub fn with_anthropic_api_key(mut self, key: String) -> Self {
        self.set_env("ANTHROPIC_API_KEY", key);
        self
    }

    /// Use an explicit MCP config path for service-created agents.
    #[must_use]
    pub fn with_mcp_config(mut self, path: impl Into<PathBuf>) -> Self {
        self.mcp_config = Some(path.into());
        self
    }

    /// Make non-MCP local tools available to every service-created provider.
    #[must_use]
    pub fn with_local_tool_runtime(mut self, runtime: Arc<LocalToolRuntime>) -> Self {
        self.local_tool_runtime = Some(runtime);
        self
    }

    /// Set the maximum cache entries.
    #[must_use]
    pub fn with_cache_size(mut self, max_entries: usize) -> Self {
        self.cache = CacheCell::new(max_entries);
        self
    }

    /// Set the default thinking/reasoning token cap for capable models.
    #[must_use]
    pub fn with_thinking_budget(mut self, max_thinking_tokens: u32) -> Self {
        self.thinking_cap = ThinkingCapCell::new(max_thinking_tokens);
        self
    }

    /// Configure output convergence detection.
    #[must_use]
    pub fn with_convergence_detection(
        mut self,
        window_size: usize,
        similarity_threshold: f64,
        consecutive_trigger: usize,
    ) -> Self {
        self.convergence =
            ConvergenceDetectionCell::new(window_size, similarity_threshold, consecutive_trigger);
        self
    }

    /// Use a specific run id for emitted events and feedback.
    #[must_use]
    pub fn with_run_id(mut self, run_id: impl Into<String>) -> Self {
        self.run_id = run_id.into();
        self
    }

    /// Attach a metric registry for emitting LLM call/error/token/cost/
    /// context/throughput metrics on every model call.
    #[must_use]
    pub fn with_metrics(mut self, registry: Arc<roko_core::obs::metrics::MetricRegistry>) -> Self {
        self.metrics = Some(registry);
        self
    }

    /// Enable `--dangerously-skip-permissions` for agent subprocesses.
    ///
    /// When set, provider adapters that construct a `ClaudeCliAgent` (or any
    /// subprocess-backed agent) will launch the subprocess without interactive
    /// file-write permission prompts.  Required for serve-side plan execution
    /// where there is no user terminal to approve writes.
    #[must_use]
    pub fn with_dangerously_skip_permissions(mut self, enabled: bool) -> Self {
        self.dangerously_skip_permissions = enabled;
        self
    }

    /// Resolve which model to use for a request.
    fn resolve_model(&self, req: &ModelCallRequest) -> String {
        if req.model.is_empty() {
            if let Some(router) = &self.model_router {
                return router(req.role.as_deref());
            }
            self.default_model.clone()
        } else {
            req.model.clone()
        }
    }

    /// Predict the cost of a model call before executing it.
    #[must_use]
    pub fn cost_predict(&self, req: &ModelCallRequest) -> CostEstimate {
        let model = self.resolve_model(req);
        let total_chars = req
            .system
            .as_deref()
            .map_or(0_u64, |system| system.chars().count() as u64)
            + req
                .messages
                .iter()
                .map(|message| message.content.chars().count() as u64)
                .sum::<u64>();
        let structured_text_chars = req
            .input_messages
            .iter()
            .flat_map(|message| &message.content)
            .filter_map(|block| match block {
                ModelInputBlock::Text { text } => Some(text.chars().count() as u64),
                ModelInputBlock::Image { .. } => None,
            })
            .sum::<u64>();
        let image_count = req
            .input_messages
            .iter()
            .flat_map(|message| &message.content)
            .filter(|block| matches!(block, ModelInputBlock::Image { .. }))
            .count() as u64;
        // Provider image token accounting varies with resolution/detail. Use a
        // conservative non-zero floor without treating base64 bytes as text.
        let estimated_input_tokens = total_chars
            .max(structured_text_chars)
            .saturating_div(4)
            .saturating_add(image_count.saturating_mul(85));
        let max_output_tokens = u64::from(
            req.max_tokens
                .unwrap_or(roko_core::defaults::DEFAULT_FALLBACK_MAX_OUTPUT_TOKENS),
        );
        let usage_estimate = Usage {
            input_tokens: estimated_input_tokens.min(u64::from(u32::MAX)) as u32,
            output_tokens: max_output_tokens.min(u64::from(u32::MAX)) as u32,
            ..Usage::zero()
        };
        let predicted_cost_usd = self
            .cost_table
            .calculate(pricing_slug(&self.config, &model), &usage_estimate);

        CostEstimate {
            model,
            estimated_input_tokens,
            max_output_tokens,
            predicted_cost_usd,
        }
    }

    fn set_env(&mut self, key: &str, value: String) {
        if let Some((_, existing)) = self.env.iter_mut().find(|(name, _)| name == key) {
            *existing = value;
        } else {
            self.env.push((key.to_string(), value));
        }
    }

    /// The config a call dispatches under: the service's, and for a role
    /// kept off the network ([`Self::with_role_network`]) with no model
    /// grounding in Google Search, which the Gemini adapter asks for by the
    /// model's `supports_grounding` alone when no contract reaches it.
    fn config_for_model(&self, _model: &str) -> Arc<RokoConfig> {
        if self.role_contract.as_ref().is_none_or(role_network) {
            return Arc::clone(&self.config);
        }
        let mut config = (*self.config).clone();
        for profile in config.models.values_mut() {
            profile.supports_grounding = false;
        }
        Arc::new(config)
    }

    /// The dated price snapshot the service's calls are priced from: its
    /// workspace's, the immune root's else the working directory's, as
    /// decision 2113 picks it (`[pricing] snapshot`, else the newest in
    /// `config/prices/`, else the built-in copy). `None` for a service that
    /// knows no workspace, or whose snapshot cannot be read: a model with no
    /// rate then counts at the built-in snapshot's fallback rate.
    fn price_snapshot(&self) -> Option<Arc<PriceSnapshot>> {
        let root = self.immune_root.as_ref().or(self.working_dir.as_ref())?;
        PriceSnapshot::shared(&self.config.pricing, root)
    }

    fn build_agent_options(
        &self,
        req: &ModelCallRequest,
        system_prompt: Option<String>,
    ) -> AgentOptions {
        let mut options = AgentOptions {
            system_prompt,
            // System guidance is normalized into `system_prompt` before
            // dispatch. Keeping system-role structured messages here would
            // make adapters that lift both sources send it twice.
            input_messages: req
                .input_messages
                .iter()
                .filter(|message| message.role != MessageRole::System)
                .cloned()
                .collect(),
            mcp_config: self.mcp_config.clone(),
            working_dir: self.working_dir.clone(),
            immune_root: self
                .immune_root
                .clone()
                .or_else(|| self.working_dir.clone()),
            name: req.role.clone().unwrap_or_else(|| "model_call".to_string()),
            env: self.env.clone(),
            effort: Some(self.config.agent.default_effort.clone())
                .filter(|effort| !effort.trim().is_empty()),
            thinking: req.thinking.clone(),
            dangerously_skip_permissions: self.dangerously_skip_permissions,
            ..AgentOptions::default()
        };
        options.mcp_config = req
            .mcp_config
            .clone()
            .or_else(|| self.mcp_config.clone())
            .or_else(|| self.config_agent_mcp_config());
        options.pre_discovered_local_tools = self.local_tool_runtime.clone();
        if !req.tools.is_empty() {
            options.pre_discovered_mcp_tools = Some(Arc::new(req.tools.clone()));
        }
        // Thread per-request generation settings into extra_args so callers
        // that use build_agent_options directly get the full override chain.
        if let Some(ref gen_settings) = req.generation_settings {
            if let Some(temperature) = gen_settings.temperature {
                options
                    .extra_args
                    .push(format!("--temperature={temperature}"));
            }
            if let Some(top_p) = gen_settings.top_p {
                options.extra_args.push(format!("--top-p={top_p}"));
            }
            for stop in &gen_settings.stop_sequences {
                options.extra_args.push(format!("--stop={stop}"));
            }
        }
        options
    }

    fn config_agent_mcp_config(&self) -> Option<PathBuf> {
        self.config.agent.mcp_config.clone()
    }

    fn emit(&self, event: RuntimeEvent) {
        with_event_persist_publish_order(|| {
            let cursor = self.emit_with_cursor(&event);
            if let Some(observer) = &self.inference_observer {
                observer.on_runtime_event_with_cursor(&event, cursor);
            }
        });
    }

    fn emit_with_cursor(&self, event: &RuntimeEvent) -> Option<u64> {
        let mut cursor = None;
        for consumer in &self.event_consumers {
            let consumed_cursor = consumer.consume_with_cursor(event);
            if cursor.is_none() {
                cursor = consumed_cursor;
            }
        }
        cursor
    }

    fn inference_started(
        &self,
        run_id: &str,
        request_id: &str,
        model: &str,
        agent_id: &str,
        auto_routed: bool,
    ) {
        let event = RuntimeEvent::InferenceStarted {
            run_id: run_id.to_string(),
            request_id: request_id.to_string(),
            model: model.to_string(),
            agent_id: agent_id.to_string(),
            auto_routed,
        };
        with_event_persist_publish_order(|| {
            let cursor = self.emit_with_cursor(&event);
            if let Some(observer) = &self.inference_observer {
                observer.on_start_with_cursor(
                    run_id,
                    request_id,
                    model,
                    agent_id,
                    auto_routed,
                    cursor,
                );
            }
        });
    }

    fn inference_completed(
        &self,
        run_id: &str,
        request_id: &str,
        model: &str,
        agent_id: &str,
        usage: &TokenUsage,
        duration_ms: u64,
    ) {
        let event = RuntimeEvent::InferenceCompleted {
            run_id: run_id.to_string(),
            request_id: request_id.to_string(),
            model: model.to_string(),
            agent_id: agent_id.to_string(),
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cost_usd: usage.cost_usd,
            duration_ms,
        };
        with_event_persist_publish_order(|| {
            let cursor = self.emit_with_cursor(&event);
            if let Some(observer) = &self.inference_observer {
                observer.on_complete_with_cursor(
                    run_id,
                    request_id,
                    model,
                    agent_id,
                    usage.input_tokens,
                    usage.output_tokens,
                    usage.cost_usd,
                    duration_ms,
                    cursor,
                );
            }
        });
    }

    fn inference_failed(
        &self,
        run_id: &str,
        request_id: &str,
        model: &str,
        agent_id: &str,
        error: &str,
    ) {
        let event = RuntimeEvent::InferenceFailed {
            run_id: run_id.to_string(),
            request_id: request_id.to_string(),
            model: model.to_string(),
            agent_id: agent_id.to_string(),
            error: error.to_string(),
        };
        with_event_persist_publish_order(|| {
            let cursor = self.emit_with_cursor(&event);
            if let Some(observer) = &self.inference_observer {
                observer.on_error_with_cursor(run_id, request_id, model, agent_id, error, cursor);
            }
        });
    }

    fn emit_agent_trace_events(
        &self,
        run_id: &str,
        agent_id: &str,
        traces: &[AgentTracePayload],
        fallback_usage: &TokenUsage,
    ) {
        if traces.is_empty() {
            self.emit(RuntimeEvent::AgentTrace {
                run_id: run_id.to_string(),
                agent_id: agent_id.to_string(),
                turn: 1,
                tool_calls: Vec::new(),
                reasoning: None,
                usage: fallback_usage.clone(),
            });
            return;
        }

        for trace in traces {
            self.emit(RuntimeEvent::AgentTrace {
                run_id: run_id.to_string(),
                agent_id: agent_id.to_string(),
                turn: trace.turn,
                tool_calls: trace.tool_calls.clone(),
                reasoning: trace.reasoning.clone(),
                usage: trace.usage.clone(),
            });
        }
    }

    async fn record_feedback(
        &self,
        req: &ModelCallRequest,
        request_id: &str,
        model: &str,
        provider: Option<&str>,
        usage: &TokenUsage,
        latency_ms: u64,
        success: bool,
        error_class: Option<&str>,
        model_reported: Option<&str>,
        cache_hit: bool,
        priced_as: Option<&str>,
    ) -> Result<()> {
        let Some(sink) = &self.feedback_sink else {
            tracing::debug!("feedback sink not configured for model call service; skipping");
            return Ok(());
        };

        sink.record(FeedbackEvent::ModelCall {
            run_id: Some(self.request_run_id(req)?.to_string()),
            request_id: Some(request_id.to_string()),
            prompt_section_ids: req.prompt_section_ids.clone(),
            knowledge_ids: req.knowledge_ids.clone(),
            model: Some(model.to_string()),
            provider: provider.map(ToOwned::to_owned),
            token_usage: Some(usage.total_tokens),
            cost: Some(usage.cost_usd),
            role: req.role.clone().unwrap_or_else(|| "model_call".to_string()),
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cost_usd: usage.cost_usd,
            latency_ms,
            success,
            error_class: error_class.map(ToOwned::to_owned),
            model_reported: model_reported.map(ToOwned::to_owned),
            // The service serves callers outside Graph attempts (serve,
            // chat, CLI), so no call it makes belongs to one.
            attempt_key: None,
            cache_hit,
            priced_as: priced_as.map(ToOwned::to_owned),
        })
        .await
    }

    fn request_run_id<'a>(&'a self, req: &'a ModelCallRequest) -> Result<&'a str> {
        if let Some(run_id) = req
            .run_id
            .as_deref()
            .filter(|run_id| !run_id.trim().is_empty())
        {
            return canonical_run_id(run_id).then_some(run_id).ok_or_else(|| {
                RokoError::invalid(
                    "model call run_id must be 1..=128 ASCII alphanumeric/._:- bytes without '..'",
                )
            });
        }
        canonical_run_id(&self.run_id)
            .then_some(self.run_id.as_str())
            .ok_or_else(|| RokoError::invalid("model call service run_id is invalid"))
    }

    fn emits_agent_terminal(req: &ModelCallRequest) -> bool {
        // EffectDriver owns the role-scoped terminal event. Emitting the
        // provider wrapper's generic terminal too would double-count the same
        // model usage in run projections.
        req.caller.as_deref() != Some("effect_driver")
    }

    fn next_request_id(&self, run_id: &str, cache_key: u64) -> String {
        let seq = self.request_seq.fetch_add(1, Ordering::Relaxed);
        format!("{run_id}:{seq}:{cache_key:016x}")
    }

    /// Look up the context window (in tokens) for `model` from configuration,
    /// falling back to the heuristic table in [`crate::token_estimator`].
    ///
    /// Returns 0 when the context window is unknown; the pre-dispatch check
    /// skips the comparison in that case to avoid false rejections.
    fn context_window_for_model(&self, model: &str) -> u64 {
        let models = self.config.effective_models();
        let from_config = models
            .get(model)
            .or_else(|| models.values().find(|p| p.slug == model))
            .map(|p| p.context_window)
            .filter(|&cw| cw > 0);

        if let Some(cw) = from_config {
            return cw;
        }

        // Fall back to the static heuristic table.
        crate::token_estimator::context_window_for_slug(model).unwrap_or(0)
    }

    /// Emit a context-overflow metric counter when a pre-dispatch check fires.
    ///
    /// The counter is labeled `{provider, model, status}` where `status` is
    /// either `"warning"` (80–95% utilization) or `"rejected"` (>= 95%).
    fn emit_context_overflow_metric(&self, model: &str, status: &str) {
        use roko_core::obs::metrics::LabelSet;
        use roko_core::obs::schema;

        let Some(registry) = &self.metrics else {
            return;
        };

        let provider = self.provider_for_model(model);
        let labels = LabelSet::from_pairs(&[
            (
                schema::LABEL_PROVIDER,
                provider.as_deref().unwrap_or("unknown"),
            ),
            (schema::LABEL_MODEL, model),
            (schema::LABEL_STATUS, status),
        ]);
        registry
            .register_counter(
                "roko_context_overflow_checks_total",
                "Pre-dispatch context-window checks that fired a warning or rejection",
                labels,
            )
            .inc();
    }

    fn provider_for_model(&self, model: &str) -> Option<String> {
        let models = self.config.effective_models();
        models
            .get(model)
            .or_else(|| models.values().find(|profile| profile.slug == model))
            .map(|profile| profile.provider.clone())
            .filter(|provider| !provider.trim().is_empty())
    }

    fn record_force_backend_override(
        &self,
        requested_model: &str,
        model_used: &str,
        success: bool,
        cost_usd: f64,
        latency_ms: u64,
    ) {
        if requested_model.is_empty() {
            return;
        }

        let Some(router) = &self.cascade_router else {
            return;
        };

        if !router.record_override_outcome(model_used, success, cost_usd, latency_ms) {
            tracing::debug!(
                requested_model,
                model_used,
                success,
                "force_backend override outcome was not accepted by cascade router"
            );
        }
    }

    /// Record a real LLM provider outcome into the shared circuit-breaker.
    ///
    /// `provider_id` is typically the config key for the provider (e.g.
    /// `"anthropic"`, `"openai"`, `"gemini"`). When no provider is configured
    /// for the model, falls back to the model slug itself so the health registry
    /// can still track failures.
    #[cfg(test)]
    fn record_provider_outcome(&self, provider_id: Option<&str>, model: &str, success: bool) {
        let Some(recorder) = &self.provider_outcome_recorder else {
            return;
        };
        let effective_provider = provider_id.filter(|p| !p.is_empty()).unwrap_or(model);
        if success {
            recorder.record_provider_success(effective_provider);
        } else {
            // Classify the failure kind from recent error context; at this
            // point we only know it was a generic non-success, so use "unknown"
            // as the fallback. Callers that have a typed error use the specific
            // variant helpers below.
            recorder.record_provider_failure(effective_provider, "unknown");
        }
    }

    /// Emit metrics for a completed model call (success, cache hit, or error).
    fn emit_call_metrics(
        &self,
        provider: &str,
        model: &str,
        status: &str,
        usage: &roko_core::foundation::TokenUsage,
        duration_secs: f64,
    ) {
        use roko_core::obs::histograms::LLM_LATENCY_BUCKETS;
        use roko_core::obs::metrics::LabelSet;
        use roko_core::obs::schema;

        let Some(registry) = &self.metrics else {
            return;
        };

        // roko_llm_calls_total{provider, model, status}
        let call_labels = LabelSet::from_pairs(&[
            (schema::LABEL_PROVIDER, provider),
            (schema::LABEL_MODEL, model),
            (schema::LABEL_STATUS, status),
        ]);
        registry
            .register_counter(
                schema::ROKO_LLM_CALLS_TOTAL,
                "Total LLM calls by provider, model, and status",
                call_labels,
            )
            .inc();

        // roko_llm_tokens_total{provider, model, direction="input"|"output"}
        if usage.input_tokens > 0 {
            let in_labels = LabelSet::from_pairs(&[
                (schema::LABEL_PROVIDER, provider),
                (schema::LABEL_MODEL, model),
                (schema::LABEL_DIRECTION, "input"),
            ]);
            registry
                .register_counter(
                    schema::ROKO_LLM_TOKENS_TOTAL,
                    "LLM tokens consumed/produced, by provider, model, direction",
                    in_labels,
                )
                .inc_by(usage.input_tokens);
        }
        if usage.output_tokens > 0 {
            let out_labels = LabelSet::from_pairs(&[
                (schema::LABEL_PROVIDER, provider),
                (schema::LABEL_MODEL, model),
                (schema::LABEL_DIRECTION, "output"),
            ]);
            registry
                .register_counter(
                    schema::ROKO_LLM_TOKENS_TOTAL,
                    "LLM tokens consumed/produced, by provider, model, direction",
                    out_labels,
                )
                .inc_by(usage.output_tokens);
        }

        // roko_llm_cost_usd_total{provider, model} -- microdollars to avoid float drift
        if usage.cost_usd > 0.0 {
            let cost_labels = LabelSet::from_pairs(&[
                (schema::LABEL_PROVIDER, provider),
                (schema::LABEL_MODEL, model),
            ]);
            let cost_micro = (usage.cost_usd * 1_000_000.0) as u64;
            registry
                .register_counter(
                    schema::ROKO_LLM_COST_USD_TOTAL,
                    "Cumulative LLM spend in microdollars, by provider and model",
                    cost_labels,
                )
                .inc_by(cost_micro);
        }

        // roko_llm_request_duration_seconds{provider, model}
        if duration_secs > 0.0 {
            let dur_labels = LabelSet::from_pairs(&[
                (schema::LABEL_PROVIDER, provider),
                (schema::LABEL_MODEL, model),
            ]);
            registry
                .register_histogram(
                    schema::ROKO_LLM_REQUEST_DURATION_SECONDS,
                    "LLM total request duration in seconds",
                    dur_labels,
                    LLM_LATENCY_BUCKETS.to_vec(),
                )
                .observe(duration_secs);
        }

        // roko_context_utilization{provider, model} -- basis points
        if usage.input_tokens > 0 {
            let models = self.config.effective_models();
            let context_window = models
                .get(model)
                .or_else(|| models.values().find(|p| p.slug == model))
                .map(|p| p.context_window)
                .unwrap_or(0);
            if context_window > 0 {
                let utilization_bps =
                    (usage.input_tokens as f64 / context_window as f64 * 10_000.0) as i64;
                let ctx_labels = LabelSet::from_pairs(&[
                    (schema::LABEL_PROVIDER, provider),
                    (schema::LABEL_MODEL, model),
                ]);
                registry
                    .register_gauge(
                        schema::ROKO_CONTEXT_UTILIZATION,
                        "Context window utilization in basis points (1 bp = 0.01%)",
                        ctx_labels,
                    )
                    .set(utilization_bps);
            }
        }

        // roko_token_throughput_per_second{provider, model} -- integer tokens/sec
        if usage.output_tokens > 0 && duration_secs > 0.0 {
            let throughput = (usage.output_tokens as f64 / duration_secs).round() as i64;
            let tp_labels = LabelSet::from_pairs(&[
                (schema::LABEL_PROVIDER, provider),
                (schema::LABEL_MODEL, model),
            ]);
            registry
                .register_gauge(
                    schema::ROKO_TOKEN_THROUGHPUT_PER_SECOND,
                    "Output token throughput for the latest call (integer tokens/sec)",
                    tp_labels,
                )
                .set(throughput);
        }
    }

    /// Emit error metrics for a failed model call.
    fn emit_error_metrics(&self, provider: &str, model: &str, error: &RokoError) {
        use roko_core::obs::metrics::LabelSet;
        use roko_core::obs::schema;

        let Some(registry) = &self.metrics else {
            return;
        };

        let error_type = categorize_error(error);
        let labels = LabelSet::from_pairs(&[
            (schema::LABEL_PROVIDER, provider),
            (schema::LABEL_MODEL, model),
            (schema::LABEL_ERROR_TYPE, error_type),
        ]);
        registry
            .register_counter(
                schema::ROKO_LLM_ERRORS_TOTAL,
                "Total LLM errors by provider, model, and error type",
                labels,
            )
            .inc();
    }

    fn fallback_models_for_request(&self, model: &str) -> Vec<String> {
        self.fallback_models
            .iter()
            .filter(|fallback| fallback.as_str() != model)
            .cloned()
            .collect()
    }

    fn model_supports_input_images(&self, model: &str) -> bool {
        let resolved = roko_core::agent::resolve_model(&self.config, model);
        resolved.provider_kind.supports_inline_images()
            && resolved
                .profile
                .as_ref()
                .is_some_and(|profile| profile.supports_vision)
    }

    fn build_knowledge_advice(
        &self,
        candidate_slugs: &[String],
        role: Option<&str>,
        task_hint: Option<&str>,
    ) -> Option<KnowledgeRoutingAdvice> {
        let store = self.knowledge_store.as_ref()?;

        let query = format!(
            "{} {} routing model",
            role.unwrap_or("default"),
            task_hint.unwrap_or("general")
        );

        let entries = match store.query_knowledge(&query, 10) {
            Ok(entries) => entries,
            Err(err) => {
                tracing::debug!(error = %err, "knowledge store query failed for routing");
                return None;
            }
        };

        if entries.is_empty() {
            return None;
        }

        let mut hints = Vec::new();
        let entry_ids = entries
            .iter()
            .filter_map(knowledge_id)
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>();
        let prompt_facts = entries
            .iter()
            .filter(|entry| knowledge_confidence(entry) >= 0.5)
            .filter_map(knowledge_prompt_fact)
            .take(3)
            .collect::<Vec<_>>();

        for slug in candidate_slugs {
            let slug_lower = slug.to_lowercase();
            let mut score = 0.0_f64;
            let mut supporting = 0_u32;

            for entry in &entries {
                let content_matches = knowledge_content(entry)
                    .to_lowercase()
                    .contains(&slug_lower)
                    || knowledge_source_model(entry)
                        .is_some_and(|sm| sm.eq_ignore_ascii_case(slug))
                    || knowledge_tags(entry)
                        .iter()
                        .any(|tag| tag.eq_ignore_ascii_case(slug));
                if !content_matches {
                    continue;
                }
                supporting += 1;
                let weight = knowledge_confidence(entry).clamp(0.0, 1.0);
                if knowledge_is_anti(entry) {
                    score -= weight * 0.15;
                } else {
                    score += weight * 0.10;
                }
            }

            if supporting > 0 {
                hints.push(KnowledgeHint {
                    model_slug: slug.clone(),
                    score: score.clamp(-0.3, 0.3),
                    supporting_entries: supporting,
                });
            }
        }

        let has_signal = !hints.is_empty();
        Some(KnowledgeRoutingAdvice {
            hints,
            entry_ids,
            prompt_facts,
            has_signal,
        })
    }
}

#[derive(Debug, Clone)]
struct KnowledgeHint {
    model_slug: String,
    score: f64,
    supporting_entries: u32,
}

#[derive(Debug, Clone)]
struct KnowledgeRoutingAdvice {
    hints: Vec<KnowledgeHint>,
    entry_ids: Vec<String>,
    prompt_facts: Vec<String>,
    has_signal: bool,
}

fn apply_knowledge_advice(req: &mut ModelCallRequest, advice: &KnowledgeRoutingAdvice) {
    for id in &advice.entry_ids {
        if !id.trim().is_empty() && !req.knowledge_ids.contains(id) {
            req.knowledge_ids.push(id.clone());
        }
    }
    for hint in &advice.hints {
        let routing_hint = format!(
            "knowledge:{}:{:.3}:{}",
            hint.model_slug, hint.score, hint.supporting_entries
        );
        if !req.routing_hints.contains(&routing_hint) {
            req.routing_hints.push(routing_hint);
        }
    }
}

fn append_knowledge_to_system_prompt(
    system_prompt: Option<String>,
    advice: Option<&KnowledgeRoutingAdvice>,
) -> Option<String> {
    let Some(advice) = advice else {
        return system_prompt;
    };
    if advice.prompt_facts.is_empty() {
        return system_prompt;
    }

    let knowledge = format!(
        "## Relevant Knowledge\n\n{}",
        advice
            .prompt_facts
            .iter()
            .map(|fact| format!("- {fact}"))
            .collect::<Vec<_>>()
            .join("\n")
    );

    Some(match system_prompt {
        Some(existing) if !existing.trim().is_empty() => format!("{existing}\n\n{knowledge}"),
        _ => knowledge,
    })
}

fn canonical_system_prompt(req: &ModelCallRequest) -> Option<String> {
    let mut segments = Vec::new();

    push_unique_system_segment(&mut segments, req.system.as_deref());
    for message in &req.messages {
        if message.role == MessageRole::System {
            push_unique_system_segment(&mut segments, Some(&message.content));
        }
    }
    for message in &req.input_messages {
        if message.role != MessageRole::System {
            continue;
        }
        let content = message
            .content
            .iter()
            .filter_map(|block| match block {
                ModelInputBlock::Text { text } if !text.trim().is_empty() => Some(text.as_str()),
                ModelInputBlock::Text { .. } | ModelInputBlock::Image { .. } => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        push_unique_system_segment(&mut segments, Some(&content));
    }

    (!segments.is_empty()).then(|| segments.join("\n\n"))
}

fn push_unique_system_segment(segments: &mut Vec<String>, value: Option<&str>) {
    let Some(value) = value.filter(|value| !value.trim().is_empty()) else {
        return;
    };
    if !segments.iter().any(|existing| existing == value) {
        segments.push(value.to_string());
    }
}

fn request_prompt(messages: &[ChatMessage]) -> (Option<String>, String) {
    let mut system_prompt: Option<String> = None;
    let mut user_content = String::new();
    let conversational_turns = messages
        .iter()
        .filter(|msg| !matches!(msg.role, MessageRole::System))
        .count();
    let single_plain_user_turn = conversational_turns == 1
        && messages
            .iter()
            .any(|msg| matches!(msg.role, MessageRole::User));

    for msg in messages {
        match msg.role {
            MessageRole::System => {
                system_prompt = Some(match system_prompt {
                    Some(existing) if !existing.trim().is_empty() => {
                        format!("{existing}\n\n{}", msg.content)
                    }
                    _ => msg.content.clone(),
                });
            }
            MessageRole::User => {
                if !user_content.is_empty() {
                    user_content.push_str("\n\n");
                }
                if single_plain_user_turn {
                    user_content.push_str(&msg.content);
                } else {
                    user_content.push_str("User:\n");
                    user_content.push_str(&msg.content);
                }
            }
            MessageRole::Assistant => {
                if !user_content.is_empty() {
                    user_content.push_str("\n\n");
                }
                user_content.push_str("Assistant:\n");
                user_content.push_str(&msg.content);
            }
        }
    }

    (system_prompt, user_content)
}

fn request_task_hint(messages: &[ChatMessage]) -> Option<&str> {
    messages
        .iter()
        .find(|message| matches!(message.role, MessageRole::User) && !message.content.is_empty())
        .map(|message| message.content.as_str())
}

fn knowledge_content(entry: &serde_json::Value) -> &str {
    entry
        .get("content")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
}

fn knowledge_id(entry: &serde_json::Value) -> Option<&str> {
    entry.get("id").and_then(serde_json::Value::as_str)
}

fn knowledge_prompt_fact(entry: &serde_json::Value) -> Option<String> {
    let content = knowledge_content(entry).trim();
    if content.is_empty() {
        return None;
    }
    let kind = entry
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("Knowledge");
    Some(format!("{kind}: {}", truncate_knowledge_fact(content, 240)))
}

fn truncate_knowledge_fact(value: &str, max_chars: usize) -> &str {
    value
        .char_indices()
        .nth(max_chars)
        .map_or(value, |(index, _)| &value[..index])
}

fn knowledge_source_model(entry: &serde_json::Value) -> Option<&str> {
    entry
        .get("source_model")
        .and_then(serde_json::Value::as_str)
}

fn knowledge_tags(entry: &serde_json::Value) -> Vec<&str> {
    entry
        .get("tags")
        .and_then(serde_json::Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(serde_json::Value::as_str)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

fn knowledge_confidence(entry: &serde_json::Value) -> f64 {
    entry
        .get("confidence")
        .and_then(serde_json::Value::as_f64)
        .unwrap_or_default()
}

fn knowledge_is_anti(entry: &serde_json::Value) -> bool {
    entry
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|kind| {
            kind.eq_ignore_ascii_case("AntiKnowledge")
                || kind.eq_ignore_ascii_case("anti_knowledge")
                || kind.eq_ignore_ascii_case("anti-knowledge")
        })
}

/// Categorize an error into a metric label value.
///
/// Returns a lowercase snake_case string suitable for the `error_type` label on
/// `roko_llm_errors_total`.
fn categorize_error(err: &RokoError) -> &'static str {
    let msg = err.to_string().to_lowercase();
    if msg.contains("rate limit") || msg.contains("rate_limit") || msg.contains("throttl") {
        "rate_limit"
    } else if msg.contains("timed out")
        || msg.contains("timeout")
        || msg.contains("ttft timeout")
        || msg.contains("deadline exceeded")
    {
        "timeout"
    } else if msg.contains("model error")
        || msg.contains("internal server error")
        || msg.contains("model_error")
        || msg.contains("500")
    {
        "model_error"
    } else if msg.contains("network")
        || msg.contains("connection")
        || msg.contains("dns")
        || msg.contains("tcp")
        || msg.contains("tls")
    {
        "network_error"
    } else {
        "unknown"
    }
}

fn output_text(output: &Signal) -> String {
    match &output.body {
        Body::Text(text) => text.clone(),
        Body::Json(value) => value.to_string(),
        Body::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        Body::Empty => String::new(),
    }
}

/// The name a call on `model` is priced under: the slug of the `[models.*]`
/// entry `model` is the key of, else `model` itself. Cost tables and the
/// built-in prices are keyed by slug, so a key that is not its slug
/// (`gpt-5-4-mini` for `gpt-5.4-mini`) priced its calls at $0 (bug-4e5731).
fn pricing_slug<'a>(config: &'a RokoConfig, model: &'a str) -> &'a str {
    config
        .models
        .get(model)
        .map(|profile| profile.slug.trim())
        .filter(|slug| !slug.is_empty())
        .unwrap_or(model)
}

fn token_usage(usage: &Usage, cost_usd: f64) -> TokenUsage {
    TokenUsage {
        input_tokens: u64::from(usage.input_tokens),
        output_tokens: u64::from(usage.output_tokens),
        total_tokens: u64::from(usage.total_tokens()),
        cost_usd,
    }
}

#[derive(Debug, Clone)]
struct AgentTracePayload {
    turn: u32,
    tool_calls: Vec<ToolCallSummary>,
    reasoning: Option<String>,
    usage: TokenUsage,
}

fn agent_trace_payloads(result: &crate::agent::AgentResult) -> Vec<AgentTracePayload> {
    result
        .trace
        .iter()
        .filter_map(agent_trace_payload)
        .collect()
}

fn agent_trace_payload(signal: &Signal) -> Option<AgentTracePayload> {
    if signal.kind.as_str() != "agent.trace" {
        return None;
    }

    let Body::Json(value) = &signal.body else {
        return None;
    };

    let turn = value
        .get("turn")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(1)
        .min(u64::from(u32::MAX)) as u32;

    Some(AgentTracePayload {
        turn,
        tool_calls: agent_trace_tool_calls(value),
        reasoning: value
            .get("reasoning")
            .and_then(serde_json::Value::as_str)
            .filter(|reasoning| !reasoning.is_empty())
            .map(ToString::to_string),
        usage: agent_trace_usage(value),
    })
}

fn agent_trace_tool_calls(value: &serde_json::Value) -> Vec<ToolCallSummary> {
    value
        .get("tool_calls")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let name = item.get("name").and_then(serde_json::Value::as_str)?;
            let result_preview = item
                .get("result_preview")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            Some(ToolCallSummary {
                name: name.to_string(),
                result_preview: result_preview.to_string(),
            })
        })
        .collect()
}

fn agent_trace_usage(value: &serde_json::Value) -> TokenUsage {
    let usage = value.get("usage");
    let input_tokens = usage
        .and_then(|usage| usage.get("input_tokens"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or_default();
    let output_tokens = usage
        .and_then(|usage| usage.get("output_tokens"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or_default();
    let total_tokens = usage
        .and_then(|usage| usage.get("total_tokens"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or_else(|| input_tokens.saturating_add(output_tokens));
    let cost_usd = usage
        .and_then(|usage| usage.get("cost_usd"))
        .and_then(serde_json::Value::as_f64)
        .unwrap_or_default();

    TokenUsage {
        input_tokens,
        output_tokens,
        total_tokens,
        cost_usd,
    }
}

fn configured_fallback_models(config: &RokoConfig, default_model: &str) -> Vec<String> {
    let mut fallbacks = Vec::new();
    if let Some(fallback) = config.agent.fallback_model.as_deref() {
        push_unique_model_slug(config, &mut fallbacks, fallback);
    }

    let mut tier_models = config.agent.tier_models.values().collect::<Vec<_>>();
    tier_models.sort();
    for tier_model in tier_models {
        push_unique_model_slug(config, &mut fallbacks, tier_model);
    }

    let mut model_slugs = config
        .effective_models()
        .into_values()
        .map(|profile| profile.slug)
        .collect::<Vec<_>>();
    model_slugs.sort();
    for slug in model_slugs {
        push_unique_model_slug(config, &mut fallbacks, &slug);
    }

    fallbacks.retain(|fallback| fallback != default_model);
    fallbacks
}

fn push_unique_model_slug(config: &RokoConfig, fallbacks: &mut Vec<String>, model_key: &str) {
    let slug = roko_core::agent::resolve_model(config, model_key).slug;
    if !slug.trim().is_empty() && !fallbacks.contains(&slug) {
        fallbacks.push(slug);
    }
}

/// L1 in-memory response cache. Keyed by (model, messages, temperature).
///
/// Uses a single `RwLock` over the combined entries + LRU order to eliminate
/// the dual-mutex deadlock risk from the previous design (§15.2).
struct CacheCell {
    inner: RwLock<CacheCellInner>,
}

struct CacheCellInner {
    max_entries: usize,
    entries: HashMap<u64, CachedResponse>,
    /// Insertion-order keys for LRU eviction (oldest at front).
    order: Vec<u64>,
}

#[derive(Debug, Clone)]
struct CachedResponse {
    content: String,
    model: String,
    usage: TokenUsage,
    stop_reason: Option<String>,
    /// The model whose rates estimated the cached call's cost (SL-02).
    priced_as: Option<String>,
}

impl CacheCell {
    fn new(max_entries: usize) -> Self {
        Self {
            inner: RwLock::new(CacheCellInner {
                max_entries,
                entries: HashMap::new(),
                order: Vec::new(),
            }),
        }
    }

    /// Compute a cache key from request fields.
    /// Hash of: model + system prompt + ordered messages + relevant generation
    /// parameters, the thinking setting among them (bug-b9cb83).
    fn cache_key(
        model: &str,
        system: Option<&str>,
        messages: &[ChatMessage],
        input_messages: &[ModelInputMessage],
        temperature: Option<f32>,
        max_tokens: Option<u32>,
        thinking: Option<&roko_core::foundation::ThinkingConfig>,
    ) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        model.hash(&mut hasher);
        system.hash(&mut hasher);
        messages.len().hash(&mut hasher);

        for message in messages {
            message_role_tag(&message.role).hash(&mut hasher);
            message.content.hash(&mut hasher);
        }
        // Hash MIME types, ordered block boundaries, and image bytes into the
        // identity. The digest is the only derived value exposed in request ids;
        // raw base64 never enters logs or telemetry.
        input_messages.hash(&mut hasher);

        temperature.map(f32::to_bits).hash(&mut hasher);
        max_tokens.hash(&mut hasher);
        thinking.hash(&mut hasher);
        hasher.finish()
    }

    /// Look up a cached response. Returns None on miss.
    /// On hit, promotes the key to most-recently-used.
    fn lookup(&self, key: u64) -> Option<CachedResponse> {
        // Fast path: read lock for miss check.
        {
            let inner = self.inner.read();
            if !inner.entries.contains_key(&key) {
                return None;
            }
        }

        // Slow path: write lock to clone + promote.
        let mut inner = self.inner.write();
        let response = inner.entries.get(&key).cloned();
        if response.is_some() {
            if let Some(index) = inner.order.iter().position(|existing| *existing == key) {
                inner.order.remove(index);
            }
            inner.order.push(key);
        }
        response
    }

    /// Store a successful response. Evicts the oldest entry if at capacity.
    fn store(&self, key: u64, response: CachedResponse) {
        let mut inner = self.inner.write();
        if inner.max_entries == 0 {
            return;
        }

        if inner.entries.contains_key(&key) {
            inner.order.retain(|existing| *existing != key);
        } else if inner.entries.len() >= inner.max_entries
            && let Some(oldest) = inner.order.first().copied()
        {
            inner.entries.remove(&oldest);
            inner.order.remove(0);
        }

        inner.entries.insert(key, response);
        inner.order.push(key);
    }

    fn evict(&self, key: u64) {
        let mut inner = self.inner.write();
        inner.entries.remove(&key);
        inner.order.retain(|existing| *existing != key);
    }
}

fn message_role_tag(role: &MessageRole) -> u8 {
    match role {
        MessageRole::System => 0,
        MessageRole::User => 1,
        MessageRole::Assistant => 2,
    }
}

/// Caps thinking/reasoning tokens for models that support extended thinking.
struct ThinkingCapCell {
    /// Default maximum thinking tokens when thinking is enabled.
    default_thinking_budget: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ThinkingCapResult {
    /// Effective thinking budget (None = thinking not applicable).
    thinking_budget: Option<u32>,
    /// Whether the cap was applied (original was higher or unset).
    was_capped: bool,
    /// Original value before capping.
    original: Option<u32>,
}

impl ThinkingCapCell {
    fn new(default_thinking_budget: u32) -> Self {
        Self {
            default_thinking_budget,
        }
    }

    /// Apply thinking cap to a request, returning the effective thinking budget.
    fn apply(&self, model: &str, max_tokens: Option<u32>) -> ThinkingCapResult {
        if !supports_thinking(model) {
            return ThinkingCapResult {
                thinking_budget: None,
                was_capped: false,
                original: max_tokens,
            };
        }

        match max_tokens {
            Some(tokens) if tokens < self.default_thinking_budget => ThinkingCapResult {
                thinking_budget: Some(tokens),
                was_capped: false,
                original: max_tokens,
            },
            Some(tokens) if tokens == self.default_thinking_budget => ThinkingCapResult {
                thinking_budget: Some(tokens),
                was_capped: false,
                original: max_tokens,
            },
            _ => ThinkingCapResult {
                thinking_budget: Some(self.default_thinking_budget),
                was_capped: true,
                original: max_tokens,
            },
        }
    }
}

fn supports_thinking(model: &str) -> bool {
    let lower = model.to_ascii_lowercase();
    lower.contains("opus")
        || lower.contains("o1")
        || lower.contains("o3")
        || lower.contains("o4")
        || lower.contains("deepseek-r1")
}

/// Detects when an agent produces near-identical outputs repeatedly.
struct ConvergenceDetectionCell {
    /// Maximum number of recent outputs to track per key.
    window_size: usize,
    /// Similarity threshold (0.0-1.0). Above this = "identical enough".
    similarity_threshold: f64,
    /// Number of consecutive similar outputs before triggering.
    consecutive_trigger: usize,
    /// Recent outputs keyed by (run_id, role).
    history: Mutex<HashMap<String, Vec<String>>>,
}

impl ConvergenceDetectionCell {
    fn new(window_size: usize, similarity_threshold: f64, consecutive_trigger: usize) -> Self {
        Self {
            window_size,
            similarity_threshold,
            consecutive_trigger,
            history: Mutex::new(HashMap::new()),
        }
    }

    /// Check a new output against the history for this key.
    fn check(&self, key: &str, new_output: &str) -> std::result::Result<(), GatewayError> {
        if self.consecutive_trigger <= 1 {
            return Err(GatewayError::ConvergenceDetected { consecutive: 1 });
        }

        let previous = {
            let history = self.history.lock();
            history.get(key).cloned().unwrap_or_default()
        };

        if previous.len() + 1 < self.consecutive_trigger {
            return Ok(());
        }

        let start = previous
            .len()
            .saturating_add(1)
            .saturating_sub(self.consecutive_trigger);
        let mut recent = previous.into_iter().skip(start).collect::<Vec<String>>();
        recent.push(new_output.to_string());

        let converged = recent
            .windows(2)
            .all(|pair| similarity(&pair[0], &pair[1]) >= self.similarity_threshold);

        if converged {
            Err(GatewayError::ConvergenceDetected {
                consecutive: self.consecutive_trigger as u32,
            })
        } else {
            Ok(())
        }
    }

    /// Record an output in the history for future checks.
    fn record(&self, key: &str, output: String) {
        if self.window_size == 0 {
            return;
        }

        let mut history = self.history.lock();
        let outputs = history.entry(key.to_string()).or_default();
        outputs.push(output);
        if outputs.len() > self.window_size {
            let drain_count = outputs.len() - self.window_size;
            outputs.drain(0..drain_count);
        }
    }
}

fn set_max_tokens_option(options: &mut AgentOptions, max_tokens: u32) {
    options
        .extra_args
        .retain(|arg| !arg.starts_with("max_tokens="));
    options.extra_args.push(format!("max_tokens={max_tokens}"));
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a = a.chars().take(500).collect::<Vec<_>>();
    let b = b.chars().take(500).collect::<Vec<_>>();

    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }

    let mut previous = (0..=b.len()).collect::<Vec<_>>();
    let mut current = vec![0; b.len() + 1];

    for (i, left) in a.iter().enumerate() {
        current[0] = i + 1;
        for (j, right) in b.iter().enumerate() {
            let substitution = usize::from(left != right);
            current[j + 1] = (previous[j + 1] + 1)
                .min(current[j] + 1)
                .min(previous[j] + substitution);
        }
        std::mem::swap(&mut previous, &mut current);
    }

    previous[b.len()]
}

fn similarity(a: &str, b: &str) -> f64 {
    let a = a.chars().take(500).collect::<String>();
    let b = b.chars().take(500).collect::<String>();

    if a.is_empty() && b.is_empty() {
        return 1.0;
    }

    let max_len = a.chars().count().max(b.chars().count());
    if max_len == 0 {
        return 1.0;
    }

    let distance = edit_distance(&a, &b);
    1.0 - (distance as f64 / max_len as f64)
}

/// Encapsulates a single provider execution attempt with fallback support.
struct ProviderCallCell {
    config: Arc<RokoConfig>,
    /// The contract of the role the call runs under, for the network alone
    /// ([`ModelCallService::with_role_network`]).
    role_contract: Option<AgentContract>,
    cost_table: CostTable,
    /// The price snapshot a call's usage is priced from when the table has
    /// no rate for its model ([`CostTable::price`]).
    snapshot: Option<Arc<PriceSnapshot>>,
    /// Optional shared rate limiter acquired before every live LLM request.
    rate_limiter: Option<Arc<ProviderRateLimiter>>,
    /// Optional direct recorder for each live provider attempt.
    ///
    /// This lives at the provider-call boundary rather than the outer
    /// `ModelCaller::call` boundary so fallback attempts are attributed to
    /// the provider that actually handled them and each attempt is counted
    /// exactly once.
    provider_outcome_recorder: Option<Arc<dyn ProviderOutcomeRecorder>>,
}

impl ProviderCallCell {
    fn new(
        config: Arc<RokoConfig>,
        role_contract: Option<AgentContract>,
        cost_table: CostTable,
        snapshot: Option<Arc<PriceSnapshot>>,
        rate_limiter: Option<Arc<ProviderRateLimiter>>,
        provider_outcome_recorder: Option<Arc<dyn ProviderOutcomeRecorder>>,
    ) -> Self {
        Self {
            config,
            role_contract,
            cost_table,
            snapshot,
            rate_limiter,
            provider_outcome_recorder,
        }
    }

    fn record_provider_attempt(&self, provider_id: &str, result: &crate::AgentResult) {
        let Some(recorder) = &self.provider_outcome_recorder else {
            return;
        };
        if result.success {
            recorder.record_provider_success(provider_id);
            return;
        }

        let message = output_text(&result.output);
        recorder.record_provider_failure(provider_id, provider_error_kind(&message));
    }

    /// The refusal of `model_key` for the call's role when its model searches
    /// the web on its provider's side and the role may not reach the network
    /// ([`web_search_refusal`]); `None` for a call with no role.
    fn web_search_refusal(&self, model_key: &str) -> Option<AgentCreationError> {
        let contract = self.role_contract.as_ref()?;
        let resolved = roko_core::agent::resolve_model(&self.config, model_key);
        web_search_refusal(&resolved, contract)
    }

    /// Resolve the provider ID for a model key using the cell's config.
    fn provider_id_for(&self, model_key: &str) -> String {
        let models = self.config.effective_models();
        models
            .get(model_key)
            .or_else(|| models.values().find(|p| p.slug == model_key))
            .map(|p| p.provider.clone())
            .filter(|p| !p.trim().is_empty())
            .unwrap_or_else(|| model_key.to_string())
    }

    /// Execute a model call through the provider layer.
    ///
    /// 1. Acquires a slot from the shared `ProviderRateLimiter` (if set) for
    ///    the resolved provider ID -- this is the canonical rate-limit gate.
    /// 2. Calls `create_agent_for_model_async()` to get a `Box<dyn Agent>`:
    ///    an agent that discovers MCP tools is built off the runtime's workers.
    /// 3. Runs `agent.run()` with the prompt.
    /// 4. Classifies the result as success or failure.
    /// 5. On rate-limit failure, applies exponential backoff (2s / 4s / 8s)
    ///    before trying the next fallback model.
    /// 6. On other retryable failures, tries the next model immediately.
    /// 7. Returns the response or the final error.
    async fn execute(
        &self,
        model: &str,
        system_prompt: Option<&str>,
        user_content: &str,
        options: AgentOptions,
        fallback_models: &[String],
    ) -> std::result::Result<CellOutput, CellError> {
        use crate::retry::RetryPolicy;

        let total_start = Instant::now();
        let prompt = Signal::builder(Kind::Prompt)
            .body(Body::text(user_content))
            .build();
        let mut last_error = None;
        let rate_limit_policy = RetryPolicy::for_rate_limit();

        for (attempt_index, attempt_model) in std::iter::once(model)
            .chain(fallback_models.iter().map(String::as_str))
            .enumerate()
        {
            // A role kept off the network runs no model that searches the
            // web on its provider's side (gap-0bf6c2): the planned model is
            // refused, as the agent factory refuses it, and a fallback model
            // passed over.
            if let Some(refusal) = self.web_search_refusal(attempt_model) {
                if attempt_index == 0 {
                    return Err(CellError::Construction {
                        message: refusal.to_string(),
                    });
                }
                tracing::debug!(
                    model = %attempt_model,
                    %refusal,
                    "passed over a fallback model that searches the web"
                );
                continue;
            }

            // On rate-limit errors, apply exponential backoff before the next
            // attempt so we don't hammer the provider in a tight loop.
            if attempt_index > 0
                && let Some(CellError::Retryable { ref message }) = last_error
                && is_rate_limit_message(message)
            {
                let delay_ms = rate_limit_policy.rate_limit_delay(attempt_index as u32 - 1, None);
                tracing::warn!(
                    model = %attempt_model,
                    delay_ms,
                    attempt = attempt_index,
                    "rate limited; backing off before fallback attempt"
                );
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
            }

            // Acquire a rate-limit slot before dispatching to the provider.
            // This is the canonical enforcement point for RPM budgets shared
            // across all concurrent agent calls in this runtime.
            let provider_id = self.provider_id_for(attempt_model);
            if let Some(ref limiter) = self.rate_limiter
                && let Err(error) = limiter.try_acquire(&provider_id).await
            {
                last_error = Some(CellError::Retryable {
                    message: error.to_string(),
                });
                continue;
            }

            let mut attempt_options = options.clone();
            attempt_options.system_prompt = system_prompt.map(ToOwned::to_owned);

            let agent = create_agent_for_model_async(&self.config, attempt_model, attempt_options)
                .await
                .map_err(|err| CellError::Construction {
                    message: err.to_string(),
                })?;

            let ctx = Context::now();
            let result = agent.run(&prompt, &ctx).await;
            self.record_provider_attempt(&provider_id, &result);
            if let Some(ref limiter) = self.rate_limiter {
                limiter
                    .record_tokens(
                        &provider_id,
                        result
                            .usage
                            .input_tokens
                            .saturating_add(result.usage.output_tokens)
                            .into(),
                    )
                    .await;
            }
            // One rule for what a call cost, a model with no rate counted at
            // the fallback rate as on a plan run (SL-02, gap-b8291a).
            // An unknown cost is recorded as 0, which readers of a call's
            // tokens count as unknown, not free.
            let price = self
                .cost_table
                .price(
                    pricing_slug(&self.config, attempt_model),
                    &result.usage,
                    self.snapshot.as_deref(),
                )
                .unwrap_or_default();
            let agent_traces = agent_trace_payloads(&result);

            if result.success {
                return Ok(CellOutput {
                    content: output_text(&result.output),
                    model_used: attempt_model.to_string(),
                    model_reported: result
                        .usage_obs
                        .as_ref()
                        .and_then(|usage| usage.model.clone()),
                    usage: result.usage,
                    cost_usd: price.cost_usd,
                    priced_as: price.priced_as,
                    latency_ms: (total_start.elapsed().as_millis() as u64).max(1),
                    agent_traces,
                });
            }

            let message = output_text(&result.output);
            let error = if is_retryable_provider_message(&message) {
                CellError::Retryable { message }
            } else {
                CellError::Terminal { message }
            };

            if !matches!(error, CellError::Retryable { .. }) {
                return Err(error);
            }

            last_error = Some(error);
        }

        Err(last_error.unwrap_or_else(|| CellError::Retryable {
            message: "provider call failed with no fallback model available".to_string(),
        }))
    }
}

/// Returns `true` if the error message looks like a provider rate-limit rejection.
fn is_rate_limit_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("rate limit")
        || lower.contains("rate_limit")
        || lower.contains("429")
        || lower.contains("too many requests")
}

/// Classify the provider-facing error text of a failed attempt for
/// circuit-breaker outcome recording.
///
/// Provider adapters normalize typed transport errors into `AgentResult`
/// output, so the call cell classifies at this boundary before fallback or
/// outer workflow handling can erase the provider identity. It delegates to
/// the shared classifier ([`classify_call_failure_text`]): the class is the one
/// Graph dispatch's provider health reads from the same text, except that a
/// failure it calls unknown can be a context overflow or a content-policy
/// block here (gap-466060).
///
/// [`classify_call_failure_text`]: crate::provider::error_classify::classify_call_failure_text
pub(crate) fn provider_error_kind(message: &str) -> &'static str {
    crate::provider::error_classify::classify_call_failure_text(&message.to_ascii_lowercase())
}

struct CellOutput {
    content: String,
    model_used: String,
    /// Model the provider reported serving, when its response named one.
    model_reported: Option<String>,
    usage: Usage,
    cost_usd: f64,
    /// The model whose rates estimated `cost_usd` (SL-02).
    priced_as: Option<String>,
    latency_ms: u64,
    agent_traces: Vec<AgentTracePayload>,
}

/// Classified cell-level error.
#[derive(Debug)]
enum CellError {
    /// Provider returned an error but another provider may work.
    Retryable { message: String },
    /// Permanent failure, do not retry.
    Terminal { message: String },
    /// Agent construction failed (missing credentials, bad config).
    Construction { message: String },
}

impl std::fmt::Display for CellError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message())
    }
}

impl CellError {
    fn message(&self) -> &str {
        match self {
            Self::Retryable { message }
            | Self::Terminal { message }
            | Self::Construction { message } => message,
        }
    }
}

fn is_retryable_provider_message(message: &str) -> bool {
    let normalized = message.to_ascii_lowercase();
    normalized.contains("rate limit")
        || normalized.contains("timeout")
        || normalized.contains("timed out")
        || normalized.contains("503")
        || normalized.contains("temporarily unavailable")
}

fn canonical_run_id(run_id: &str) -> bool {
    !run_id.is_empty()
        && run_id.len() <= 128
        && run_id != "."
        && !run_id.contains("..")
        && run_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
}

#[async_trait]
impl ModelCaller for ModelCallService {
    async fn call(&self, mut req: ModelCallRequest) -> Result<ModelCallResponse> {
        validate_model_input_messages(&req.input_messages).map_err(RokoError::invalid)?;
        let run_id = self.request_run_id(&req)?.to_string();
        let model = self.resolve_model(&req);
        let has_images = contains_images(&req.input_messages);
        if has_images && !self.model_supports_input_images(&model) {
            return Err(RokoError::invalid(format!(
                "model {model:?} or its configured provider does not support inline image input"
            )));
        }

        let mut knowledge_candidates = Vec::new();
        if !req.model.is_empty() {
            knowledge_candidates.push(req.model.clone());
        }
        if !self.default_model.is_empty() && !knowledge_candidates.contains(&self.default_model) {
            knowledge_candidates.push(self.default_model.clone());
        }
        for fallback in &self.fallback_models {
            if !knowledge_candidates.contains(fallback) {
                knowledge_candidates.push(fallback.clone());
            }
        }
        let knowledge_advice = self.build_knowledge_advice(
            &knowledge_candidates,
            req.role.as_deref(),
            request_task_hint(&req.messages),
        );
        if let Some(advice) = &knowledge_advice {
            apply_knowledge_advice(&mut req, advice);
        }
        if self.knowledge_store.is_some() {
            if let Some(advice) = &knowledge_advice {
                tracing::debug!(
                    has_signal = advice.has_signal,
                    hints = advice.hints.len(),
                    candidates = ?knowledge_candidates,
                    "knowledge routing advice produced"
                );
            } else {
                tracing::debug!(
                    candidates = ?knowledge_candidates,
                    "knowledge routing advice unavailable"
                );
            }
        }
        let start = Instant::now();
        let agent_id = format!("model-call:{model}");
        let auto_routed = req.model.trim().is_empty() || req.model != model;
        let cache_key = CacheCell::cache_key(
            &model,
            req.system.as_deref(),
            &req.messages,
            &req.input_messages,
            req.temperature,
            req.max_tokens,
            req.thinking.as_ref(),
        );
        let request_id = self.next_request_id(&run_id, cache_key);
        let provider = self.provider_for_model(&model);

        match req.cache_policy {
            CachePolicy::Default => {
                if let Some(cached) = self.cache.lookup(cache_key) {
                    let latency_ms = start.elapsed().as_millis() as u64;
                    let cached_provider = self.provider_for_model(&cached.model);
                    self.record_feedback(
                        &req,
                        &request_id,
                        &cached.model,
                        cached_provider.as_deref(),
                        &cached.usage,
                        latency_ms,
                        true,
                        None,
                        None,
                        true,
                        cached.priced_as.as_deref(),
                    )
                    .await?;
                    self.emit_call_metrics(
                        cached_provider.as_deref().unwrap_or("unknown"),
                        &cached.model,
                        "cache_hit",
                        &cached.usage,
                        latency_ms as f64 / 1000.0,
                    );
                    if Self::emits_agent_terminal(&req) {
                        self.emit(RuntimeEvent::AgentCompleted {
                            run_id: run_id.clone(),
                            agent_id: format!("model-call:{}", cached.model),
                            output: cached.content.clone(),
                            tokens_used: cached.usage.total_tokens,
                            cost_usd: cached.usage.cost_usd,
                        });
                    }
                    return Ok(ModelCallResponse {
                        content: cached.content,
                        model: cached.model,
                        usage: cached.usage,
                        stop_reason: cached.stop_reason,
                        request_id: Some(request_id),
                        priced_as: cached.priced_as,
                    });
                }
            }
            CachePolicy::Bypass => {}
            CachePolicy::ForceRefresh => self.cache.evict(cache_key),
        }

        if let Some(budget) = &req.budget {
            if let Some(max_cost_usd) = budget.max_cost_usd
                && max_cost_usd <= 0.0
            {
                return Err(GatewayError::BudgetExceeded {
                    detail: format!(
                        "per-call max_cost_usd must be positive, got {max_cost_usd:.6}"
                    ),
                }
                .into());
            }
            let estimate = self.cost_predict(&req);
            if let Some(max_input) = budget.max_input
                && estimate.estimated_input_tokens > max_input
            {
                return Err(GatewayError::BudgetExceeded {
                    detail: format!(
                        "estimated input tokens {} exceed per-call limit {}",
                        estimate.estimated_input_tokens, max_input
                    ),
                }
                .into());
            }
            if let Some(max_output) = budget.max_output
                && estimate.max_output_tokens > max_output
            {
                return Err(GatewayError::BudgetExceeded {
                    detail: format!(
                        "requested output tokens {} exceed per-call limit {}",
                        estimate.max_output_tokens, max_output
                    ),
                }
                .into());
            }
            if let Some(max_cost_usd) = budget.max_cost_usd
                && estimate.predicted_cost_usd > max_cost_usd
            {
                return Err(GatewayError::BudgetExceeded {
                    detail: format!(
                        "predicted cost {:.6} USD exceeds per-call limit {:.6} USD",
                        estimate.predicted_cost_usd, max_cost_usd
                    ),
                }
                .into());
            }
        }

        // ── Pre-dispatch context-window check (E48-T07) ──────────────────────
        // Estimate prompt tokens and compare against the model's configured
        // context window before touching the network.
        //
        // Rules:
        //   < 50% utilization  → skip (fast path, no overhead)
        //   50%–80%            → Ok
        //   80%–95%            → warn; dispatch still proceeds
        //   >= 95%             → reject; return an error before dispatch
        {
            let estimate = self.cost_predict(&req);
            let cw = self.context_window_for_model(&model);

            if let Some(status) = crate::token_estimator::check_context_window(
                estimate.estimated_input_tokens,
                cw,
                &model,
            ) {
                match &status {
                    crate::token_estimator::ContextWindowStatus::Warning {
                        estimated_tokens,
                        context_window,
                        utilization,
                    } => {
                        tracing::warn!(
                            model = %model,
                            estimated_tokens,
                            context_window,
                            utilization = format!("{:.1}%", utilization * 100.0),
                            "pre-dispatch: prompt is above 80% of context window; \
                             dispatch will proceed but may approach provider limit"
                        );
                        self.emit_context_overflow_metric(&model, "warning");
                    }
                    crate::token_estimator::ContextWindowStatus::Rejected {
                        estimated_tokens,
                        context_window,
                        utilization,
                        reason,
                    } => {
                        tracing::warn!(
                            model = %model,
                            estimated_tokens,
                            context_window,
                            utilization = format!("{:.1}%", utilization * 100.0),
                            reason,
                            "pre-dispatch: prompt exceeds 95% of context window; rejecting"
                        );
                        self.emit_context_overflow_metric(&model, "rejected");
                        return Err(RokoError::invalid(reason.clone()));
                    }
                    crate::token_estimator::ContextWindowStatus::Ok { .. } => {}
                }
            }
        }

        let (_, user_content) = request_prompt(&req.messages);
        let system_prompt = append_knowledge_to_system_prompt(
            canonical_system_prompt(&req),
            knowledge_advice.as_ref(),
        );
        let config = self.config_for_model(&model);

        let mut options = self.build_agent_options(&req, None);
        let thinking_cap = self.thinking_cap.apply(&model, req.max_tokens);
        if let Some(max_tokens) = thinking_cap.thinking_budget {
            set_max_tokens_option(&mut options, max_tokens);
        }
        // Thread per-request generation settings through AgentOptions.
        if let Some(ref gen_settings) = req.generation_settings {
            if let Some(max_tokens) = gen_settings.max_tokens {
                set_max_tokens_option(&mut options, max_tokens);
            }
            if let Some(temperature) = gen_settings.temperature {
                options
                    .extra_args
                    .push(format!("--temperature={temperature}"));
            }
            if let Some(top_p) = gen_settings.top_p {
                options.extra_args.push(format!("--top-p={top_p}"));
            }
            for stop in &gen_settings.stop_sequences {
                options.extra_args.push(format!("--stop={stop}"));
            }
        }
        // Thread per-request MCP config, overriding the service-level default.
        if let Some(ref mcp) = req.mcp_config {
            options.mcp_config = Some(mcp.clone());
        }

        let fallback_models = self
            .fallback_models_for_request(&model)
            .into_iter()
            .filter(|fallback| !has_images || self.model_supports_input_images(fallback))
            .collect::<Vec<_>>();
        let cell = ProviderCallCell::new(
            config,
            self.role_contract.clone(),
            self.cost_table.clone(),
            self.price_snapshot(),
            self.rate_limiter.clone(),
            self.provider_outcome_recorder.clone(),
        );
        self.inference_started(&run_id, &request_id, &model, &agent_id, auto_routed);
        let inference_start = Instant::now();
        let output = match cell
            .execute(
                &model,
                system_prompt.as_deref(),
                &user_content,
                options,
                &fallback_models,
            )
            .await
        {
            Ok(output) => output,
            Err(error) => {
                let latency_ms = start.elapsed().as_millis() as u64;
                let usage = token_usage(&Usage::zero(), 0.0);
                let message = error.to_string();
                self.inference_failed(&run_id, &request_id, &model, &agent_id, &message);
                if Self::emits_agent_terminal(&req) {
                    self.emit(RuntimeEvent::AgentFailed {
                        run_id: run_id.clone(),
                        agent_id,
                        error: message.clone(),
                    });
                }
                self.record_force_backend_override(
                    &req.model,
                    &model,
                    false,
                    usage.cost_usd,
                    latency_ms,
                );
                self.record_feedback(
                    &req,
                    &request_id,
                    &model,
                    provider.as_deref(),
                    &usage,
                    latency_ms,
                    false,
                    Some(provider_error_kind(&message)),
                    None,
                    false,
                    None,
                )
                .await?;
                let prov = provider.as_deref().unwrap_or("unknown");
                self.emit_call_metrics(prov, &model, "error", &usage, latency_ms as f64 / 1000.0);
                let roko_err = RokoError::Agent {
                    backend: model.clone(),
                    message: message.clone(),
                };
                self.emit_error_metrics(prov, &model, &roko_err);
                return Err(RokoError::Agent {
                    backend: model,
                    message,
                });
            }
        };

        let usage = token_usage(&output.usage, output.cost_usd);
        self.inference_completed(
            &run_id,
            &request_id,
            &output.model_used,
            &agent_id,
            &usage,
            inference_start.elapsed().as_millis() as u64,
        );
        // The guard catches a loop inside one run, so only a request that names
        // its run is checked, against that run's history. A standalone call has
        // no loop to detect, and independent calls that get the same answer are
        // not one: they used to share the service's history (bug-7a89a9).
        let role = req.role.as_deref().unwrap_or("default");
        let convergence_key = req
            .run_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty())
            .then(|| format!("{run_id}:{role}"));
        if let Some(key) = &convergence_key
            && let Err(error) = self.convergence.check(key, &output.content)
        {
            let latency_ms = start.elapsed().as_millis() as u64;
            if Self::emits_agent_terminal(&req) {
                self.emit(RuntimeEvent::AgentFailed {
                    run_id: run_id.clone(),
                    agent_id: format!("model-call:{}", output.model_used),
                    error: error.to_string(),
                });
            }
            self.record_force_backend_override(
                &req.model,
                &output.model_used,
                false,
                usage.cost_usd,
                latency_ms,
            );
            let output_provider = self.provider_for_model(&output.model_used);
            self.record_feedback(
                &req,
                &request_id,
                &output.model_used,
                output_provider.as_deref(),
                &usage,
                latency_ms,
                false,
                Some("convergence_failure"),
                output.model_reported.as_deref(),
                false,
                output.priced_as.as_deref(),
            )
            .await?;
            let convergence_err = RokoError::from(error);
            let conv_prov = output_provider.as_deref().unwrap_or("unknown");
            self.emit_call_metrics(
                conv_prov,
                &output.model_used,
                "error",
                &usage,
                latency_ms as f64 / 1000.0,
            );
            self.emit_error_metrics(conv_prov, &output.model_used, &convergence_err);
            return Err(convergence_err);
        }
        if let Some(key) = &convergence_key {
            self.convergence.record(key, output.content.clone());
        }

        self.cache.store(
            cache_key,
            CachedResponse {
                content: output.content.clone(),
                model: output.model_used.clone(),
                usage: usage.clone(),
                stop_reason: Some("end_turn".to_string()),
                priced_as: output.priced_as.clone(),
            },
        );

        let agent_id = format!("model-call:{}", output.model_used);
        // ToolLoopAgent attaches per-turn state as trace metadata; emit it
        // separately from AgentOutput before the completion event.
        self.emit_agent_trace_events(&run_id, &agent_id, &output.agent_traces, &usage);
        if Self::emits_agent_terminal(&req) {
            self.emit(RuntimeEvent::AgentCompleted {
                run_id,
                agent_id,
                output: output.content.clone(),
                tokens_used: usage.total_tokens,
                cost_usd: usage.cost_usd,
            });
        }
        self.record_force_backend_override(
            &req.model,
            &output.model_used,
            true,
            usage.cost_usd,
            output.latency_ms,
        );
        let output_provider = self.provider_for_model(&output.model_used);
        self.record_feedback(
            &req,
            &request_id,
            &output.model_used,
            output_provider.as_deref(),
            &usage,
            output.latency_ms,
            true,
            None,
            output.model_reported.as_deref(),
            false,
            output.priced_as.as_deref(),
        )
        .await?;
        self.emit_call_metrics(
            output_provider.as_deref().unwrap_or("unknown"),
            &output.model_used,
            "success",
            &usage,
            output.latency_ms as f64 / 1000.0,
        );

        Ok(ModelCallResponse {
            content: output.content,
            model: output.model_used,
            usage,
            stop_reason: Some("end_turn".to_string()),
            request_id: Some(request_id),
            priced_as: output.priced_as,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cost_table::ModelPricing;
    use futures::StreamExt;
    use roko_core::tool::{ToolCategory, ToolDef, ToolPermission};
    use roko_core::{
        ModelStreamEvent, model_call_failure_to_stream, model_call_response_to_stream,
    };
    #[derive(Default)]
    struct TestCascadeRecorder {
        confidence_stats: Mutex<HashMap<String, (u64, u64)>>,
    }

    impl TestCascadeRecorder {
        fn confidence_snapshot(&self) -> HashMap<String, (u64, u64)> {
            self.confidence_stats.lock().clone()
        }
    }

    impl ForceBackendOverrideRecorder for TestCascadeRecorder {
        fn record_override_outcome(
            &self,
            model_slug: &str,
            success: bool,
            _cost_usd: f64,
            _latency_ms: u64,
        ) -> bool {
            let mut stats = self.confidence_stats.lock();
            let entry = stats.entry(model_slug.to_string()).or_default();
            entry.0 += 1;
            entry.1 += u64::from(success);
            true
        }
    }

    struct RecordingEventConsumer {
        events: Arc<Mutex<Vec<RuntimeEvent>>>,
    }

    impl EventConsumer for RecordingEventConsumer {
        fn consume(&self, event: &RuntimeEvent) {
            self.events.lock().push(event.clone());
        }
    }

    fn user_request(model: impl Into<String>, content: impl Into<String>) -> ModelCallRequest {
        ModelCallRequest {
            model: model.into(),
            system: None,
            messages: vec![ChatMessage {
                role: MessageRole::User,
                content: content.into(),
            }],
            input_messages: Vec::new(),
            max_tokens: None,
            temperature: None,
            role: None,
            caller: None,
            run_id: None,
            prompt_section_ids: Vec::new(),
            knowledge_ids: Vec::new(),
            budget: None,
            budget_remaining: None,
            routing_hints: Vec::new(),
            cache_policy: roko_core::foundation::CachePolicy::Default,
            tools: Vec::new(),
            generation_settings: None,
            mcp_config: None,
            thinking: None,
        }
    }

    #[test]
    fn request_run_id_owns_observability_identity() {
        let service = ModelCallService::new("test-model".to_string()).with_run_id("service-run");
        let mut request = user_request("test-model", "hello");

        assert_eq!(service.request_run_id(&request).unwrap(), "service-run");

        request.run_id = Some("workflow-run".to_string());
        assert_eq!(service.request_run_id(&request).unwrap(), "workflow-run");
        assert!(
            service
                .next_request_id(service.request_run_id(&request).unwrap(), 0xabc)
                .starts_with("workflow-run:")
        );

        request.run_id = Some("  ".to_string());
        assert_eq!(service.request_run_id(&request).unwrap(), "service-run");

        request.run_id = Some(".".to_string());
        assert!(service.request_run_id(&request).is_err());
        request.run_id = Some("../escape".to_string());
        assert!(service.request_run_id(&request).is_err());

        request.caller = Some("effect_driver".to_string());
        assert!(!ModelCallService::emits_agent_terminal(&request));
        request.caller = Some("serve".to_string());
        assert!(ModelCallService::emits_agent_terminal(&request));
    }

    #[tokio::test]
    async fn explicit_invalid_request_run_id_fails_before_dispatch() {
        let service = ModelCallService::new("test-model".to_string());
        let mut request = user_request("test-model", "hello");
        request.run_id = Some("../escape".to_string());

        let error = service
            .call(request)
            .await
            .expect_err("invalid run id must fail closed");

        assert!(error.to_string().contains("run_id"));
    }

    #[test]
    fn inference_lifecycle_reaches_durable_consumers_with_request_run_id() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let service = ModelCallService::new("test-model".to_string()).with_event_consumer(
            Arc::new(RecordingEventConsumer {
                events: Arc::clone(&events),
            }),
        );
        let usage = TokenUsage {
            input_tokens: 4,
            output_tokens: 2,
            total_tokens: 6,
            cost_usd: 0.01,
        };

        service.inference_started("workflow-run", "request-1", "test-model", "agent-1", false);
        service.inference_completed(
            "workflow-run",
            "request-1",
            "test-model",
            "agent-1",
            &usage,
            12,
        );
        service.inference_failed(
            "workflow-run",
            "request-2",
            "test-model",
            "agent-1",
            "failed",
        );

        let events = events.lock();
        assert_eq!(events.len(), 3);
        assert!(events.iter().all(|event| event.run_id() == "workflow-run"));
        assert!(matches!(&events[0], RuntimeEvent::InferenceStarted { .. }));
        assert!(matches!(
            &events[1],
            RuntimeEvent::InferenceCompleted { .. }
        ));
        assert!(matches!(&events[2], RuntimeEvent::InferenceFailed { .. }));
    }

    #[test]
    fn request_prompt_keeps_single_user_turn_plain() {
        let (system, prompt) = request_prompt(&[ChatMessage {
            role: MessageRole::User,
            content: "hello".to_string(),
        }]);

        assert_eq!(system, None);
        assert_eq!(prompt, "hello");
    }

    #[test]
    fn request_prompt_preserves_roles_for_history() {
        let (system, prompt) = request_prompt(&[
            ChatMessage {
                role: MessageRole::System,
                content: "system one".to_string(),
            },
            ChatMessage {
                role: MessageRole::System,
                content: "system two".to_string(),
            },
            ChatMessage {
                role: MessageRole::User,
                content: "first".to_string(),
            },
            ChatMessage {
                role: MessageRole::Assistant,
                content: "second".to_string(),
            },
            ChatMessage {
                role: MessageRole::User,
                content: "third".to_string(),
            },
        ]);

        assert_eq!(system.as_deref(), Some("system one\n\nsystem two"));
        assert_eq!(prompt, "User:\nfirst\n\nAssistant:\nsecond\n\nUser:\nthird");
    }

    #[test]
    fn system_guidance_is_lifted_once_and_removed_from_structured_messages() {
        let req = ModelCallRequest {
            system: Some("shared guidance".to_string()),
            messages: vec![
                ChatMessage {
                    role: MessageRole::System,
                    content: "shared guidance".to_string(),
                },
                ChatMessage {
                    role: MessageRole::System,
                    content: "legacy-only guidance".to_string(),
                },
                ChatMessage {
                    role: MessageRole::User,
                    content: "inspect the image".to_string(),
                },
            ],
            input_messages: vec![
                ModelInputMessage::new(
                    MessageRole::System,
                    vec![ModelInputBlock::text("shared guidance")],
                ),
                ModelInputMessage::new(
                    MessageRole::System,
                    vec![ModelInputBlock::text("structured-only guidance")],
                ),
                ModelInputMessage::new(
                    MessageRole::User,
                    vec![
                        ModelInputBlock::text("before"),
                        ModelInputBlock::image("image/png", "aGVsbG8="),
                        ModelInputBlock::text("after"),
                    ],
                ),
            ],
            ..user_request("gpt-4o", "inspect the image")
        };

        let system = canonical_system_prompt(&req).expect("system prompt");
        assert_eq!(
            system,
            "shared guidance\n\nlegacy-only guidance\n\nstructured-only guidance"
        );
        assert_eq!(system.matches("shared guidance").count(), 1);

        let options =
            ModelCallService::new("gpt-4o".to_string()).build_agent_options(&req, Some(system));
        assert!(
            options
                .input_messages
                .iter()
                .all(|message| message.role != MessageRole::System)
        );
        assert_eq!(options.input_messages.len(), 1);
        assert!(matches!(
            &options.input_messages[0].content[1],
            ModelInputBlock::Image { data, .. } if data == "aGVsbG8="
        ));
    }

    #[tokio::test]
    async fn model_stream_adapter_maps_successful_response() {
        let usage = TokenUsage {
            input_tokens: 1,
            output_tokens: 2,
            total_tokens: 3,
            cost_usd: 0.01,
        };
        let response = ModelCallResponse {
            content: "ok".to_string(),
            model: "model-a".to_string(),
            usage: usage.clone(),
            stop_reason: Some("end_turn".to_string()),
            request_id: Some("req-1".to_string()),
            priced_as: None,
        };

        let events = model_call_response_to_stream(response)
            .collect::<Vec<_>>()
            .await;

        assert_eq!(
            events,
            vec![
                ModelStreamEvent::Started {
                    model: "model-a".to_string()
                },
                ModelStreamEvent::ContentDelta {
                    text: "ok".to_string()
                },
                ModelStreamEvent::Usage { usage },
                ModelStreamEvent::Completed {
                    stop_reason: Some("end_turn".to_string())
                }
            ]
        );
    }

    #[tokio::test]
    async fn model_stream_adapter_maps_failure_response() {
        let events = model_call_failure_to_stream("provider failed")
            .collect::<Vec<_>>()
            .await;

        assert_eq!(
            events,
            vec![ModelStreamEvent::Failed {
                error: "provider failed".to_string()
            }]
        );
    }

    #[tokio::test]
    async fn default_model_resolution() {
        let svc = ModelCallService::new("claude-sonnet-4-20250514".into());
        let req = ModelCallRequest {
            model: String::new(),
            system: None,
            messages: vec![ChatMessage {
                role: MessageRole::User,
                content: "hello".into(),
            }],
            input_messages: Vec::new(),
            max_tokens: None,
            temperature: None,
            role: None,
            caller: None,
            run_id: None,
            prompt_section_ids: Vec::new(),
            knowledge_ids: Vec::new(),
            budget: None,
            budget_remaining: None,
            routing_hints: Vec::new(),
            cache_policy: roko_core::foundation::CachePolicy::Default,
            tools: Vec::new(),
            generation_settings: None,
            mcp_config: None,
            thinking: None,
        };
        assert_eq!(svc.resolve_model(&req), "claude-sonnet-4-20250514");
    }

    #[tokio::test]
    async fn explicit_model_resolution() {
        let svc = ModelCallService::new("default".into());
        let req = ModelCallRequest {
            model: "claude-opus-4-20250514".into(),
            system: None,
            messages: vec![],
            input_messages: Vec::new(),
            max_tokens: None,
            temperature: None,
            role: None,
            caller: None,
            run_id: None,
            prompt_section_ids: Vec::new(),
            knowledge_ids: Vec::new(),
            budget: None,
            budget_remaining: None,
            routing_hints: Vec::new(),
            cache_policy: roko_core::foundation::CachePolicy::Default,
            tools: Vec::new(),
            generation_settings: None,
            mcp_config: None,
            thinking: None,
        };
        assert_eq!(svc.resolve_model(&req), "claude-opus-4-20250514");
    }

    #[tokio::test]
    async fn cascade_router_selects_model_when_request_is_empty() {
        let svc = ModelCallService::new("default".into()).with_model_router(|role| {
            assert_eq!(role, Some("reviewer"));
            "router-selected-model".to_string()
        });
        let req = ModelCallRequest {
            model: String::new(),
            system: None,
            messages: vec![],
            input_messages: Vec::new(),
            max_tokens: None,
            temperature: None,
            role: Some("reviewer".to_string()),
            caller: None,
            run_id: None,
            prompt_section_ids: Vec::new(),
            knowledge_ids: Vec::new(),
            budget: None,
            budget_remaining: None,
            routing_hints: Vec::new(),
            cache_policy: roko_core::foundation::CachePolicy::Default,
            tools: Vec::new(),
            generation_settings: None,
            mcp_config: None,
            thinking: None,
        };

        assert_eq!(svc.resolve_model(&req), "router-selected-model");
    }

    /// A feedback sink that keeps every event it is given.
    #[derive(Default)]
    struct RecordingFeedbackSink {
        events: Mutex<Vec<FeedbackEvent>>,
    }

    #[async_trait]
    impl FeedbackSink for RecordingFeedbackSink {
        async fn record(&self, event: FeedbackEvent) -> Result<()> {
            self.events.lock().push(event);
            Ok(())
        }

        async fn flush(&self) -> Result<()> {
            Ok(())
        }
    }

    /// The service's `model_call` row names the model the provider reported
    /// serving beside the one the call asked for (bug-92f655). The service
    /// serves no Graph attempt, so the row's attempt key stays unset; the
    /// Graph bridge's rows carry theirs.
    /// bug-7a89a9: the convergence guard catches a loop inside one run. A
    /// request that names its run is checked against that run's history, and
    /// its third identical answer in a row trips the guard; another run starts
    /// a history of its own. Standalone calls, which name no run, share none:
    /// three of them that get the same answer all succeed. Each request asks
    /// something different, so none is answered from the cache.
    #[cfg(unix)]
    #[tokio::test]
    async fn convergence_is_checked_per_run_and_never_across_standalone_calls() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().expect("tempdir");
        let script = tmp.path().join("claude-fake.sh");
        std::fs::write(
            &script,
            r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"the same answer"}}'
printf '%s\n' '{"type":"result","session_id":"s","model":"glm-4.7","total_cost_usd":0.01,"usage":{"input_tokens":3,"output_tokens":4}}'
"#,
        )
        .expect("write script");
        let mut permissions = std::fs::metadata(&script).expect("metadata").permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&script, permissions).expect("chmod");
        let mut config = RokoConfig::default();
        config.providers.clear();
        config.models.clear();
        config.agent.bare_mode = false;
        config.providers.insert(
            "fake_cli".to_string(),
            roko_core::config::schema::ProviderConfig {
                kind: roko_core::agent::ProviderKind::ClaudeCli,
                base_url: None,
                api_key_env: None,
                command: Some(script.display().to_string()),
                args: None,
                timeout_ms: Some(10_000),
                ttft_timeout_ms: Some(10_000),
                connect_timeout_ms: Some(5_000),
                extra_headers: None,
                max_concurrent: None,
                limits: None,
                require_confirmation: false,
                stream_usage: None,
                billing: None,
            },
        );
        config.models.insert(
            "pinned".to_string(),
            roko_core::config::schema::ModelProfile {
                provider: "fake_cli".to_string(),
                slug: "claude-sonnet-4-6".to_string(),
                ..Default::default()
            },
        );
        let svc = ModelCallService::new("pinned".into())
            .with_config(config)
            .with_working_dir(tmp.path());
        let ask = |content: &str, run_id: Option<&str>| {
            let mut request = user_request("pinned", content);
            request.run_id = run_id.map(str::to_string);
            request
        };

        for question in ["question 1", "question 2", "question 3"] {
            svc.call(ask(question, None))
                .await
                .expect("independent calls with the same answer are no loop");
        }
        svc.call(ask("step 1", Some("run-a")))
            .await
            .expect("the run's first answer");
        svc.call(ask("step 2", Some("run-a")))
            .await
            .expect("the run's second answer");
        let error = svc
            .call(ask("step 3", Some("run-a")))
            .await
            .expect_err("the run's third identical answer is a loop");
        assert!(error.to_string().contains("convergence"), "{error}");
        svc.call(ask("step 1", Some("run-b")))
            .await
            .expect("another run has a history of its own");
    }

    #[tokio::test]
    async fn model_call_rows_carry_the_reported_model_and_the_attempt_key() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().expect("tempdir");
        let script = tmp.path().join("claude-fake.sh");
        std::fs::write(
            &script,
            r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"hello"}}'
printf '%s\n' '{"type":"result","session_id":"s","model":"glm-4.7","total_cost_usd":0.01,"usage":{"input_tokens":3,"output_tokens":4}}'
"#,
        )
        .expect("write script");
        let mut permissions = std::fs::metadata(&script).expect("metadata").permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&script, permissions).expect("chmod");

        let mut config = RokoConfig::default();
        config.providers.clear();
        config.models.clear();
        config.agent.bare_mode = false;
        config.providers.insert(
            "fake_cli".to_string(),
            roko_core::config::schema::ProviderConfig {
                kind: roko_core::agent::ProviderKind::ClaudeCli,
                base_url: None,
                api_key_env: None,
                command: Some(script.display().to_string()),
                args: None,
                timeout_ms: Some(10_000),
                ttft_timeout_ms: Some(10_000),
                connect_timeout_ms: Some(5_000),
                extra_headers: None,
                max_concurrent: None,
                limits: None,
                require_confirmation: false,
                stream_usage: None,
                billing: None,
            },
        );
        config.models.insert(
            "pinned".to_string(),
            roko_core::config::schema::ModelProfile {
                provider: "fake_cli".to_string(),
                slug: "claude-sonnet-4-6".to_string(),
                ..Default::default()
            },
        );
        let sink = Arc::new(RecordingFeedbackSink::default());
        let svc = ModelCallService::new("pinned".into())
            .with_config(config)
            .with_working_dir(tmp.path())
            .with_feedback_sink(Arc::clone(&sink) as Arc<dyn FeedbackSink>);

        svc.call(user_request("pinned", "hello"))
            .await
            .expect("the fake CLI answers");

        let events = sink.events.lock();
        let Some(FeedbackEvent::ModelCall {
            model_reported,
            attempt_key,
            success,
            ..
        }) = events.first()
        else {
            panic!("expected a model_call event, got {events:?}");
        };
        assert!(*success);
        assert_eq!(model_reported.as_deref(), Some("glm-4.7"));
        assert_eq!(attempt_key, &None, "the service serves no attempt");
    }

    #[tokio::test]
    async fn force_backend_records_when_router_present() {
        let model = "ux34-model";
        let recorder = Arc::new(TestCascadeRecorder::default());
        // An unknown model key needs a command to run (gap-fd44df).
        let mut config = RokoConfig::default();
        config.agent.command = Some("cat".to_string());
        let workspace = tempfile::tempdir().expect("tempdir");
        let svc = ModelCallService::new("default".into())
            .with_config(config)
            .with_immune_root(workspace.path())
            .with_cascade_router(Arc::clone(&recorder));

        let response = svc
            .call(user_request(model, "learn this override"))
            .await
            .expect("model call should succeed");

        assert_eq!(response.model, model);
        assert_eq!(recorder.confidence_snapshot().get(model), Some(&(1, 1)));
    }

    #[tokio::test]
    async fn force_backend_noop_when_no_router() {
        // An unknown model key needs a command to run (gap-fd44df).
        let mut config = RokoConfig::default();
        config.agent.command = Some("cat".to_string());
        let workspace = tempfile::tempdir().expect("tempdir");
        let svc = ModelCallService::new("default".into())
            .with_config(config)
            .with_immune_root(workspace.path());

        let response = svc
            .call(user_request("ux34-model", "no router attached"))
            .await
            .expect("model call should succeed without router");

        assert_eq!(response.model, "ux34-model");
    }

    /// bug-e03f92: the circuit breaker counts a 401 as an auth failure only
    /// when it is an HTTP status.
    #[test]
    fn http_401_is_an_auth_failure_only_as_a_status() {
        assert_eq!(provider_error_kind("http 401: bad key"), "auth_failure");
        assert_eq!(
            provider_error_kind("stream ended after 1401 tokens and 401 chunks"),
            "unknown"
        );
    }

    /// gap-466060: `provider_error_kind` delegates to the shared classifier,
    /// so the provider-call boundary's circuit breaker names a failure as
    /// Graph dispatch's provider health names the same text, except that a
    /// context overflow or a content-policy block is not unknown here. Where
    /// the copy it replaced answered otherwise, the shared answer is pinned,
    /// with the copy's answer beside it.
    #[test]
    fn provider_error_kind_delegates_to_the_shared_classifier() {
        use crate::provider::error_classify::{classify_call_failure_text, classify_failure_text};

        // The copy's answer, kept.
        let kept = [
            (
                "agent error (openai): provider error: context overflow",
                "context_overflow",
            ),
            (
                "This model's maximum context length is 128000 tokens. However, your messages \
                 resulted in 130000 tokens.",
                "context_overflow",
            ),
            (
                "input exceeds the context window of this model",
                "context_overflow",
            ),
            (
                "agent error (openai): provider error: content policy violation",
                "content_policy",
            ),
            (
                "The response was blocked by the safety policy",
                "content_policy",
            ),
            (
                "agent error (openai): provider error: rate limited",
                "rate_limit",
            ),
            (
                "agent error (openai): provider error: authentication failed",
                "auth_failure",
            ),
            ("Error: 403 Forbidden", "auth_failure"),
            // Anthropic's authentication_error: the Claude CLI's text for an
            // expired OAuth token, and a bad key (bug-217107).
            (
                "API Error: 401 {\"type\":\"error\",\"error\":{\"type\":\
                 \"authentication_error\",\"message\":\"OAuth token has expired.\"}}",
                "auth_failure",
            ),
            ("authentication_error: invalid x-api-key", "auth_failure"),
            (
                "You've hit your session limit · resets 4pm (Europe/Berlin)",
                "provider_exhausted",
            ),
            (
                "insufficient_quota: You exceeded your current quota",
                "insufficient_credits",
            ),
            (
                "agent error (openai): provider error: openai refused the request (HTTP 400): \
                 bad param (param reasoning_effort)",
                "request_refused",
            ),
            (
                "agent error (openai): network error: operation timed out",
                "timeout",
            ),
            ("upstream returned 503 service unavailable", "server_error"),
            // A status number counts only as a status: a 504 is a server
            // error, and digits inside an id decide nothing (bug-4cde49).
            ("upstream returned 504", "server_error"),
            (
                "context length exceeded (request id req_5031)",
                "context_overflow",
            ),
            (
                "Cannot reach provider 'local' at http://127.0.0.1:11434/v1. Is the server \
                 running?",
                "unknown",
            ),
        ];
        // Where the copy answered otherwise: the text, the shared answer and
        // the copy's answer.
        let changed = [
            // A model the provider does not serve never counts toward the
            // provider's circuit (bug-80f0d0).
            (
                "agent error (openai): provider error: model not found",
                "model_not_found",
                "unknown",
            ),
            (
                "model not found (request timed out)",
                "model_not_found",
                "timeout",
            ),
            // Login and key failures only the shared classifier knew (backlog
            // 1113), named before a rate limit or a timeout.
            (
                "Not logged in · Please run /login",
                "auth_failure",
                "unknown",
            ),
            (
                "Invalid API key · Please run /login",
                "auth_failure",
                "unknown",
            ),
            (
                "not logged in: timed out waiting for login",
                "auth_failure",
                "timeout",
            ),
            (
                "401 Unauthorized (request id req_429170)",
                "auth_failure",
                "rate_limit",
            ),
            // Auth words only the copy had. A 403 that does not say forbidden
            // is most often a refusal scoped to the model (bug-80f0d0), and
            // 1403 is no status.
            (
                "HTTP 403: Your organization does not have access to this model",
                "unknown",
                "auth_failure",
            ),
            ("forbidden: region not supported", "unknown", "auth_failure"),
            ("Permission denied (os error 13)", "unknown", "auth_failure"),
            ("stream ended after 1403 tokens", "unknown", "auth_failure"),
            // A stream broken mid-response is a transient server failure
            // (bug-9b65dc).
            (
                "agent error (openai): network error: read chunk failed: error decoding \
                 response body",
                "server_error",
                "timeout",
            ),
            (
                "read chunk failed: error decoding response body",
                "server_error",
                "unknown",
            ),
            (
                "connection reset by peer (os error 54)",
                "server_error",
                "timeout",
            ),
            ("broken pipe (os error 32)", "server_error", "timeout"),
            // A connection that never opened has no class of its own
            // (gap-354ea9).
            (
                "agent error (openai): network error: error sending request for url \
                 (https://api.example.test/v1/chat/completions): client error (Connect): tcp \
                 connect error: Connection refused (os error 61)",
                "unknown",
                "timeout",
            ),
            (
                "dns error: failed to lookup address information",
                "unknown",
                "timeout",
            ),
            ("network is unreachable (os error 51)", "unknown", "timeout"),
            ("connect ECONNREFUSED 127.0.0.1:443", "unknown", "timeout"),
            (
                "getaddrinfo ENOTFOUND api.example.test",
                "unknown",
                "timeout",
            ),
            // Digits inside a longer number are no status (bug-4cde49).
            ("wrote 15040 bytes", "unknown", "server_error"),
            // A class the shared classifier names wins over a context window.
            (
                "server error: context window exceeded",
                "server_error",
                "context_overflow",
            ),
            // Classes the copy had no name for; provider health counts both
            // as unknown.
            (
                "empty_response: the model returned no text and no tool call",
                "empty_response",
                "unknown",
            ),
            (
                "provider_glitch: malformed_tool_arguments: ls: a whitespace run outside strings",
                "provider_glitch",
                "unknown",
            ),
        ];
        for (text, class) in kept {
            assert_eq!(provider_error_kind(text), class, "{text}");
        }
        for (text, class, copy) in changed {
            assert_eq!(
                provider_error_kind(text),
                class,
                "{text} (the copy said {copy})"
            );
        }
        // Every answer is the shared classifier's, and it differs from the
        // class Graph dispatch reads only where that class is unknown.
        let texts = kept.iter().map(|(text, _)| *text);
        for text in texts.chain(changed.iter().map(|(text, _, _)| *text)) {
            let lower = text.to_ascii_lowercase();
            let kind = provider_error_kind(text);
            assert_eq!(kind, classify_call_failure_text(&lower), "{text}");
            let shared = classify_failure_text(&lower);
            assert!(
                kind == shared || shared == "unknown",
                "{text}: {kind}, against {shared}"
            );
        }
    }

    #[tokio::test]
    async fn force_backend_records_failure_when_router_present() {
        let model = "ux34-failing-model";
        let recorder = Arc::new(TestCascadeRecorder::default());
        let mut config = RokoConfig::default();
        config.agent.command = Some("false".to_string());
        let workspace = tempfile::tempdir().expect("tempdir");
        let svc = ModelCallService::new("default".into())
            .with_config(config)
            .with_immune_root(workspace.path())
            .with_cascade_router(Arc::clone(&recorder));

        let result = svc.call(user_request(model, "this should fail")).await;

        assert!(result.is_err());
        assert_eq!(recorder.confidence_snapshot().get(model), Some(&(1, 0)));
    }

    #[test]
    fn config_for_model_does_not_synthesize_providers_from_runtime_inputs() {
        let mut config = RokoConfig::default();
        config.providers.clear();
        config.models.clear();

        let svc = ModelCallService::new("default".into())
            .with_config(config)
            .with_anthropic_api_key("sk-test".into());
        let req = ModelCallRequest {
            model: "claude-haiku-4".into(),
            system: None,
            messages: vec![],
            input_messages: Vec::new(),
            max_tokens: None,
            temperature: None,
            role: None,
            caller: None,
            run_id: None,
            prompt_section_ids: Vec::new(),
            knowledge_ids: Vec::new(),
            budget: None,
            budget_remaining: None,
            routing_hints: Vec::new(),
            cache_policy: roko_core::foundation::CachePolicy::Default,
            tools: Vec::new(),
            generation_settings: None,
            mcp_config: None,
            thinking: None,
        };
        let model = svc.resolve_model(&req);
        let config = svc.config_for_model(&model);

        assert!(config.providers.is_empty());
        assert!(config.models.is_empty());

        let options = svc.build_agent_options(&req, None);
        assert!(
            options
                .env
                .iter()
                .any(|(key, value)| key == "ANTHROPIC_API_KEY" && value == "sk-test")
        );
    }

    #[test]
    fn mcp_config_is_threaded_to_agent_options() {
        let svc = ModelCallService::new("claude".into()).with_mcp_config("/tmp/mcp.json");
        let req = ModelCallRequest {
            model: String::new(),
            system: None,
            messages: vec![],
            input_messages: Vec::new(),
            max_tokens: None,
            temperature: None,
            role: None,
            caller: None,
            run_id: None,
            prompt_section_ids: Vec::new(),
            knowledge_ids: Vec::new(),
            budget: None,
            budget_remaining: None,
            routing_hints: Vec::new(),
            cache_policy: roko_core::foundation::CachePolicy::Default,
            tools: Vec::new(),
            generation_settings: None,
            mcp_config: None,
            thinking: None,
        };

        assert_eq!(svc.resolve_model(&req), "claude");

        let options = svc.build_agent_options(&req, None);
        assert_eq!(options.mcp_config, Some(PathBuf::from("/tmp/mcp.json")));
    }

    #[test]
    fn request_tools_are_threaded_to_agent_options() {
        let svc = ModelCallService::new("claude".into());
        let tool = ToolDef::new(
            "read_file",
            "Read a file",
            ToolCategory::Read,
            ToolPermission {
                read: true,
                ..Default::default()
            },
        );
        let req = ModelCallRequest {
            tools: vec![tool.clone()],
            ..user_request("claude", "hello")
        };

        let options = svc.build_agent_options(&req, None);
        let tools = options.pre_discovered_mcp_tools.expect("tools threaded");
        assert_eq!(tools.as_ref(), &vec![tool]);
    }

    /// bug-b9cb83: the request's thinking setting reaches the provider.
    #[test]
    fn request_thinking_is_threaded_to_agent_options() {
        let svc = ModelCallService::new("claude".into());
        let thinking = roko_core::foundation::ThinkingConfig {
            kind: roko_core::foundation::ThinkingMode::Enabled,
            budget_tokens: Some(2_048),
        };
        let req = ModelCallRequest {
            thinking: Some(thinking.clone()),
            ..user_request("claude", "hello")
        };

        let options = svc.build_agent_options(&req, None);
        assert_eq!(options.thinking, Some(thinking));
    }

    /// MCP config precedence: explicit `with_mcp_config` > `AgentConfig.mcp_config` > None.
    ///
    /// Uses temporary paths and injected configuration; no process-global env,
    /// network, or MCP server mutation.
    #[test]
    fn mcp_config_falls_back_to_roko_config() {
        use roko_core::config::schema::RokoConfig;

        // ── Row 1: explicit override wins over AgentConfig ──────────────
        let mut config_with_agent_mcp = RokoConfig::default();
        config_with_agent_mcp.agent.mcp_config =
            Some(PathBuf::from("/workspace/.mcp/agent-level.json"));

        let svc = ModelCallService::new("claude".into())
            .with_config(config_with_agent_mcp.clone())
            .with_mcp_config("/explicit/override.json");

        let req = user_request("claude", "hello");
        let options = svc.build_agent_options(&req, None);
        assert_eq!(
            options.mcp_config,
            Some(PathBuf::from("/explicit/override.json")),
            "explicit with_mcp_config must win over AgentConfig.mcp_config"
        );

        // ── Row 2: AgentConfig.mcp_config used when no explicit override ─
        let svc_no_explicit =
            ModelCallService::new("claude".into()).with_config(config_with_agent_mcp);

        let options = svc_no_explicit.build_agent_options(&req, None);
        assert_eq!(
            options.mcp_config,
            Some(PathBuf::from("/workspace/.mcp/agent-level.json")),
            "AgentConfig.mcp_config must be used when no explicit override is set"
        );

        // ── Row 3: no config at all → None ──────────────────────────────
        let svc_bare = ModelCallService::new("claude".into());
        let options = svc_bare.build_agent_options(&req, None);
        assert_eq!(
            options.mcp_config, None,
            "no explicit or AgentConfig mcp_config → None"
        );

        // ── Row 4: relative path is preserved as-is ─────────────────────
        let mut config_rel = RokoConfig::default();
        config_rel.agent.mcp_config = Some(PathBuf::from(".mcp/relative.json"));

        let svc_rel = ModelCallService::new("claude".into()).with_config(config_rel);
        let options = svc_rel.build_agent_options(&req, None);
        assert_eq!(
            options.mcp_config,
            Some(PathBuf::from(".mcp/relative.json")),
            "relative path from AgentConfig must be threaded without silent resolution"
        );

        // ── Row 5: non-existent explicit path is threaded, not swallowed ─
        let svc_missing =
            ModelCallService::new("claude".into()).with_mcp_config("/does/not/exist/mcp.json");
        let options = svc_missing.build_agent_options(&req, None);
        assert_eq!(
            options.mcp_config,
            Some(PathBuf::from("/does/not/exist/mcp.json")),
            "missing explicit path must surface (fail closed), not silently fall through"
        );

        // ── Row 6: resolved path metadata is redactable ─────────────────
        let debug_repr = format!("{:?}", options.mcp_config);
        assert!(
            debug_repr.contains("/does/not/exist/mcp.json"),
            "debug output contains canonical path metadata"
        );
        // The path itself is all we thread — no file contents, env values,
        // or credentials are exposed in the AgentOptions.
        assert!(
            !debug_repr.contains("sk-") && !debug_repr.contains("ANTHROPIC_API_KEY"),
            "resolved path metadata must not leak credentials"
        );
    }

    /// Per-request `generation_settings` and `mcp_config` are threaded through
    /// `build_agent_options` into `AgentOptions`.
    #[test]
    fn per_request_generation_settings_and_mcp_config_threaded() {
        use roko_core::foundation::GenerationSettings;

        let svc = ModelCallService::new("claude".into()).with_mcp_config("/service/default.json");

        // Per-request overrides should take precedence.
        let req = ModelCallRequest {
            generation_settings: Some(GenerationSettings {
                max_tokens: Some(4096),
                temperature: Some(0.7),
                top_p: Some(0.9),
                stop_sequences: vec!["DONE".into()],
            }),
            mcp_config: Some(PathBuf::from("/per-request/override.json")),
            ..user_request("claude", "hello")
        };

        let options = svc.build_agent_options(&req, None);

        // MCP config: per-request wins over service-level.
        assert_eq!(
            options.mcp_config,
            Some(PathBuf::from("/per-request/override.json")),
            "per-request mcp_config must override service-level default"
        );

        // Generation settings should be threaded as extra_args.
        let args_joined = options.extra_args.join(" ");
        assert!(
            args_joined.contains("--temperature=0.7"),
            "temperature not threaded: {args_joined}"
        );
        assert!(
            args_joined.contains("--top-p=0.9"),
            "top_p not threaded: {args_joined}"
        );
        assert!(
            args_joined.contains("--stop=DONE"),
            "stop sequence not threaded: {args_joined}"
        );
    }

    #[test]
    fn cost_predict_returns_zero_for_unknown_model() {
        let svc = ModelCallService::new("default".into());
        let req = ModelCallRequest {
            model: "mystery-model".into(),
            system: None,
            messages: vec![ChatMessage {
                role: MessageRole::User,
                content: "hello".into(),
            }],
            input_messages: Vec::new(),
            max_tokens: None,
            temperature: None,
            role: None,
            caller: None,
            run_id: None,
            prompt_section_ids: Vec::new(),
            knowledge_ids: Vec::new(),
            budget: None,
            budget_remaining: None,
            routing_hints: Vec::new(),
            cache_policy: roko_core::foundation::CachePolicy::Default,
            tools: Vec::new(),
            generation_settings: None,
            mcp_config: None,
            thinking: None,
        };

        let estimate = svc.cost_predict(&req);

        assert_eq!(estimate.model, "mystery-model");
        // An unknown model is unpriced (gap-ad0d39): its predicted cost is
        // the unknown 0.0, not Sonnet's rates.
        assert!(estimate.predicted_cost_usd.abs() < 1e-12);
    }

    #[test]
    fn cost_predict_estimates_cost_for_known_model() {
        let mut cost_table = CostTable::default();
        cost_table.insert(
            "known-model",
            ModelPricing {
                input_per_m: 3.0,
                output_per_m: 15.0,
                cache_read_per_m: 0.0,
                cache_write_per_m: 0.0,
            },
        );
        let svc = ModelCallService::new("default".into()).with_cost_table(cost_table);
        let req = ModelCallRequest {
            model: "known-model".into(),
            system: None,
            messages: vec![ChatMessage {
                role: MessageRole::User,
                content: "x".repeat(1000),
            }],
            input_messages: Vec::new(),
            max_tokens: Some(2048),
            temperature: None,
            role: None,
            caller: None,
            run_id: None,
            prompt_section_ids: Vec::new(),
            knowledge_ids: Vec::new(),
            budget: None,
            budget_remaining: None,
            routing_hints: Vec::new(),
            cache_policy: roko_core::foundation::CachePolicy::Default,
            tools: Vec::new(),
            generation_settings: None,
            mcp_config: None,
            thinking: None,
        };

        let estimate = svc.cost_predict(&req);

        assert_eq!(estimate.model, "known-model");
        assert_eq!(estimate.estimated_input_tokens, 250);
        assert_eq!(estimate.max_output_tokens, 2048);
        assert!(estimate.predicted_cost_usd > 0.0);
    }

    /// bug-4e5731: a call on a `[models.*]` key that is not its slug is priced
    /// at the slug's rate, predicted and charged, where it used to cost $0.
    #[tokio::test]
    async fn a_model_key_is_priced_at_its_slugs_rate() {
        use std::os::unix::fs::PermissionsExt;

        // A CLI that reports its usage but no cost, as the OpenAI adapter does.
        let tmp = tempfile::tempdir().expect("tempdir");
        let script = tmp.path().join("cli-fake.sh");
        std::fs::write(
            &script,
            r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"hello"}}'
printf '%s\n' '{"type":"result","session_id":"s","total_cost_usd":0.0,"usage":{"input_tokens":1000,"output_tokens":100}}'
"#,
        )
        .expect("write script");
        let mut permissions = std::fs::metadata(&script).expect("metadata").permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&script, permissions).expect("chmod");

        let mut config = RokoConfig::default();
        config.providers.clear();
        config.models.clear();
        config.agent.bare_mode = false;
        config.providers.insert(
            "fake_cli".to_string(),
            roko_core::config::schema::ProviderConfig {
                kind: roko_core::agent::ProviderKind::ClaudeCli,
                command: Some(script.display().to_string()),
                timeout_ms: Some(10_000),
                ..Default::default()
            },
        );
        config.models.insert(
            "house-sonnet".to_string(),
            roko_core::config::schema::ModelProfile {
                provider: "fake_cli".to_string(),
                slug: "claude-sonnet-4-6".to_string(),
                ..Default::default()
            },
        );
        let rate = roko_core::config::model_registry::builtin_pricing("claude-sonnet-4-6")
            .expect("a built-in rate");
        let svc = ModelCallService::new("house-sonnet".into())
            .with_config(config)
            .with_working_dir(tmp.path());

        let mut request = user_request("house-sonnet", "x".repeat(4_000));
        request.max_tokens = Some(1_000);
        let predicted = svc.cost_predict(&request).predicted_cost_usd;
        let expected = (1_000.0 * rate.input_per_m + 1_000.0 * rate.output_per_m) / 1e6;
        assert!(
            (predicted - expected).abs() < 1e-9,
            "{predicted} vs {expected}"
        );

        let response = svc
            .call(user_request("house-sonnet", "hello"))
            .await
            .expect("the fake CLI answers");
        let charged = (1_000.0 * rate.input_per_m + 100.0 * rate.output_per_m) / 1e6;
        assert!(
            (response.usage.cost_usd - charged).abs() < 1e-9,
            "{:?} vs {charged}",
            response.usage
        );
    }

    /// gap-b8291a: a call on a model roko has no rate for, whose provider
    /// reports no cost, counts at the fallback rate, the price snapshot's
    /// priciest model's, as a plan run's call does (SL-02), and the response
    /// and the call's cost row name the model whose rates estimated it. Its
    /// cost used to be $0, which every spend cap read as unknown.
    #[tokio::test]
    async fn an_unpriced_model_call_counts_at_the_fallback_rate() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().expect("tempdir");
        let script = tmp.path().join("cli-fake.sh");
        std::fs::write(
            &script,
            r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"hello"}}'
printf '%s\n' '{"type":"result","session_id":"s","total_cost_usd":0.0,"usage":{"input_tokens":1000,"output_tokens":100}}'
"#,
        )
        .expect("write script");
        let mut permissions = std::fs::metadata(&script).expect("metadata").permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&script, permissions).expect("chmod");

        let mut config = RokoConfig::default();
        config.providers.clear();
        config.models.clear();
        config.agent.bare_mode = false;
        config.providers.insert(
            "fake_cli".to_string(),
            roko_core::config::schema::ProviderConfig {
                kind: roko_core::agent::ProviderKind::ClaudeCli,
                command: Some(script.display().to_string()),
                timeout_ms: Some(10_000),
                ..Default::default()
            },
        );
        config.models.insert(
            "house-model".to_string(),
            roko_core::config::schema::ModelProfile {
                provider: "fake_cli".to_string(),
                slug: "house-model-without-a-price".to_string(),
                ..Default::default()
            },
        );
        let sink = Arc::new(RecordingFeedbackSink::default());
        let svc = ModelCallService::new("house-model".into())
            .with_config(config)
            .with_working_dir(tmp.path())
            .with_feedback_sink(Arc::clone(&sink) as Arc<dyn FeedbackSink>);

        let response = svc
            .call(user_request("house-model", "hello"))
            .await
            .expect("the fake CLI answers");
        let fable = PriceSnapshot::builtin()
            .expect("the built-in snapshot")
            .fallback_row()
            .cloned()
            .expect("its priciest row");
        let estimate = (1_000.0 * fable.input + 100.0 * fable.output) / 1e6;
        assert!(
            (response.usage.cost_usd - estimate).abs() < 1e-9,
            "{:?} vs {estimate}",
            response.usage
        );
        assert_eq!(response.priced_as.as_deref(), Some(fable.slug.as_str()));

        let events = sink.events.lock();
        let Some(FeedbackEvent::ModelCall {
            cost_usd,
            priced_as,
            ..
        }) = events.first()
        else {
            panic!("expected a model_call event, got {events:?}");
        };
        assert!((cost_usd - estimate).abs() < 1e-9, "{cost_usd}");
        assert_eq!(priced_as.as_deref(), Some(fable.slug.as_str()));
    }

    /// A stand-in for Perplexity's API on a local port that counts the
    /// connections made to it and answers none.
    async fn counting_stand_in() -> (String, Arc<AtomicU64>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the stand-in");
        let base_url = format!("http://{}", listener.local_addr().expect("its address"));
        let connections = Arc::new(AtomicU64::new(0));
        let counted = Arc::clone(&connections);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                counted.fetch_add(1, Ordering::SeqCst);
                drop(stream);
            }
        });
        (base_url, connections)
    }

    /// gap-0bf6c2: a service held to the network of a role kept off it (a
    /// strategist ACP session's) runs no model that searches the web on its
    /// provider's side: the planned one is refused before any request, as
    /// the agent factory refuses it, naming the role, the provider and the
    /// model; a fallback one is passed over; and no model grounds in Google
    /// Search. A researcher's keeps them, and a service with no role (chat,
    /// serve's prompts) is as it was.
    #[tokio::test]
    async fn a_service_held_to_a_role_off_the_network_runs_no_model_that_searches_the_web() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().expect("tempdir");
        let (base_url, connections) = counting_stand_in().await;
        // A CLI the service plans on, which fails as a provider does when it
        // is unavailable, so the service tries its fallbacks.
        let script = tmp.path().join("cli-unavailable.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\ncat >/dev/null\necho 'service temporarily unavailable (503)' >&2\nexit 1\n",
        )
        .expect("write script");
        let mut permissions = std::fs::metadata(&script).expect("metadata").permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&script, permissions).expect("chmod");

        let mut config = RokoConfig::default();
        config.providers.clear();
        config.models.clear();
        config.agent.bare_mode = false;
        config.agent.fallback_model = None;
        config.agent.tier_models.clear();
        config.routing.fallback_models.clear();
        config.providers.insert(
            "perplexity".to_string(),
            roko_core::config::schema::ProviderConfig {
                kind: roko_core::agent::ProviderKind::PerplexityApi,
                base_url: Some(base_url),
                // `PATH` is always set, standing in for the provider's key.
                api_key_env: Some("PATH".to_string()),
                timeout_ms: Some(5_000),
                ..Default::default()
            },
        );
        config.providers.insert(
            "fake_cli".to_string(),
            roko_core::config::schema::ProviderConfig {
                kind: roko_core::agent::ProviderKind::ClaudeCli,
                command: Some(script.display().to_string()),
                timeout_ms: Some(10_000),
                ..Default::default()
            },
        );
        config.models.insert(
            "sonar-pro".to_string(),
            roko_core::config::schema::ModelProfile {
                provider: "perplexity".to_string(),
                slug: "sonar-pro".to_string(),
                ..Default::default()
            },
        );
        config.models.insert(
            "house-model".to_string(),
            roko_core::config::schema::ModelProfile {
                provider: "fake_cli".to_string(),
                slug: "house-model".to_string(),
                ..Default::default()
            },
        );
        config.models.insert(
            "gemini-grounded".to_string(),
            roko_core::config::schema::ModelProfile {
                provider: "fake_cli".to_string(),
                slug: "gemini-2.5-pro".to_string(),
                supports_grounding: true,
                ..Default::default()
            },
        );
        let service = |planned: &str, role: Option<&str>| {
            let svc = ModelCallService::new(planned.to_string())
                .with_config(config.clone())
                .with_working_dir(tmp.path());
            match role {
                Some(role) => svc.with_role_network(AgentContract::load_or_restricted(role)),
                None => svc,
            }
        };

        // The planned model searches the web: refused before any request.
        let refused = service("sonar-pro", Some("strategist"))
            .call(user_request("sonar-pro", "what changed this week?"))
            .await
            .expect_err("a strategist's call on sonar-pro is refused");
        let refusal = refused.to_string();
        for named in ["strategist", "PerplexityApi", "sonar-pro", "network ban"] {
            assert!(refusal.contains(named), "{refusal}");
        }
        // The planned model is unavailable and sonar-pro is among its
        // fallbacks: passed over.
        service("house-model", Some("implementer"))
            .call(user_request("house-model", "hello"))
            .await
            .expect_err("the unavailable model fails, and no fallback runs");
        assert_eq!(
            connections.load(Ordering::SeqCst),
            0,
            "a request reached sonar-pro"
        );

        // No model grounds for a role kept off the network; a researcher's
        // and a role-less service's keep their grounding.
        let grounds = |svc: &ModelCallService| {
            svc.config_for_model("gemini-grounded").models["gemini-grounded"].supports_grounding
        };
        assert!(!grounds(&service("house-model", Some("strategist"))));
        assert!(grounds(&service("house-model", Some("researcher"))));
        assert!(grounds(&service("house-model", None)));

        // A researcher's call on sonar-pro reaches it.
        let _ = service("sonar-pro", Some("researcher"))
            .call(user_request("sonar-pro", "what changed this week?"))
            .await;
        assert!(
            connections.load(Ordering::SeqCst) > 0,
            "the researcher's call ran"
        );
    }

    /// bug-dc1273: a service built from a config prices a Cerebras model's
    /// cache reads at its input rate, as Cerebras bills them, where the
    /// profile's own rates would price them at a tenth of it.
    #[test]
    fn a_service_prices_cerebras_cache_reads_at_the_input_rate() {
        let mut config = RokoConfig::default();
        config.providers.insert(
            "cerebras".to_string(),
            roko_core::config::schema::ProviderConfig {
                kind: roko_core::agent::ProviderKind::CerebrasApi,
                ..Default::default()
            },
        );
        config.models.insert(
            "glm".to_string(),
            roko_core::config::schema::ModelProfile {
                provider: "cerebras".to_string(),
                slug: "zai-glm-4.7".to_string(),
                cost_input_per_m: Some(2.25),
                cost_output_per_m: Some(2.75),
                ..Default::default()
            },
        );
        let svc = ModelCallService::new("glm".into()).with_config(config);
        let cache_reads = Usage {
            cache_read_tokens: 1_000_000,
            ..Usage::zero()
        };
        let cost = svc
            .cost_table
            .calculate(pricing_slug(&svc.config, "glm"), &cache_reads);
        assert!((cost - 2.25).abs() < 1e-9, "{cost}");
    }

    /// bug-4e5731: a service given a config prices a model the config sets a
    /// rate for, unless the caller set its own pricing table.
    #[test]
    fn a_service_prices_at_its_configs_rates() {
        let mut config = RokoConfig::default();
        config.models.insert(
            "local-coder".to_string(),
            roko_core::config::schema::ModelProfile {
                provider: "local".to_string(),
                slug: "acme-coder-7b".to_string(),
                cost_input_per_m: Some(2.0),
                cost_output_per_m: Some(8.0),
                ..Default::default()
            },
        );
        let mut request = user_request("local-coder", "x".repeat(4_000));
        request.max_tokens = Some(1_000);

        let svc = ModelCallService::new("local-coder".into()).with_config(config.clone());
        let predicted = svc.cost_predict(&request).predicted_cost_usd;
        assert!((predicted - 0.01).abs() < 1e-9, "{predicted}");

        // The caller's own table wins, whichever builder ran first.
        let svc = ModelCallService::new("local-coder".into())
            .with_cost_table(CostTable::default())
            .with_config(config);
        let predicted = svc.cost_predict(&request).predicted_cost_usd;
        assert!(predicted.abs() < 1e-12, "{predicted}");
    }

    #[test]
    fn cache_key_deterministic() {
        let messages = vec![ChatMessage {
            role: MessageRole::User,
            content: "hello".into(),
        }];

        let first =
            CacheCell::cache_key("model-a", None, &messages, &[], Some(0.2), Some(1024), None);
        let second =
            CacheCell::cache_key("model-a", None, &messages, &[], Some(0.2), Some(1024), None);

        assert_eq!(first, second);
    }

    #[test]
    fn cache_key_differs_on_model() {
        let messages = vec![ChatMessage {
            role: MessageRole::User,
            content: "hello".into(),
        }];

        let first = CacheCell::cache_key("model-a", None, &messages, &[], None, None, None);
        let second = CacheCell::cache_key("model-b", None, &messages, &[], None, None, None);

        assert_ne!(first, second);
    }

    #[test]
    fn cache_key_differs_on_temperature() {
        let messages = vec![ChatMessage {
            role: MessageRole::User,
            content: "hello".into(),
        }];

        let first = CacheCell::cache_key("model-a", None, &messages, &[], Some(0.1), None, None);
        let second = CacheCell::cache_key("model-a", None, &messages, &[], Some(0.9), None, None);

        assert_ne!(first, second);
    }

    #[test]
    fn cache_key_differs_on_max_tokens() {
        let messages = vec![ChatMessage {
            role: MessageRole::User,
            content: "hello".into(),
        }];

        let first = CacheCell::cache_key("model-a", None, &messages, &[], None, Some(1024), None);
        let second = CacheCell::cache_key("model-a", None, &messages, &[], None, Some(2048), None);

        assert_ne!(first, second);
    }

    /// bug-b9cb83: a cached answer is not reused for another thinking setting.
    #[test]
    fn cache_key_differs_on_thinking() {
        let messages = vec![ChatMessage {
            role: MessageRole::User,
            content: "hello".into(),
        }];
        let thinking = roko_core::foundation::ThinkingConfig {
            kind: roko_core::foundation::ThinkingMode::Enabled,
            budget_tokens: Some(2_048),
        };

        let first = CacheCell::cache_key("model-a", None, &messages, &[], None, None, None);
        let second =
            CacheCell::cache_key("model-a", None, &messages, &[], None, None, Some(&thinking));

        assert_ne!(first, second);
    }

    #[test]
    fn cache_key_preserves_message_order() {
        let first_messages = vec![
            ChatMessage {
                role: MessageRole::User,
                content: "first".into(),
            },
            ChatMessage {
                role: MessageRole::Assistant,
                content: "second".into(),
            },
        ];
        let swapped_messages = vec![
            ChatMessage {
                role: MessageRole::Assistant,
                content: "second".into(),
            },
            ChatMessage {
                role: MessageRole::User,
                content: "first".into(),
            },
        ];

        let first = CacheCell::cache_key(
            "model-a",
            None,
            &first_messages,
            &[],
            Some(0.2),
            Some(1024),
            None,
        );
        let second = CacheCell::cache_key(
            "model-a",
            None,
            &swapped_messages,
            &[],
            Some(0.2),
            Some(1024),
            None,
        );

        assert_ne!(first, second);
    }

    #[test]
    fn cache_key_includes_ordered_image_mime_and_bytes_without_exposing_them() {
        let messages = vec![ChatMessage {
            role: MessageRole::User,
            content: "inspect this".into(),
        }];
        let structured = |mime: &str, data: &str| {
            vec![ModelInputMessage::new(
                MessageRole::User,
                vec![
                    ModelInputBlock::text("before"),
                    ModelInputBlock::image(mime, data),
                    ModelInputBlock::text("after"),
                ],
            )]
        };
        let first_input = structured("image/png", "aGVsbG8=");
        let bytes_changed = structured("image/png", "d29ybGQ=");
        let mime_changed = structured("image/jpeg", "aGVsbG8=");
        let reordered = vec![ModelInputMessage::new(
            MessageRole::User,
            vec![
                ModelInputBlock::image("image/png", "aGVsbG8="),
                ModelInputBlock::text("before"),
                ModelInputBlock::text("after"),
            ],
        )];

        let key = |input: &[ModelInputMessage]| {
            CacheCell::cache_key("model-a", None, &messages, input, None, None, None)
        };
        assert_ne!(key(&first_input), key(&bytes_changed));
        assert_ne!(key(&first_input), key(&mime_changed));
        assert_ne!(key(&first_input), key(&reordered));
        let debug = format!("{first_input:?}");
        assert!(!debug.contains("aGVsbG8="));
        assert!(debug.contains("REDACTED"));
    }

    #[test]
    fn cache_evicts_oldest_when_full() {
        let cache = CacheCell::new(2);
        let response = |content: &str| CachedResponse {
            content: content.to_string(),
            model: "model-a".to_string(),
            usage: TokenUsage::default(),
            stop_reason: Some("end_turn".to_string()),
            priced_as: None,
        };

        cache.store(1, response("one"));
        cache.store(2, response("two"));
        cache.store(3, response("three"));

        assert!(cache.lookup(1).is_none());
        assert_eq!(cache.lookup(2).expect("second entry").content, "two");
        assert_eq!(cache.lookup(3).expect("third entry").content, "three");
    }

    #[test]
    fn thinking_cap_ignores_non_thinking_models() {
        let cap = ThinkingCapCell::new(16_384);

        let result = cap.apply("claude-sonnet-4-6", None);

        assert_eq!(result.thinking_budget, None);
        assert!(!result.was_capped);
    }

    #[test]
    fn thinking_cap_caps_opus() {
        let cap = ThinkingCapCell::new(16_384);

        let result = cap.apply("claude-opus-4-6", None);

        assert_eq!(result.thinking_budget, Some(16_384));
        assert!(result.was_capped);
        assert_eq!(result.original, None);
    }

    #[test]
    fn thinking_cap_respects_lower_explicit() {
        let cap = ThinkingCapCell::new(16_384);

        let result = cap.apply("claude-opus-4-6", Some(4096));

        assert_eq!(result.thinking_budget, Some(4096));
        assert!(!result.was_capped);
        assert_eq!(result.original, Some(4096));
    }

    #[test]
    fn convergence_allows_different_outputs() {
        let convergence = ConvergenceDetectionCell::new(5, 0.85, 3);

        for output in ["first output", "second response", "third answer"] {
            convergence
                .check("run:role", output)
                .expect("different output should not converge");
            convergence.record("run:role", output.to_string());
        }
    }

    #[test]
    fn convergence_detects_identical_outputs() {
        let convergence = ConvergenceDetectionCell::new(5, 0.85, 3);

        for _ in 0..2 {
            convergence
                .check("run:role", "same output")
                .expect("first two identical outputs should not trigger");
            convergence.record("run:role", "same output".to_string());
        }

        let err = convergence
            .check("run:role", "same output")
            .expect_err("third identical output should trigger");
        assert!(matches!(
            err,
            GatewayError::ConvergenceDetected { consecutive: 3 }
        ));
    }

    #[test]
    fn convergence_resets_on_different_output() {
        let convergence = ConvergenceDetectionCell::new(5, 0.85, 3);
        let outputs = [
            "repeat output",
            "repeat output",
            "a materially different response",
            "repeat output",
            "repeat output",
        ];

        for output in outputs {
            convergence
                .check("run:role", output)
                .expect("different output should reset the convergence sequence");
            convergence.record("run:role", output.to_string());
        }
    }

    #[test]
    fn edit_distance_basic() {
        assert_eq!(edit_distance("kitten", "sitting"), 3);
    }

    #[test]
    fn similarity_identical_strings() {
        assert_eq!(similarity("abc", "abc"), 1.0);
    }

    #[test]
    fn categorize_error_maps_known_patterns() {
        // Timeout variant: display includes "timeout"
        let timeout = RokoError::timeout("request", 30_000);
        assert_eq!(super::categorize_error(&timeout), "timeout");

        // RateLimited variant: display includes "rate limit"
        let rate_limit = RokoError::rate_limited("429 Too Many Requests");
        assert_eq!(super::categorize_error(&rate_limit), "rate_limit");

        // Model error: message includes "model error"
        let model_err = RokoError::invalid("model error: context length exceeded");
        assert_eq!(super::categorize_error(&model_err), "model_error");

        // Network error: transport message includes "connection"
        let network = RokoError::transport("connection reset by peer");
        assert_eq!(super::categorize_error(&network), "network_error");

        // Unknown: generic invalid without matching patterns
        let generic = RokoError::invalid("something else");
        assert_eq!(super::categorize_error(&generic), "unknown");
    }

    #[test]
    fn emit_call_metrics_increments_counters() {
        use roko_core::obs::metrics::MetricRegistry;
        use std::sync::Arc;

        let registry = Arc::new(MetricRegistry::new());
        let svc =
            ModelCallService::new("test-model".to_string()).with_metrics(Arc::clone(&registry));

        let usage = TokenUsage {
            input_tokens: 1000,
            output_tokens: 200,
            total_tokens: 1200,
            cost_usd: 0.048,
        };
        svc.emit_call_metrics("test-provider", "test-model", "success", &usage, 1.5);

        let output = registry.render_prometheus();
        assert!(
            output.contains("roko_llm_calls_total"),
            "should contain roko_llm_calls_total: {output}"
        );
        assert!(
            output.contains("roko_llm_request_duration_seconds"),
            "should contain request duration: {output}"
        );
    }

    // ─── ProviderOutcomeRecorder unit tests ───────────────────────────────────

    /// `ProviderOutcomeRecorder` trait can be implemented and is callable.
    ///
    /// Verifies the trait definition: `record_provider_success` and
    /// `record_provider_failure` are dispatch-able through the trait object.
    #[test]
    fn provider_outcome_recorder_trait_is_object_safe() {
        use std::sync::atomic::{AtomicBool, Ordering};

        struct RecordingRecorder {
            got_success: AtomicBool,
            got_failure: AtomicBool,
        }

        impl ProviderOutcomeRecorder for RecordingRecorder {
            fn record_provider_success(&self, _provider_id: &str) {
                self.got_success.store(true, Ordering::Relaxed);
            }
            fn record_provider_failure(&self, _provider_id: &str, _error_kind: &str) {
                self.got_failure.store(true, Ordering::Relaxed);
            }
        }

        let recorder = Arc::new(RecordingRecorder {
            got_success: AtomicBool::new(false),
            got_failure: AtomicBool::new(false),
        });

        let svc = ModelCallService::new("test-model".to_string())
            .with_provider_outcome_recorder(Arc::clone(&recorder));

        // The service must hold the recorder.
        assert!(svc.provider_outcome_recorder.is_some());

        // Call helpers directly to verify they dispatch through the trait.
        svc.record_provider_outcome(Some("anthropic"), "test-model", true);
        assert!(
            recorder.got_success.load(Ordering::Relaxed),
            "record_provider_success should have been called"
        );

        svc.record_provider_outcome(Some("anthropic"), "test-model", false);
        assert!(
            recorder.got_failure.load(Ordering::Relaxed),
            "record_provider_failure should have been called"
        );
    }

    /// `record_provider_outcome` falls back to the model slug when no provider is known.
    #[test]
    fn provider_outcome_recorder_uses_model_as_fallback() {
        use std::sync::Mutex as StdMutex;

        struct CaptureRecorder {
            captured: StdMutex<Vec<(String, bool)>>,
        }

        impl ProviderOutcomeRecorder for CaptureRecorder {
            fn record_provider_success(&self, provider_id: &str) {
                self.captured
                    .lock()
                    .unwrap()
                    .push((provider_id.to_string(), true));
            }
            fn record_provider_failure(&self, provider_id: &str, _: &str) {
                self.captured
                    .lock()
                    .unwrap()
                    .push((provider_id.to_string(), false));
            }
        }

        let recorder = Arc::new(CaptureRecorder {
            captured: StdMutex::new(Vec::new()),
        });

        let svc = ModelCallService::new("my-model".to_string())
            .with_provider_outcome_recorder(Arc::clone(&recorder));

        // None provider → model slug is the fallback.
        svc.record_provider_outcome(None, "my-model", true);
        let captured = recorder.captured.lock().unwrap().clone();
        assert_eq!(
            captured,
            vec![("my-model".to_string(), true)],
            "should use model slug when provider is None"
        );
    }

    /// A `ModelCallService` built with `with_rate_limiter` stores the shared limiter.
    #[test]
    fn provider_rate_limit_wired_into_model_call_service() {
        use crate::rate_limit::ProviderRateLimiter;

        let limiter = Arc::new(ProviderRateLimiter::new(60));
        let svc =
            ModelCallService::new("test-model".to_string()).with_rate_limiter(Arc::clone(&limiter));

        assert!(
            svc.rate_limiter.is_some(),
            "with_rate_limiter should store the shared limiter"
        );
    }

    /// `ProviderCallCell::provider_id_for` resolves from config when available.
    #[test]
    fn provider_call_cell_resolves_provider_id_from_config() {
        use crate::rate_limit::ProviderRateLimiter;
        use roko_core::agent::ProviderKind;
        use roko_core::config::provider::{ProviderConfig, ProviderLimits};
        use roko_core::config::schema::{ModelProfile, RokoConfig};

        let mut config = RokoConfig::default();
        config.providers.insert(
            "anthropic".to_string(),
            ProviderConfig {
                kind: ProviderKind::AnthropicApi,
                base_url: None,
                api_key_env: None,
                command: None,
                args: None,
                timeout_ms: None,
                ttft_timeout_ms: None,
                connect_timeout_ms: None,
                extra_headers: None,
                max_concurrent: None,
                limits: Some(ProviderLimits {
                    rpm: 50,
                    tpm: 40_000,
                    ..Default::default()
                }),
                require_confirmation: false,
                stream_usage: None,
                billing: None,
            },
        );
        config.models.insert(
            "claude-3-5-sonnet".to_string(),
            ModelProfile {
                provider: "anthropic".to_string(),
                slug: "claude-3-5-sonnet-20241022".to_string(),
                context_window: 200_000,
                supports_tools: true,
                ..Default::default()
            },
        );

        let cell = ProviderCallCell {
            config: Arc::new(config),
            role_contract: None,
            cost_table: CostTable::default(),
            snapshot: None,
            rate_limiter: Some(Arc::new(ProviderRateLimiter::new(60))),
            provider_outcome_recorder: None,
        };

        // Model key in config resolves to provider "anthropic".
        let provider = cell.provider_id_for("claude-3-5-sonnet");
        assert_eq!(provider, "anthropic", "should resolve provider from config");

        // Unknown model falls back to the model key itself.
        let fallback = cell.provider_id_for("unknown-model");
        assert_eq!(
            fallback, "unknown-model",
            "unknown model should fall back to model key"
        );
    }

    /// `ProviderRateLimiter::from_provider_configs` feeds configured limits into
    /// the shared limiter used by concurrent calls.
    #[tokio::test]
    async fn provider_rate_limit_configured_from_provider_config() {
        use crate::rate_limit::ProviderRateLimiter;
        use roko_core::agent::ProviderKind;
        use roko_core::config::provider::{ProviderConfig, ProviderLimits};
        use std::collections::HashMap;
        use std::time::Instant;

        let mut configs = HashMap::new();
        // Very high RPM so the test does not actually throttle.
        configs.insert(
            "test-provider".to_string(),
            ProviderConfig {
                kind: ProviderKind::OpenAiCompat,
                base_url: None,
                api_key_env: None,
                command: None,
                args: None,
                timeout_ms: None,
                ttft_timeout_ms: None,
                connect_timeout_ms: None,
                extra_headers: None,
                max_concurrent: None,
                limits: Some(ProviderLimits {
                    rpm: 600,
                    tpm: 100_000,
                    ..Default::default()
                }),
                require_confirmation: false,
                stream_usage: None,
                billing: None,
            },
        );

        let limiter = Arc::new(ProviderRateLimiter::from_provider_configs(
            60,
            configs.iter(),
        ));

        // Two concurrent acquires for different providers should not contend.
        let start = Instant::now();
        let ((), ()) = tokio::join!(
            limiter.acquire("test-provider"),
            limiter.acquire("other-provider"),
        );
        assert!(
            start.elapsed() < std::time::Duration::from_secs(1),
            "independent providers should not contend: {:?}",
            start.elapsed()
        );

        // TPM tracking works.
        let tpm = limiter.record_tokens("test-provider", 500).await;
        assert!(tpm > 0, "TPM should be non-zero after recording tokens");
    }

    // ── context_window_for_model (E48-T07) ───────────────────────────────────

    /// `context_window_for_model` returns the configured context window from
    /// `ModelProfile` when the model key is present in `RokoConfig`.
    #[test]
    fn token_context_window_from_config_model_profile() {
        use roko_core::config::schema::{ModelProfile, RokoConfig};

        let mut config = RokoConfig::default();
        config.models.insert(
            "my-model".to_string(),
            ModelProfile {
                provider: "test".to_string(),
                slug: "my-model".to_string(),
                context_window: 32_000,
                ..Default::default()
            },
        );

        let svc = ModelCallService::new("my-model".into()).with_config(config);
        assert_eq!(
            svc.context_window_for_model("my-model"),
            32_000,
            "should read context_window from ModelProfile"
        );
    }

    /// `context_window_for_model` falls back to the heuristic table when the
    /// model is not present in configuration.
    #[test]
    fn token_context_window_falls_back_to_heuristic() {
        let svc = ModelCallService::new("claude-sonnet-4-6".into());
        // No config: should use heuristic → 200K for sonnet
        let cw = svc.context_window_for_model("claude-sonnet-4-6");
        assert_eq!(
            cw, 200_000,
            "heuristic should return 200K for claude-sonnet slug"
        );
    }

    /// `context_window_for_model` returns 0 for a completely unknown model.
    #[test]
    fn token_context_window_unknown_model_returns_zero() {
        let svc = ModelCallService::new("default".into());
        let cw = svc.context_window_for_model("my-custom-model-v99");
        assert_eq!(
            cw, 0,
            "unknown model should return 0 so the check is skipped"
        );
    }

    /// `cost_predict` estimated_input_tokens agrees with the 4-chars/token
    /// heuristic on a known-size input.
    #[test]
    fn token_cost_estimate_matches_heuristic() {
        let svc = ModelCallService::new("test-model".into());
        // 400 chars / 4 chars-per-token = 100 tokens expected
        let req = ModelCallRequest {
            model: "test-model".into(),
            system: Some("x".repeat(200)),
            messages: vec![ChatMessage {
                role: MessageRole::User,
                content: "x".repeat(200),
            }],
            input_messages: Vec::new(),
            max_tokens: None,
            temperature: None,
            role: None,
            caller: None,
            run_id: None,
            prompt_section_ids: Vec::new(),
            knowledge_ids: Vec::new(),
            budget: None,
            budget_remaining: None,
            routing_hints: Vec::new(),
            cache_policy: roko_core::foundation::CachePolicy::Default,
            tools: Vec::new(),
            generation_settings: None,
            mcp_config: None,
            thinking: None,
        };

        let estimate = svc.cost_predict(&req);
        // System = 200 chars → 50 tokens; message = 200 chars → 50 tokens; total = 100
        assert_eq!(
            estimate.estimated_input_tokens, 100,
            "4 chars/token heuristic: 400 chars = 100 tokens"
        );
    }
}
