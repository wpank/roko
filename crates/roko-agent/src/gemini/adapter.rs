//! Gemini provider adapter.
//!
//! This task wires Gemini into the provider abstraction and selects the
//! appropriate concrete agent shape based on model capabilities.

use super::embed::GeminiEmbedAgent;
use super::native::{GeminiNativeAgent, grounding_enabled};
use crate::agent::Agent;
use crate::http::ReqwestPoster;
use crate::provider::openai_compat::{max_tokens_for_model, no_tools, tool_registry_for_options};
use crate::provider::{
    AgentCreationError, AgentOptions, ProviderAdapter, TurnCapEnforcement,
    build_provider_tool_dispatcher, tool_loop_max_iterations_for_options, with_tool_call_settings,
};
use crate::tool_loop::backends::create_tool_loop_backend;
use crate::tool_loop::{MultimodalInputFormat, OpenAiCompatBackend, ToolLoop, ToolLoopAgent};
use crate::translate::{GeminiTranslator, OpenAiTranslator, Translator};
use roko_core::agent::ProviderKind;
#[cfg(test)]
use roko_core::config::DEFAULT_TTFT_TIMEOUT_MS;
use roko_core::config::schema::{ModelProfile, ProviderConfig};
use serde_json::Value;
use std::sync::Arc;

const DEFAULT_BASE_URL: &str = "https://generativelanguage.googleapis.com";

fn gemini_tool_loop_base_url(base_url: &str) -> String {
    // Strip the path suffix if already present in base_url (idempotent).
    let trimmed = base_url
        .trim_end_matches('/')
        .trim_end_matches("/v1beta/openai/v1")
        .trim_end_matches("/v1beta/openai")
        .trim_end_matches('/');
    format!("{trimmed}/v1beta/openai/v1")
}

/// The agent of a model on Gemini's OpenAI-compatible surface: roko's tool
/// loop over the OpenAI-compatible client at `{base}/v1beta/openai/v1`. A
/// model without tools gets the loop with nothing to call, one model call per
/// run, as on every OpenAI-compatible provider (gap-38e879).
fn gemini_tool_loop_agent(
    api_key: String,
    provider: &ProviderConfig,
    model: &ModelProfile,
    options: &AgentOptions,
) -> Result<Box<dyn Agent>, AgentCreationError> {
    let (registry, tools, resolver) = if model.supports_tools {
        tool_registry_for_options(model, options)?
    } else {
        no_tools()
    };
    let translator: Arc<dyn Translator> = Arc::new(OpenAiTranslator);
    let dispatcher =
        build_provider_tool_dispatcher(registry, resolver, options, model, translator.format());
    let timeout_ms = options.effective_timeout_ms(None);
    let mut extra_body_params = serde_json::Map::new();
    if let Some(cached_content) = options.cached_content.as_deref() {
        extra_body_params.insert(
            "cached_content".to_string(),
            Value::String(cached_content.to_string()),
        );
    }

    let backend = OpenAiCompatBackend::new(api_key, model.slug.clone())
        .with_provider_id(model.provider.clone())
        .with_supports_vision(model.supports_vision)
        .with_base_url(gemini_tool_loop_base_url(
            provider.base_url.as_deref().unwrap_or(DEFAULT_BASE_URL),
        ))
        .with_timeout_ms(timeout_ms)
        .with_max_tokens(max_tokens_for_model(model))
        .with_extra_headers(provider.extra_headers.clone().unwrap_or_default())
        .with_extra_body_params(extra_body_params)
        .with_stream_usage(provider.stream_usage.unwrap_or(true))
        .with_poster(Box::new(ReqwestPoster::new()))
        .with_live_output(options.live_output.clone())
        .with_provider_semaphores(options.provider_semaphores.clone());

    let mut tool_loop = ToolLoop::new(translator, dispatcher, Arc::new(backend))
        .with_context_token_limit(usize::try_from(model.context_window).unwrap_or(usize::MAX))
        .with_model_profile(model.clone())
        // A streamed call waits its provider's `timeout_ms` for a response,
        // not the attempt's timeout (bug-5e597a).
        .with_request_timeout_ms(provider.timeout_ms)
        .with_optional_data_llm(options.data_llm.clone())
        .with_optional_turn_budget(options.turn_budget.clone());
    tool_loop = if model.supports_tools {
        tool_loop
            .with_max_iterations(tool_loop_max_iterations_for_options(model, options))
            .with_optional_hand_off_check(options.hand_off_check.clone())
    } else {
        tool_loop.with_max_iterations(1)
    };

    let name = if options.name.is_empty() {
        format!("gemini-compat:{}", model.slug)
    } else {
        options.name.clone()
    };

    let mut agent = ToolLoopAgent::new(tool_loop)
        .with_tools(tools)
        .with_name(name)
        .with_env_passthrough(options.env_passthrough.clone())
        .with_input_messages(options.input_messages.clone())
        .with_multimodal_input_format(MultimodalInputFormat::OpenAi);
    if let Some(prompt) = &options.system_prompt {
        agent = agent.with_system_prompt(prompt.clone());
    }
    if let Some(ref dir) = options.working_dir {
        agent = agent.with_worktree_path(dir.clone());
    }
    if let Some(root) = options.effective_immune_root() {
        agent = agent.with_immune_root(root);
    }
    if let Some(ref token) = options.cancel_token {
        agent = agent.with_cancel_token(Arc::clone(token));
    }
    agent = with_tool_call_settings(agent, options);
    if let Some(max_turns) = options.max_turns {
        agent = agent.with_turn_cap(max_turns);
    }

    Ok(Box::new(agent))
}

fn gemini_native_tool_loop_agent(
    provider: &ProviderConfig,
    model: &ModelProfile,
    options: &AgentOptions,
) -> Result<Box<dyn Agent>, AgentCreationError> {
    let (registry, tools, resolver) = tool_registry_for_options(model, options)?;
    let translator: Arc<dyn Translator> = Arc::new(GeminiTranslator);
    let dispatcher =
        build_provider_tool_dispatcher(registry, resolver, options, model, translator.format());
    let backend =
        create_tool_loop_backend(provider, model, options, Arc::new(ReqwestPoster::new()))?;

    let tool_loop = ToolLoop::new(translator, dispatcher, backend)
        .with_max_iterations(tool_loop_max_iterations_for_options(model, options))
        .with_context_token_limit(usize::try_from(model.context_window).unwrap_or(usize::MAX))
        .with_model_profile(model.clone())
        // A streamed call waits its provider's `timeout_ms` for a response,
        // not the attempt's timeout (bug-5e597a).
        .with_request_timeout_ms(provider.timeout_ms)
        .with_optional_data_llm(options.data_llm.clone())
        .with_optional_turn_budget(options.turn_budget.clone())
        .with_optional_hand_off_check(options.hand_off_check.clone());

    let name = if options.name.is_empty() {
        format!("gemini-native:{}", model.slug)
    } else {
        options.name.clone()
    };

    let mut agent = ToolLoopAgent::new(tool_loop)
        .with_tools(tools)
        .with_name(name)
        .with_env_passthrough(options.env_passthrough.clone())
        .with_input_messages(options.input_messages.clone())
        .with_multimodal_input_format(MultimodalInputFormat::Gemini);
    if let Some(prompt) = &options.system_prompt {
        agent = agent.with_system_prompt(prompt.clone());
    }
    if let Some(ref dir) = options.working_dir {
        agent = agent.with_worktree_path(dir.clone());
    }
    if let Some(root) = options.effective_immune_root() {
        agent = agent.with_immune_root(root);
    }
    if let Some(ref token) = options.cancel_token {
        agent = agent.with_cancel_token(Arc::clone(token));
    }
    agent = with_tool_call_settings(agent, options);
    if let Some(max_turns) = options.max_turns {
        agent = agent.with_turn_cap(max_turns);
    }

    Ok(Box::new(agent))
}

/// Provider adapter for Gemini.
pub struct GeminiAdapter;

impl ProviderAdapter for GeminiAdapter {
    fn kind(&self) -> ProviderKind {
        ProviderKind::GeminiApi
    }

    fn create_agent(
        &self,
        provider: &ProviderConfig,
        model: &ModelProfile,
        options: &AgentOptions,
    ) -> Result<Box<dyn Agent>, AgentCreationError> {
        let api_key = provider.resolve_api_key().ok_or_else(|| {
            AgentCreationError::MissingApiKey(
                provider
                    .api_key_env
                    .clone()
                    .unwrap_or_else(|| "GEMINI_API_KEY".into()),
            )
        })?;

        let base_url = provider
            .base_url
            .clone()
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        let options = AgentOptions {
            timeout_ms: options.timeout_ms.or(provider.timeout_ms),
            ..options.clone()
        };

        if model.is_embedding_model {
            let mut agent = GeminiEmbedAgent::new(api_key, base_url, model.slug.clone());
            if let Some(timeout_ms) = options.timeout_ms {
                agent = agent.with_timeout_ms(timeout_ms);
            }
            if !options.name.is_empty() {
                agent = agent.with_name(options.name.clone());
            }
            return Ok(Box::new(agent));
        }

        // Gemini grounding and code execution are surfaced by the native API
        // itself, not the shared tool dispatcher, so a model that uses either
        // runs on the native agent. A run whose role may not reach the
        // network gets no grounding (`grounding_enabled`), so a grounding
        // model runs for it as any Gemini model does, on roko's tool loop.
        let needs_native = grounding_enabled(model, &options) || model.supports_code_execution;

        if needs_native {
            let safety = options.safety_layer_for("gemini-native");
            Ok(Box::new(GeminiNativeAgent::new(
                api_key,
                base_url,
                model.clone(),
                &options,
                safety,
            )))
        } else if model.supports_tools && model.tool_format == "gemini_native" {
            gemini_native_tool_loop_agent(provider, model, &options)
        } else {
            gemini_tool_loop_agent(api_key, provider, model, &options)
        }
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

    fn gemini_provider() -> ProviderConfig {
        ProviderConfig {
            kind: ProviderKind::GeminiApi,
            base_url: Some("https://generativelanguage.googleapis.com".to_string()),
            api_key_env: Some("PATH".to_string()),
            command: None,
            args: None,
            timeout_ms: Some(90_000),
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

    fn base_model() -> ModelProfile {
        ModelProfile {
            provider: "gemini".to_string(),
            slug: "gemini-2.5-flash-lite".to_string(),
            context_window: 1_048_576,
            compact_at_tokens: None,
            max_output: Some(65_536),
            supports_tools: true,
            supports_thinking: false,
            supports_vision: false,
            supports_web_search: false,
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
            supports_search: false,
            supports_citations: false,
            supports_async: false,
            is_embedding_model: false,
            search_context_size: None,
            cost_per_request: None,
            use_max_completion_tokens: false,
            tier: None,
            temperature: None,
            seed: None,
            reasoning_effort: None,
            api: None,
        }
    }

    fn named_options(name: &str) -> AgentOptions {
        AgentOptions {
            name: name.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn gemini_adapter_kind() {
        assert_eq!(GeminiAdapter.kind(), ProviderKind::GeminiApi);
    }

    #[test]
    fn gemini_adapter_routes_simple_models_to_compat_agent() {
        let agent = GeminiAdapter
            .create_agent(&gemini_provider(), &base_model(), &named_options(""))
            .expect("create compat agent");
        assert_eq!(agent.name(), "gemini-compat:gemini-2.5-flash-lite");
    }

    #[test]
    fn gemini_adapter_routes_grounding_models_to_native_agent() {
        let model = ModelProfile {
            supports_grounding: true,
            slug: "gemini-3-flash-preview".to_string(),
            ..base_model()
        };
        let agent = GeminiAdapter
            .create_agent(&gemini_provider(), &model, &named_options(""))
            .expect("create native agent");
        assert_eq!(agent.name(), "gemini-native:gemini-3-flash-preview");
    }

    /// A grounding model runs on the native agent for its grounding alone,
    /// so a run whose contract keeps its role off the network, which gets
    /// none, runs it as any Gemini model: on roko's tool loop, its tools held
    /// to the contract. The researcher's keeps the native agent and its
    /// grounding (gap-1149ce).
    #[test]
    fn a_grounding_model_runs_natively_only_for_a_role_that_may_reach_the_network() {
        use crate::safety::contract::AgentContract;

        let model = ModelProfile {
            supports_grounding: true,
            slug: "gemini-3-flash-preview".to_string(),
            ..base_model()
        };
        let options = |role: &str| AgentOptions {
            agent_contract: Some(AgentContract::load_for_role(role).expect("bundled contract")),
            ..AgentOptions::default()
        };
        for role in ["implementer", "strategist", "auto-fixer"] {
            let agent = GeminiAdapter
                .create_agent(&gemini_provider(), &model, &options(role))
                .expect("create agent");
            assert_eq!(
                agent.name(),
                "gemini-compat:gemini-3-flash-preview",
                "{role}"
            );
        }
        let agent = GeminiAdapter
            .create_agent(&gemini_provider(), &model, &options("researcher"))
            .expect("create agent");
        assert_eq!(agent.name(), "gemini-native:gemini-3-flash-preview");
    }

    #[test]
    fn gemini_adapter_routes_code_execution_models_to_native_agent() {
        let model = ModelProfile {
            supports_code_execution: true,
            slug: "gemini-2.5-pro".to_string(),
            ..base_model()
        };
        let agent = GeminiAdapter
            .create_agent(&gemini_provider(), &model, &named_options(""))
            .expect("create native agent");
        assert_eq!(agent.name(), "gemini-native:gemini-2.5-pro");
    }

    #[test]
    fn gemini_adapter_routes_dynamic_thinking_models_to_native_agent() {
        let model = ModelProfile {
            slug: "gemini-3.1-pro-preview".to_string(),
            thinking_level: Some("dynamic".to_string()),
            tool_format: "gemini_native".to_string(),
            ..base_model()
        };
        let agent = GeminiAdapter
            .create_agent(&gemini_provider(), &model, &named_options(""))
            .expect("create native tool-loop agent");
        assert_eq!(agent.name(), "gemini-native:gemini-3.1-pro-preview");
    }

    #[test]
    fn gemini_adapter_routes_embedding_models_to_embed_agent() {
        let model = ModelProfile {
            is_embedding_model: true,
            slug: "gemini-embedding-2-preview".to_string(),
            ..base_model()
        };
        let agent = GeminiAdapter
            .create_agent(&gemini_provider(), &model, &named_options(""))
            .expect("create embed agent");
        assert_eq!(agent.name(), "gemini-embed:gemini-embedding-2-preview");
    }

    #[test]
    fn gemini_adapter_uses_custom_name_override() {
        let agent = GeminiAdapter
            .create_agent(
                &gemini_provider(),
                &base_model(),
                &named_options("gemini-custom"),
            )
            .expect("create named agent");
        assert_eq!(agent.name(), "gemini-custom");
    }

    #[test]
    fn gemini_adapter_missing_api_key_uses_default_env_name() {
        let provider = ProviderConfig {
            api_key_env: None,
            ..gemini_provider()
        };

        let Err(AgentCreationError::MissingApiKey(env_name)) =
            GeminiAdapter.create_agent(&provider, &base_model(), &named_options(""))
        else {
            panic!("expected MissingApiKey");
        };

        assert_eq!(env_name, "GEMINI_API_KEY");
    }

    #[test]
    fn gemini_tool_loop_base_url_idempotent_with_suffix() {
        let with_suffix = "https://generativelanguage.googleapis.com/v1beta/openai";
        let bare = "https://generativelanguage.googleapis.com";
        assert_eq!(
            gemini_tool_loop_base_url(with_suffix),
            gemini_tool_loop_base_url(bare)
        );
        assert_eq!(
            gemini_tool_loop_base_url(with_suffix),
            "https://generativelanguage.googleapis.com/v1beta/openai/v1"
        );
    }

    #[test]
    fn gemini_tool_loop_base_url_idempotent_with_trailing_slash() {
        let with_slash = "https://generativelanguage.googleapis.com/v1beta/openai/";
        let bare = "https://generativelanguage.googleapis.com";
        assert_eq!(
            gemini_tool_loop_base_url(with_slash),
            gemini_tool_loop_base_url(bare)
        );
    }

    #[test]
    fn gemini_tool_loop_base_url_idempotent_with_v1_suffix() {
        let with_v1 = "https://generativelanguage.googleapis.com/v1beta/openai/v1";
        let bare = "https://generativelanguage.googleapis.com";
        assert_eq!(
            gemini_tool_loop_base_url(with_v1),
            gemini_tool_loop_base_url(bare)
        );
    }

    /// Serve one chat completions answer at a local address and capture the
    /// raw request it answered.
    fn serve_one_answer(answer: serde_json::Value) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("server addr");
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept request");
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .expect("set read timeout");
            let mut request = Vec::new();
            loop {
                let mut chunk = [0_u8; 4096];
                let n = stream.read(&mut chunk).expect("read request");
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&request);
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length = head
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if body.len() >= length {
                        break;
                    }
                }
            }
            let body = answer.to_string();
            let wire = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(wire.as_bytes()).expect("write response");
            String::from_utf8_lossy(&request).into_owned()
        });
        (format!("http://{addr}"), handle)
    }

    /// One run of a Gemini model without tools against a local server: the
    /// agent's result and the raw request.
    async fn no_tools_gemini_run(options: &AgentOptions) -> (crate::agent::AgentResult, String) {
        let (base_url, server) = serve_one_answer(serde_json::json!({
            "choices": [{"message": {"content": "compat ok"}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 12, "completion_tokens": 4}
        }));
        let provider = ProviderConfig {
            base_url: Some(base_url),
            timeout_ms: Some(5_000),
            ..gemini_provider()
        };
        let model = ModelProfile {
            supports_tools: false,
            ..base_model()
        };
        let agent = GeminiAdapter
            .create_agent(&provider, &model, options)
            .expect("create agent");
        let input = roko_core::Signal::builder(roko_core::Kind::Prompt)
            .body(roko_core::Body::text("Say hi"))
            .build();
        let result = agent.run(&input, &roko_core::Context::now()).await;
        (result, server.join().expect("server thread"))
    }

    /// A Gemini model without tools makes one call on the OpenAI-compatible
    /// surface, through the same client and URL rule as a model with tools
    /// (gap-38e879).
    #[tokio::test]
    async fn a_gemini_model_without_tools_calls_the_openai_compatible_surface() {
        let (result, request) = no_tools_gemini_run(&AgentOptions::default()).await;

        assert!(
            result.success,
            "{}",
            result.output.body.as_text().unwrap_or("")
        );
        assert_eq!(result.output.body.as_text().ok(), Some("compat ok"));
        assert!(
            request.starts_with("POST /v1beta/openai/v1/chat/completions HTTP/1.1"),
            "{request}"
        );
        assert!(request.contains("\"model\":\"gemini-2.5-flash-lite\""));
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer "),
            "{request}"
        );
    }

    /// A cached-content handle rides in the body of a model without tools.
    #[tokio::test]
    async fn a_gemini_model_without_tools_sends_its_cached_content() {
        let options = AgentOptions {
            cached_content: Some("cachedContents/cache-123".to_string()),
            ..AgentOptions::default()
        };
        let (result, request) = no_tools_gemini_run(&options).await;

        assert!(result.success);
        assert!(request.contains("\"cached_content\":\"cachedContents/cache-123\""));
    }
}
