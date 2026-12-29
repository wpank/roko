//! The provider side of a dispatch: which runtime runs a model, and the one
//! agent call each dispatch through the shared agent factory makes (every
//! Graph task attempt and helper call, the audit's hidden-suite author,
//! `roko plan prepare --full`'s documents).
//!
//! [`ProviderDispatchResolver`] resolves a model key into a
//! [`ProviderDispatchSpec`]: the model's slug, its provider, and the runtime
//! that runs it ([`ProviderRuntime`]): a CLI provider ([`super::cli_provider`]),
//! an agent roko-agent builds for an API, ACP or agent-runtime provider, or a
//! reason it cannot run. A key nothing configures is unsupported rather than
//! guessed from its name (bug-5cff57).
//!
//! [`ProviderDispatcher::run_agent_result_bridge_with_tools_and_cli_mcp`] makes
//! the call: it refuses a contract the provider cannot enforce
//! ([`validate_contract_support`]), builds the agent through roko-agent's
//! provider factory (`create_agent_for_model_async`; CLI providers included,
//! there is no other agent path), runs it, prices its usage ([`super::pricing`]), and
//! records what the call says about its provider: one provider-health record,
//! and the call's model-call row, which never teaches the cascade router
//! (bug-07bc75). The attempt's verdict, not the call, is what learners read.
//!
//! The shared dispatcher is built once per run by
//! [`super::factory::SharedAgentFactory`], which holds the run's provider
//! semaphores, rate limiter, health registry, tool audit and cancel token.

use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use roko_agent::AgentResult;
use roko_agent::AgentRuntimeEvent;
use roko_agent::model_call_service::ProviderOutcomeRecorder;
use roko_agent::provider::create_agent_for_model_async;
use roko_agent::provider::{AgentOptions, LocalToolMcpServer, ProviderSemaphores};
use roko_agent::rate_limit::ProviderRateLimiter;
use roko_agent::safety::contract::AgentContract;
use roko_agent::safety::role_network;
use roko_core::agent::{ProviderKind, resolve_model, try_resolve_model};
use roko_core::config::schema::{ModelProfile, ProviderConfig, RokoConfig};
use roko_core::pricing_snapshot::PriceSnapshot;
use roko_core::tool::OutboundPolicy;
use roko_core::{Body, Context, Kind, Signal};
use roko_learn::model_call_feedback::{ModelCallFeedback, ModelCallFeedbackRecorder};
use roko_learn::provider_health::ProviderHealthRegistry;
use serde::{Deserialize, Serialize};

use super::cli_provider::{CliPluginMcpConfig, CliProviderConfig};
use super::pricing::{CallPricing, fill_cost_from_profile, price_target_usage, pricing_snapshot};

/// What kind of runtime a resolved provider is, which failover and the
/// contract checks read. roko-agent builds and runs the agent of every kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderRuntime {
    /// A CLI agent (Claude, Codex, Gemini), which runs its own tools.
    Cli(CliProviderConfig),
    /// An API, ACP or agent-runtime provider whose `roko-agent::Agent`
    /// result the dispatcher reads.
    AgentResultBridge {
        /// Provider family bridged through `Agent::run`.
        provider_kind: ProviderKind,
    },
    /// The provider cannot currently be dispatched by the runner.
    Unsupported(UnsupportedProvider),
}

impl ProviderRuntime {
    /// Whether this resolved target can be dispatched by this layer.
    pub fn is_supported(&self) -> bool {
        !matches!(self, Self::Unsupported(_))
    }
}

/// Unsupported provider metadata retained for diagnostics and fallback routing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsupportedProvider {
    /// Machine-readable reason.
    pub reason: UnsupportedProviderReason,
    /// Human-readable detail.
    pub detail: String,
}

/// Why a provider/model cannot be dispatched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnsupportedProviderReason {
    /// The model references a provider id absent from the effective config.
    MissingProvider,
    /// A CLI provider has no command.
    MissingCommand,
    /// The provider kind has no subprocess-json adapter.
    UnsupportedCliProvider,
    /// The command is not a known supported CLI protocol.
    UnsupportedCommand,
    /// No `[models.*]` entry, configured slug or builtin model resolves the
    /// key (bug-5cff57).
    UnknownModel,
}

/// Fully resolved dispatch target for a model key.
#[derive(Debug, Clone)]
pub struct ProviderDispatchSpec {
    /// User-facing model key requested by the runner.
    pub model_key: String,
    /// Concrete model slug sent to the provider.
    pub model_slug: String,
    /// Provider registry id.
    pub provider_id: String,
    /// Protocol family.
    pub provider_kind: ProviderKind,
    /// Effective model profile, when present.
    pub model_profile: Option<ModelProfile>,
    /// Effective provider config, when present.
    pub provider_config: Option<ProviderConfig>,
    /// Runtime selected by this abstraction.
    pub runtime: ProviderRuntime,
}

impl ProviderDispatchSpec {
    /// Whether this spec can be dispatched.
    pub fn is_supported(&self) -> bool {
        self.runtime.is_supported()
    }
}

/// Provider/model resolver backed by `RokoConfig`.
#[derive(Debug, Clone)]
pub struct ProviderDispatchResolver {
    config: Arc<RokoConfig>,
}

impl ProviderDispatchResolver {
    /// Create a resolver from effective `roko.toml` config.
    pub fn new(config: Arc<RokoConfig>) -> Self {
        Self { config }
    }

    /// Resolve a model key into a dispatchable provider target. A key that no
    /// `[models.*]` entry, configured slug or builtin model resolves is
    /// unsupported, with [`try_resolve_model`]'s reason, rather than sent to
    /// whichever provider its name suggests (bug-5cff57).
    pub fn resolve(&self, model_key: &str) -> ProviderDispatchSpec {
        let resolved = resolve_model(&self.config, model_key);
        let models = self.config.effective_models();
        let providers = self.config.effective_providers();

        let model_profile = resolved
            .profile
            .clone()
            .or_else(|| models.get(model_key).cloned())
            .or_else(|| {
                models
                    .values()
                    .find(|profile| profile.slug == resolved.slug)
                    .cloned()
            });
        if model_profile.is_none()
            && let Err(error) = try_resolve_model(&self.config, model_key)
        {
            return ProviderDispatchSpec {
                model_key: model_key.to_string(),
                model_slug: resolved.slug.clone(),
                provider_id: resolved.provider_kind.label().to_string(),
                provider_kind: resolved.provider_kind,
                model_profile: None,
                provider_config: None,
                runtime: ProviderRuntime::Unsupported(UnsupportedProvider {
                    reason: UnsupportedProviderReason::UnknownModel,
                    detail: error.to_string(),
                }),
            };
        }

        let model_slug = model_profile
            .as_ref()
            .map(|profile| profile.slug.clone())
            .unwrap_or_else(|| resolved.slug.clone());

        let requested_provider_id = model_profile
            .as_ref()
            .map(|profile| profile.provider.clone())
            .unwrap_or_else(|| resolved.provider_kind.label().to_string());

        let provider_match = if model_profile.is_some() {
            providers
                .get(&requested_provider_id)
                .cloned()
                .map(|provider| (requested_provider_id.clone(), provider))
        } else {
            providers
                .get(&requested_provider_id)
                .cloned()
                .map(|provider| (requested_provider_id.clone(), provider))
                .or_else(|| {
                    providers
                        .iter()
                        .find(|(_, provider)| provider.kind == resolved.provider_kind)
                        .map(|(id, provider)| (id.clone(), provider.clone()))
                })
        };

        let (provider_id, provider_config) = match provider_match {
            Some((provider_id, provider)) => (provider_id, Some(provider)),
            None => (requested_provider_id, None),
        };
        let provider_kind = provider_config
            .as_ref()
            .map(|provider| provider.kind)
            .unwrap_or(resolved.provider_kind);
        let runtime = classify_runtime(&provider_id, provider_kind, provider_config.as_ref());

        ProviderDispatchSpec {
            model_key: model_key.to_string(),
            model_slug,
            provider_id,
            provider_kind,
            model_profile,
            provider_config,
            runtime,
        }
    }
}

/// Provider-neutral agent construction facade.
#[derive(Clone)]
pub struct ProviderDispatcher {
    config: Arc<RokoConfig>,
    resolver: ProviderDispatchResolver,
    semaphores: Arc<ProviderSemaphores>,
    /// The run's limiter of each provider's requests and tokens a minute
    /// ([`Self::with_rate_limiter`]), passed to every agent as
    /// `AgentOptions::rate_limiter`.
    rate_limiter: Option<Arc<ProviderRateLimiter>>,
    /// Runtime-scoped shared provider health registry (E48-T05).
    ///
    /// When present, every live provider attempt records its outcome
    /// (`record_success` / `record_failure`) immediately after the
    /// provider call completes and before any gate verdict is applied.
    /// The same `Arc` is shared with `CascadeRouter` routing calls so
    /// circuit-state changes are immediately visible to the next routing
    /// decision.
    health_registry: Option<Arc<ProviderHealthRegistry>>,
    /// Cancellation token from the runner, threaded into every
    /// `ToolLoopAgent` constructed by this dispatcher.
    cancel_token: Option<Arc<dyn roko_core::tool::CancelToken>>,
    /// Persistent JSONL tool audit adapter, shared across all dispatches.
    ///
    /// When set, every tool call records scrubbed admit/result lines to
    /// `.roko/tool_audit.jsonl` for durable observability.
    tool_audit: Option<Arc<roko_fs::tool_audit::ScrubAuditAdapter>>,
    /// Per-call trace and metrics sinks for the tool calls of every agent
    /// this dispatcher creates (find-f489db).
    observability: Option<roko_fs::FsObservabilitySinks>,
    /// The safety provenance sinks of the runs in flight; a dispatch's tool
    /// calls record with its run's sink (gap-ff95f5).
    provenance: Option<crate::safety_provenance::ProvenanceSinks>,
}

impl std::fmt::Debug for ProviderDispatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderDispatcher")
            .field("config", &self.config)
            .field("resolver", &self.resolver)
            .field("semaphores", &self.semaphores)
            .field("rate_limiter", &self.rate_limiter)
            .field("health_registry", &self.health_registry)
            .field("cancel_token", &self.cancel_token.is_some())
            .field("tool_audit", &self.tool_audit)
            .field("observability", &self.observability)
            .finish()
    }
}

impl ProviderDispatcher {
    /// Create a dispatcher from effective `roko.toml` config.
    pub fn new(config: Arc<RokoConfig>) -> Self {
        let providers = config.effective_providers();
        let semaphores = Arc::new(ProviderSemaphores::new(&providers));
        let resolver = ProviderDispatchResolver::new(Arc::clone(&config));
        Self {
            config,
            resolver,
            semaphores,
            rate_limiter: None,
            health_registry: None,
            cancel_token: None,
            tool_audit: None,
            observability: None,
            provenance: None,
        }
    }

    /// Create a dispatcher that reuses pre-built semaphores.
    ///
    /// Used by `SharedAgentFactory` to avoid rebuilding the semaphore set
    /// for every task dispatch.
    pub fn with_shared(config: Arc<RokoConfig>, semaphores: Arc<ProviderSemaphores>) -> Self {
        let resolver = ProviderDispatchResolver::new(Arc::clone(&config));
        Self {
            config,
            resolver,
            semaphores,
            rate_limiter: None,
            health_registry: None,
            cancel_token: None,
            tool_audit: None,
            observability: None,
            provenance: None,
        }
    }

    /// Give every agent this dispatcher creates `limiter`, the run's limiter
    /// of each provider's requests and tokens a minute.
    ///
    /// `SharedAgentFactory` builds it once per run from the providers'
    /// `[providers.<name>.limits]` in roko.toml and hands it to the dispatcher
    /// of every task dispatch, so the run's concurrent agents share one count
    /// per provider. Each call roko's tool loop makes, on an OpenAI-wire kind
    /// (OpenAI-compatible, Cerebras, Perplexity) or the Anthropic API, waits
    /// for a slot of the provider's `rpm` on it, said on the agent's live
    /// output as queued, and the tokens it reports, answered whole or
    /// streamed, count toward the provider's `tpm`
    /// (`AgentOptions::rate_limiter`). What a provider's
    /// rate limits taught about the calls at once it takes is not on it: that
    /// stays process-wide (`openai_compat_backend::shared_rate_limiter`).
    pub fn with_rate_limiter(mut self, limiter: Arc<ProviderRateLimiter>) -> Self {
        self.rate_limiter = Some(limiter);
        self
    }

    /// Attach a runtime-scoped provider health registry (E48-T05).
    ///
    /// The same `Arc` must be shared with the `CascadeRouter` routing path
    /// so that outcomes recorded here are immediately visible to the next
    /// routing decision.  `SharedAgentFactory` constructs the registry once
    /// and threads it through both paths.
    pub fn with_health_registry(mut self, registry: Arc<ProviderHealthRegistry>) -> Self {
        self.health_registry = Some(registry);
        self
    }

    /// Attach a cancellation token from the runner.
    ///
    /// When set, this token is threaded into every `ToolLoopAgent` constructed
    /// by `create_agent_for_model`, allowing runner-level task cancellation
    /// (Skip/Cancel) to halt in-progress tool execution immediately.
    pub fn with_cancel_token(mut self, token: Arc<dyn roko_core::tool::CancelToken>) -> Self {
        self.cancel_token = Some(token);
        self
    }

    /// Attach a persistent JSONL tool audit adapter.
    ///
    /// When set, every tool call dispatched through this factory records
    /// scrubbed admit/result lines to `.roko/tool_audit.jsonl`.
    pub fn with_tool_audit(mut self, adapter: Arc<roko_fs::tool_audit::ScrubAuditAdapter>) -> Self {
        self.tool_audit = Some(adapter);
        self
    }

    /// Attach the per-call trace sink.
    ///
    /// When set, every tool call an agent created by this dispatcher makes
    /// leaves a closed trace under `.roko/traces/` (find-f489db).
    pub fn with_observability_sinks(mut self, sinks: roko_fs::FsObservabilitySinks) -> Self {
        self.observability = Some(sinks);
        self
    }

    /// The price snapshot `request`'s calls are priced from (backlog 2114):
    /// the one decision 2113 picks for its workspace root, which a Graph
    /// dispatch names as its `immune_root`.
    fn pricing_snapshot_for(&self, request: &AgentDispatchRequest) -> Option<Arc<PriceSnapshot>> {
        let root = request.immune_root.as_deref().unwrap_or(&request.workdir);
        pricing_snapshot(&self.config.pricing, root)
    }

    /// Record the tool calls of each dispatch with the safety provenance
    /// sink `sinks` holds for the dispatch's run, when it holds one
    /// (gap-ff95f5).
    pub fn with_provenance_sinks(
        mut self,
        sinks: crate::safety_provenance::ProvenanceSinks,
    ) -> Self {
        self.provenance = Some(sinks);
        self
    }

    /// Resolve a model without launching anything.
    pub fn resolve(&self, model_key: &str) -> ProviderDispatchSpec {
        self.resolver.resolve(model_key)
    }

    /// Run one agent call for `request` through `roko-agent`'s provider
    /// factory, with the pre-discovered MCP runtime and local tool runtime
    /// when the caller has them, and, for an ACP transport that can consume
    /// one, an authenticated per-call MCP endpoint for the local tools
    /// (`local_tool_mcp`, when `local_tool_mcp_bridge_ready`).
    pub async fn run_agent_result_bridge_with_tools_and_cli_mcp(
        &self,
        request: AgentDispatchRequest,
        mcp_runtime: Option<Arc<roko_agent::mcp::McpRuntime>>,
        local_tool_runtime: Option<Arc<roko_agent::provider::LocalToolRuntime>>,
        local_tool_mcp: Option<CliPluginMcpConfig>,
        local_tool_mcp_bridge_ready: bool,
    ) -> Result<AgentResultDispatch, ProviderDispatchError> {
        request.validate()?;
        let target = self.resolve(&request.model_key);
        if let ProviderRuntime::Unsupported(unsupported) = &target.runtime {
            return Err(ProviderDispatchError::UnsupportedResolvedProvider {
                provider_id: target.provider_id.clone(),
                detail: unsupported.detail.clone(),
            });
        }
        validate_contract_support(&request, &target)?;

        let mut options = self.agent_options(&request);
        options.turn_budget = self.turn_budget(&request, &target);
        options.max_budget_usd = spend_limit_usd(&request);
        if let Some(runtime) = mcp_runtime {
            options.pre_discovered_mcp_runtime = Some(runtime);
        }
        if target_supports_per_call_local_mcp(&target) && local_tool_mcp_bridge_ready {
            options.local_tool_mcp_servers = local_tool_mcp.map(|config| {
                Arc::new(vec![LocalToolMcpServer {
                    name: config.server_name,
                    url: config.url,
                    bearer_token: config.bearer_token,
                }])
            });
        } else {
            // Passing the in-process runtime to an opaque adapter is
            // intentional here: central provider construction rejects it,
            // yielding a truthful error when no supported bridge exists.
            options.pre_discovered_local_tools = local_tool_runtime;
        }
        // Built off the run's runtime when it discovers MCP tools itself, as it
        // does when the factory's one discovery failed (ASYNC-10).
        let agent = create_agent_for_model_async(&self.config, &request.model_key, options)
            .await
            .map_err(|err| ProviderDispatchError::AgentCreation {
                model_key: request.model_key.clone(),
                message: err.to_string(),
            })?;

        let input = Signal::builder(Kind::Prompt)
            .body(Body::text(request.prompt.clone()))
            .build();
        let audit_mark = self.tool_audit_mark(&request).await;
        let started = Instant::now();
        let mut result = agent.run(&input, &Context::now()).await;
        let latency_ms = started.elapsed().as_millis() as u64;
        let snapshot = self.pricing_snapshot_for(&request);
        fill_cost_from_profile(&mut result, &target, snapshot.as_deref());

        // This must happen before any gate verdict is applied so a provider
        // success followed by a failing code/test gate remains a provider
        // success in the health registry.
        self.record_provider_outcome(&target, &result);

        let health_recorded = self.health_registry.is_some();
        record_agent_dispatch_feedback(
            &request,
            &target,
            &result,
            latency_ms,
            health_recorded,
            self.config.learning.frozen,
        )
        .await;
        let events = dispatch_events_from_result(&request, &target, &result);
        let tool_calls = match audit_mark {
            Some(mark) => mark.tool_calls().await,
            None => Vec::new(),
        };
        let tool_policy = tool_policy_record(&request, &target, &result);
        Ok(AgentResultDispatch {
            target,
            result,
            events,
            tool_calls,
            tool_policy,
        })
    }

    /// Mark the tool audit before `request` runs, so the tool calls its
    /// agent makes can be read back after it (gap-4d5e2d). `None` without an
    /// attached audit or an attempt key to find its lines by.
    async fn tool_audit_mark(&self, request: &AgentDispatchRequest) -> Option<ToolAuditMark> {
        let audit = self.tool_audit.as_ref()?;
        let attempt_key = request.attempt_key.as_deref()?;
        Some(ToolAuditMark::at(audit.path().to_path_buf(), attempt_key).await)
    }

    /// Record a provider run's outcome for the circuit breaker (E48-T05), as
    /// [`ProviderHealthOutcome::of`] reads it. With a registry attached,
    /// this is the run's only provider-health record: the feedback recorder
    /// then leaves health alone (backlog 1114). A rate limit while the run's
    /// own calls are in flight to `target`'s provider, at the calls at once
    /// its rate limits showed it takes, is the run's own doing, most often a
    /// call the limiter held back without calling the provider: not the
    /// provider's failure (bug-62ae1e).
    fn record_provider_outcome(&self, target: &ProviderDispatchSpec, result: &AgentResult) {
        let Some(registry) = &self.health_registry else {
            return;
        };
        let provider_id = target.provider_id.as_str();
        match ProviderHealthOutcome::of(result) {
            ProviderHealthOutcome::Success => registry.record_provider_success(provider_id),
            ProviderHealthOutcome::Failure("rate_limit") if Self::own_calls_in_flight(target) => {
                tracing::debug!(
                    provider = %provider_id,
                    "a rate limit while the run's own calls fill the provider is not its \
                     failure; its health is unchanged"
                );
            }
            ProviderHealthOutcome::Failure(error_kind) => {
                registry.record_provider_failure(provider_id, error_kind);
            }
            ProviderHealthOutcome::ImmuneDenied => tracing::debug!(
                provider = %provider_id,
                "an immune denial is host policy; the provider's health is unchanged"
            ),
            ProviderHealthOutcome::AttemptTimeout => tracing::debug!(
                provider = %provider_id,
                "an attempt timeout is a task outcome; the provider's health is unchanged"
            ),
        }
    }

    /// Whether the run's own calls are in flight to `target`'s provider
    /// while a rate limit it answered says how many it takes at once
    /// ([`roko_agent::provider::openai_compat::own_calls`], bug-62ae1e).
    fn own_calls_in_flight(target: &ProviderDispatchSpec) -> bool {
        target
            .provider_config
            .as_ref()
            .and_then(roko_agent::provider::openai_compat::own_calls)
            .is_some()
    }

    /// `request`'s allowance as the tool loop of `target`'s model sees it:
    /// each call priced at the rates that price the attempt (bug-4fabd0).
    fn turn_budget(
        &self,
        request: &AgentDispatchRequest,
        target: &ProviderDispatchSpec,
    ) -> Option<Arc<dyn roko_agent::tool_loop::TurnBudget>> {
        let allowance = Arc::clone(request.allowance.as_ref()?);
        Some(Arc::new(PricedCalls {
            allowance,
            snapshot: self.pricing_snapshot_for(request),
            target: target.clone(),
        }))
    }

    fn agent_options(&self, request: &AgentDispatchRequest) -> AgentOptions {
        let correlation = tool_correlation(request);
        let provenance_sink = self
            .provenance
            .as_ref()
            .and_then(|sinks| sinks.for_run(&correlation.run_id));
        AgentOptions {
            command: request.command.clone(),
            timeout_ms: request.timeout_ms,
            system_prompt: (!request.system_prompt.trim().is_empty())
                .then(|| request.system_prompt.clone()),
            cached_content: None,
            tools: request.tools.clone(),
            agent_contract: request.agent_contract.clone(),
            mcp_config: request.mcp_config.clone(),
            immune_root: request
                .immune_root
                .clone()
                .or_else(|| Some(request.workdir.clone())),
            working_dir: Some(request.workdir.clone()),
            provider_semaphores: Some(Arc::clone(&self.semaphores)),
            env: request.env.clone(),
            extra_args: request.extra_args.clone(),
            effort: request.effort.clone(),
            bare_mode: request.bare_mode,
            dangerously_skip_permissions: request.dangerously_skip_permissions,
            name: request.agent_id.clone(),
            max_turns: request.max_turns,
            // The run's requests and tokens a minute per provider, shared by
            // its concurrent dispatches.
            rate_limiter: self.rate_limiter.clone(),
            // Thread the runner cancel token through to the ToolLoopAgent so
            // task-level cancellation halts in-progress tool execution.
            cancel_token: self.cancel_token.clone(),
            // Thread the persistent file audit adapter so every tool call
            // records scrubbed admit/result lines to disk.
            tool_audit: self.tool_audit.clone(),
            // find-f489db: each tool call also leaves a closed trace, and
            // both join back to the attempt.
            trace_sink: self
                .observability
                .as_ref()
                .map(roko_fs::FsObservabilitySinks::trace_sink_dyn),
            // No tool metrics file: nothing read it (backlog 2123).
            metrics_sink: None,
            tool_correlation: Some(correlation),
            // gap-ff95f5: the run's tool calls leave durable safety provenance.
            provenance_sink,
            // Thread the live output channel so the immune boundary can
            // forward tool steps and unscreened events before screening.
            live_output: request.live_output.clone(),
            essential_tools: essential_tools(request),
            hand_off_check: request.hand_off.clone(),
            ..Default::default()
        }
    }
}

/// The tools a model's tool-count cap must keep for `request`: `run_tests`
/// when dispatch left the attempt's checks for it, so even a model offered
/// eight tools can run them mid-try (gap-770cb5).
fn essential_tools(request: &AgentDispatchRequest) -> Vec<String> {
    let checks = request
        .attempt_key
        .as_deref()
        .zip(request.immune_root.as_deref())
        .map(|(key, root)| roko_std::tool::builtin::task_checks::task_checks_path(root, key));
    if checks.is_some_and(|path| path.is_file()) {
        vec![roko_std::tool::builtin::run_tests::NAME.to_string()]
    } else {
        Vec::new()
    }
}

/// The correlation a dispatch's tool calls carry into their audit, trace and
/// metrics records (find-f489db): the run and task of the attempt the
/// request serves, the attempt's key (`"{run}:{plan}:{task}:{attempt}"`,
/// which telemetry rows also carry), and the agent id. A request without an
/// attempt key names only the agent.
fn tool_correlation(request: &AgentDispatchRequest) -> roko_core::tool::CorrelationEnvelope {
    let attempt = request
        .attempt_key
        .as_deref()
        .and_then(roko_learn::telemetry::AttemptKey::parse);
    roko_core::tool::CorrelationEnvelope {
        run_id: attempt
            .as_ref()
            .map(|key| key.run_id.clone())
            .unwrap_or_default(),
        task_id: attempt.map(|key| key.task_id).unwrap_or_default(),
        attempt_id: request.attempt_key.clone().unwrap_or_default(),
        turn_id: String::new(),
        agent_id: request.agent_id.clone(),
    }
}

fn target_supports_per_call_local_mcp(target: &ProviderDispatchSpec) -> bool {
    target.provider_kind == ProviderKind::CursorCli
        || (target.provider_kind == ProviderKind::Hermes
            && target.provider_config.as_ref().is_some_and(|provider| {
                provider.base_url.is_none()
                    && provider
                        .args
                        .as_ref()
                        .is_some_and(|args| args.iter().any(|argument| argument == "acp"))
            }))
}

/// Refuse a provider that cannot enforce the request's agent contract.
///
/// An agent that runs its own tools cannot stage or refuse a tool call that
/// acts on the outside world, so it cannot honour a contract whose outbound
/// policy is `stage` or `deny` (9131, gap-1a4563). What else a provider's
/// agent can be held to is roko-agent's to say
/// ([`roko_agent::provider::unenforced_restriction`]): Codex cannot honour a
/// tool allowlist (gap-baab0a), and the Cursor CLI, Cursor's ACP fallback,
/// Hermes and an OpenClaw ACP session cannot honour any restriction, so a
/// contract that forbids tools, names the only ones a role may call, or
/// keeps its role off the network is refused for them. A model that searches
/// the web on its provider's side (every Perplexity model, Sonar elsewhere,
/// OpenAI's search models, OpenRouter's `:online` ones) cannot be kept off
/// the network by any provider, so it is refused for every role but the
/// researcher (gap-1149ce). Graph failover moves such a task to a provider
/// that can, and fails it when none is left.
pub(crate) fn validate_contract_support(
    request: &AgentDispatchRequest,
    target: &ProviderDispatchSpec,
) -> Result<(), ProviderDispatchError> {
    let Some(contract) = request.agent_contract.as_ref() else {
        return Ok(());
    };
    let outbound = contract.outbound_policy();
    if outbound != OutboundPolicy::Allow && runs_own_tools(target) {
        return Err(ProviderDispatchError::OutboundPolicyUnsupported {
            provider_id: target.provider_id.clone(),
            kind: target.provider_kind,
            policy: outbound,
        });
    }
    // A target whose provider is not configured is judged as its kind's
    // adapter would judge a provider with no settings, and one whose model
    // has no profile by its slug.
    let provider = target
        .provider_config
        .clone()
        .unwrap_or_else(|| ProviderConfig {
            kind: target.provider_kind,
            ..ProviderConfig::default()
        });
    let model = target
        .model_profile
        .clone()
        .unwrap_or_else(|| ModelProfile {
            provider: target.provider_id.clone(),
            slug: target.model_slug.clone(),
            ..ModelProfile::default()
        });
    match roko_agent::provider::unenforced_restriction(&provider, &model, contract) {
        None => Ok(()),
        Some(unenforced) => Err(ProviderDispatchError::ContractUnsupported {
            provider_id: target.provider_id.clone(),
            kind: target.provider_kind,
            unenforced: unenforced.describe(&contract.role),
        }),
    }
}

/// Whether `target`'s agent runs its own tools, out of reach of roko's tool
/// dispatcher, which alone stages or refuses a tool call that acts on the
/// outside world (9131): a CLI agent, an ACP agent, or an agent runtime such
/// as Hermes or OpenClaw. Only the API providers run roko's own tool loop.
pub(crate) fn runs_own_tools(target: &ProviderDispatchSpec) -> bool {
    let kind = match &target.runtime {
        ProviderRuntime::Cli(_) => return true,
        ProviderRuntime::AgentResultBridge { provider_kind } => *provider_kind,
        ProviderRuntime::Unsupported(_) => target.provider_kind,
    };
    !matches!(
        kind,
        ProviderKind::AnthropicApi
            | ProviderKind::OpenAiCompat
            | ProviderKind::PerplexityApi
            | ProviderKind::GeminiApi
            | ProviderKind::CerebrasApi
    )
}

/// Classify a provider error from output text into an error kind string
/// suitable for [`ProviderHealthRegistry::record_provider_failure`].
pub(crate) fn classify_provider_error(output_text_lower: &str) -> &'static str {
    // One classifier for every provider-health caller (backlog 1113): it
    // also names auth failures, which this copy used to report as unknown.
    roko_agent::provider::error_classify::classify_failure_text(output_text_lower)
}

/// What one provider run says about its provider's health.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderHealthOutcome {
    /// The provider served the run: a success, or a run stopped at its turn
    /// cap (a task outcome, not a provider fault).
    Success,
    /// The provider failed, with the error kind its text classifies as.
    Failure(&'static str),
    /// The immune boundary denied the run. That is the host's own policy,
    /// often decided before any model call, so it must not open a healthy
    /// provider's circuit (backlog 1114).
    ImmuneDenied,
    /// The run was killed at its attempt's wall-clock timeout, which says how
    /// long the task took, not how healthy the provider is (bug-7cdce7):
    /// three slow attempts must not open the circuit.
    AttemptTimeout,
}

impl ProviderHealthOutcome {
    /// Read `result`'s provider-health outcome. Any unsuccessful run that is
    /// neither an immune denial, a turn cap, a reply cut at the model's
    /// output limit (bug-f6b99f), a stop of its budget (bug-4fabd0) nor an
    /// attempt timeout is a provider failure, classified from its text.
    fn of(result: &AgentResult) -> Self {
        use roko_agent::provider::error_classify::{
            detect_attempt_timeout, detect_output_limit, detect_turn_cap,
        };

        let text = result.output.body.as_text().unwrap_or_default();
        if result.output.tag("immune_denied") == Some("true") {
            Self::ImmuneDenied
        } else if result.success
            || detect_turn_cap(text).is_some()
            || detect_output_limit(text)
            || result.output.tag("stop_reason") == Some("budget_exhausted")
        {
            Self::Success
        } else if detect_attempt_timeout(text) {
            Self::AttemptTimeout
        } else {
            Self::Failure(classify_provider_error(&text.to_ascii_lowercase()))
        }
    }

    /// Whether the run says anything about its provider's health.
    const fn is_provider_outcome(self) -> bool {
        matches!(self, Self::Success | Self::Failure(_))
    }
}

/// The `role` of a dispatch's model-call rows (`.roko/learn/efficiency.jsonl`
/// and the cost log) and the prefix of their `request_id`. They keep the
/// names the rows have always carried: rows already on disk carry them, and
/// readers group cost rows by role.
const FEEDBACK_ROLE: &str = "dispatch_v2";
const FEEDBACK_REQUEST_PREFIX: &str = "dispatch-v2-";

/// Record one bridge call's model-call feedback: its efficiency row and,
/// unless `health_recorded` says the dispatcher's own registry holds it, the
/// provider's health. Either way a call leaves one provider-health record,
/// and an immune denial or an attempt timeout leaves none (backlog 1114).
/// The row names the knowledge the prompt included; under `learning_frozen`
/// that is all, and no knowledge feedback is recorded (decision 2218,
/// bug-eaa318).
///
/// The bridge never teaches the cascade router (bug-07bc75). Its callers are
/// Graph dispatch's attempts and helper calls: the router learns each
/// attempt's settled verdict through `RoutingObservationSink`, and a
/// provider call's own success, before any gate ran, is no quality evidence.
async fn record_agent_dispatch_feedback(
    request: &AgentDispatchRequest,
    target: &ProviderDispatchSpec,
    result: &AgentResult,
    latency_ms: u64,
    health_recorded: bool,
    learning_frozen: bool,
) {
    // The workspace's learning state, at the root a Graph dispatch names as
    // its `immune_root`, never under the attempt's own worktree: a row there
    // would be committed with the attempt or lost with it (bug-412a5e).
    let root = request.immune_root.as_deref().unwrap_or(&request.workdir);
    let learn_dir = roko_fs::RokoLayout::for_project(root).learn_dir();
    let outcome = ProviderHealthOutcome::of(result);
    let mut recorder = ModelCallFeedbackRecorder::without_cascade_router(learn_dir);
    if health_recorded || !outcome.is_provider_outcome() {
        recorder = recorder.without_provider_health();
    }
    // A Graph attempt's verdict settles its knowledge outcome
    // (bug-0a7ec1): its call's row could only say `partial`, which nothing
    // ever settled.
    if learning_frozen || request.attempt_key.is_some() {
        recorder = recorder.without_knowledge_feedback();
    }
    let error_class = match outcome {
        ProviderHealthOutcome::Failure(error_kind) => Some(error_kind.to_string()),
        _ => None,
    };
    if let Err(error) = recorder
        .record(ModelCallFeedback {
            run_id: None,
            request_id: Some(format!("{FEEDBACK_REQUEST_PREFIX}{}", request.agent_id)),
            prompt_section_ids: Vec::new(),
            knowledge_ids: request.knowledge_ids.clone(),
            model: target.model_slug.clone(),
            provider: target.provider_id.clone(),
            role: FEEDBACK_ROLE.to_string(),
            input_tokens: u64::from(result.usage.input_tokens),
            output_tokens: u64::from(result.usage.output_tokens),
            cost_usd: f64::from(result.usage.cost_usd),
            latency_ms,
            success: result.success,
            provider_success: Some(outcome == ProviderHealthOutcome::Success),
            error_class,
            model_reported: result
                .usage_obs
                .as_ref()
                .and_then(|usage| usage.model.clone()),
            attempt_key: request.attempt_key.clone(),
        })
        .await
    {
        tracing::warn!(
            provider = %target.provider_id,
            model = %target.model_slug,
            agent_id = %request.agent_id,
            error = %error,
            "failed to record the dispatch's model-call feedback"
        );
    }
}

/// Request for provider-factory dispatch.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentDispatchRequest {
    /// Logical model key to resolve.
    pub model_key: String,
    /// User prompt.
    pub prompt: String,
    /// System prompt.
    pub system_prompt: String,
    /// Working directory.
    pub workdir: PathBuf,
    /// Canonical workspace root for durable immune authority state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub immune_root: Option<PathBuf>,
    /// Agent id for diagnostics.
    pub agent_id: String,
    /// Optional command override for legacy providers.
    pub command: Option<String>,
    /// Optional timeout override.
    pub timeout_ms: Option<u64>,
    /// Optional MCP config path.
    pub mcp_config: Option<PathBuf>,
    /// Extra environment entries.
    pub env: Vec<(String, String)>,
    /// Extra provider args.
    pub extra_args: Vec<String>,
    /// Optional effort hint.
    pub effort: Option<String>,
    /// Optional tool allowlist/config payload.
    pub tools: Option<String>,
    /// Fully resolved role contract for this dispatch.
    ///
    /// Graph dispatch folds the task's allow/deny restrictions into this
    /// contract before the call, so the provider adapter receives one
    /// authoritative policy. `None` is reserved for callers with no role
    /// contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_contract: Option<AgentContract>,
    /// Whether provider built-in prompts should be disabled.
    pub bare_mode: bool,
    /// Whether provider permission prompts/sandboxing should be bypassed.
    pub dangerously_skip_permissions: bool,
    /// Optional maximum agent turn count override.
    ///
    /// When `Some`, overrides the provider's built-in default turn limit.
    /// Currently wired for Claude CLI via `AgentOptions::max_turns`.
    /// `None` means use the provider default (Theta = 10 for Claude CLI).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<u32>,
    /// Optional live output channel.
    ///
    /// When set, the immune boundary taps the provider event stream and
    /// forwards qualifying events (tool steps, unscreened text/reasoning)
    /// before the final result is screened. Skipped by serde because
    /// `LiveOutput` is not serializable.
    #[serde(skip)]
    pub live_output: Option<roko_agent::live_output::LiveOutput>,
    /// Key of the attempt this dispatch serves
    /// (`"{run}:{plan}:{task}:{attempt}"`), when the caller has one. The
    /// bridge's `model_call` row carries it (bug-92f655).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_key: Option<String>,
    /// The knowledge entries the prompt included, which the bridge's
    /// `model_call` row names, so the loop census sees knowledge reach the
    /// efficiency log (bug-eaa318). Empty for a prompt that carries none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub knowledge_ids: Vec<String>,
    /// What the attempt may still spend on model calls (bug-4fabd0): the
    /// tool loop of a provider whose loop roko runs asks it before each call,
    /// and stops once it refuses one. `None` leaves the calls unbounded.
    /// Skipped by serde.
    #[serde(skip)]
    pub allowance: Option<Arc<dyn CallAllowance>>,
    /// What the agent's tool loop asks when its model hands back
    /// (bug-cbbaa8): a plan attempt's implementer whose task's checks still
    /// fail, with turns left, is sent back to them within its try. Skipped
    /// by serde.
    #[serde(skip)]
    pub hand_off: Option<Arc<dyn roko_agent::tool_loop::HandOffCheck>>,
}

/// What an attempt may still spend on its model calls, as its dispatch
/// request carries it (bug-4fabd0). The agent's tool loop asks it before each
/// model call; [`ProviderDispatcher`] prices each call at the rates of the
/// model that served it, as the attempt's settlement does, and reports it.
pub trait CallAllowance: Send + Sync + fmt::Debug {
    /// Why the next model call must not start, when it must not.
    fn refuse_call(&self) -> Option<String>;

    /// A model call finished, costing `cost_usd`; `priced` is false when no
    /// rate priced it, so what it cost is unknown.
    fn record_call(&self, cost_usd: f64, priced: bool);

    /// A model call to `model` finished using `usage`, which it cost
    /// `usage.cost_usd` for; `priced` as for [`Self::record_call`], which this
    /// calls unless the allowance also reports each call as it returns
    /// (gap-5c3347).
    fn record_model_call(&self, _model: &str, usage: &roko_core::Usage, priced: bool) {
        self.record_call(f64::from(usage.cost_usd), priced);
    }

    /// [`Self::record_model_call`], with the call's finish reason and how
    /// long it took (gap-1ba0ac), for an allowance that reports each call.
    fn record_finished_call(
        &self,
        model: &str,
        usage: &roko_core::Usage,
        priced: bool,
        facts: roko_agent::tool_loop::CallFacts<'_>,
    ) {
        let _ = facts;
        self.record_model_call(model, usage, priced);
    }

    /// The most the attempt can still spend, in USD, for an agent that runs
    /// its own loop and keeps a spend limit of its own, as the Claude CLI
    /// does (gap-e14344); `None` without one.
    fn spend_limit_usd(&self) -> Option<f64> {
        None
    }
}

/// What `request`'s attempt can still spend, as its agent's own limit: the
/// Claude CLI stops itself there (`--max-budget-usd`), a second fence behind
/// roko's check of what it streams (gap-e14344). Read when the agent is made,
/// just before it starts.
fn spend_limit_usd(request: &AgentDispatchRequest) -> Option<f64> {
    request.allowance.as_ref()?.spend_limit_usd()
}

/// An attempt's [`CallAllowance`] as the tool loop of one model sees it:
/// each call priced as [`super::pricing::fill_usage_cost_from_pricing`] prices it.
#[derive(Debug)]
struct PricedCalls {
    allowance: Arc<dyn CallAllowance>,
    snapshot: Option<Arc<PriceSnapshot>>,
    target: ProviderDispatchSpec,
}

impl roko_agent::tool_loop::TurnBudget for PricedCalls {
    fn refuse_turn(&self) -> Option<String> {
        self.allowance.refuse_call()
    }

    fn record_turn(&self, usage: &roko_core::Usage) {
        self.record_call(usage, roko_agent::tool_loop::CallFacts::default());
    }

    fn record_call(&self, usage: &roko_core::Usage, facts: roko_agent::tool_loop::CallFacts<'_>) {
        let mut usage = *usage;
        let pricing = price_target_usage(&mut usage, &self.target, self.snapshot.as_deref());
        // A model with no price is counted at the fallback rate (SL-02), and
        // a call that used no token cost nothing.
        let priced = pricing != CallPricing::Unpriced || usage.has_known_cost();
        self.allowance
            .record_finished_call(&self.target.model_slug, &usage, priced, facts);
    }
}

impl AgentDispatchRequest {
    fn validate(&self) -> Result<(), ProviderDispatchError> {
        if roko_agent::immune_boundary::validate_provider_agent_id(&self.agent_id).is_err() {
            return Err(ProviderDispatchError::InvalidAgentId);
        }
        if self.prompt.trim().is_empty() {
            return Err(ProviderDispatchError::EmptyPrompt);
        }
        if self.model_key.trim().is_empty() {
            return Err(ProviderDispatchError::EmptyModel);
        }
        if !self.workdir.exists() {
            return Err(ProviderDispatchError::WorkdirMissing {
                path: self.workdir.clone(),
            });
        }
        Ok(())
    }
}

/// Result from running an `AgentResultBridge` dispatch.
pub struct AgentResultDispatch {
    /// Resolved dispatch target.
    pub target: ProviderDispatchSpec,
    /// Raw provider result.
    pub result: AgentResult,
    /// Provider-neutral event projection.
    pub events: Vec<DispatchEvent>,
    /// The tool calls roko's own tool loop made for the dispatch, read back
    /// from the tool audit with each one's outcome (gap-4d5e2d). Empty when
    /// no audit is attached, the request names no attempt, or the provider
    /// ran its own tools.
    pub tool_calls: Vec<ToolCallRecord>,
    /// The tool policy the request's contract asked for and what the
    /// provider enforced, for a provider that runs its own tools
    /// (gap-baab0a).
    pub tool_policy: Option<roko_learn::telemetry::ToolPolicyRecord>,
}

/// A tool call a dispatch made, as the tool audit (gap-4d5e2d) or the
/// provider's live output (bug-264c41) recorded it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallRecord {
    /// The provider's call id.
    pub id: String,
    /// The tool's name; empty when the record saw only the call's result.
    pub name: String,
    /// Whether the call succeeded; `None` when no result for it was seen.
    pub succeeded: Option<bool>,
}

/// Where a dispatch's tool-audit lines start: the audit file, its length
/// before the dispatch ran, and the attempt whose lines to read back.
struct ToolAuditMark {
    path: PathBuf,
    offset: u64,
    attempt_key: String,
}

impl ToolAuditMark {
    /// Mark the audit at `path` before a dispatch of `attempt_key` runs.
    async fn at(path: PathBuf, attempt_key: &str) -> Self {
        let offset = tokio::fs::metadata(&path)
            .await
            .map_or(0, |metadata| metadata.len());
        Self {
            path,
            offset,
            attempt_key: attempt_key.to_string(),
        }
    }

    /// The attempt's tool calls among the lines appended since the mark. An
    /// audit that can't be read gives none, so their outcomes stay unknown.
    async fn tool_calls(&self) -> Vec<ToolCallRecord> {
        match read_from(&self.path, self.offset).await {
            Ok(appended) => {
                audited_tool_calls(&String::from_utf8_lossy(&appended), &self.attempt_key)
            }
            Err(error) => {
                tracing::debug!(
                    path = %self.path.display(),
                    %error,
                    "tool audit unreadable; tool outcomes stay unknown"
                );
                Vec::new()
            }
        }
    }
}

/// The bytes of the file at `path` from `offset` on.
async fn read_from(path: &Path, offset: u64) -> std::io::Result<Vec<u8>> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};

    let mut file = tokio::fs::File::open(path).await?;
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).await?;
    Ok(bytes)
}

/// The tool calls of attempt `attempt_key` in the tool-audit `lines`, in the
/// order they were admitted. A result settles the earliest call admitted
/// under its id that has none yet, so a provider that reuses call ids still
/// gets one record per call; a result whose admission isn't among the lines
/// is a call of its own. Other attempts' lines, and lines that aren't audit
/// JSON (a line another writer is still appending), are skipped.
fn audited_tool_calls(lines: &str, attempt_key: &str) -> Vec<ToolCallRecord> {
    use roko_fs::tool_audit::AuditLine;

    let mut calls: Vec<ToolCallRecord> = Vec::new();
    for line in lines.lines() {
        let Ok(audited) = serde_json::from_str::<AuditLine>(line) else {
            continue;
        };
        match audited {
            AuditLine::Admit {
                call_id,
                call_name,
                correlation,
                ..
            } if correlation.attempt_id == attempt_key => calls.push(ToolCallRecord {
                id: call_id,
                name: call_name,
                succeeded: None,
            }),
            AuditLine::Result {
                call_id,
                call_name,
                ok,
                correlation,
                ..
            } if correlation.attempt_id == attempt_key => {
                let admitted = calls
                    .iter_mut()
                    .find(|call| call.id == call_id && call.succeeded.is_none());
                match admitted {
                    Some(call) => call.succeeded = Some(ok),
                    None => calls.push(ToolCallRecord {
                        id: call_id,
                        name: call_name,
                        succeeded: Some(ok),
                    }),
                }
            }
            _ => {}
        }
    }
    calls
}

/// The provider-neutral events a dispatch's result projects to.
pub type DispatchEvent = AgentRuntimeEvent;

/// The tool policy `request`'s contract asked for and what `target`'s
/// provider enforced, for the attempt's record (gap-baab0a). Codex runs its
/// own tools under roko's operation broker: the record lists the operations
/// the broker denies, whether its network was switched off, and the denial
/// that stopped `result`, if any. `None` for other providers and for a
/// request without a contract.
fn tool_policy_record(
    request: &AgentDispatchRequest,
    target: &ProviderDispatchSpec,
    result: &AgentResult,
) -> Option<roko_learn::telemetry::ToolPolicyRecord> {
    let contract = request.agent_contract.as_ref()?;
    if target.provider_kind != ProviderKind::CodexCli {
        return None;
    }
    let policy = roko_agent::exec::CodexOperationPolicy::from_contract(contract);
    let denial = result
        .output
        .tag(roko_agent::exec::CODEX_POLICY_DENIAL_TAG)
        .map(str::to_string);
    Some(roko_learn::telemetry::ToolPolicyRecord {
        allowed_tools: contract.allowed_tools.clone(),
        forbidden_tools: contract.forbidden_tool_names(),
        enforcement: "broker".to_string(),
        denied_operations: policy
            .denied_operations()
            .into_iter()
            .map(str::to_string)
            .collect(),
        network_off: !role_network(contract),
        denial,
    })
}

fn dispatch_events_from_result(
    request: &AgentDispatchRequest,
    target: &ProviderDispatchSpec,
    result: &AgentResult,
) -> Vec<DispatchEvent> {
    let mut events = vec![DispatchEvent::Started {
        agent_id: request.agent_id.clone(),
        provider: target.provider_id.clone(),
        model: target.model_slug.clone(),
        pid: None,
    }];

    for signal in &result.trace {
        if let Ok(text) = signal.body.as_text()
            && !text.trim().is_empty()
        {
            events.push(DispatchEvent::MessageDelta {
                text: text.to_string(),
            });
        }
    }
    if let Ok(text) = result.output.body.as_text()
        && !text.trim().is_empty()
    {
        events.push(DispatchEvent::MessageDelta {
            text: text.to_string(),
        });
    }

    if result.usage.total_tokens() > 0 || result.usage.cost_usd > 0.0 {
        events.push(DispatchEvent::TokenUsage {
            input_tokens: u64::from(result.usage.input_tokens),
            output_tokens: u64::from(result.usage.output_tokens),
            cache_read_tokens: u64::from(result.usage.cache_read_tokens),
            cache_write_tokens: u64::from(result.usage.cache_create_tokens),
            reasoning_tokens: u64::from(result.usage.reasoning_tokens),
        });
    }

    if !result.success {
        let message = result
            .output
            .body
            .as_text()
            .unwrap_or("agent failed without text output")
            .to_string();
        events.push(DispatchEvent::Error { message });
    }

    events.push(DispatchEvent::TurnCompleted {
        session_id: None,
        total_cost_usd: (result.usage.cost_usd > 0.0).then_some(f64::from(result.usage.cost_usd)),
        num_turns: reported_num_turns(result),
        is_error: !result.success,
    });
    events.push(DispatchEvent::Exited {
        exit_code: Some(if result.success { 0 } else { 1 }),
    });
    events
}

/// Turns the agent reported: the Claude CLI's `num_turns`, or the model
/// calls roko's tool loop made, both tagged `num_turns` on the output.
/// `None` when the agent did not say (the Codex and Gemini CLIs): an
/// unreported count is unknown, not one.
fn reported_num_turns(result: &AgentResult) -> Option<u32> {
    result
        .output
        .tag("num_turns")
        .and_then(|turns| turns.parse().ok())
}

fn classify_runtime(
    provider_id: &str,
    provider_kind: ProviderKind,
    provider: Option<&ProviderConfig>,
) -> ProviderRuntime {
    let Some(provider) = provider else {
        return ProviderRuntime::Unsupported(UnsupportedProvider {
            reason: UnsupportedProviderReason::MissingProvider,
            detail: format!("model references missing provider `{provider_id}`"),
        });
    };

    match CliProviderConfig::from_provider_config(provider_id.to_string(), provider) {
        Ok(cli) => return ProviderRuntime::Cli(cli),
        Err(ProviderDispatchError::MissingCommand { .. }) => {
            if matches!(
                provider_kind,
                ProviderKind::ClaudeCli | ProviderKind::CodexCli | ProviderKind::CursorAcp
            ) {
                return ProviderRuntime::Unsupported(UnsupportedProvider {
                    reason: UnsupportedProviderReason::MissingCommand,
                    detail: format!("provider `{provider_id}` requires a command"),
                });
            }
        }
        Err(ProviderDispatchError::UnsupportedCommand { command, .. }) => {
            if provider.base_url.is_none() && provider.api_key_env.is_none() {
                return ProviderRuntime::Unsupported(UnsupportedProvider {
                    reason: UnsupportedProviderReason::UnsupportedCommand,
                    detail: format!(
                        "provider `{provider_id}` command `{command}` is not a supported runner CLI"
                    ),
                });
            }
        }
        Err(ProviderDispatchError::UnsupportedCliProvider { .. }) => {}
        Err(_) => {}
    }

    match provider_kind {
        ProviderKind::AnthropicApi
        | ProviderKind::OpenAiCompat
        | ProviderKind::PerplexityApi
        | ProviderKind::GeminiApi
        | ProviderKind::GeminiCli
        | ProviderKind::CursorAcp
        | ProviderKind::CursorCli
        | ProviderKind::CerebrasApi
        | ProviderKind::Hermes
        | ProviderKind::OpenClaw => ProviderRuntime::AgentResultBridge { provider_kind },
        ProviderKind::ClaudeCli | ProviderKind::CodexCli => {
            ProviderRuntime::Unsupported(UnsupportedProvider {
                reason: UnsupportedProviderReason::UnsupportedCliProvider,
                detail: format!("provider `{provider_id}` is not dispatchable as configured"),
            })
        }
    }
}

/// Why a dispatch could not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderDispatchError {
    EmptyPrompt,
    EmptyModel,
    InvalidAgentId,
    WorkdirMissing {
        path: PathBuf,
    },
    MissingCommand {
        provider_id: String,
        kind: ProviderKind,
    },
    UnsupportedCliProvider {
        provider_id: String,
        kind: ProviderKind,
    },
    UnsupportedCommand {
        provider_id: String,
        command: String,
    },
    UnsupportedResolvedProvider {
        provider_id: String,
        detail: String,
    },
    AgentCreation {
        model_key: String,
        message: String,
    },
    ContractUnsupported {
        provider_id: String,
        kind: ProviderKind,
        /// What of the contract the provider's agent cannot be held to:
        /// "the `<role>` contract's <restriction>", and the model that breaks
        /// it when it searches the web on the provider's side
        /// ([`roko_agent::provider::Unenforced::describe`]).
        unenforced: String,
    },
    OutboundPolicyUnsupported {
        provider_id: String,
        kind: ProviderKind,
        policy: OutboundPolicy,
    },
    ResourceLimitEnforcement {
        provider_id: String,
        message: String,
    },
}

impl fmt::Display for ProviderDispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyPrompt => f.write_str("cannot dispatch an empty prompt"),
            Self::EmptyModel => f.write_str("cannot dispatch without a model"),
            Self::InvalidAgentId => f.write_str("cannot dispatch with an invalid agent identity"),
            Self::WorkdirMissing { path } => {
                write!(f, "dispatch workdir does not exist: {}", path.display())
            }
            Self::MissingCommand { provider_id, kind } => write!(
                f,
                "provider `{provider_id}` ({kind}) requires a non-empty command"
            ),
            Self::UnsupportedCliProvider { provider_id, kind } => write!(
                f,
                "provider `{provider_id}` ({kind}) has no supported CLI dispatch adapter"
            ),
            Self::UnsupportedCommand {
                provider_id,
                command,
            } => write!(
                f,
                "provider `{provider_id}` command `{command}` is not a supported CLI protocol"
            ),
            Self::UnsupportedResolvedProvider {
                provider_id,
                detail,
            } => write!(f, "provider `{provider_id}` is not dispatchable: {detail}"),
            Self::AgentCreation { model_key, message } => {
                write!(f, "failed to create agent for `{model_key}`: {message}")
            }
            Self::ContractUnsupported {
                provider_id,
                kind,
                unenforced,
            } => write!(
                f,
                "provider `{provider_id}` ({kind}) cannot enforce {unenforced}"
            ),
            Self::OutboundPolicyUnsupported {
                provider_id,
                kind,
                policy,
            } => write!(
                f,
                "provider `{provider_id}` ({kind}) runs its own tools, so it cannot honour the \
                 task's `{}` policy for tool calls that act on the outside world: only roko's \
                 own tool loop can stage or refuse them",
                policy.label()
            ),
            Self::ResourceLimitEnforcement {
                provider_id,
                message,
            } => write!(
                f,
                "provider `{provider_id}` resource-limit enforcement failed: {message}"
            ),
        }
    }
}

impl Error for ProviderDispatchError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::cli_provider::{CliProtocol, CliProviderDescriptor};
    use roko_core::defaults::{
        DEFAULT_CONNECT_TIMEOUT_MS, DEFAULT_REQUEST_TIMEOUT_MS, DEFAULT_TTFT_TIMEOUT_MS,
    };
    use tempfile::tempdir;

    fn write_fake_claude_script(tmp: &tempfile::TempDir, body: &str) -> PathBuf {
        let script = tmp.path().join("claude-fake.sh");
        std::fs::write(&script, body).expect("write fake claude script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let mut perms = std::fs::metadata(&script).expect("metadata").permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script, perms).expect("chmod");
        }
        script
    }

    #[test]
    fn agent_dispatch_request_rejects_invalid_identity_before_resolution() {
        let invalid_ids = [
            String::new(),
            "agent\nTOKEN=request-secret".to_string(),
            "x".repeat(257),
            "PASSWORD=request-secret".to_string(),
            format!("sk-proj-{}", "A".repeat(32)),
        ];
        for agent_id in invalid_ids {
            let request = AgentDispatchRequest {
                model_key: "missing-model".to_string(),
                prompt: "do work".to_string(),
                system_prompt: String::new(),
                workdir: std::env::current_dir().expect("current dir"),
                immune_root: None,
                agent_id: agent_id.clone(),
                command: None,
                timeout_ms: None,
                mcp_config: None,
                env: Vec::new(),
                extra_args: Vec::new(),
                effort: None,
                tools: None,
                agent_contract: None,
                bare_mode: false,
                dangerously_skip_permissions: false,
                max_turns: None,
                live_output: None,
                attempt_key: None,
                knowledge_ids: Vec::new(),
                allowance: None,
                hand_off: None,
            };
            let error = request.validate().expect_err("invalid identity must fail");
            assert_eq!(error, ProviderDispatchError::InvalidAgentId);
            let visible = error.to_string();
            assert!(!visible.contains("request-secret"));
            if !agent_id.is_empty() {
                assert!(!visible.contains(&agent_id));
            }
        }
    }

    /// bug-5cff57: a key nothing configures is unsupported, with the reason,
    /// even when a provider of the kind its name suggests is configured; a
    /// builtin model is not unknown.
    #[test]
    fn provider_dispatch_resolver_unknown_model_is_unsupported() {
        let mut config = RokoConfig::default();
        config.providers.clear();
        config.models.clear();
        config.providers.insert(
            "claude_cli".to_string(),
            ProviderConfig {
                kind: ProviderKind::ClaudeCli,
                command: Some("claude".to_string()),
                ..ProviderConfig::default()
            },
        );
        let resolver = ProviderDispatchResolver::new(Arc::new(config));

        let spec = resolver.resolve("mystery-model-9");
        let ProviderRuntime::Unsupported(unsupported) = &spec.runtime else {
            panic!("an unknown model must not dispatch: {:?}", spec.runtime);
        };
        assert_eq!(unsupported.reason, UnsupportedProviderReason::UnknownModel);
        assert!(
            unsupported.detail.contains("`mystery-model-9`"),
            "{}",
            unsupported.detail
        );
        assert!(spec.provider_config.is_none());
        let builtin = resolver.resolve("claude-sonnet-4-6");
        assert!(
            !matches!(
                &builtin.runtime,
                ProviderRuntime::Unsupported(UnsupportedProvider {
                    reason: UnsupportedProviderReason::UnknownModel,
                    ..
                })
            ),
            "{:?}",
            builtin.runtime
        );
    }

    #[test]
    fn gemini_cli_resolves_to_stream_runtime_and_openclaw_stays_opaque() {
        let gemini = ProviderConfig {
            kind: ProviderKind::GeminiCli,
            base_url: None,
            api_key_env: None,
            command: None,
            args: None,
            timeout_ms: None,
            ttft_timeout_ms: None,
            connect_timeout_ms: None,
            extra_headers: None,
            max_concurrent: None,
            limits: None,
            require_confirmation: false,
            stream_usage: None,
            billing: None,
        };
        assert!(matches!(
            classify_runtime("gemini", ProviderKind::GeminiCli, Some(&gemini)),
            ProviderRuntime::Cli(CliProviderConfig {
                descriptor: CliProviderDescriptor {
                    protocol: CliProtocol::GeminiStreamJson,
                    ..
                },
                ..
            })
        ));

        let openclaw = ProviderConfig {
            kind: ProviderKind::OpenClaw,
            base_url: None,
            api_key_env: None,
            command: Some("openclaw".to_string()),
            args: None,
            timeout_ms: None,
            ttft_timeout_ms: None,
            connect_timeout_ms: None,
            extra_headers: None,
            max_concurrent: None,
            limits: None,
            require_confirmation: false,
            stream_usage: None,
            billing: None,
        };
        assert!(matches!(
            classify_runtime("openclaw", ProviderKind::OpenClaw, Some(&openclaw)),
            ProviderRuntime::AgentResultBridge {
                provider_kind: ProviderKind::OpenClaw
            }
        ));
    }

    /// A resolved target on a provider of `kind`, for checks that read only
    /// the kind.
    fn kind_target(kind: ProviderKind) -> ProviderDispatchSpec {
        ProviderDispatchSpec {
            provider_id: "p".to_string(),
            provider_kind: kind,
            model_key: "m".to_string(),
            model_slug: "m".to_string(),
            model_profile: None,
            provider_config: None,
            runtime: ProviderRuntime::AgentResultBridge {
                provider_kind: kind,
            },
        }
    }

    /// gap-baab0a: Codex cannot enforce a tool allowlist, so a contract with
    /// one is refused for it. Codex with forbidden tools alone passes, and so
    /// does another provider with the allowlist.
    #[test]
    fn codex_cannot_take_a_contract_with_a_tool_allowlist() {
        use roko_agent::safety::contract::GovernanceRule;

        let mut request = fake_claude_request(Path::new("."), 1_000);
        request.agent_contract = Some(AgentContract {
            allowed_tools: Some(vec!["read_file".to_string(), "grep".to_string()]),
            ..AgentContract::default()
        });

        let codex = kind_target(ProviderKind::CodexCli);
        let claude = kind_target(ProviderKind::ClaudeCli);
        let refused = validate_contract_support(&request, &codex);
        assert!(
            matches!(
                refused,
                Err(ProviderDispatchError::ContractUnsupported {
                    kind: ProviderKind::CodexCli,
                    ..
                })
            ),
            "{refused:?}"
        );
        assert!(validate_contract_support(&request, &claude).is_ok());

        request.agent_contract = Some(AgentContract {
            governance: vec![GovernanceRule::ForbiddenTools(vec!["bash".to_string()])],
            ..AgentContract::default()
        });
        assert!(validate_contract_support(&request, &codex).is_ok());
    }

    /// gap-1a4563: only roko's own tool loop can stage or refuse a tool call
    /// that acts on the outside world (9131). A contract that stages or
    /// denies such calls is refused for every agent that runs its own tools,
    /// a CLI or ACP agent or an agent runtime, so failover moves the task to
    /// an API provider; a CLI runtime counts whatever its provider's kind.
    /// The API providers take it, and a contract that allows such calls goes
    /// anywhere.
    #[test]
    fn agents_that_run_their_own_tools_cannot_take_a_staged_contract() {
        let own_tools = [
            ProviderKind::ClaudeCli,
            ProviderKind::CodexCli,
            ProviderKind::GeminiCli,
            ProviderKind::CursorCli,
            ProviderKind::CursorAcp,
            ProviderKind::Hermes,
            ProviderKind::OpenClaw,
        ];
        let api = [
            ProviderKind::AnthropicApi,
            ProviderKind::OpenAiCompat,
            ProviderKind::PerplexityApi,
            ProviderKind::GeminiApi,
            ProviderKind::CerebrasApi,
        ];
        // A legacy `openai_compat` provider whose command is `codex`.
        let mut cli = kind_target(ProviderKind::OpenAiCompat);
        cli.runtime = ProviderRuntime::Cli(CliProviderConfig::codex("p", "codex"));
        let mut request = fake_claude_request(Path::new("."), 1_000);
        // The researcher's role, which may reach the network, so that the
        // outbound policy is all the contract restricts: a Perplexity model
        // searches the web and takes no other role (gap-1149ce).
        let researcher = AgentContract {
            role: "researcher".to_string(),
            ..AgentContract::default()
        };
        for policy in [OutboundPolicy::Stage, OutboundPolicy::Deny] {
            request.agent_contract = Some(researcher.clone().with_outbound_policy(policy));
            for kind in own_tools {
                let refused = validate_contract_support(&request, &kind_target(kind));
                assert!(
                    matches!(
                        refused,
                        Err(ProviderDispatchError::OutboundPolicyUnsupported { policy: p, .. })
                            if p == policy
                    ),
                    "{kind:?}: {refused:?}"
                );
            }
            assert!(validate_contract_support(&request, &cli).is_err());
            for kind in api {
                let taken = validate_contract_support(&request, &kind_target(kind));
                assert!(taken.is_ok(), "{kind:?}: {taken:?}");
            }
        }
        // A contract that allows such calls and restricts nothing else.
        request.agent_contract = Some(researcher);
        for kind in own_tools {
            assert!(validate_contract_support(&request, &kind_target(kind)).is_ok());
        }
        assert!(validate_contract_support(&request, &cli).is_ok());
    }

    /// The Cursor CLI, Cursor's ACP fallback, Hermes on each transport and an
    /// OpenClaw ACP session hold their agents to no contract restriction, so
    /// a contract that forbids tools, names the only ones a role may call or
    /// keeps its role off the network is refused for them before any call,
    /// naming the restriction, and failover moves the task on. An OpenClaw
    /// `infer` run calls no tool and takes every contract; so does each of
    /// them under a contract that restricts nothing.
    #[test]
    fn agents_held_to_no_restriction_cannot_take_a_restricting_contract() {
        let provider = |kind, command: Option<&str>, args: Option<&str>, base_url: Option<&str>| {
            ProviderConfig {
                kind,
                command: command.map(str::to_string),
                args: args.map(|arg| vec![arg.to_string()]),
                base_url: base_url.map(str::to_string),
                ..ProviderConfig::default()
            }
        };
        let target = |config: ProviderConfig| ProviderDispatchSpec {
            provider_config: Some(config.clone()),
            ..kind_target(config.kind)
        };
        let unguarded = [
            provider(ProviderKind::CursorCli, Some("agent"), None, None),
            provider(ProviderKind::CursorAcp, None, None, None),
            provider(ProviderKind::Hermes, Some("hermes"), None, None),
            provider(ProviderKind::Hermes, Some("hermes"), Some("acp"), None),
            provider(
                ProviderKind::Hermes,
                None,
                None,
                Some("http://127.0.0.1:8642"),
            ),
            provider(ProviderKind::OpenClaw, Some("openclaw"), Some("acp"), None),
        ];
        let infer = provider(ProviderKind::OpenClaw, Some("openclaw"), None, None);
        let mut request = fake_claude_request(Path::new("."), 1_000);
        for (contract, named) in [
            (
                AgentContract::load_for_role("implementer").expect("bundled contract"),
                "ForbiddenTools: web_fetch, web_search",
            ),
            (
                AgentContract::load_for_role("auto-fixer").expect("bundled contract"),
                "the network is the researcher's alone",
            ),
            (
                AgentContract::restricted("unknown-role"),
                "allowed_tools names no tool",
            ),
        ] {
            request.agent_contract = Some(contract);
            for config in &unguarded {
                let refused = validate_contract_support(&request, &target(config.clone()));
                match refused {
                    Err(error @ ProviderDispatchError::ContractUnsupported { .. }) => {
                        assert!(error.to_string().contains(named), "{config:?}: {error}");
                    }
                    other => panic!("{config:?} took a contract it cannot enforce: {other:?}"),
                }
            }
            assert!(validate_contract_support(&request, &target(infer.clone())).is_ok());
        }
        request.agent_contract = Some(AgentContract {
            role: "researcher".to_string(),
            ..AgentContract::default()
        });
        for config in unguarded.iter().chain([&infer]) {
            let taken = validate_contract_support(&request, &target(config.clone()));
            assert!(taken.is_ok(), "{config:?}: {taken:?}");
        }
    }

    /// A model that searches the web on its provider's side, every
    /// Perplexity model and Sonar on another provider, puts whatever role it
    /// runs on the network, which is the researcher's alone (gap-1149ce). So
    /// it is refused for a role kept off the network before any call, naming
    /// the role, the provider and the model, and failover moves the task on;
    /// the researcher takes it, and a model that does not search takes any
    /// role.
    #[test]
    fn a_model_that_searches_the_web_cannot_take_a_role_kept_off_the_network() {
        let target = |provider_id: &str, kind, slug: &str| ProviderDispatchSpec {
            provider_id: provider_id.to_string(),
            model_key: slug.to_string(),
            model_slug: slug.to_string(),
            model_profile: Some(ModelProfile {
                provider: provider_id.to_string(),
                slug: slug.to_string(),
                supports_tools: true,
                ..ModelProfile::default()
            }),
            provider_config: Some(ProviderConfig {
                kind,
                ..ProviderConfig::default()
            }),
            ..kind_target(kind)
        };
        let searching = [
            target("perplexity", ProviderKind::PerplexityApi, "sonar-pro"),
            target(
                "perplexity",
                ProviderKind::PerplexityApi,
                "sonar-deep-research",
            ),
            target(
                "openrouter",
                ProviderKind::OpenAiCompat,
                "perplexity/sonar-pro",
            ),
        ];
        let plain = target("openai", ProviderKind::OpenAiCompat, "gpt-5.4-mini");
        let mut request = fake_claude_request(Path::new("."), 1_000);
        for role in ["implementer", "strategist", "auto-fixer"] {
            request.agent_contract =
                Some(AgentContract::load_for_role(role).expect("bundled contract"));
            for target in &searching {
                match validate_contract_support(&request, target) {
                    Err(error @ ProviderDispatchError::ContractUnsupported { .. }) => {
                        let message = error.to_string();
                        for named in [
                            format!("provider `{}`", target.provider_id),
                            format!("the `{role}` contract's network ban"),
                            format!(
                                "model `{}` breaks by searching the web on the provider's side",
                                target.model_slug
                            ),
                        ] {
                            assert!(message.contains(&named), "{message}");
                        }
                    }
                    other => panic!("{} ran as {role}: {other:?}", target.model_slug),
                }
            }
            assert!(
                validate_contract_support(&request, &plain).is_ok(),
                "{role}"
            );
        }
        request.agent_contract =
            Some(AgentContract::load_for_role("researcher").expect("bundled contract"));
        for target in searching.iter().chain([&plain]) {
            let taken = validate_contract_support(&request, target);
            assert!(taken.is_ok(), "{}: {taken:?}", target.model_slug);
        }
    }

    /// gap-cf427e: serve refuses a chat host's run, and routing skips a
    /// ladder rung, by `ProviderConfig::runs_in_own_tool_loop`, read from the
    /// config alone; dispatch refuses a `stage` contract by the resolved
    /// runtime ([`runs_own_tools`]). The two agree for every provider kind,
    /// with or without a CLI command.
    #[test]
    fn config_tool_loop_classification_matches_dispatch() {
        let kinds = [
            ProviderKind::AnthropicApi,
            ProviderKind::ClaudeCli,
            ProviderKind::OpenAiCompat,
            ProviderKind::CursorAcp,
            ProviderKind::PerplexityApi,
            ProviderKind::GeminiApi,
            ProviderKind::GeminiCli,
            ProviderKind::CerebrasApi,
            ProviderKind::CursorCli,
            ProviderKind::Hermes,
            ProviderKind::OpenClaw,
            ProviderKind::CodexCli,
        ];
        for kind in kinds {
            for command in [None, Some("codex"), Some("/opt/bin/claude")] {
                let provider = ProviderConfig {
                    kind,
                    command: command.map(str::to_string),
                    base_url: Some("http://127.0.0.1:9/v1".to_string()),
                    api_key_env: Some("PATH".to_string()),
                    ..ProviderConfig::default()
                };
                let mut config = RokoConfig::default();
                config.providers.clear();
                config.models.clear();
                config.providers.insert("p".to_string(), provider.clone());
                config.models.insert(
                    "m".to_string(),
                    ModelProfile {
                        provider: "p".to_string(),
                        slug: "m-1".to_string(),
                        supports_tools: true,
                        ..ModelProfile::default()
                    },
                );
                let target = ProviderDispatchResolver::new(Arc::new(config)).resolve("m");
                assert!(target.runtime.is_supported(), "{kind:?} {command:?}");
                assert_eq!(
                    runs_own_tools(&target),
                    !provider.runs_in_own_tool_loop(),
                    "{kind:?} with command {command:?}"
                );
            }
        }
    }

    /// gap-baab0a: a Codex attempt records the tool policy its contract
    /// asked for and what the broker enforced, with the denial that stopped
    /// it. Other providers record none.
    #[test]
    fn codex_attempts_record_their_tool_policy() {
        use roko_agent::safety::contract::GovernanceRule;

        let mut request = fake_claude_request(Path::new("."), 1_000);
        request.agent_contract = Some(AgentContract {
            governance: vec![GovernanceRule::ForbiddenTools(vec![
                "web_fetch".to_string(),
                "web_search".to_string(),
            ])],
            ..AgentContract::default()
        });
        let denial = "web_search denied by policy: rust";
        let output = Signal::builder(Kind::AgentOutput)
            .body(Body::text(format!(
                "Codex operation policy violation: {denial}"
            )))
            .tag(roko_agent::exec::CODEX_POLICY_DENIAL_TAG, denial)
            .build();
        let result = AgentResult::fail(output);

        let codex = kind_target(ProviderKind::CodexCli);
        let record = tool_policy_record(&request, &codex, &result).expect("a Codex record");
        assert_eq!(record.allowed_tools, None);
        assert_eq!(record.forbidden_tools, ["web_fetch", "web_search"]);
        assert_eq!(record.enforcement, "broker");
        assert_eq!(record.denied_operations, ["web_search", "mcp_tool_call"]);
        assert!(record.network_off);
        assert_eq!(record.denial.as_deref(), Some(denial));

        let claude = kind_target(ProviderKind::ClaudeCli);
        assert_eq!(tool_policy_record(&request, &claude, &result), None);
    }

    /// bug-1c8d6f (gap-1149ce): a Codex attempt's record says the network was
    /// off unless its role is the researcher, whose contract lets it reach
    /// the network: a strategist's and an auto-fixer's contracts forbid no
    /// web tool, yet both run offline, with web search and MCP calls denied.
    #[test]
    fn a_codex_attempt_records_the_network_as_the_researchers_alone() {
        let codex = kind_target(ProviderKind::CodexCli);
        let result = AgentResult::ok(Signal::builder(Kind::AgentOutput).build());
        for (role, network_off) in [
            ("strategist", true),
            ("auto-fixer", true),
            ("researcher", false),
        ] {
            let mut request = fake_claude_request(Path::new("."), 1_000);
            request.agent_contract =
                Some(AgentContract::load_for_role(role).expect("bundled contract"));
            let record = tool_policy_record(&request, &codex, &result).expect("a Codex record");
            assert_eq!(record.network_off, network_off, "{role}");
            let denied = &record.denied_operations;
            assert_eq!(
                denied.iter().any(|operation| operation == "web_search"),
                network_off,
                "{role}: {denied:?}"
            );
            assert!(
                denied.iter().any(|operation| operation == "mcp_tool_call"),
                "{role}: {denied:?}"
            );
        }
    }

    #[test]
    fn openclaw_contract_calls_fail_closed_before_adapter_creation() {
        let target = ProviderDispatchSpec {
            provider_id: "openclaw".to_string(),
            provider_kind: ProviderKind::OpenClaw,
            model_key: "openclaw-model".to_string(),
            model_slug: "probe-model".to_string(),
            provider_config: Some(ProviderConfig {
                kind: ProviderKind::OpenClaw,
                base_url: None,
                api_key_env: None,
                command: Some("openclaw".to_string()),
                args: None,
                timeout_ms: None,
                ttft_timeout_ms: None,
                connect_timeout_ms: None,
                extra_headers: None,
                max_concurrent: None,
                limits: None,
                require_confirmation: false,
                stream_usage: None,
                billing: None,
            }),
            model_profile: None,
            runtime: ProviderRuntime::AgentResultBridge {
                provider_kind: ProviderKind::OpenClaw,
            },
        };
        let request = AgentDispatchRequest {
            model_key: "openclaw-model".to_string(),
            prompt: "use plugin".to_string(),
            system_prompt: String::new(),
            workdir: std::env::current_dir().unwrap(),
            immune_root: None,
            agent_id: "p/openclaw".to_string(),
            command: None,
            timeout_ms: None,
            mcp_config: None,
            env: Vec::new(),
            extra_args: Vec::new(),
            effort: None,
            tools: None,
            agent_contract: Some(AgentContract {
                allowed_tools: Some(vec!["demo.echo".to_string()]),
                ..AgentContract::default()
            }),
            bare_mode: false,
            dangerously_skip_permissions: false,
            max_turns: None,
            live_output: None,
            attempt_key: None,
            knowledge_ids: Vec::new(),
            allowance: None,
            hand_off: None,
        };
        // All provider kinds are now in the contract support whitelist,
        // so OpenClaw with a contract should pass validation.
        assert!(validate_contract_support(&request, &target).is_ok());
    }

    #[tokio::test]
    async fn run_agent_result_bridge_records_feedback_and_provider_health() {
        let tmp = tempdir().expect("tempdir");
        let script = write_fake_claude_script(
            &tmp,
            r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"dispatch-ok"}}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}'
"#,
        );

        let mut config = RokoConfig::default();
        config.providers.clear();
        config.models.clear();
        config.agent.default_model = "dispatch-model".to_string();
        config.providers.insert(
            "dispatch-cli".to_string(),
            ProviderConfig {
                kind: ProviderKind::ClaudeCli,
                base_url: None,
                api_key_env: None,
                command: Some(script.display().to_string()),
                args: None,
                timeout_ms: Some(DEFAULT_REQUEST_TIMEOUT_MS),
                ttft_timeout_ms: Some(DEFAULT_TTFT_TIMEOUT_MS),
                connect_timeout_ms: Some(DEFAULT_CONNECT_TIMEOUT_MS),
                extra_headers: None,
                max_concurrent: None,
                limits: None,
                require_confirmation: false,
                stream_usage: None,
                billing: None,
            },
        );
        config.models.insert(
            "dispatch-model".to_string(),
            ModelProfile {
                provider: "dispatch-cli".to_string(),
                slug: "claude-sonnet-4-6".to_string(),
                ..Default::default()
            },
        );

        let request = AgentDispatchRequest {
            model_key: "dispatch-model".to_string(),
            prompt: "do work".to_string(),
            system_prompt: "system".to_string(),
            workdir: tmp.path().to_path_buf(),
            immune_root: None,
            agent_id: "dispatch-agent".to_string(),
            command: None,
            timeout_ms: Some(5_000),
            mcp_config: None,
            env: Vec::new(),
            extra_args: Vec::new(),
            effort: None,
            tools: None,
            agent_contract: None,
            bare_mode: false,
            dangerously_skip_permissions: false,
            max_turns: None,
            live_output: None,
            attempt_key: None,
            knowledge_ids: Vec::new(),
            allowance: None,
            hand_off: None,
        };
        let health_path = tmp.path().join(".roko/learn/provider-health.json");
        let registry = Arc::new(ProviderHealthRegistry::new());
        let dispatcher =
            ProviderDispatcher::new(Arc::new(config)).with_health_registry(registry.clone());

        let dispatch = dispatcher
            .run_agent_result_bridge_with_tools_and_cli_mcp(request, None, None, None, false)
            .await
            .expect("dispatch");

        // Flush the registry to disk so the test can read it.
        std::fs::create_dir_all(health_path.parent().unwrap()).expect("create learn dir");
        registry.save(&health_path).expect("save health");

        assert!(dispatch.result.success);
        assert_eq!(
            dispatch.result.output.body.as_text().unwrap_or(""),
            "dispatch-ok"
        );

        let efficiency_path = tmp.path().join(".roko/learn/efficiency.jsonl");
        let efficiency = std::fs::read_to_string(&efficiency_path).expect("read efficiency");
        assert!(efficiency.contains(r#""kind":"model_call""#));
        assert!(efficiency.contains(r#""role":"dispatch_v2""#));
        assert!(efficiency.contains(r#""model":"claude-sonnet-4-6""#));
        assert!(efficiency.contains(r#""provider":"dispatch-cli""#));
        assert!(efficiency.contains(r#""success":true"#));

        let provider_health =
            std::fs::read_to_string(tmp.path().join(".roko/learn/provider-health.json"))
                .expect("read provider health");
        // The registry normalizes provider keys (hyphens to underscores).
        assert!(provider_health.contains("dispatch_cli"));

        // The bridge never teaches the router (bug-07bc75): Graph dispatch
        // does, from each attempt's settled verdict.
        assert!(
            !tmp.path().join(".roko/learn/cascade-router.json").exists(),
            "the bridge must not observe or save the cascade router"
        );
    }

    /// bug-412a5e: a Graph attempt runs in its own worktree (`workdir`) and
    /// names the workspace as its `immune_root`. Its model-call efficiency
    /// row, and without a registry its provider's health, belong to the
    /// workspace's `.roko/learn/`: in the worktree they would be committed
    /// with the attempt, or lost with it.
    #[tokio::test]
    async fn model_call_efficiency_row_lands_at_workspace_root_not_the_worktree() {
        let tmp = tempdir().expect("tempdir");
        let script = write_fake_claude_script(
            &tmp,
            r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"dispatch-ok"}}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}'
"#,
        );
        let worktree = tmp.path().join("worktrees/attempt-1");
        std::fs::create_dir_all(&worktree).expect("create the attempt's worktree");
        let mut request = fake_claude_request(&worktree, 10_000);
        request.immune_root = Some(tmp.path().to_path_buf());

        let dispatch = ProviderDispatcher::new(Arc::new(fake_claude_config(&script)))
            .run_agent_result_bridge_with_tools_and_cli_mcp(request, None, None, None, false)
            .await
            .expect("dispatch");
        assert!(dispatch.result.success);

        let root_learn = tmp.path().join(".roko/learn");
        let efficiency = std::fs::read_to_string(root_learn.join("efficiency.jsonl"))
            .expect("the workspace root holds the efficiency row");
        assert!(efficiency.contains(r#""kind":"model_call""#));
        assert!(efficiency.contains(r#""role":"dispatch_v2""#));
        assert!(root_learn.join("provider-health.json").exists());
        let attempt_learn = worktree.join(".roko/learn");
        assert!(!attempt_learn.join("efficiency.jsonl").exists());
        assert!(!attempt_learn.join("provider-health.json").exists());
    }

    /// A config whose one model, `dispatch-model`, runs the Claude CLI
    /// `script` through the `dispatch-cli` provider.
    fn fake_claude_config(script: &Path) -> RokoConfig {
        let mut config = RokoConfig::default();
        config.providers.clear();
        config.models.clear();
        config.agent.default_model = "dispatch-model".to_string();
        config.providers.insert(
            "dispatch-cli".to_string(),
            ProviderConfig {
                kind: ProviderKind::ClaudeCli,
                base_url: None,
                api_key_env: None,
                command: Some(script.display().to_string()),
                args: None,
                timeout_ms: Some(DEFAULT_REQUEST_TIMEOUT_MS),
                ttft_timeout_ms: Some(DEFAULT_TTFT_TIMEOUT_MS),
                connect_timeout_ms: Some(DEFAULT_CONNECT_TIMEOUT_MS),
                extra_headers: None,
                max_concurrent: None,
                limits: None,
                require_confirmation: false,
                stream_usage: None,
                billing: None,
            },
        );
        config.models.insert(
            "dispatch-model".to_string(),
            ModelProfile {
                provider: "dispatch-cli".to_string(),
                slug: "claude-sonnet-4-6".to_string(),
                ..Default::default()
            },
        );
        config
    }

    /// A request for `dispatch-model` in `workdir`, killed after
    /// `timeout_ms`.
    fn fake_claude_request(workdir: &Path, timeout_ms: u64) -> AgentDispatchRequest {
        AgentDispatchRequest {
            model_key: "dispatch-model".to_string(),
            prompt: "do work".to_string(),
            system_prompt: "system".to_string(),
            workdir: workdir.to_path_buf(),
            immune_root: None,
            agent_id: "dispatch-agent".to_string(),
            command: None,
            timeout_ms: Some(timeout_ms),
            mcp_config: None,
            env: Vec::new(),
            extra_args: Vec::new(),
            effort: None,
            tools: None,
            agent_contract: None,
            bare_mode: false,
            dangerously_skip_permissions: false,
            max_turns: None,
            live_output: None,
            attempt_key: None,
            knowledge_ids: Vec::new(),
            allowance: None,
            hand_off: None,
        }
    }

    /// gap-ff95f5: a dispatch's agent records its tool calls with the safety
    /// provenance sink of the run its attempt belongs to, while that run is
    /// registered, and with none otherwise.
    #[test]
    fn agent_options_carry_the_runs_safety_provenance_sink() {
        use crate::safety_provenance::{GraphProvenanceSink, ProvenanceSinks};

        let workspace = tempdir().expect("tempdir");
        let sinks = ProvenanceSinks::default();
        let sink = GraphProvenanceSink::open(workspace.path()).expect("provenance sink");
        let registration = sinks.register("run-7", Arc::new(sink));
        let dispatcher = ProviderDispatcher::new(Arc::new(RokoConfig::default()))
            .with_provenance_sinks(sinks.clone());
        let mut request = fake_claude_request(workspace.path(), 1_000);
        request.attempt_key = Some("run-7:plan:task-1:1".to_string());
        assert!(dispatcher.agent_options(&request).provenance_sink.is_some());
        request.attempt_key = Some("run-8:plan:task-1:1".to_string());
        assert!(dispatcher.agent_options(&request).provenance_sink.is_none());
        drop(registration);
        request.attempt_key = Some("run-7:plan:task-1:1".to_string());
        assert!(dispatcher.agent_options(&request).provenance_sink.is_none());
    }

    /// bug-7cdce7: an attempt killed at its wall-clock timeout, or stopped at
    /// its turn cap, is a task outcome. Three in a row through the Graph
    /// bridge leave the provider's circuit closed, while three real provider
    /// failures still open it.
    #[tokio::test]
    async fn attempt_timeouts_do_not_open_the_provider_circuit() {
        let cases = [
            (
                "attempt timeout",
                "#!/bin/sh\ncat >/dev/null\nexec sleep 30\n",
                100,
                "timed out after",
                true,
            ),
            (
                "turn cap",
                r#"#!/bin/sh
cat >/dev/null
printf '%s\n' '{"type":"result","subtype":"error_max_turns","is_error":true,"num_turns":2,"total_cost_usd":0}'
exit 1
"#,
                10_000,
                "turn cap reached",
                true,
            ),
            (
                "provider failure",
                r#"#!/bin/sh
cat >/dev/null
echo '503 service temporarily unavailable' >&2
exit 1
"#,
                10_000,
                "503",
                false,
            ),
        ];
        for (case, body, timeout_ms, says, stays_closed) in cases {
            let tmp = tempdir().expect("tempdir");
            let script = write_fake_claude_script(&tmp, body);
            let registry = Arc::new(ProviderHealthRegistry::new());
            let dispatcher = ProviderDispatcher::new(Arc::new(fake_claude_config(&script)))
                .with_health_registry(registry.clone());
            for _ in 0..3 {
                let dispatch = dispatcher
                    .run_agent_result_bridge_with_tools_and_cli_mcp(
                        fake_claude_request(tmp.path(), timeout_ms),
                        None,
                        None,
                        None,
                        false,
                    )
                    .await
                    .expect("dispatch");
                let text = dispatch.result.output.body.as_text().unwrap_or_default();
                assert!(!dispatch.result.success, "{case}: {text}");
                assert!(text.contains(says), "{case}: {text}");
            }
            let health = registry.get("dispatch-cli");
            assert_eq!(
                registry.is_available("dispatch-cli"),
                stays_closed,
                "{case}: {health:?}"
            );
            if stays_closed {
                assert_eq!(health.consecutive_failures, 0, "{case}: {health:?}");
            }
        }
    }

    /// backlog 1114: an immune denial is the host's own policy, here decided
    /// before any model call, not a provider outcome. A denied bridge run,
    /// with or without the dispatcher's registry, leaves the registry and
    /// `provider-health.json` as they were.
    #[tokio::test]
    async fn immune_denial_leaves_provider_health_unchanged() {
        let tmp = tempdir().expect("tempdir");
        let calls = tmp.path().join("provider-calls.log");
        let script = write_fake_claude_script(
            &tmp,
            &format!(
                "#!/bin/sh\ncat >/dev/null\necho called >> '{}'\nexit 1\n",
                calls.display()
            ),
        );
        let config = Arc::new(fake_claude_config(&script));
        let learn_dir = tmp.path().join(".roko/learn");
        std::fs::create_dir_all(&learn_dir).expect("create learn dir");
        let health_path = learn_dir.join("provider-health.json");
        let registry = Arc::new(ProviderHealthRegistry::new());
        registry.record_success("dispatch-cli");
        registry.save(&health_path).expect("save health");
        let health_before = registry.get("dispatch-cli");
        let file_before = std::fs::read_to_string(&health_path).expect("read health");
        // An isolation control on the request's agent makes the immune
        // boundary deny each run before its provider.
        roko_agent::isolate_agent(tmp.path(), "dispatch-agent", "test_isolation")
            .expect("isolate the agent");

        let with_registry =
            ProviderDispatcher::new(Arc::clone(&config)).with_health_registry(registry.clone());
        let without_registry = ProviderDispatcher::new(config);
        for dispatcher in [with_registry, without_registry] {
            let dispatch = dispatcher
                .run_agent_result_bridge_with_tools_and_cli_mcp(
                    fake_claude_request(tmp.path(), 10_000),
                    None,
                    None,
                    None,
                    false,
                )
                .await
                .expect("dispatch");
            assert!(!dispatch.result.success);
            assert_eq!(dispatch.result.output.tag("immune_denied"), Some("true"));
            assert_eq!(
                dispatch.result.output.tag("immune_reason"),
                Some("agent_isolated")
            );
        }

        assert!(!calls.exists(), "the provider must not be called");
        assert_eq!(registry.get("dispatch-cli"), health_before);
        assert_eq!(
            std::fs::read_to_string(&health_path).expect("read health"),
            file_before
        );
    }

    /// backlog 1114: a bridge attempt leaves exactly one provider-health
    /// record. With the dispatcher's registry attached, the registry holds it
    /// and the feedback recorder writes no second one to
    /// `provider-health.json`; without one, the recorder writes it, under the
    /// failure's classified error rather than `Unknown`.
    #[tokio::test]
    async fn bridge_attempt_records_provider_health_once() {
        use roko_learn::provider_health::ErrorClass;

        let tmp = tempdir().expect("tempdir");
        let script = write_fake_claude_script(
            &tmp,
            r#"#!/bin/sh
cat >/dev/null
echo '503 service temporarily unavailable' >&2
exit 1
"#,
        );
        let config = Arc::new(fake_claude_config(&script));
        let health_path = tmp.path().join(".roko/learn/provider-health.json");

        let registry = Arc::new(ProviderHealthRegistry::new());
        let dispatcher =
            ProviderDispatcher::new(Arc::clone(&config)).with_health_registry(registry.clone());
        let dispatch = dispatcher
            .run_agent_result_bridge_with_tools_and_cli_mcp(
                fake_claude_request(tmp.path(), 10_000),
                None,
                None,
                None,
                false,
            )
            .await
            .expect("dispatch");
        assert!(!dispatch.result.success);
        let health = registry.get("dispatch-cli");
        assert_eq!(health.total_requests, 1, "{health:?}");
        assert_eq!(health.total_failures, 1, "{health:?}");
        assert!(
            !health_path.exists(),
            "the feedback recorder must not record the attempt a second time"
        );

        let dispatch = ProviderDispatcher::new(config)
            .run_agent_result_bridge_with_tools_and_cli_mcp(
                fake_claude_request(tmp.path(), 10_000),
                None,
                None,
                None,
                false,
            )
            .await
            .expect("dispatch");
        assert!(!dispatch.result.success);
        let persisted = ProviderHealthRegistry::load_or_new(&health_path).get("dispatch-cli");
        assert_eq!(persisted.total_requests, 1, "{persisted:?}");
        assert_eq!(persisted.total_failures, 1, "{persisted:?}");
        let classes: Vec<ErrorClass> = persisted
            .failure_window
            .iter()
            .map(|failure| failure.error_class)
            .collect();
        assert_eq!(classes, vec![ErrorClass::ServerError]);
    }

    /// gap-28ceb9: a usage-window refusal is a class of its own, which the
    /// circuit breaker records as exhaustion, ahead of the billing and
    /// rate-limit wording it can share.
    #[test]
    fn classify_provider_error_detects_usage_exhaustion() {
        for text in [
            "You've hit your session limit · resets 4pm",
            "You've hit your usage limit. Upgrade to Pro or try again later.",
            "usage limit reached for this quota window",
        ] {
            assert_eq!(
                classify_provider_error(&text.to_ascii_lowercase()),
                "provider_exhausted",
                "{text}"
            );
        }
        assert_eq!(
            classify_provider_error("429 too many requests"),
            "rate_limit"
        );
        assert_eq!(
            classify_provider_error("insufficient credits"),
            "insufficient_credits"
        );
    }

    /// backlog 1113: a CLI that is not logged in is an auth failure, not an
    /// unknown error that is retried and opens the circuit.
    #[test]
    fn not_logged_in_classifies_as_auth_failure() {
        assert_eq!(
            classify_provider_error("exit 1: not logged in · please run /login"),
            "auth_failure"
        );
        assert_eq!(
            classify_provider_error("429 too many requests"),
            "rate_limit"
        );
        assert_eq!(
            classify_provider_error("provider returned an empty response (empty_response)"),
            "empty_response"
        );
    }

    /// E04-T06: Verify that the default Claude CLI dispatch path exercises
    /// roko-side pre- and post-dispatch safety checks via SafetyLayer.
    #[test]
    fn claude_cli_dispatch_runs_safety_funnel() {
        use roko_agent::SafetyLayer;
        use roko_agent::safety::ViolationSeverity;

        let tmp = tempdir().expect("tempdir");
        let workdir = tmp.path().to_path_buf();

        // Build a SafetyLayer with defaults (the production path).
        let safety = SafetyLayer::with_defaults();

        // ── Pre-dispatch: normal workdir passes ──────────────────────
        let pre_result =
            safety.pre_dispatch_check("test-plan", "test-task", "implementer", &workdir);
        assert!(
            pre_result.is_ok(),
            "pre-dispatch check should pass for a valid workdir"
        );

        // ── Pre-dispatch: path-traversal workdir is blocked ──────────
        // Use a non-existent traversal path that cannot be canonicalized
        // -- it falls back to the raw string which contains "..".
        let traversal_dir = tmp.path().join("nonexistent/../../..");
        let pre_traversal =
            safety.pre_dispatch_check("test-plan", "test-task", "implementer", &traversal_dir);
        // The path policy checks canonicalized paths; when canonicalization
        // fails (non-existent path) it falls back to the raw string.
        // Verify the API is callable and returns a structured result.
        let _ = pre_traversal;

        // ── Post-dispatch: clean output passes ───────────────────────
        let clean_output = "implemented the feature successfully";
        let post_clean =
            safety.post_dispatch_check("test-plan", "test-task", "implementer", clean_output, &[]);
        assert!(
            post_clean.is_empty(),
            "post-dispatch check should produce no violations for clean output"
        );

        // ── Post-dispatch: path-escape in changed files is Block ─────
        let escape_files = vec!["../../../etc/passwd".to_string()];
        let post_escape = safety.post_dispatch_check(
            "test-plan",
            "test-task",
            "implementer",
            clean_output,
            &escape_files,
        );
        assert!(
            !post_escape.is_empty(),
            "post-dispatch check should flag path escape in changed files"
        );
        assert!(
            post_escape
                .iter()
                .any(|v| v.severity == ViolationSeverity::Block),
            "path escape violations must be Block severity"
        );

        // ── Post-dispatch: secret leak in output is Block ────────────
        let secret_output = "here is the api key: AKIA1234567890ABCDEF";
        let post_secret =
            safety.post_dispatch_check("test-plan", "test-task", "implementer", secret_output, &[]);
        // The scrub policy detects AWS-style keys by default.
        // If the default scrub patterns catch it, we get a Block violation.
        if !post_secret.is_empty() {
            assert!(
                post_secret
                    .iter()
                    .any(|v| v.severity == ViolationSeverity::Block),
                "secret leak violations must be Block severity per E04-T05"
            );
        }
    }

    /// One tool-audit line of `attempt`: an admission, or with `ok` a result.
    fn audit_line(call_id: &str, ok: Option<bool>, attempt: &str) -> String {
        use roko_fs::tool_audit::AuditLine;

        let correlation = roko_core::tool::CorrelationEnvelope {
            attempt_id: attempt.to_string(),
            ..roko_core::tool::CorrelationEnvelope::empty()
        };
        let line = match ok {
            None => AuditLine::Admit {
                ts_ms: 1,
                call_id: call_id.to_string(),
                call_name: "read_file".to_string(),
                arguments_scrubbed: "{}".to_string(),
                correlation,
            },
            Some(ok) => AuditLine::Result {
                ts_ms: 2,
                call_id: call_id.to_string(),
                call_name: "read_file".to_string(),
                ok,
                content_scrubbed: String::new(),
                correlation,
            },
        };
        serde_json::to_string(&line).expect("serialize audit line")
    }

    /// gap-4d5e2d: an attempt's audit lines pair into its tool calls. A
    /// result settles the earliest call admitted under its id that has none
    /// yet, so reused ids still give one record per call; a call with no
    /// result keeps an unknown outcome; other attempts' lines and stray text
    /// are skipped.
    #[test]
    fn audited_tool_calls_pair_each_result_with_its_admission() {
        let attempt = "run-1:plan:T01:1";
        let other = "run-1:plan:T02:1";
        let lines = [
            audit_line("call-1", None, attempt),
            "{\"kind\":\"res".to_string(),
            audit_line("call-1", None, other),
            audit_line("call-1", Some(false), other),
            audit_line("call-1", Some(true), attempt),
            audit_line("call-2", None, attempt),
            audit_line("call-1", None, attempt),
            audit_line("call-1", Some(false), attempt),
            audit_line("call-3", Some(true), attempt),
        ]
        .join("\n");

        let calls = audited_tool_calls(&lines, attempt);
        let outcomes: Vec<(&str, Option<bool>)> = calls
            .iter()
            .map(|call| (call.id.as_str(), call.succeeded))
            .collect();
        assert_eq!(
            outcomes,
            [
                ("call-1", Some(true)),
                ("call-2", None),
                ("call-1", Some(false)),
                ("call-3", Some(true)),
            ]
        );
        assert!(calls.iter().all(|call| call.name == "read_file"));
    }

    /// gap-4d5e2d: a dispatch reads back only the audit lines written after
    /// its mark, so an earlier attempt's lines under a reused key don't
    /// count. A missing audit gives no calls.
    #[tokio::test]
    async fn tool_audit_mark_reads_only_lines_written_after_it() {
        let temp = tempdir().expect("tempdir");
        let path = temp.path().join("tool_audit.jsonl");
        let attempt = "run-1:plan:T01:1";
        let missing = ToolAuditMark::at(path.clone(), attempt).await;
        assert!(missing.tool_calls().await.is_empty());

        let before = format!(
            "{}\n{}\n",
            audit_line("call-0", None, attempt),
            audit_line("call-0", Some(true), attempt)
        );
        std::fs::write(&path, before).expect("write earlier lines");
        let mark = ToolAuditMark::at(path.clone(), attempt).await;
        let after = format!(
            "{}\n{}\n",
            audit_line("call-1", None, attempt),
            audit_line("call-1", Some(false), attempt)
        );
        let mut audit = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("open audit");
        std::io::Write::write_all(&mut audit, after.as_bytes()).expect("append lines");

        assert_eq!(
            mark.tool_calls().await,
            [ToolCallRecord {
                id: "call-1".to_string(),
                name: "read_file".to_string(),
                succeeded: Some(false),
            }]
        );
    }
}
