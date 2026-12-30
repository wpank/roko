//! Perplexity Sonar provider adapter.
//!
//! Routes model creation to the appropriate agent type based on model capabilities:
//! - Embedding models → [`PerplexityEmbedAgent`]
//! - Async/deep-research models → [`PerplexityDeepResearchAgent`]
//! - Standard chat models → [`PerplexityChatAgent`]
//!
//! Every model but an embedding one searches the web on Perplexity's side
//! for each answer, where roko's tool loop never sees it, so its agent is
//! held to no network ban (`contract_support::searches_the_web`). A contract
//! whose role may not reach the network, every role's but the researcher's,
//! is refused before the agent exists, here as in the agent factory, and
//! Graph failover moves such a task to another provider (gap-1149ce).

use crate::agent::{Agent, AgentResult, derived_output};
use crate::http::ReqwestPoster;
use crate::openai_compat_backend::OpenAiCompatLlmBackend;
use crate::perplexity::PerplexityDeepResearchAgent;
use crate::perplexity::chat::PerplexityChatAgent;
use crate::perplexity::embed;
use crate::perplexity::tool_loop::{PerplexityToolLoopAgent, PerplexityToolLoopBackend};
use crate::perplexity::types::SearchOptions;
use crate::provider::contract_support::refuse_unenforced_contract;
use crate::provider::openai_compat::tool_registry_for_options;
use crate::provider::{
    AgentCreationError, AgentOptions, PERPLEXITY_SEARCH_OPTIONS_ARG_PREFIX, ProviderAdapter,
    TurnCapEnforcement, build_provider_tool_dispatcher, tool_loop_max_iterations_for_options,
};
use crate::tool_loop::ToolLoop;
use crate::tool_loop::backends::{observed_client, openai_compat_client};
use crate::translate::{OpenAiTranslator, Translator};
use async_trait::async_trait;
use roko_core::agent::ProviderKind;
#[cfg(test)]
use roko_core::config::DEFAULT_TTFT_TIMEOUT_MS;
use roko_core::config::schema::{ModelProfile, ProviderConfig};
use roko_core::{Body, Context, Kind, Provenance, Signal};
use std::sync::Arc;

/// Default Perplexity API base URL.
const DEFAULT_BASE_URL: &str = "https://api.perplexity.ai";

// ─── PerplexityEmbedAgentAdapter ─────────────────────────────────────────────

/// `Agent` wrapper around the real Perplexity `/v1/embeddings` client.
///
/// Extracts text from the input `Signal`, calls `embed::PerplexityEmbedAgent`
/// for real embeddings, and returns the float vectors as a JSON body.
pub struct PerplexityEmbedAgentAdapter {
    inner: embed::PerplexityEmbedAgent,
    name: String,
}

impl PerplexityEmbedAgentAdapter {
    #[must_use]
    pub fn new(api_key: String, base_url: String, model_slug: String) -> Self {
        let name = format!("perplexity-embed:{model_slug}");
        // The real embed client expects the base_url to include /v1 for the
        // embeddings path construction (`{base_url}/embeddings`).
        let embed_base_url = if base_url.ends_with("/v1") || base_url.ends_with("/v1/") {
            base_url
        } else {
            format!("{}/v1", base_url.trim_end_matches('/'))
        };
        let inner = embed::PerplexityEmbedAgent::new(api_key, embed_base_url, model_slug);
        Self { inner, name }
    }
}

#[async_trait]
impl Agent for PerplexityEmbedAgentAdapter {
    async fn run(&self, input: &Signal, _ctx: &Context) -> AgentResult {
        let text = input.body.as_text().unwrap_or_default();
        match self.inner.embed(&[text]).await {
            Ok(vectors) => {
                let body_json = serde_json::to_string(&vectors).unwrap_or_default();
                let output = derived_output(input, Kind::AgentOutput, Body::text(&body_json))
                    .provenance(Provenance::agent(&self.name))
                    .tag("agent", &self.name)
                    .tag(
                        "embedding_dims",
                        vectors.first().map_or(0, |v| v.len()).to_string(),
                    )
                    .build();
                AgentResult::ok(output)
            }
            Err(err) => {
                let output = derived_output(
                    input,
                    Kind::AgentOutput,
                    Body::text(format!("embedding error: {err}")),
                )
                .provenance(Provenance::agent(&self.name))
                .tag("agent", &self.name)
                .tag("error", err.to_string())
                .build();
                AgentResult::fail(output)
            }
        }
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn backend_id(&self) -> &'static str {
        "perplexity"
    }

    fn supports_streaming(&self) -> bool {
        false
    }
}

fn agent_name(options: &AgentOptions, default: &str) -> String {
    if options.name.is_empty() {
        default.to_string()
    } else {
        options.name.clone()
    }
}

fn merge_search_options(target: &mut SearchOptions, source: &SearchOptions) {
    if source.search_domain_filter.is_some() {
        target.search_domain_filter = source.search_domain_filter.clone();
    }
    if source.search_recency_filter.is_some() {
        target.search_recency_filter = source.search_recency_filter.clone();
    }
    if source.search_after_date_filter.is_some() {
        target.search_after_date_filter = source.search_after_date_filter.clone();
    }
    if source.search_before_date_filter.is_some() {
        target.search_before_date_filter = source.search_before_date_filter.clone();
    }
    if source.last_updated_after_filter.is_some() {
        target.last_updated_after_filter = source.last_updated_after_filter.clone();
    }
    if source.last_updated_before_filter.is_some() {
        target.last_updated_before_filter = source.last_updated_before_filter.clone();
    }
    if source.search_context_size.is_some() {
        target.search_context_size = source.search_context_size.clone();
    }
    if source.search_mode.is_some() {
        target.search_mode = source.search_mode.clone();
    }
    if source.return_images.is_some() {
        target.return_images = source.return_images;
    }
    if source.return_related_questions.is_some() {
        target.return_related_questions = source.return_related_questions;
    }
    if source.user_location.is_some() {
        target.user_location = source.user_location.clone();
    }
}

fn perplexity_search_options(model: &ModelProfile, options: &AgentOptions) -> SearchOptions {
    let mut search_options = SearchOptions {
        search_context_size: model.search_context_size.clone(),
        ..Default::default()
    };
    for extra_arg in &options.extra_args {
        if let Some(payload) = extra_arg.strip_prefix(PERPLEXITY_SEARCH_OPTIONS_ARG_PREFIX)
            && let Ok(extra) = serde_json::from_str::<SearchOptions>(payload)
        {
            merge_search_options(&mut search_options, &extra);
        }
    }
    search_options
}

/// The OpenAI-compatible client a Perplexity model's calls go through: the
/// client every OpenAI-compatible provider's calls go through, configured from
/// `provider` and `model` the same way, at the timeout `options` give, and
/// calling as an agent built from `options` does ([`observed_client`]).
fn perplexity_client(
    provider: &ProviderConfig,
    model: &ModelProfile,
    options: &AgentOptions,
) -> Result<OpenAiCompatLlmBackend, AgentCreationError> {
    let mut provider = provider.clone();
    provider.timeout_ms = Some(options.effective_timeout_ms(provider.timeout_ms));
    let client = openai_compat_client(&provider, model, Arc::new(ReqwestPoster::new()))?
        .ok_or(AgentCreationError::InvalidKind(provider.kind))?;
    Ok(observed_client(client, options))
}

fn perplexity_tool_loop_agent(
    provider: &ProviderConfig,
    model: &ModelProfile,
    options: &AgentOptions,
) -> Result<Box<dyn Agent>, AgentCreationError> {
    let (registry, tools, resolver) = tool_registry_for_options(model, options)?;
    let translator: Arc<dyn Translator> = Arc::new(OpenAiTranslator);
    let dispatcher =
        build_provider_tool_dispatcher(registry, resolver, options, model, translator.format());
    let backend = Arc::new(PerplexityToolLoopBackend::new(
        perplexity_client(provider, model, options)?,
        &perplexity_search_options(model, options),
    ));

    let tool_loop = ToolLoop::new(translator, dispatcher, backend.clone())
        .with_max_iterations(tool_loop_max_iterations_for_options(model, options))
        .with_context_token_limit(usize::try_from(model.context_window).unwrap_or(usize::MAX))
        .with_model_profile(model.clone())
        .with_optional_data_llm(options.data_llm.clone())
        .with_optional_turn_budget(options.turn_budget.clone())
        .with_optional_hand_off_check(options.hand_off_check.clone());

    let name = agent_name(options, &format!("perplexity-tool-loop:{}", model.slug));
    let mut agent = PerplexityToolLoopAgent::new(tool_loop, backend, model.slug.clone())
        .with_tools(tools)
        .with_name(name);
    if let Some(prompt) = &options.system_prompt {
        agent = agent.with_system_prompt(prompt.clone());
    }
    if let Some(ref dir) = options.working_dir {
        agent = agent.with_worktree_path(dir.clone());
    }
    if let Some(root) = options.effective_immune_root() {
        agent = agent.with_immune_root(root);
    }
    // T027: wire the run-scoped cancel token so tool execution responds to
    // runner-level task cancellation rather than running to completion.
    if let Some(ref token) = options.cancel_token {
        agent = agent.with_cancel_token(Arc::clone(token));
    }
    // find-f489db: the loop's tool calls leave traces, metrics and audit
    // lines that join back to the run.
    if let Some(sink) = &options.trace_sink {
        agent = agent.with_trace_sink(Arc::clone(sink));
    }
    if let Some(sink) = &options.metrics_sink {
        agent = agent.with_metrics_sink(Arc::clone(sink));
    }
    if let Some(correlation) = &options.tool_correlation {
        agent = agent.with_correlation(correlation.clone());
    }
    if let Some(max_turns) = options.max_turns {
        agent = agent.with_turn_cap(max_turns);
    }

    Ok(Box::new(agent))
}

// ─── PerplexityAdapter ───────────────────────────────────────────────────────

/// Provider adapter for the Perplexity Sonar API.
pub struct PerplexityAdapter;

impl ProviderAdapter for PerplexityAdapter {
    fn kind(&self) -> ProviderKind {
        ProviderKind::PerplexityApi
    }

    fn create_agent(
        &self,
        provider: &ProviderConfig,
        model: &ModelProfile,
        options: &AgentOptions,
    ) -> Result<Box<dyn Agent>, AgentCreationError> {
        // Sonar searches the web whatever roko tells it (see the module doc).
        refuse_unenforced_contract(self, provider, model, options)?;
        let api_key = provider.resolve_api_key().ok_or_else(|| {
            AgentCreationError::MissingApiKey(
                provider
                    .api_key_env
                    .clone()
                    .unwrap_or_else(|| "PERPLEXITY_API_KEY".into()),
            )
        })?;

        let base_url = provider
            .base_url
            .clone()
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());

        if model.is_embedding_model {
            return Ok(Box::new(PerplexityEmbedAgentAdapter::new(
                api_key,
                base_url,
                model.slug.clone(),
            )));
        }

        // Deep-research / async models follow a dedicated provider flow and do not
        // participate in the shared tool-loop dispatcher.
        if model.supports_async {
            let name = agent_name(options, &format!("perplexity-deep:{}", model.slug));
            let timeout_ms = options.effective_timeout_ms(Some(30_000));
            return Ok(Box::new(
                PerplexityDeepResearchAgent::new(api_key, base_url, model.slug.clone(), name)
                    .with_request_timeout_ms(timeout_ms),
            ));
        }

        if model.supports_tools {
            return perplexity_tool_loop_agent(provider, model, options);
        }

        let name = agent_name(options, &format!("perplexity:{}", model.slug));
        let mut agent = PerplexityChatAgent::new(
            perplexity_client(provider, model, options)?,
            model.slug.clone(),
            name,
        )
        .with_search_options(perplexity_search_options(model, options));
        // The caller's instructions (a task's role prompt, the research
        // prompt) reach a model without tools as they reach one with them.
        if let Some(prompt) = &options.system_prompt {
            agent = agent.with_system_prompt(prompt.clone());
        }
        Ok(Box::new(agent))
    }

    fn supports_local_tool_runtime(&self) -> bool {
        true
    }

    fn turn_cap_enforcement(&self, _provider: &ProviderConfig) -> TurnCapEnforcement {
        TurnCapEnforcement::ToolLoop
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roko_core::config::schema::ProviderConfig;

    fn base_model() -> ModelProfile {
        ModelProfile {
            provider: "perplexity".to_string(),
            slug: "sonar".to_string(),
            context_window: 127_072,
            compact_at_tokens: None,
            max_output: Some(8_192),
            supports_tools: false,
            supports_thinking: false,
            supports_vision: false,
            supports_web_search: true,
            supports_mcp_tools: false,
            supports_partial: false,
            supports_grounding: false,
            supports_code_execution: false,
            supports_caching: false,
            provider_routing: None,
            tool_format: "openai_json".to_string(),
            cost_input_per_m: None,
            cost_output_per_m: None,
            cost_input_per_m_high: None,
            cost_output_per_m_high: None,
            cost_cache_read_per_m: None,
            cost_cache_write_per_m: None,
            thinking_level: None,
            max_tools: None,
            max_tool_iterations: None,
            tokenizer_ratio: None,
            supports_search: true,
            supports_citations: true,
            supports_async: false,
            is_embedding_model: false,
            search_context_size: Some("medium".to_string()),
            cost_per_request: None,
            use_max_completion_tokens: false,
            tier: None,
            temperature: None,
            seed: None,
            reasoning_effort: None,
            api: None,
        }
    }

    fn perplexity_provider() -> ProviderConfig {
        ProviderConfig {
            kind: ProviderKind::PerplexityApi,
            base_url: None,
            api_key_env: Some("PATH".to_string()), // PATH is always set
            command: None,
            args: None,
            timeout_ms: None,
            ttft_timeout_ms: Some(DEFAULT_TTFT_TIMEOUT_MS),
            connect_timeout_ms: Some(5_000),
            extra_headers: None,
            max_concurrent: None,
            limits: None,
            require_confirmation: false,
            stream_usage: None,
            billing: None,
        }
    }

    fn named_options(name: &str) -> AgentOptions {
        AgentOptions {
            name: name.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn perplexity_adapter_kind() {
        assert_eq!(PerplexityAdapter.kind(), ProviderKind::PerplexityApi);
    }

    #[test]
    fn perplexity_adapter_creates_chat_agent_with_options_name() {
        let model = base_model();
        let agent = PerplexityAdapter
            .create_agent(&perplexity_provider(), &model, &named_options("my-agent"))
            .expect("create chat agent");
        assert_eq!(agent.name(), "my-agent");
    }

    #[test]
    fn perplexity_adapter_creates_chat_agent_default_name() {
        let model = base_model();
        let agent = PerplexityAdapter
            .create_agent(&perplexity_provider(), &model, &named_options(""))
            .expect("create chat agent");
        assert_eq!(agent.name(), "perplexity:sonar");
    }

    #[test]
    fn perplexity_adapter_routes_embedding_model_to_embed_agent() {
        let model = ModelProfile {
            is_embedding_model: true,
            slug: "sonar-embeddings".to_string(),
            ..base_model()
        };
        let agent = PerplexityAdapter
            .create_agent(&perplexity_provider(), &model, &named_options(""))
            .expect("create embed agent");
        assert_eq!(agent.name(), "perplexity-embed:sonar-embeddings");
    }

    #[test]
    fn perplexity_adapter_routes_async_model_to_deep_research_agent() {
        let model = ModelProfile {
            supports_async: true,
            slug: "sonar-deep-research".to_string(),
            ..base_model()
        };
        let agent = PerplexityAdapter
            .create_agent(&perplexity_provider(), &model, &named_options(""))
            .expect("create deep research agent");
        assert_eq!(agent.name(), "perplexity-deep:sonar-deep-research");
    }

    #[test]
    fn perplexity_adapter_routes_tool_capable_model_to_tool_loop_agent() {
        let model = ModelProfile {
            supports_tools: true,
            slug: "sonar-tools".to_string(),
            ..base_model()
        };
        let agent = PerplexityAdapter
            .create_agent(&perplexity_provider(), &model, &named_options(""))
            .expect("create tool-loop agent");
        assert_eq!(agent.name(), "perplexity-tool-loop:sonar-tools");
    }

    #[test]
    fn perplexity_search_options_merge_model_defaults_and_agent_overrides() {
        let model = base_model();
        let options = AgentOptions::default().with_perplexity_search_options(SearchOptions {
            search_domain_filter: Some(vec!["arxiv.org".to_string()]),
            search_recency_filter: Some("week".to_string()),
            search_context_size: Some("high".to_string()),
            search_mode: Some("academic".to_string()),
            return_images: Some(true),
            ..Default::default()
        });

        let merged = perplexity_search_options(&model, &options);
        assert_eq!(merged.search_context_size, Some("high".to_string()));
        assert_eq!(
            merged.search_domain_filter,
            Some(vec!["arxiv.org".to_string()])
        );
        assert_eq!(merged.search_recency_filter, Some("week".to_string()));
        assert_eq!(merged.search_mode, Some("academic".to_string()));
        assert_eq!(merged.return_images, Some(true));
    }

    #[test]
    fn perplexity_search_options_use_model_default_when_not_overridden() {
        let model = base_model();
        let options = AgentOptions::default().with_perplexity_search_options(SearchOptions {
            search_domain_filter: Some(vec!["arxiv.org".to_string()]),
            ..Default::default()
        });

        let merged = perplexity_search_options(&model, &options);
        assert_eq!(merged.search_context_size, Some("medium".to_string()));
        assert_eq!(
            merged.search_domain_filter,
            Some(vec!["arxiv.org".to_string()])
        );
        assert_eq!(merged.search_recency_filter, None);
        assert_eq!(merged.search_mode, None);
    }

    #[test]
    fn perplexity_adapter_embedding_takes_priority_over_async() {
        // A model that is both embedding AND async → embed agent wins
        let model = ModelProfile {
            is_embedding_model: true,
            supports_async: true,
            slug: "sonar-embed-async".to_string(),
            ..base_model()
        };
        let agent = PerplexityAdapter
            .create_agent(&perplexity_provider(), &model, &named_options(""))
            .expect("create agent");
        assert_eq!(agent.name(), "perplexity-embed:sonar-embed-async");
    }

    #[test]
    fn perplexity_adapter_missing_api_key_returns_error() {
        let model = base_model();
        let provider = ProviderConfig {
            api_key_env: Some("PERPLEXITY_TEST_KEY_NONEXISTENT_ZZZZ".to_string()),
            ..perplexity_provider()
        };
        let result = PerplexityAdapter.create_agent(&provider, &model, &named_options(""));
        assert!(matches!(result, Err(AgentCreationError::MissingApiKey(_))));
    }

    /// Every Sonar model searches the web on Perplexity's side, the deep
    /// research one too, so the adapter itself refuses a contract that keeps
    /// its role off the network, for a caller that builds through it
    /// directly, and builds the researcher's. An embedding call searches
    /// nothing and takes any contract (gap-1149ce).
    #[test]
    fn perplexity_refuses_a_role_kept_off_the_network() {
        use crate::provider::ContractRestriction;
        use crate::safety::contract::AgentContract;

        let options = |role: &str| AgentOptions {
            agent_contract: Some(AgentContract::load_for_role(role).expect("bundled contract")),
            ..AgentOptions::default()
        };
        let chat = base_model();
        let tools = ModelProfile {
            supports_tools: true,
            slug: "sonar-pro".to_string(),
            ..base_model()
        };
        let deep = ModelProfile {
            supports_async: true,
            slug: "sonar-deep-research".to_string(),
            ..base_model()
        };
        for model in [&chat, &tools, &deep] {
            let refused = PerplexityAdapter.create_agent(
                &perplexity_provider(),
                model,
                &options("implementer"),
            );
            assert!(
                matches!(
                    &refused,
                    Err(AgentCreationError::ContractUnenforceable {
                        provider: ProviderKind::PerplexityApi,
                        restriction: ContractRestriction::NoNetwork,
                        ..
                    })
                ),
                "{}: {:?}",
                model.slug,
                refused.err()
            );
            let built = PerplexityAdapter.create_agent(
                &perplexity_provider(),
                model,
                &options("researcher"),
            );
            assert!(built.is_ok(), "{}: {:?}", model.slug, built.err());
        }
        let embedding = ModelProfile {
            is_embedding_model: true,
            slug: "sonar-embeddings".to_string(),
            ..base_model()
        };
        let built = PerplexityAdapter.create_agent(
            &perplexity_provider(),
            &embedding,
            &options("implementer"),
        );
        assert!(built.is_ok(), "{:?}", built.err());
    }

    #[test]
    fn perplexity_adapter_missing_api_key_env_returns_error() {
        let model = base_model();
        let provider = ProviderConfig {
            api_key_env: None,
            ..perplexity_provider()
        };
        let result = PerplexityAdapter.create_agent(&provider, &model, &named_options(""));
        let Err(AgentCreationError::MissingApiKey(env_name)) = result else {
            panic!("expected MissingApiKey error");
        };
        assert_eq!(env_name, "PERPLEXITY_API_KEY");
    }
}
