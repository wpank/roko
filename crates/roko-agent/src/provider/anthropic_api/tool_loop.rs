// STATUS: GATED — Anthropic Messages API tool loop backend.
// Reachable via kind = "anthropic_api" in roko.toml but no default model
// profile uses this kind. To activate: add [providers.anthropic-api] with
// kind = "anthropic_api" and ANTHROPIC_API_KEY. See parent module docs.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::OwnedSemaphorePermit;

use crate::agent::Agent;
use crate::claude_agent::{AnthropicTool, DEFAULT_ANTHROPIC_VERSION, DEFAULT_BASE_URL};
use crate::http::{HttpPostError, HttpPoster, ReqwestPoster};
use crate::model_call_service::{ProviderOutcomeRecorder, provider_error_kind};
use crate::provider::openai_compat::tool_registry_for_options;
use crate::provider::{
    AgentCreationError, AgentOptions, ProviderError, ProviderSemaphores,
    build_provider_tool_dispatcher, describe_failed_call, error_classify,
    tool_loop_max_iterations_for_options, with_tool_call_settings,
};
use crate::rate_limit::ProviderRateLimiter;
use crate::tool_loop::{
    LlmBackend, LlmError, MultimodalInputFormat, StreamEvent, StreamEventKind, ToolLoop,
    ToolLoopAgent, TurnConfig,
};
use crate::translate::{
    BackendResponse, RenderedResults, RenderedTools, SessionState, Translator, TranslatorError,
};
use roko_core::agent::ProviderKind;
use roko_core::config::schema::{ModelProfile, ProviderConfig};
use roko_core::defaults::{DEFAULT_MAX_OUTPUT_TOKENS, DEFAULT_REQUEST_TIMEOUT_MS};
use roko_core::tool::{ToolCall, ToolDef, ToolFormat, ToolResult};

/// Time-to-first-semantic-event timeout for SSE streaming (30 seconds).
const STREAM_TTFT_TIMEOUT_MS: u64 = 30_000;

/// Maximum idle time between SSE events before the stream is considered
/// stalled (60 seconds).
const STREAM_IDLE_TIMEOUT_MS: u64 = 60_000;

pub(super) fn create_tool_loop_agent(
    api_key: String,
    provider: &ProviderConfig,
    model: &ModelProfile,
    options: &AgentOptions,
) -> Result<Box<dyn Agent>, AgentCreationError> {
    let (registry, tools, resolver) = tool_registry_for_options(model, options)?;
    let translator: Arc<dyn Translator> = Arc::new(AnthropicTranslator);
    let dispatcher =
        build_provider_tool_dispatcher(registry, resolver, options, model, translator.format());
    let backend = create_tool_loop_backend_with_api_key(
        api_key,
        provider,
        model,
        options,
        Box::new(ReqwestPoster::new()),
    )?;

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
        format!("anthropic-tool-loop:{}", model.slug)
    } else {
        options.name.clone()
    };

    let mut agent = ToolLoopAgent::new(tool_loop)
        .with_tools(tools)
        .with_name(name)
        .with_env_passthrough(options.env_passthrough.clone())
        .with_input_messages(options.input_messages.clone())
        .with_multimodal_input_format(MultimodalInputFormat::Anthropic);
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

pub(crate) fn create_tool_loop_backend(
    provider: &ProviderConfig,
    model: &ModelProfile,
    options: &AgentOptions,
    poster: Box<dyn HttpPoster>,
) -> Result<Arc<dyn LlmBackend>, AgentCreationError> {
    let api_key = provider.resolve_api_key().ok_or_else(|| {
        AgentCreationError::MissingApiKey(provider.api_key_env.clone().unwrap_or_default())
    })?;
    create_tool_loop_backend_with_api_key(api_key, provider, model, options, poster)
}

/// Create an Anthropic Messages API backend + translator pair from a raw API key.
///
/// This is the lightweight entry point for callers that have an API key but
/// no `ProviderConfig` / `ModelProfile` (e.g. `roko run`).
pub fn create_anthropic_backend_simple(
    api_key: String,
    model: &str,
    timeout_ms: u64,
) -> (Arc<dyn LlmBackend>, Arc<dyn Translator>) {
    let backend = AnthropicMessagesBackend::new(api_key, model).with_timeout_ms(timeout_ms);
    let translator: Arc<dyn Translator> = Arc::new(AnthropicTranslator);
    (Arc::new(backend), translator)
}

/// Create an Anthropic Messages backend that shares the caller's canonical
/// provider limiter and circuit-breaker outcome recorder.
///
/// The backend applies both dependencies to every HTTP turn in a native tool
/// loop, rather than only once around the outer multi-turn agent invocation.
pub fn create_anthropic_backend_with_runtime(
    api_key: String,
    model: &str,
    provider_id: &str,
    timeout_ms: u64,
    rate_limiter: Arc<ProviderRateLimiter>,
    outcome_recorder: Arc<dyn ProviderOutcomeRecorder>,
) -> (Arc<dyn LlmBackend>, Arc<dyn Translator>) {
    let backend = AnthropicMessagesBackend::new(api_key, model)
        .with_provider_id(provider_id)
        .with_timeout_ms(timeout_ms)
        .with_rate_limiter(rate_limiter)
        .with_outcome_recorder(outcome_recorder);
    let translator: Arc<dyn Translator> = Arc::new(AnthropicTranslator);
    (Arc::new(backend), translator)
}

fn create_tool_loop_backend_with_api_key(
    api_key: String,
    provider: &ProviderConfig,
    model: &ModelProfile,
    options: &AgentOptions,
    poster: Box<dyn HttpPoster>,
) -> Result<Arc<dyn LlmBackend>, AgentCreationError> {
    let timeout_ms = options.effective_timeout_ms(provider.timeout_ms);
    let max_tokens = model
        .max_output
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS);

    let mut backend = AnthropicMessagesBackend::new(api_key, model.slug.clone())
        .with_provider_id(model.provider.clone())
        .with_base_url(super::AnthropicApiAdapter::base_url(provider))
        .with_timeout_ms(timeout_ms)
        .with_max_tokens(max_tokens)
        .with_extra_headers(provider.extra_headers.clone().unwrap_or_default())
        .with_poster(poster);

    // A model that thinks adaptively asks for that at its effort: Claude 4.7
    // and later refuse a manual budget (bug-0e0dd9). Any other thinking
    // model keeps its budget.
    if let Some(effort) = adaptive_thinking(model, options.thinking.as_ref()) {
        backend = backend.with_adaptive_thinking(effort);
    } else if let Some(budget) = thinking_budget(model, options.thinking.as_ref(), max_tokens) {
        backend = backend.with_thinking_budget(budget);
    }
    if let Some(provider_semaphores) = options.provider_semaphores.clone() {
        backend = backend.with_provider_semaphores(provider_semaphores);
    }
    if let Some(rate_limiter) = options.rate_limiter.clone() {
        backend = backend.with_rate_limiter(rate_limiter);
    }
    backend = backend.with_live_output(options.live_output.clone());

    Ok(Arc::new(backend))
}

#[derive(Debug, Default, Clone, Copy)]
struct AnthropicTranslator;

impl Translator for AnthropicTranslator {
    fn format(&self) -> ToolFormat {
        ToolFormat::AnthropicBlocks
    }

    fn render_tools(&self, tools: &[ToolDef]) -> RenderedTools {
        let definitions: Vec<AnthropicTool> = tools
            .iter()
            .map(|tool| {
                AnthropicTool::new(
                    tool.name.clone(),
                    tool.description.clone(),
                    tool.parameters.as_value().clone(),
                )
            })
            .collect();

        RenderedTools::JsonArray(json!(definitions))
    }

    fn parse_calls(&self, response: &BackendResponse) -> Result<Vec<ToolCall>, TranslatorError> {
        let BackendResponse::Json(json) = response else {
            return Err(TranslatorError::Malformed("expected json".into()));
        };

        let Some(blocks) = json.get("content").and_then(Value::as_array) else {
            return Ok(Vec::new());
        };

        let mut calls = Vec::new();
        for block in blocks {
            if block.get("type").and_then(Value::as_str) != Some("tool_use") {
                continue;
            }

            let id = block.get("id").and_then(Value::as_str).unwrap_or_default();
            let name = block
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| TranslatorError::Malformed("missing tool_use.name".into()))?
                .to_string();
            let input = block.get("input").cloned().unwrap_or_else(|| json!({}));

            calls.push(ToolCall::new(id, name, input));
        }

        Ok(calls)
    }

    fn render_results(&self, results: &[(ToolCall, ToolResult)]) -> RenderedResults {
        // The Anthropic Messages API requires all tool results from a single
        // model turn to be sent as one user message with multiple tool_result
        // content blocks. Sending separate messages per result triggers an API
        // validation error when the model issued parallel tool calls.
        let blocks: Vec<Value> = results
            .iter()
            .map(|(call, result)| {
                json!({
                    "type": "tool_result",
                    "tool_use_id": call.id.clone(),
                    "content": tool_result_content(result),
                    "is_error": matches!(result, ToolResult::Err(_)),
                })
            })
            .collect();

        RenderedResults::JsonMessages(json!([{
            "role": "user",
            "content": blocks,
        }]))
    }

    fn render_assistant_message(&self, response: &BackendResponse) -> Option<Value> {
        let BackendResponse::Json(json) = response else {
            return None;
        };

        let content = json.get("content")?.clone();
        Some(json!({
            "role": "assistant",
            "content": content,
        }))
    }
}

fn tool_result_content(result: &ToolResult) -> Value {
    match result {
        ToolResult::Ok {
            content,
            is_structured,
            ..
        } => {
            let blocks: Vec<Value> = content
                .iter()
                .map(|block| match block {
                    roko_core::tool::ToolResultContent::Text { text } => {
                        if *is_structured {
                            serde_json::from_str(text)
                                .unwrap_or_else(|_| Value::String(text.clone()))
                        } else {
                            Value::String(text.clone())
                        }
                    }
                    roko_core::tool::ToolResultContent::Image { media_type, data } => {
                        json!({
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": media_type,
                                "data": data,
                            }
                        })
                    }
                })
                .collect();
            if blocks.len() == 1 {
                blocks
                    .into_iter()
                    .next()
                    .expect("len checked to be exactly 1 above")
            } else {
                Value::Array(blocks)
            }
        }
        ToolResult::Err(err) => Value::String(err.to_string()),
    }
}

/// Anthropic extended-thinking beta header value.
const THINKING_BETA_HEADER: &str = "extended-thinking-2025-02-19";

struct AnthropicMessagesBackend {
    api_key: String,
    model: String,
    provider_id: String,
    base_url: String,
    timeout_ms: u64,
    max_tokens: u32,
    extra_headers: Vec<(String, String)>,
    /// The run's `max_concurrent` permits per provider: each call holds one
    /// of its provider's from before it is sent until its answer, or until
    /// the end of its stream. `None` leaves the calls uncapped.
    provider_semaphores: Option<Arc<ProviderSemaphores>>,
    /// The run's limiter of the provider's requests and tokens a minute:
    /// each call waits for one of its `rpm` and counts the tokens it
    /// reports, answered whole or streamed, toward its `tpm`. `None` leaves
    /// the provider unlimited.
    rate_limiter: Option<Arc<ProviderRateLimiter>>,
    /// Where a call that waits for one of the provider's `max_concurrent`
    /// permits or a slot of its requests a minute says it is queued
    /// (gap-954742, gap-49a306).
    live_output: Option<crate::live_output::LiveOutput>,
    outcome_recorder: Option<Arc<dyn ProviderOutcomeRecorder>>,
    poster: Box<dyn HttpPoster>,
    /// When `Some`, the backend includes the `thinking` block in requests
    /// and sends the `anthropic-beta: extended-thinking-*` header.
    thinking_budget: Option<u32>,
    /// When `Some`, the effort at which requests ask for adaptive thinking
    /// (`thinking.type: "adaptive"` with `output_config.effort`), in place
    /// of a budget (bug-0e0dd9).
    adaptive_thinking: Option<&'static str>,
}

impl AnthropicMessagesBackend {
    fn new(api_key: impl Into<String>, model: impl Into<String>) -> Self {
        let model = model.into();
        Self {
            api_key: api_key.into(),
            provider_id: model.clone(),
            model,
            base_url: DEFAULT_BASE_URL.to_string(),
            timeout_ms: DEFAULT_REQUEST_TIMEOUT_MS,
            max_tokens: DEFAULT_MAX_OUTPUT_TOKENS,
            extra_headers: Vec::new(),
            provider_semaphores: None,
            rate_limiter: None,
            live_output: None,
            outcome_recorder: None,
            poster: Box::new(ReqwestPoster::new()),
            thinking_budget: None,
            adaptive_thinking: None,
        }
    }

    fn with_thinking_budget(mut self, budget: u32) -> Self {
        self.thinking_budget = Some(budget);
        self
    }

    fn with_adaptive_thinking(mut self, effort: &'static str) -> Self {
        self.adaptive_thinking = Some(effort);
        self
    }

    /// Ask for the model's thinking in `body`: adaptive at its effort, else
    /// its manual budget, else none (bug-0e0dd9).
    fn set_thinking(&self, body: &mut Value) {
        if let Some(effort) = self.adaptive_thinking {
            body["thinking"] = json!({ "type": "adaptive" });
            body["output_config"] = json!({ "effort": effort });
        } else if let Some(budget) = self.thinking_budget {
            body["thinking"] = json!({
                "type": "enabled",
                "budget_tokens": budget,
            });
        }
    }

    fn with_provider_id(mut self, provider_id: impl Into<String>) -> Self {
        self.provider_id = provider_id.into();
        self
    }

    fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = timeout_ms;
        self
    }

    fn with_max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = max_tokens;
        self
    }

    fn with_extra_headers(mut self, extra_headers: HashMap<String, String>) -> Self {
        let mut extra_headers: Vec<(String, String)> = extra_headers.into_iter().collect();
        extra_headers.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        self.extra_headers = extra_headers;
        self
    }

    fn with_provider_semaphores(mut self, provider_semaphores: Arc<ProviderSemaphores>) -> Self {
        self.provider_semaphores = Some(provider_semaphores);
        self
    }

    fn with_rate_limiter(mut self, rate_limiter: Arc<ProviderRateLimiter>) -> Self {
        self.rate_limiter = Some(rate_limiter);
        self
    }

    /// Say on `live_output`, as queued, while a call waits for one of its
    /// provider's `max_concurrent` permits or a slot of its requests a
    /// minute, so the stall watchdog and the try's time bound skip the wait
    /// (gap-954742, gap-49a306).
    fn with_live_output(mut self, live_output: Option<crate::live_output::LiveOutput>) -> Self {
        self.live_output = live_output;
        self
    }

    fn with_outcome_recorder(mut self, outcome_recorder: Arc<dyn ProviderOutcomeRecorder>) -> Self {
        self.outcome_recorder = Some(outcome_recorder);
        self
    }

    fn with_poster(mut self, poster: Box<dyn HttpPoster>) -> Self {
        self.poster = poster;
        self
    }

    fn endpoint(&self) -> String {
        format!("{}/v1/messages", self.base_url.trim_end_matches('/'))
    }

    fn headers(&self) -> Vec<(String, String)> {
        let mut headers = vec![
            ("content-type".to_owned(), "application/json".to_owned()),
            ("x-api-key".to_owned(), self.api_key.clone()),
            (
                "anthropic-version".to_owned(),
                DEFAULT_ANTHROPIC_VERSION.to_owned(),
            ),
        ];
        if self.thinking_budget.is_some() {
            headers.push(("anthropic-beta".to_owned(), THINKING_BETA_HEADER.to_owned()));
        }
        headers.extend(self.extra_headers.iter().cloned());
        headers
    }

    /// Build the JSON body with `stream: true` for SSE streaming.
    fn build_streaming_body(
        &self,
        messages: &[Value],
        tools: &RenderedTools,
    ) -> Result<Vec<u8>, LlmError> {
        let RenderedTools::JsonArray(tools) = tools else {
            return Err(LlmError::Backend("expected json tool array".into()));
        };

        let mut system_prompt = Vec::new();
        let mut anthropic_messages = Vec::with_capacity(messages.len());

        for message in messages {
            let Some(role) = message.get("role").and_then(Value::as_str) else {
                anthropic_messages.push(message.clone());
                continue;
            };

            if role == "system" {
                if let Some(content) = message.get("content") {
                    if let Some(text) = content.as_str() {
                        system_prompt.push(text.to_string());
                    } else if let Some(parts) = content.as_array() {
                        system_prompt.extend(parts.iter().filter_map(|part| {
                            (part.get("type").and_then(Value::as_str) == Some("text"))
                                .then(|| part.get("text").and_then(Value::as_str))
                                .flatten()
                                .map(str::to_string)
                        }));
                    }
                }
                continue;
            }

            anthropic_messages.push(message.clone());
        }

        crate::translate::claude::inject_cache_markers(&mut anthropic_messages);

        let mut body = json!({
            "model": self.model,
            "max_tokens": self.max_tokens,
            "messages": anthropic_messages,
            "tools": tools,
            "stream": true,
        });

        self.set_thinking(&mut body);

        if !system_prompt.is_empty() {
            let mut system = Value::String(system_prompt.join("\n"));
            let _ = crate::translate::claude::inject_cache_markers_into_content(&mut system);
            body["system"] = system;
        }

        serde_json::to_vec(&body)
            .map_err(|err| LlmError::Backend(format!("serialize streaming body: {err}")))
    }

    fn build_body(&self, messages: &[Value], tools: &RenderedTools) -> Result<Vec<u8>, LlmError> {
        let RenderedTools::JsonArray(tools) = tools else {
            return Err(LlmError::Backend("expected json tool array".into()));
        };

        let mut system_prompt = Vec::new();
        let mut anthropic_messages = Vec::with_capacity(messages.len());

        for message in messages {
            let Some(role) = message.get("role").and_then(Value::as_str) else {
                anthropic_messages.push(message.clone());
                continue;
            };

            if role == "system" {
                if let Some(content) = message.get("content") {
                    if let Some(text) = content.as_str() {
                        system_prompt.push(text.to_string());
                    } else if let Some(parts) = content.as_array() {
                        system_prompt.extend(parts.iter().filter_map(|part| {
                            (part.get("type").and_then(Value::as_str) == Some("text"))
                                .then(|| part.get("text").and_then(Value::as_str))
                                .flatten()
                                .map(str::to_string)
                        }));
                    }
                }
                continue;
            }

            anthropic_messages.push(message.clone());
        }

        crate::translate::claude::inject_cache_markers(&mut anthropic_messages);

        let mut body = json!({
            "model": self.model,
            "max_tokens": self.max_tokens,
            "messages": anthropic_messages,
            "tools": tools,
        });

        self.set_thinking(&mut body);

        if !system_prompt.is_empty() {
            let mut system = Value::String(system_prompt.join("\n"));
            let _ = crate::translate::claude::inject_cache_markers_into_content(&mut system);
            body["system"] = system;
        }

        serde_json::to_vec(&body).map_err(|err| LlmError::Backend(format!("serialize: {err}")))
    }

    fn normalize_response(raw: Value) -> Value {
        let content = raw.get("content").cloned().unwrap_or_else(|| json!([]));
        let text = content_as_text(&content);
        let usage = raw
            .get("usage")
            .map(normalize_usage)
            .unwrap_or_else(|| json!({}));

        json!({
            "id": raw.get("id").cloned().unwrap_or(Value::Null),
            "model": raw.get("model").cloned().unwrap_or(Value::Null),
            "stop_reason": raw.get("stop_reason").cloned().unwrap_or(Value::Null),
            "content": content,
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": text,
                }
            }],
            "usage": usage,
        })
    }

    /// The turn error a failed call becomes, whether it was answered or
    /// streamed: an error answer is what its status and words say
    /// ([`error_classify::classify_http_failure`], the rule the
    /// OpenAI-compatible backend applies too): a 429 or 529 whose words say
    /// the credit is spent is a billing refusal, a 400 that says the prompt is
    /// too long a context overflow, a 5xx a server error. A call that got no
    /// answer keeps [`describe_failed_call`]'s words, which say what to check.
    fn classify_failure(&self, error: &HttpPostError) -> LlmError {
        let retry_after_ms = error.retry_after_secs.map(|secs| secs * 1000);
        match error.status.and_then(|status| {
            error_classify::classify_http_failure(
                &self.provider_id,
                status,
                &error.message,
                retry_after_ms,
            )
        }) {
            Some(classified) => LlmError::Provider(classified),
            None => LlmError::Network(describe_failed_call(
                ProviderKind::AnthropicApi,
                &self.provider_id,
                Some(&self.base_url),
                error,
            )),
        }
    }

    /// One of the provider's `max_concurrent` permits, when the run caps its
    /// calls at once ([`Self::with_provider_semaphores`]). A call that has to
    /// wait for one says so on the live output as queued, on every look, as
    /// the OpenAI-compatible backend's permit wait does (gap-110202), so the
    /// stall watchdog and the try's time bound skip the wait (gap-954742).
    async fn concurrency_permit(&self) -> Option<OwnedSemaphorePermit> {
        let semaphores = self.provider_semaphores.as_ref()?;
        crate::live_output::wait_said_queued(
            self.live_output.as_ref(),
            &self.provider_id,
            "one of its provider's max_concurrent permits",
            semaphores.acquire(&self.provider_id),
        )
        .await
        .ok()
    }

    /// Wait for one of the requests a minute the run's limiter allows the
    /// provider, said on the live output as queued while it waits, as the
    /// OpenAI-compatible backend's slot wait is (gap-49a306). A provider
    /// whose circuit is open fails the call as rate-limited at once, without
    /// a slot ([`ProviderRateLimiter::try_acquire`]). Without a limiter the
    /// call does not wait.
    async fn requests_a_minute_slot(&self) -> Result<(), LlmError> {
        let Some(limiter) = &self.rate_limiter else {
            return Ok(());
        };
        crate::live_output::wait_said_queued(
            self.live_output.as_ref(),
            &self.provider_id,
            "a slot of its provider's requests a minute",
            limiter.try_acquire(&self.provider_id),
        )
        .await
        .map(|_| ())
        .map_err(|_| {
            LlmError::Provider(ProviderError::RateLimit {
                retry_after_ms: None,
            })
        })
    }

    fn record_failure(&self, error: &LlmError) {
        let Some(recorder) = &self.outcome_recorder else {
            return;
        };
        let kind = match error {
            LlmError::Provider(ProviderError::RateLimit { .. }) => "rate_limit",
            LlmError::Provider(ProviderError::AuthFailure) => "auth_failure",
            LlmError::Provider(ProviderError::InsufficientCredits) => "insufficient_credits",
            LlmError::Provider(ProviderError::ProviderExhausted { .. }) => "provider_exhausted",
            LlmError::Provider(ProviderError::Timeout) | LlmError::Timeout(_) => "timeout",
            LlmError::Provider(ProviderError::ServerError(_)) => "server_error",
            LlmError::Provider(ProviderError::ContentPolicy) => "content_policy",
            LlmError::Provider(ProviderError::ContextOverflow) => "context_overflow",
            LlmError::Provider(ProviderError::ModelNotFound) => "model_not_found",
            LlmError::Provider(ProviderError::RequestRefused {
                status, message, ..
            }) => crate::provider::error_classify::refusal_class(
                *status,
                &message.to_ascii_lowercase(),
            ),
            LlmError::Provider(ProviderError::Other(message))
            | LlmError::Backend(message)
            | LlmError::Network(message) => provider_error_kind(message),
            LlmError::RetriesExhausted => "retries_exhausted",
        };
        recorder.record_provider_failure(&self.provider_id, kind);
    }
}

#[async_trait]
impl LlmBackend for AnthropicMessagesBackend {
    async fn send_turn(
        &self,
        messages: &[Value],
        tools: &RenderedTools,
        _session: &SessionState,
    ) -> Result<BackendResponse, LlmError> {
        let body_bytes = self.build_body(messages, tools)?;
        let _permit = self.concurrency_permit().await;
        self.requests_a_minute_slot().await?;

        let raw = match self
            .poster
            .post_json(
                &self.endpoint(),
                &self.headers(),
                &body_bytes,
                self.timeout_ms,
            )
            .await
        {
            Ok(raw) => raw,
            Err(err) => {
                let mapped = self.classify_failure(&err);
                self.record_failure(&mapped);
                return Err(mapped);
            }
        };

        let json: Value = match serde_json::from_str(&raw) {
            Ok(json) => json,
            Err(err) => {
                let mapped = LlmError::Backend(format!("parse response: {err}"));
                self.record_failure(&mapped);
                return Err(mapped);
            }
        };

        let response = BackendResponse::Json(Self::normalize_response(json));
        if let Some(limiter) = &self.rate_limiter {
            limiter
                .record_usage(&self.provider_id, &response.extract_usage())
                .await;
        }
        if let Some(recorder) = &self.outcome_recorder {
            recorder.record_provider_success(&self.provider_id);
        }
        Ok(response)
    }

    async fn stream_turn(
        &self,
        messages: &[Value],
        tools: &RenderedTools,
        _session: &SessionState,
        config: &TurnConfig,
    ) -> Result<futures::stream::BoxStream<'static, Result<StreamEvent, LlmError>>, LlmError> {
        let body_bytes = self.build_streaming_body(messages, tools)?;
        let permit = self.concurrency_permit().await;
        self.requests_a_minute_slot().await?;

        let mut req = crate::provider::shared_http_client().post(self.endpoint());
        for (key, value) in &self.headers() {
            req = req.header(key.as_str(), value.as_str());
        }

        // The request has no total timeout: `request_timeout` bounds the wait
        // for the response, the TTFT and idle timeouts each silence in its
        // stream, and the stream ends at `MAX_STREAM_DURATION` (bug-91796d).
        let request_timeout = config.request_timeout;
        let request_start = std::time::Instant::now();
        let sent = tokio::time::timeout(request_timeout, req.body(body_bytes).send()).await;
        let response = match sent {
            Ok(Ok(response)) => response,
            Ok(Err(e)) => {
                let mapped = LlmError::Network(format!("request failed: {e}"));
                self.record_failure(&mapped);
                return Err(mapped);
            }
            Err(_) => {
                let mapped = crate::streaming::response_timeout(request_timeout);
                self.record_failure(&mapped);
                return Err(mapped);
            }
        };

        let status = response.status();
        if !status.is_success() {
            let retry_after = crate::http::extract_retry_after_from_response(&response);
            let text = response
                .text()
                .await
                .unwrap_or_else(|e| format!("read error body: {e}"));

            let mapped = self.classify_failure(&HttpPostError::http_with_retry_after(
                status.as_u16(),
                text,
                retry_after,
            ));
            self.record_failure(&mapped);
            return Err(mapped);
        }

        // Spawn a background task that reads SSE chunks from the HTTP
        // response, decodes them through the Anthropic stream parser, and
        // sends canonical StreamEvent values through a channel.
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<StreamEvent, LlmError>>(256);
        let endpoint = self.endpoint();

        let ttft_timeout = Duration::from_millis(
            config
                .ttft_timeout
                .as_millis()
                .min(STREAM_TTFT_TIMEOUT_MS as u128) as u64,
        );
        let idle_timeout = Duration::from_millis(STREAM_IDLE_TIMEOUT_MS);
        let rate_limiter = self.rate_limiter.clone();
        let provider_id = self.provider_id.clone();

        tokio::spawn(async move {
            use super::stream::{AnthropicStreamState, SseLineDecoder, parse_sse_frames};

            // The call is in flight until its stream ends, and holds its
            // provider's permit until then (gap-954742).
            let _permit = permit;
            // The last usage the stream reports is the call's: the input it
            // reported as the message started, and its output at the end.
            let mut usage = None;
            let relayed = async {
                let mut response = response;
                let mut decoder = SseLineDecoder::new();
                let mut state = AnthropicStreamState::new();
                let mut first_chunk = true;
                let mut first_semantic_event = true;

                loop {
                    let chunk_fut = response.chunk();
                    let timeout = if first_chunk {
                        first_chunk = false;
                        ttft_timeout
                    } else {
                        idle_timeout
                    };

                    let next = crate::streaming::chunk_wait(timeout, request_start);
                    let chunk = match tokio::time::timeout(next, chunk_fut).await {
                        Ok(Ok(Some(bytes))) => bytes,
                        Ok(Ok(None)) => {
                            // Stream ended normally.
                            break;
                        }
                        Ok(Err(e)) => {
                            let _ = tx
                                .send(Err(LlmError::Network(format!("read SSE chunk: {e}"))))
                                .await;
                            return;
                        }
                        Err(_)
                            if request_start.elapsed() >= crate::streaming::MAX_STREAM_DURATION =>
                        {
                            let error = crate::streaming::chunk_timeout(timeout, request_start);
                            let _ = tx.send(Err(error)).await;
                            return;
                        }
                        Err(_) => {
                            let kind = if first_semantic_event { "TTFT" } else { "idle" };
                            let _ = tx
                                .send(Err(LlmError::Timeout(format!(
                                    "{kind} timeout on {endpoint}: no data within {}ms",
                                    timeout.as_millis()
                                ))))
                                .await;
                            return;
                        }
                    };

                    if let Err(e) = decoder.push(&chunk) {
                        let _ = tx.send(Err(e)).await;
                        return;
                    }

                    let lines = decoder.drain_lines();
                    let frames = parse_sse_frames(&lines);

                    for (event_type, data) in frames {
                        match state.process_sse_event(&event_type, &data) {
                            Ok(events) => {
                                for event in events {
                                    if first_semantic_event {
                                        let is_semantic = matches!(
                                            event.kind,
                                            StreamEventKind::TextDelta(_)
                                                | StreamEventKind::ReasoningDelta(_)
                                                | StreamEventKind::ToolCallStart { .. }
                                        );
                                        if is_semantic {
                                            first_semantic_event = false;
                                        }
                                    }
                                    if let StreamEventKind::Usage(reported) = &event.kind {
                                        usage = Some(*reported);
                                    }
                                    if tx.send(Ok(event)).await.is_err() {
                                        // Receiver dropped -- cancel the stream promptly.
                                        return;
                                    }
                                }
                            }
                            Err(e) => {
                                let _ = tx.send(Err(e)).await;
                                return;
                            }
                        }
                    }
                }

                // Flush any remaining unterminated data.
                if let Some(remaining) = decoder.flush() {
                    let lines = vec![remaining];
                    let frames = parse_sse_frames(&lines);
                    for (event_type, data) in frames {
                        match state.process_sse_event(&event_type, &data) {
                            Ok(events) => {
                                for event in events {
                                    if let StreamEventKind::Usage(reported) = &event.kind {
                                        usage = Some(*reported);
                                    }
                                    if tx.send(Ok(event)).await.is_err() {
                                        return;
                                    }
                                }
                            }
                            Err(e) => {
                                let _ = tx.send(Err(e)).await;
                                return;
                            }
                        }
                    }
                }

                // If the stream ended without a Done event (truncation),
                // do NOT emit a synthetic Done -- the spec says truncation
                // must never emit Done.
            };
            relayed.await;
            // Its tokens count toward the provider's tokens a minute however
            // the stream ends, as the provider counted the input it reported
            // (gap-49a306). The stream stays open until they have counted, so
            // the limiter's back-off at the provider's `tpm` holds the caller
            // as it holds an answered call's.
            if let (Some(limiter), Some(usage)) = (&rate_limiter, &usage) {
                limiter.record_usage(&provider_id, usage).await;
            }
        });

        // Convert tokio mpsc::Receiver into a futures::Stream. Each event
        // says when the request went, so the loop can time the call's first
        // token (gap-0eb14e).
        let sent_at = Some(request_start);
        let stream = futures::stream::unfold(rx, move |mut rx| async move {
            rx.recv()
                .await
                .map(|item| (item.map(|event| event.with_sent_at(sent_at)), rx))
        });
        Ok(Box::pin(stream))
    }

    fn extract_session(&self, response: &BackendResponse) -> SessionState {
        match response {
            BackendResponse::Json(json) => SessionState {
                session_id: None,
                thread_id: None,
                conversation_id: json.get("id").and_then(Value::as_str).map(str::to_string),
            },
            BackendResponse::StreamJson(_) | BackendResponse::Text(_) => SessionState::default(),
        }
    }

    fn backend_id(&self) -> &'static str {
        "claude_api"
    }

    /// The API stops thinking at the budget the request sets, so roko's
    /// tool loop does not stop such a reply for its reasoning (gap-f3f950).
    fn reasoning_budget(&self) -> Option<u32> {
        self.thinking_budget
    }
}

fn content_as_text(content: &Value) -> String {
    let Some(blocks) = content.as_array() else {
        return content.as_str().unwrap_or_default().to_string();
    };

    let mut text = String::new();
    for block in blocks {
        let Some(block_type) = block.get("type").and_then(Value::as_str) else {
            continue;
        };

        if block_type == "text"
            && let Some(block_text) = block.get("text").and_then(Value::as_str)
        {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(block_text);
        }
    }
    text
}

fn normalize_usage(usage: &Value) -> Value {
    let input_tokens = usage
        .get("input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output_tokens = usage
        .get("output_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cached_tokens = usage
        .get("cache_read_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_creation_tokens = usage
        .get("cache_creation_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    // Anthropic's `input_tokens` leave out cache reads; the OpenAI-shaped
    // `prompt_tokens` include them, and the usage parser takes the cached
    // tokens back out (bug-b72a37).
    let prompt_tokens = input_tokens + cached_tokens;

    json!({
        "prompt_tokens": prompt_tokens,
        "completion_tokens": output_tokens,
        "total_tokens": prompt_tokens + output_tokens,
        "prompt_tokens_details": {
            "cached_tokens": cached_tokens,
        },
        "cache_creation_tokens": cache_creation_tokens,
    })
}

/// The smallest thinking budget the Messages API accepts.
const MIN_THINKING_BUDGET: u32 = 1_024;

/// The thinking budget of a call to `model` with `max_tokens` of output, or
/// `None` for no thinking block. Without a request setting the profile
/// decides, as before; a request can turn thinking off or on, at its own
/// budget or the family default (bug-b9cb83). Either budget, the profile's
/// default included (bug-53088d), is clamped to what the API accepts, at
/// least [`MIN_THINKING_BUDGET`] and below `max_tokens`; when even that does
/// not fit, the call runs without thinking.
fn thinking_budget(
    model: &ModelProfile,
    thinking: Option<&roko_core::foundation::ThinkingConfig>,
    max_tokens: u32,
) -> Option<u32> {
    let requested = match thinking {
        None if !model.supports_thinking => return None,
        None => default_thinking_budget(&model.slug),
        Some(thinking) if thinking.kind == roko_core::foundation::ThinkingMode::Disabled => {
            return None;
        }
        Some(thinking) => thinking
            .budget_tokens
            .unwrap_or_else(|| default_thinking_budget(&model.slug)),
    };
    let ceiling = max_tokens.saturating_sub(1);
    if ceiling < MIN_THINKING_BUDGET {
        tracing::debug!(
            model = %model.slug,
            max_tokens,
            requested,
            "no room for thinking below max_tokens; the call runs without it"
        );
        return None;
    }
    let budget = requested.clamp(MIN_THINKING_BUDGET, ceiling);
    if budget != requested {
        tracing::debug!(
            model = %model.slug,
            max_tokens,
            requested,
            budget,
            "clamped the thinking budget to what the API accepts"
        );
    }
    Some(budget)
}

/// The effort at which `model` asks for adaptive thinking, when its profile
/// says it thinks adaptively ([`ModelProfile::thinks_adaptively`]): its
/// reasoning effort, which is the request's or `[agent] default_effort`
/// unless the profile names one (bug-0e0dd9). `None` for any other model,
/// and when the request turns thinking off; a request for thinking on a
/// profile that does not say it thinks keeps it, as a budget would.
fn adaptive_thinking(
    model: &ModelProfile,
    thinking: Option<&roko_core::foundation::ThinkingConfig>,
) -> Option<&'static str> {
    use roko_core::agent::ReasoningEffort;

    if !model.thinks_adaptively() {
        return None;
    }
    match thinking {
        None if !model.supports_thinking => return None,
        Some(thinking) if thinking.kind == roko_core::foundation::ThinkingMode::Disabled => {
            return None;
        }
        _ => {}
    }
    Some(match model.reasoning_effort.unwrap_or_default() {
        ReasoningEffort::Low => "low",
        ReasoningEffort::High => "high",
        ReasoningEffort::Max => "max",
        // Medium, roko's default level, and any level added later.
        _ => "medium",
    })
}

/// Default thinking budget by model-family substring: the most for Opus, the
/// least for Haiku.
fn default_thinking_budget(model: &str) -> u32 {
    let model = model.to_ascii_lowercase();
    if model.contains("opus") {
        32_768
    } else if model.contains("haiku") {
        4_096
    } else {
        16_384
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::AgentOptions;
    use crate::provider::build_tool_dispatcher;
    use crate::provider::openai_compat::tool_registry_for_options;
    use crate::tool_loop::{LlmBackend, ToolLoop};
    use crate::translate::Translator;
    use roko_core::tool::{ToolCategory, ToolConcurrency, ToolContext, ToolDef, ToolPermission};
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// gap-fd0c0b: the native tool loop's response keeps Anthropic's
    /// `stop_reason` beside its OpenAI-shaped `choices`, and the finish
    /// reason reads it: a reply cut off at `max_tokens` is a length finish,
    /// one that ended its turn is not.
    #[test]
    fn anthropic_native_stop_reason_reaches_extract_finish_reason() {
        let reply = |stop_reason: &str| {
            BackendResponse::Json(AnthropicMessagesBackend::normalize_response(json!({
                "id": "msg_1",
                "model": "claude-sonnet-4-6",
                "stop_reason": stop_reason,
                "content": [{"type": "text", "text": "The answer is"}],
                "usage": {"input_tokens": 10, "output_tokens": 4},
            })))
        };

        let truncated = reply("max_tokens");
        assert_eq!(
            truncated.extract_finish_reason_raw().as_deref(),
            Some("max_tokens")
        );
        assert!(truncated.hit_length_limit());
        let finished = reply("end_turn");
        assert_eq!(
            finished.extract_finish_reason_raw().as_deref(),
            Some("end_turn")
        );
        assert!(!finished.hit_length_limit());
    }

    #[derive(Clone, Debug)]
    struct RecordedRequest {
        headers: Vec<(String, String)>,
        body: Value,
    }

    struct MockPoster {
        responses: Mutex<VecDeque<Result<String, HttpPostError>>>,
        requests: Mutex<Vec<RecordedRequest>>,
    }

    #[derive(Default)]
    struct RecordingOutcomes {
        successes: Mutex<Vec<String>>,
        failures: Mutex<Vec<(String, String)>>,
    }

    impl ProviderOutcomeRecorder for RecordingOutcomes {
        fn record_provider_success(&self, provider_id: &str) {
            self.successes
                .lock()
                .expect("success lock")
                .push(provider_id.to_string());
        }

        fn record_provider_failure(&self, provider_id: &str, error_kind: &str) {
            self.failures
                .lock()
                .expect("failure lock")
                .push((provider_id.to_string(), error_kind.to_string()));
        }
    }

    impl MockPoster {
        fn new(responses: Vec<Result<String, HttpPostError>>) -> Self {
            Self {
                responses: Mutex::new(responses.into_iter().collect()),
                requests: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl HttpPoster for MockPoster {
        async fn post_json(
            &self,
            _url: &str,
            headers: &[(String, String)],
            body: &[u8],
            _timeout_ms: u64,
        ) -> Result<String, HttpPostError> {
            let body: Value = serde_json::from_slice(body).expect("request body must be json");
            self.requests
                .lock()
                .expect("requests lock")
                .push(RecordedRequest {
                    headers: headers.to_vec(),
                    body,
                });
            self.responses
                .lock()
                .expect("responses lock")
                .pop_front()
                .expect("queued response")
        }
    }

    fn tool(name: &str) -> ToolDef {
        ToolDef::new(
            name,
            "test tool",
            ToolCategory::Meta,
            ToolPermission::read_only(),
        )
        .with_concurrency(ToolConcurrency::Parallel)
    }

    #[test]
    fn translator_renders_native_tools_and_results() {
        let tools = [tool("read_file")];
        let RenderedTools::JsonArray(rendered) = AnthropicTranslator.render_tools(&tools) else {
            panic!("expected JsonArray");
        };
        assert_eq!(rendered[0]["name"], "read_file");

        let call = ToolCall::new("call-1", "read_file", json!({"path": "x"}));
        let rendered = AnthropicTranslator.render_results(&[(call, ToolResult::text("ok"))]);
        let RenderedResults::JsonMessages(msgs) = rendered else {
            panic!("expected JsonMessages");
        };
        assert_eq!(msgs[0]["role"], "user");
        assert_eq!(msgs[0]["content"][0]["type"], "tool_result");
        assert_eq!(msgs[0]["content"][0]["tool_use_id"], "call-1");
    }

    #[test]
    fn backend_lifts_structured_system_and_preserves_image_blocks() {
        let backend = AnthropicMessagesBackend::new("test-key", "claude-sonnet-4-6");
        let messages = vec![
            json!({
                "role": "system",
                "content": [{"type": "text", "text": "structured system"}]
            }),
            json!({
                "role": "user",
                "content": [
                    {"type": "text", "text": "before"},
                    {"type": "image", "source": {
                        "type": "base64", "media_type": "image/png", "data": "aGVsbG8="
                    }},
                    {"type": "text", "text": "after"}
                ]
            }),
        ];
        let body = backend
            .build_body(&messages, &RenderedTools::JsonArray(json!([])))
            .expect("build body");
        let request: Value = serde_json::from_slice(&body).expect("request json");

        assert_eq!(request["system"], "structured system");
        assert_eq!(request["messages"].as_array().map(Vec::len), Some(1));
        assert_eq!(request["messages"][0]["content"][0]["text"], "before");
        assert_eq!(
            request["messages"][0]["content"][1]["source"]["data"],
            "aGVsbG8="
        );
        assert_eq!(request["messages"][0]["content"][2]["text"], "after");
    }

    #[tokio::test]
    async fn backend_normalizes_anthropic_responses_for_tool_loop() {
        let poster = MockPoster::new(vec![Ok(json!({
            "id": "msg_1",
            "model": "claude-sonnet-4-6",
            "stop_reason": "tool_use",
            "content": [
                { "type": "text", "text": "working" },
                { "type": "tool_use", "id": "t1", "name": "echo", "input": { "value": 1 } }
            ],
            "usage": {
                "input_tokens": 11,
                "output_tokens": 22,
                "cache_read_input_tokens": 3,
                "cache_creation_input_tokens": 4
            }
        })
        .to_string())]);
        let backend = AnthropicMessagesBackend::new("test-key", "claude-sonnet-4-6")
            .with_base_url("https://example.test")
            .with_poster(Box::new(poster));

        let response = backend
            .send_turn(
                &[json!({"role": "user", "content": "hi"})],
                &RenderedTools::JsonArray(json!([])),
                &SessionState::default(),
            )
            .await
            .expect("send turn");

        let text = response.extract_text();
        assert_eq!(text, "working");
        assert_eq!(response.extract_usage().input_tokens, 11);
        assert_eq!(response.extract_usage().cache_read_tokens, 3);
        let calls = AnthropicTranslator
            .parse_calls(&response)
            .expect("parse calls");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "echo");
    }

    #[tokio::test]
    async fn native_backend_applies_shared_rate_and_outcome_hooks_per_turn() {
        use crate::rate_limit::ProviderLimits;

        let success = json!({
            "id": "msg_ok",
            "model": "claude-sonnet-4-6",
            "stop_reason": "end_turn",
            "content": [{ "type": "text", "text": "ok" }],
            "usage": {
                "input_tokens": 11,
                "output_tokens": 22,
                "cache_read_input_tokens": 0,
                "cache_creation_input_tokens": 0
            }
        })
        .to_string();
        let poster = MockPoster::new(vec![
            Ok(success),
            Err(HttpPostError::http(429, "rate limited")),
        ]);
        let limiter = Arc::new(ProviderRateLimiter::with_provider_limits(
            60_000,
            HashMap::from([(
                "anthropic-primary".to_string(),
                ProviderLimits {
                    rpm: 60_000,
                    tpm: 1_000_000,
                },
            )]),
        ));
        let outcomes = Arc::new(RecordingOutcomes::default());
        let backend = AnthropicMessagesBackend::new("test-key", "claude-sonnet-4-6")
            .with_provider_id("anthropic-primary")
            .with_base_url("https://example.test")
            .with_rate_limiter(Arc::clone(&limiter))
            .with_outcome_recorder(outcomes.clone())
            .with_poster(Box::new(poster));
        let messages = [json!({"role": "user", "content": "hi"})];
        let tools = RenderedTools::JsonArray(json!([]));

        backend
            .send_turn(&messages, &tools, &SessionState::default())
            .await
            .expect("successful turn");
        let error = backend
            .send_turn(&messages, &tools, &SessionState::default())
            .await
            .expect_err("rate-limited turn");

        assert!(matches!(
            error,
            LlmError::Provider(ProviderError::RateLimit { .. })
        ));
        assert_eq!(
            outcomes.successes.lock().expect("success lock").as_slice(),
            ["anthropic-primary"]
        );
        assert_eq!(
            outcomes.failures.lock().expect("failure lock").as_slice(),
            [("anthropic-primary".to_string(), "rate_limit".to_string())]
        );
        let snapshot = limiter
            .snapshot()
            .into_iter()
            .find(|snapshot| snapshot.provider_id == "anthropic-primary")
            .expect("configured provider snapshot");
        assert_eq!(snapshot.rpm_used, 2);
        assert_eq!(snapshot.tpm_used, 33);
    }

    #[tokio::test]
    async fn tool_loop_agent_executes_anthropic_tool_calls() {
        let first_response = json!({
            "id": "msg_1",
            "model": "claude-sonnet-4-6",
            "stop_reason": "tool_use",
            "content": [
                { "type": "tool_use", "id": "t1", "name": "ls", "input": {} }
            ],
            "usage": {
                "input_tokens": 10,
                "output_tokens": 1,
                "cache_read_input_tokens": 0,
                "cache_creation_input_tokens": 0
            }
        })
        .to_string();
        let second_response = json!({
            "id": "msg_2",
            "model": "claude-sonnet-4-6",
            "stop_reason": "end_turn",
            "content": [
                { "type": "text", "text": "anthropic-final" }
            ],
            "usage": {
                "input_tokens": 12,
                "output_tokens": 2,
                "cache_read_input_tokens": 1,
                "cache_creation_input_tokens": 0
            }
        })
        .to_string();
        let poster = MockPoster::new(vec![Ok(first_response), Ok(second_response)]);

        let (registry, tools, resolver) = tool_registry_for_options(
            &ModelProfile {
                provider: "anthropic".to_string(),
                slug: "claude-sonnet-4-6".to_string(),
                context_window: 200_000,
                supports_tools: true,
                tool_format: "anthropic_blocks".to_string(),
                ..Default::default()
            },
            &AgentOptions {
                tools: Some("ls".to_string()),
                ..Default::default()
            },
        )
        .expect("tools");
        let dispatcher = build_tool_dispatcher(registry, resolver);
        let backend = AnthropicMessagesBackend::new("test-key", "claude-sonnet-4-6")
            .with_base_url("https://example.test")
            .with_poster(Box::new(poster));
        let tool_loop = ToolLoop::new(Arc::new(AnthropicTranslator), dispatcher, Arc::new(backend));
        let ctx = ToolContext::testing(".");

        let output = tool_loop.run("system", "please use ls", &tools, &ctx).await;

        assert_eq!(output.final_text, "anthropic-final");
        assert_eq!(output.tool_calls.len(), 1);
        assert_eq!(output.tool_calls[0].name, "ls");
    }

    #[test]
    fn content_as_text_joins_text_blocks_only() {
        let content = json!([
            { "type": "text", "text": "hello" },
            { "type": "tool_use", "id": "x", "name": "echo", "input": {} },
            { "type": "text", "text": "world" }
        ]);
        assert_eq!(content_as_text(&content), "hello\nworld");
    }

    #[tokio::test]
    async fn retry_after_header_429_anthropic_maps_to_provider_rate_limit() {
        let poster = MockPoster::new(vec![Err(HttpPostError::http_with_retry_after(
            429,
            "rate limited",
            Some(30),
        ))]);
        let backend = AnthropicMessagesBackend::new("test-key", "claude-sonnet-4-6")
            .with_base_url("https://example.test")
            .with_poster(Box::new(poster));
        let err = backend
            .send_turn(
                &[json!({"role": "user", "content": "hi"})],
                &RenderedTools::JsonArray(json!([])),
                &SessionState::default(),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                LlmError::Provider(ProviderError::RateLimit {
                    retry_after_ms: Some(30_000)
                })
            ),
            "expected Provider(RateLimit {{ 30_000ms }}), got {err:?}"
        );
    }

    #[tokio::test]
    async fn retry_after_header_absent_anthropic_produces_rate_limit_none() {
        let poster = MockPoster::new(vec![Err(HttpPostError::http(429, "no header"))]);
        let backend = AnthropicMessagesBackend::new("test-key", "claude-sonnet-4-6")
            .with_base_url("https://example.test")
            .with_poster(Box::new(poster));
        let err = backend
            .send_turn(
                &[json!({"role": "user", "content": "hi"})],
                &RenderedTools::JsonArray(json!([])),
                &SessionState::default(),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                LlmError::Provider(ProviderError::RateLimit {
                    retry_after_ms: None
                })
            ),
            "expected Provider(RateLimit {{ None }}), got {err:?}"
        );
    }

    /// A local server that answers one request with `status` and the JSON
    /// `body`.
    fn spawn_status_server(status: u16, body: String) -> String {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("server addr");
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept request");
            stream
                .set_read_timeout(Some(std::time::Duration::from_millis(500)))
                .expect("set read timeout");
            let mut request = Vec::new();
            let mut chunk = [0_u8; 4096];
            while let Ok(n) = stream.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&request);
                if let Some((head, sent)) = text.split_once("\r\n\r\n") {
                    let length = head.lines().find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    });
                    if length.is_none_or(|length| sent.len() >= length) {
                        break;
                    }
                }
            }
            let response = format!(
                "HTTP/1.1 {status} Error\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream
                .write_all(response.as_bytes())
                .expect("write response");
            stream.flush().expect("flush response");
        });
        format!("http://{addr}")
    }

    /// An Anthropic error body of `kind` saying `message`.
    fn anthropic_error(kind: &str, message: &str) -> String {
        json!({"type": "error", "error": {"type": kind, "message": message}}).to_string()
    }

    /// What the Anthropic API's error answers are, whichever call made them:
    /// a 429 whose words say the credit is spent is a billing refusal, not a
    /// rate limit to wait out; a 400 saying the prompt is too long is a
    /// context overflow; a 5xx is a server error; a 401 is an auth failure;
    /// any other 4xx is a refusal in the provider's own words.
    fn anthropic_error_answers() -> Vec<(u16, String, fn(&LlmError) -> bool)> {
        vec![
            (
                429,
                anthropic_error(
                    "rate_limit_error",
                    "Your credit balance is too low to access the Anthropic API. Please go to \
                     Plans & Billing to upgrade or purchase credits.",
                ),
                |error| {
                    matches!(
                        error,
                        LlmError::Provider(ProviderError::ProviderExhausted { message, .. })
                            if message.contains("credit balance is too low")
                    )
                },
            ),
            (
                400,
                anthropic_error(
                    "invalid_request_error",
                    "prompt is too long: 215000 tokens > 200000 maximum",
                ),
                |error| matches!(error, LlmError::Provider(ProviderError::ContextOverflow)),
            ),
            (
                500,
                anthropic_error("api_error", "Internal server error"),
                |error| matches!(error, LlmError::Provider(ProviderError::ServerError(500))),
            ),
            (
                401,
                anthropic_error("authentication_error", "invalid x-api-key"),
                |error| matches!(error, LlmError::Provider(ProviderError::AuthFailure)),
            ),
            (
                404,
                anthropic_error("not_found_error", "model: claude-nonexistent"),
                |error| {
                    matches!(
                        error,
                        LlmError::Provider(ProviderError::RequestRefused { status: 404, message, .. })
                            if message.contains("claude-nonexistent")
                    )
                },
            ),
        ]
    }

    #[tokio::test]
    async fn a_streamed_call_s_error_answer_is_classified_by_its_status_and_words() {
        for (status, body, expected) in anthropic_error_answers() {
            let backend = AnthropicMessagesBackend::new("test-key", "claude-sonnet-4-6")
                .with_base_url(spawn_status_server(status, body.clone()));
            let Err(error) = backend
                .stream_turn(
                    &[json!({"role": "user", "content": "hi"})],
                    &RenderedTools::JsonArray(json!([])),
                    &SessionState::default(),
                    &TurnConfig::default(),
                )
                .await
            else {
                panic!("HTTP {status} must fail the call");
            };
            assert!(expected(&error), "HTTP {status} {body}: got {error:?}");
        }
    }

    #[tokio::test]
    async fn an_answered_call_s_error_answer_is_classified_by_its_status_and_words() {
        for (status, body, expected) in anthropic_error_answers() {
            let poster = MockPoster::new(vec![Err(HttpPostError::http(status, body.clone()))]);
            let backend = AnthropicMessagesBackend::new("test-key", "claude-sonnet-4-6")
                .with_base_url("https://example.test")
                .with_poster(Box::new(poster));
            let error = backend
                .send_turn(
                    &[json!({"role": "user", "content": "hi"})],
                    &RenderedTools::JsonArray(json!([])),
                    &SessionState::default(),
                )
                .await
                .expect_err("an error answer fails the call");
            assert!(expected(&error), "HTTP {status} {body}: got {error:?}");
        }
    }

    // ─── stream_turn integration tests (backlog #192) ─────────────────

    /// Helper: spawn a local TCP server that sends an SSE response.
    ///
    /// The caller provides the raw SSE body (with `event:` and `data:` lines).
    /// The server writes HTTP/1.1 200 with `Content-Type: text/event-stream`.
    fn spawn_sse_server(sse_body: String) -> String {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("server addr");

        thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept request");
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .expect("set read timeout");

            // Consume the full request before responding.
            let mut buf = Vec::new();
            let mut header_end = None;
            let mut content_length = None;
            loop {
                let mut chunk = [0_u8; 4096];
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if header_end.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        let headers = String::from_utf8_lossy(&buf[..pos + 4]);
                        content_length = headers.lines().find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        });
                    }
                }
                if let (Some(he), Some(cl)) = (header_end, content_length) {
                    if buf.len() >= he + cl {
                        break;
                    }
                }
            }

            let response = format!(
                "HTTP/1.1 200 OK\r\n\
                 Content-Type: text/event-stream\r\n\
                 Transfer-Encoding: chunked\r\n\
                 Connection: close\r\n\
                 \r\n"
            );
            stream
                .write_all(response.as_bytes())
                .expect("write response headers");

            // Write SSE body in HTTP chunked encoding.
            let body_bytes = sse_body.as_bytes();
            let chunk_header = format!("{:x}\r\n", body_bytes.len());
            stream
                .write_all(chunk_header.as_bytes())
                .expect("write chunk header");
            stream.write_all(body_bytes).expect("write chunk body");
            stream.write_all(b"\r\n").expect("write chunk crlf");
            // Final empty chunk to signal end of response.
            stream.write_all(b"0\r\n\r\n").expect("write final chunk");
            stream.flush().expect("flush response");
        });

        format!("http://{}", addr)
    }

    /// Collect all events from a `stream_turn` call into a `Vec`.
    async fn collect_events(
        mut stream: futures::stream::BoxStream<'static, Result<StreamEvent, LlmError>>,
    ) -> Result<Vec<StreamEvent>, LlmError> {
        use futures::StreamExt;
        let mut events = Vec::new();
        while let Some(item) = stream.next().await {
            events.push(item?);
        }
        Ok(events)
    }

    #[tokio::test]
    async fn anthropic_stream_text_response() {
        let sse = "\
event: message_start\n\
data: {\"message\":{\"id\":\"msg_s1\",\"usage\":{\"input_tokens\":20,\"cache_read_input_tokens\":3,\"cache_creation_input_tokens\":0}}}\n\
\n\
event: content_block_start\n\
data: {\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\
\n\
event: content_block_delta\n\
data: {\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello\"}}\n\
\n\
event: content_block_delta\n\
data: {\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\", world!\"}}\n\
\n\
event: content_block_stop\n\
data: {\"index\":0}\n\
\n\
event: message_delta\n\
data: {\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":8}}\n\
\n\
event: message_stop\n\
data: {}\n\
\n";

        let base_url = spawn_sse_server(sse.to_string());

        let backend =
            AnthropicMessagesBackend::new("test-key", "claude-sonnet-4-6").with_base_url(base_url);

        let stream = backend
            .stream_turn(
                &[json!({"role": "user", "content": "hi"})],
                &RenderedTools::JsonArray(json!([])),
                &SessionState::default(),
                &TurnConfig::default(),
            )
            .await
            .expect("stream_turn");

        let events = collect_events(stream).await.expect("collect events");

        // First text event emitted before response completion
        let first_text = events
            .iter()
            .find(|e| matches!(e.kind, StreamEventKind::TextDelta(_)));
        assert!(first_text.is_some(), "should have text delta");

        let text: String = events
            .iter()
            .filter_map(|e| {
                if let StreamEventKind::TextDelta(t) = &e.kind {
                    Some(t.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(text, "Hello, world!");

        // Usage equals fixture totals without duplication
        let final_usage = events
            .iter()
            .filter_map(|e| {
                if let StreamEventKind::Usage(u) = &e.kind {
                    Some(u)
                } else {
                    None
                }
            })
            .last()
            .expect("should have usage");
        assert_eq!(final_usage.input_tokens, 20);
        assert_eq!(final_usage.output_tokens, 8);
        assert_eq!(final_usage.cache_read_tokens, 3);

        // Exactly one Done event
        let done_count = events
            .iter()
            .filter(|e| matches!(e.kind, StreamEventKind::Done { .. }))
            .count();
        assert_eq!(done_count, 1);

        // Each event says when its request went, so the tool loop can time
        // the call's first token (gap-0eb14e).
        assert!(
            events
                .iter()
                .all(|e| e.sent_at.is_some_and(|sent_at| sent_at <= e.timestamp)),
            "{events:?}"
        );
    }

    #[tokio::test]
    async fn anthropic_stream_parallel_tool_calls() {
        let sse = "\
event: message_start\n\
data: {\"message\":{\"id\":\"msg_s2\",\"usage\":{\"input_tokens\":40,\"cache_read_input_tokens\":0,\"cache_creation_input_tokens\":0}}}\n\
\n\
event: content_block_start\n\
data: {\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_a\",\"name\":\"read_file\"}}\n\
\n\
event: content_block_start\n\
data: {\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_b\",\"name\":\"write_file\"}}\n\
\n\
event: content_block_delta\n\
data: {\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\"}}\n\
\n\
event: content_block_delta\n\
data: {\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\"}}\n\
\n\
event: content_block_delta\n\
data: {\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"foo.txt\\\"}\"}}\n\
\n\
event: content_block_delta\n\
data: {\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"bar.txt\\\",\\\"content\\\":\\\"hello\\\"}\"}}\n\
\n\
event: content_block_stop\n\
data: {\"index\":0}\n\
\n\
event: content_block_stop\n\
data: {\"index\":1}\n\
\n\
event: message_delta\n\
data: {\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":22}}\n\
\n\
event: message_stop\n\
data: {}\n\
\n";

        let base_url = spawn_sse_server(sse.to_string());

        let backend =
            AnthropicMessagesBackend::new("test-key", "claude-sonnet-4-6").with_base_url(base_url);

        let stream = backend
            .stream_turn(
                &[json!({"role": "user", "content": "use tools"})],
                &RenderedTools::JsonArray(json!([])),
                &SessionState::default(),
                &TurnConfig::default(),
            )
            .await
            .expect("stream_turn");

        let events = collect_events(stream).await.expect("collect events");

        // Verify one start/end pair per tool
        let starts: Vec<_> = events
            .iter()
            .filter_map(|e| {
                if let StreamEventKind::ToolCallStart { id, name } = &e.kind {
                    Some((id.as_str(), name.as_str()))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(starts.len(), 2);
        assert_eq!(starts[0], ("call_a", "read_file"));
        assert_eq!(starts[1], ("call_b", "write_file"));

        let ends: Vec<_> = events
            .iter()
            .filter_map(|e| {
                if let StreamEventKind::ToolCallEnd { id, name, args } = &e.kind {
                    Some((id.as_str(), name.as_str(), args.clone()))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(ends.len(), 2);
        assert_eq!(ends[0].0, "call_a");
        assert_eq!(ends[0].1, "read_file");
        assert_eq!(ends[0].2, json!({"path": "foo.txt"}));
        assert_eq!(ends[1].0, "call_b");
        assert_eq!(ends[1].1, "write_file");
        assert_eq!(ends[1].2, json!({"path": "bar.txt", "content": "hello"}));

        // Verify usage
        let final_usage = events
            .iter()
            .filter_map(|e| {
                if let StreamEventKind::Usage(u) = &e.kind {
                    Some(u)
                } else {
                    None
                }
            })
            .last()
            .expect("should have usage");
        assert_eq!(final_usage.input_tokens, 40);
        assert_eq!(final_usage.output_tokens, 22);

        // Verify finish reason
        let done = events
            .iter()
            .find(|e| matches!(e.kind, StreamEventKind::Done { .. }))
            .expect("should have done");
        assert!(matches!(
            &done.kind,
            StreamEventKind::Done { finish_reason } if finish_reason == "tool_calls"
        ));
    }

    #[tokio::test]
    async fn anthropic_stream_error_frame_no_done() {
        let sse = "\
event: message_start\n\
data: {\"message\":{\"id\":\"msg_s3\",\"usage\":{\"input_tokens\":10,\"cache_read_input_tokens\":0,\"cache_creation_input_tokens\":0}}}\n\
\n\
event: content_block_start\n\
data: {\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\
\n\
event: content_block_delta\n\
data: {\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"partial\"}}\n\
\n\
event: error\n\
data: {\"error\":{\"type\":\"overloaded_error\",\"message\":\"API is overloaded\"}}\n\
\n";

        let base_url = spawn_sse_server(sse.to_string());

        let backend =
            AnthropicMessagesBackend::new("test-key", "claude-sonnet-4-6").with_base_url(base_url);

        let stream = backend
            .stream_turn(
                &[json!({"role": "user", "content": "hi"})],
                &RenderedTools::JsonArray(json!([])),
                &SessionState::default(),
                &TurnConfig::default(),
            )
            .await
            .expect("stream_turn should succeed (error is in-stream)");

        // Collect events -- should get some events before the error.
        use futures::StreamExt;
        let mut stream = stream;
        let mut events = Vec::new();
        let mut error = None;
        while let Some(item) = stream.next().await {
            match item {
                Ok(event) => events.push(event),
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }

        // Earlier deltas should be observable.
        let text: Vec<_> = events
            .iter()
            .filter_map(|e| {
                if let StreamEventKind::TextDelta(t) = &e.kind {
                    Some(t.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(text, vec!["partial"]);

        // Error should be present.
        assert!(error.is_some(), "should have error from stream");
        assert!(
            error.unwrap().to_string().contains("API is overloaded"),
            "error should contain overloaded message"
        );

        // Done should NOT have been emitted.
        let done_count = events
            .iter()
            .filter(|e| matches!(e.kind, StreamEventKind::Done { .. }))
            .count();
        assert_eq!(done_count, 0, "error/truncation must never emit Done");
    }

    #[tokio::test]
    async fn anthropic_stream_body_includes_stream_true() {
        let backend = AnthropicMessagesBackend::new("test-key", "claude-sonnet-4-6");
        let body_bytes = backend
            .build_streaming_body(
                &[json!({"role": "user", "content": "hi"})],
                &RenderedTools::JsonArray(json!([])),
            )
            .expect("build streaming body");
        let body: Value = serde_json::from_slice(&body_bytes).expect("parse body");
        assert_eq!(
            body["stream"], true,
            "streaming body must include stream: true"
        );
        assert_eq!(body["model"], "claude-sonnet-4-6");
    }

    #[tokio::test]
    async fn anthropic_stream_cancellation_closes_stream() {
        // Test that dropping the receiver ends the spawned task promptly.
        let sse = "\
event: message_start\n\
data: {\"message\":{\"id\":\"msg_s4\",\"usage\":{\"input_tokens\":5,\"cache_read_input_tokens\":0,\"cache_creation_input_tokens\":0}}}\n\
\n\
event: content_block_start\n\
data: {\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\
\n\
event: content_block_delta\n\
data: {\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"content\"}}\n\
\n\
event: message_delta\n\
data: {\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\
\n\
event: message_stop\n\
data: {}\n\
\n";

        let base_url = spawn_sse_server(sse.to_string());

        let backend =
            AnthropicMessagesBackend::new("test-key", "claude-sonnet-4-6").with_base_url(base_url);

        let stream = backend
            .stream_turn(
                &[json!({"role": "user", "content": "hi"})],
                &RenderedTools::JsonArray(json!([])),
                &SessionState::default(),
                &TurnConfig::default(),
            )
            .await
            .expect("stream_turn");

        // Drop the stream immediately -- the spawned task should exit
        // without waiting for the request timeout.
        drop(stream);

        // Give a brief moment for the task to clean up.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        // If we get here without hanging, cancellation worked.
    }

    #[tokio::test]
    async fn anthropic_stream_thinking_deltas() {
        let sse = "\
event: message_start\n\
data: {\"message\":{\"id\":\"msg_s5\",\"usage\":{\"input_tokens\":15,\"cache_read_input_tokens\":0,\"cache_creation_input_tokens\":0}}}\n\
\n\
event: content_block_start\n\
data: {\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\
\n\
event: content_block_delta\n\
data: {\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Let me think.\"}}\n\
\n\
event: content_block_delta\n\
data: {\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"EqQBCgIYAhIM\"}}\n\
\n\
event: content_block_stop\n\
data: {\"index\":0}\n\
\n\
event: content_block_start\n\
data: {\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\
\n\
event: content_block_delta\n\
data: {\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"The answer.\"}}\n\
\n\
event: content_block_stop\n\
data: {\"index\":1}\n\
\n\
event: message_delta\n\
data: {\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":10}}\n\
\n\
event: message_stop\n\
data: {}\n\
\n";

        let base_url = spawn_sse_server(sse.to_string());

        let backend =
            AnthropicMessagesBackend::new("test-key", "claude-sonnet-4-6").with_base_url(base_url);

        let stream = backend
            .stream_turn(
                &[json!({"role": "user", "content": "think"})],
                &RenderedTools::JsonArray(json!([])),
                &SessionState::default(),
                &TurnConfig::default(),
            )
            .await
            .expect("stream_turn");

        let events = collect_events(stream).await.expect("collect events");

        // Reasoning deltas should be present
        let reasoning: Vec<_> = events
            .iter()
            .filter_map(|e| {
                if let StreamEventKind::ReasoningDelta(t) = &e.kind {
                    Some(t.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(reasoning, vec!["Let me think."]);

        // Text deltas should also be present
        let text: Vec<_> = events
            .iter()
            .filter_map(|e| {
                if let StreamEventKind::TextDelta(t) = &e.kind {
                    Some(t.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(text, vec!["The answer."]);
    }

    /// The thinking block the stand-in's first reply sends: its summary
    /// text and its signature, which carries the full thinking encrypted.
    fn stand_in_thinking() -> Value {
        json!({
            "type": "thinking",
            "thinking": "The user wants the files listed, so I'll call ls.",
            "signature": "EqQBCgIYAhIM1gbcDa9GJwZA2b3hGgxBdjrkzLoky3dl1pkiMOYds",
        })
    }

    /// One streamed Messages reply: each event as an SSE frame.
    fn sse_reply(events: &[Value]) -> String {
        events
            .iter()
            .map(|event| {
                let kind = event["type"].as_str().unwrap_or_default();
                format!("event: {kind}\ndata: {event}\n\n")
            })
            .collect()
    }

    /// The `message_start` of the stand-in's reply `id`.
    fn message_start(id: &str) -> Value {
        json!({"type": "message_start", "message": {
            "id": id, "type": "message", "role": "assistant", "content": [],
            "model": "claude-sonnet-4-5", "stop_reason": null, "stop_sequence": null,
            "usage": {"input_tokens": 120, "output_tokens": 1},
        }})
    }

    /// A thinking block at `index`, streamed as the API streams one: it
    /// opens empty, its text comes in `thinking_delta`s, and one
    /// `signature_delta` comes just before it closes.
    fn thinking_events(index: u64, parts: &[&str], signature: &str) -> Vec<Value> {
        let mut events = vec![json!({"type": "content_block_start", "index": index,
            "content_block": {"type": "thinking", "thinking": "", "signature": ""}})];
        for part in parts {
            events.push(json!({"type": "content_block_delta", "index": index,
                "delta": {"type": "thinking_delta", "thinking": part}}));
        }
        events.push(json!({"type": "content_block_delta", "index": index,
            "delta": {"type": "signature_delta", "signature": signature}}));
        events.push(json!({"type": "content_block_stop", "index": index}));
        events
    }

    /// The stand-in's first reply: it thinks, then calls `ls`.
    fn thinking_tool_reply() -> String {
        let thinking = stand_in_thinking();
        let text = thinking["thinking"].as_str().unwrap_or_default();
        let signature = thinking["signature"].as_str().unwrap_or_default();
        let (first, rest) = text.split_at(text.len() / 2);
        let mut events = vec![message_start("msg_01")];
        events.extend(thinking_events(0, &[first, rest], signature));
        events.extend([
            json!({"type": "content_block_start", "index": 1, "content_block":
                {"type": "tool_use", "id": "toolu_01", "name": "ls", "input": {}}}),
            json!({"type": "content_block_delta", "index": 1,
                "delta": {"type": "input_json_delta", "partial_json": "{}"}}),
            json!({"type": "content_block_stop", "index": 1}),
            json!({"type": "message_delta",
                "delta": {"stop_reason": "tool_use", "stop_sequence": null},
                "usage": {"output_tokens": 40}}),
            json!({"type": "message_stop"}),
        ]);
        sse_reply(&events)
    }

    /// The stand-in's answer once `ls` has run: it thinks, then says so.
    fn answer_reply() -> String {
        let mut events = vec![message_start("msg_02")];
        events.extend(thinking_events(0, &["ls listed them."], "Es8CCkYICxIM"));
        events.extend([
            json!({"type": "content_block_start", "index": 1,
                "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": 1,
                "delta": {"type": "text_delta", "text": "listed"}}),
            json!({"type": "content_block_stop", "index": 1}),
            json!({"type": "message_delta",
                "delta": {"stop_reason": "end_turn", "stop_sequence": null},
                "usage": {"output_tokens": 12}}),
            json!({"type": "message_stop"}),
        ]);
        sse_reply(&events)
    }

    /// Whether `request`'s last assistant turn starts with the stand-in's
    /// thinking block, text and signature unchanged: what the API requires
    /// of a tool-use follow-up while thinking is on.
    fn starts_with_its_thinking(request: &Value) -> bool {
        request["messages"]
            .as_array()
            .and_then(|messages| messages.iter().rev().find(|m| m["role"] == "assistant"))
            .and_then(|turn| turn["content"].as_array())
            .and_then(|content| content.first())
            == Some(&stand_in_thinking())
    }

    /// The body of the HTTP request on `stream`, read to its Content-Length.
    fn read_request_body(stream: &mut std::net::TcpStream) -> Value {
        use std::io::Read;

        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .expect("set read timeout");
        let mut buf = Vec::new();
        let mut chunk = [0_u8; 4096];
        loop {
            let read = stream.read(&mut chunk).expect("read the request");
            assert!(read > 0, "the request closed early");
            buf.extend_from_slice(&chunk[..read]);
            let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                continue;
            };
            let headers = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
            let length = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if buf.len() >= end + 4 + length {
                return serde_json::from_slice(&buf[end + 4..end + 4 + length])
                    .expect("the request body is json");
            }
        }
    }

    /// A stand-in for the Messages API that holds a thinking tool loop to
    /// the API's rule (bug-f30f36). Its first reply streams thinking in the
    /// API's own event shapes and calls `ls`. A follow-up whose last
    /// assistant turn does not start with that thinking block, text and
    /// signature unchanged, gets the API's 400; one that does gets the
    /// answer. It keeps each request's body.
    fn serve_thinking_tool_loop() -> (String, Arc<Mutex<Vec<Value>>>) {
        use std::io::Write;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind the stand-in");
        let base_url = format!(
            "http://{}",
            listener.local_addr().expect("stand-in address")
        );
        let requests = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&requests);
        std::thread::spawn(move || {
            for turn in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let request = read_request_body(&mut stream);
                let response = if turn == 0 || starts_with_its_thinking(&request) {
                    let reply = if turn == 0 {
                        thinking_tool_reply()
                    } else {
                        answer_reply()
                    };
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{reply}"
                    )
                } else {
                    let body = json!({"type": "error", "error": {
                        "type": "invalid_request_error",
                        "message": "messages.1.content.0.type: Expected `thinking` or \
                            `redacted_thinking`, but found `tool_use`. When `thinking` is \
                            enabled, a final `assistant` message must start with a thinking \
                            block.",
                    }})
                    .to_string();
                    format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                kept.lock().expect("requests lock").push(request);
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        (base_url, requests)
    }

    /// bug-f30f36: a streamed tool turn with thinking on keeps its thinking.
    /// The parser read the API's `thinking_delta` and `signature_delta` as
    /// unknown deltas, and the collected stream kept no content blocks, so
    /// the loop found no tool call in a streamed reply; with one found, the
    /// follow-up would have gone without the thinking block the API
    /// requires. Against a stand-in that holds roko to that rule, the loop
    /// streams the reasoning, dispatches the `ls` call (this dispatcher's
    /// policy refuses it, and the refusal goes back as its result), sends
    /// the thinking block back unchanged and gets the answer.
    #[tokio::test]
    async fn a_streamed_anthropic_tool_turn_sends_its_thinking_back() {
        use crate::tool_loop::StopReason;

        let (base_url, requests) = serve_thinking_tool_loop();
        let (registry, tools, resolver) = tool_registry_for_options(
            &ModelProfile {
                provider: "anthropic".to_string(),
                slug: "claude-sonnet-4-5".to_string(),
                context_window: 200_000,
                supports_tools: true,
                tool_format: "anthropic_blocks".to_string(),
                ..Default::default()
            },
            &AgentOptions {
                tools: Some("ls".to_string()),
                ..Default::default()
            },
        )
        .expect("tools");
        let dispatcher = build_tool_dispatcher(registry, resolver);
        let backend = AnthropicMessagesBackend::new("test-key", "claude-sonnet-4-5")
            .with_base_url(base_url)
            .with_thinking_budget(2_048);
        let tool_loop = ToolLoop::new(Arc::new(AnthropicTranslator), dispatcher, Arc::new(backend));
        let (tx, mut rx) = tokio::sync::mpsc::channel::<StreamEvent>(256);
        let reasoning = tokio::spawn(async move {
            let mut reasoning = String::new();
            while let Some(event) = rx.recv().await {
                if let StreamEventKind::ReasoningDelta(text) = event.kind {
                    reasoning.push_str(&text);
                }
            }
            reasoning
        });

        let out = tool_loop
            .run_streaming(
                "system",
                "list the files",
                &tools,
                &ToolContext::testing("."),
                tx,
            )
            .await;

        let requests = requests.lock().expect("requests lock").clone();
        assert_eq!(
            (out.tool_calls.len(), requests.len()),
            (1, 2),
            "the ls call is dispatched and the follow-up goes: {:?}",
            out.stop_reason
        );
        assert!(
            starts_with_its_thinking(&requests[1]),
            "the follow-up's last assistant turn: {}; the run: {:?}",
            requests[1]["messages"],
            out.stop_reason
        );
        assert_eq!(out.stop_reason, StopReason::Stop);
        assert_eq!(out.final_text, "listed");
        assert_eq!(
            reasoning.await.expect("the forwarded events"),
            "The user wants the files listed, so I'll call ls.ls listed them."
        );
    }

    /// Records each request, which the test keeps reading after the backend
    /// took the poster, and answers it with a finished turn.
    struct RecordingPoster {
        requests: Arc<Mutex<Vec<RecordedRequest>>>,
    }

    #[async_trait]
    impl HttpPoster for RecordingPoster {
        async fn post_json(
            &self,
            _url: &str,
            headers: &[(String, String)],
            body: &[u8],
            _timeout_ms: u64,
        ) -> Result<String, HttpPostError> {
            let body = serde_json::from_slice(body).expect("request body must be json");
            self.requests
                .lock()
                .expect("requests lock")
                .push(RecordedRequest {
                    headers: headers.to_vec(),
                    body,
                });
            Ok(json!({
                "id": "msg_1",
                "model": "claude-opus-4-1",
                "stop_reason": "end_turn",
                "content": [{ "type": "text", "text": "done" }],
                "usage": { "input_tokens": 1, "output_tokens": 1 }
            })
            .to_string())
        }
    }

    fn thinking_opus() -> ModelProfile {
        ModelProfile {
            provider: "anthropic".to_string(),
            slug: "claude-opus-4-1".to_string(),
            context_window: 200_000,
            max_output: Some(64_000),
            supports_tools: true,
            supports_thinking: true,
            tool_format: "anthropic_blocks".to_string(),
            ..Default::default()
        }
    }

    /// The `thinking` block and `anthropic-beta` header of one turn sent
    /// with `thinking` as the request's setting.
    async fn sent_thinking(
        thinking: Option<roko_core::foundation::ThinkingConfig>,
    ) -> (Option<Value>, Option<String>) {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let backend = create_tool_loop_backend_with_api_key(
            "test-key".to_string(),
            &ProviderConfig::default(),
            &thinking_opus(),
            &AgentOptions {
                thinking,
                ..Default::default()
            },
            Box::new(RecordingPoster {
                requests: Arc::clone(&requests),
            }),
        )
        .expect("backend");
        backend
            .send_turn(
                &[json!({"role": "user", "content": "hi"})],
                &RenderedTools::JsonArray(json!([])),
                &SessionState::default(),
            )
            .await
            .expect("turn");
        let request = requests.lock().expect("requests lock").remove(0);
        let beta = request
            .headers
            .into_iter()
            .find(|(name, _)| name == "anthropic-beta")
            .map(|(_, value)| value);
        (request.body.get("thinking").cloned(), beta)
    }

    /// bug-b9cb83: a request's thinking setting overrides the profile's.
    #[tokio::test]
    async fn a_request_can_turn_off_the_profiles_thinking() {
        let (profile_default, beta) = sent_thinking(None).await;
        assert_eq!(
            profile_default,
            Some(json!({"type": "enabled", "budget_tokens": 32_768}))
        );
        assert_eq!(beta.as_deref(), Some(THINKING_BETA_HEADER));

        let (thinking, beta) = sent_thinking(Some(roko_core::foundation::ThinkingConfig {
            kind: roko_core::foundation::ThinkingMode::Disabled,
            budget_tokens: None,
        }))
        .await;
        assert_eq!(thinking, None);
        assert_eq!(beta, None);
    }

    #[tokio::test]
    async fn a_requested_thinking_budget_overrides_the_default() {
        let (thinking, beta) = sent_thinking(Some(roko_core::foundation::ThinkingConfig {
            kind: roko_core::foundation::ThinkingMode::Enabled,
            budget_tokens: Some(2_048),
        }))
        .await;
        assert_eq!(
            thinking,
            Some(json!({"type": "enabled", "budget_tokens": 2_048}))
        );
        assert_eq!(beta.as_deref(), Some(THINKING_BETA_HEADER));
    }

    #[test]
    fn a_requested_thinking_budget_is_clamped_to_what_the_api_accepts() {
        use roko_core::foundation::{ThinkingConfig, ThinkingMode};

        let enabled = |budget_tokens| ThinkingConfig {
            kind: ThinkingMode::Enabled,
            budget_tokens,
        };
        let opus = thinking_opus();
        let plain = ModelProfile {
            supports_thinking: false,
            ..thinking_opus()
        };

        assert_eq!(thinking_budget(&plain, None, 16_384), None);
        assert_eq!(
            thinking_budget(&plain, Some(&enabled(Some(4_096))), 16_384),
            Some(4_096),
            "a request turns thinking on"
        );
        assert_eq!(
            thinking_budget(&opus, Some(&enabled(None)), 64_000),
            Some(32_768),
            "the family default"
        );
        assert_eq!(
            thinking_budget(&opus, Some(&enabled(Some(100))), 16_384),
            Some(MIN_THINKING_BUDGET)
        );
        assert_eq!(
            thinking_budget(&opus, Some(&enabled(None)), 16_384),
            Some(16_383),
            "below max_tokens"
        );
        assert_eq!(
            thinking_budget(&opus, Some(&enabled(Some(2_048))), 1_024),
            None,
            "no room below max_tokens"
        );
    }

    /// A profile's default budget is clamped as a requested one is: without
    /// a max output, Opus's 32768 and Sonnet's 16384 would reach the 16384
    /// output cap, which the API rejects (bug-53088d).
    #[test]
    fn the_profile_thinking_budget_is_clamped_below_max_tokens() {
        let opus = thinking_opus();
        let sonnet = ModelProfile {
            slug: "claude-sonnet-4-6".to_string(),
            ..thinking_opus()
        };

        assert_eq!(
            thinking_budget(&opus, None, DEFAULT_MAX_OUTPUT_TOKENS),
            Some(DEFAULT_MAX_OUTPUT_TOKENS - 1)
        );
        assert_eq!(
            thinking_budget(&sonnet, None, DEFAULT_MAX_OUTPUT_TOKENS),
            Some(DEFAULT_MAX_OUTPUT_TOKENS - 1)
        );
        assert_eq!(
            thinking_budget(&opus, None, 64_000),
            Some(32_768),
            "the default fits"
        );
        assert_eq!(
            thinking_budget(&opus, None, 1_024),
            None,
            "no room below max_tokens"
        );
    }

    /// A stand-in for the Messages API serving a model that thinks only
    /// adaptively, as Claude 4.7 and later do (bug-0e0dd9). A request that
    /// asks for manual extended thinking gets the API's 400; one that asks
    /// for adaptive thinking at an effort gets an answer, its thinking
    /// omitted as these models omit it by default. It keeps each request's
    /// body.
    fn serve_adaptive_only() -> (String, Arc<Mutex<Vec<Value>>>) {
        use std::io::Write;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind the stand-in");
        let base_url = format!(
            "http://{}",
            listener.local_addr().expect("stand-in address")
        );
        let requests = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&requests);
        std::thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let request = read_request_body(&mut stream);
                let adaptive = request["thinking"] == json!({"type": "adaptive"})
                    && request["output_config"]["effort"].is_string();
                let response = if adaptive {
                    let mut events = vec![message_start("msg_a1")];
                    events.extend(thinking_events(0, &[""], "EosnCkYICxIM"));
                    events.extend([
                        json!({"type": "content_block_start", "index": 1,
                            "content_block": {"type": "text", "text": ""}}),
                        json!({"type": "content_block_delta", "index": 1,
                            "delta": {"type": "text_delta", "text": "ok"}}),
                        json!({"type": "content_block_stop", "index": 1}),
                        json!({"type": "message_delta",
                            "delta": {"stop_reason": "end_turn", "stop_sequence": null},
                            "usage": {"output_tokens": 9}}),
                        json!({"type": "message_stop"}),
                    ]);
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{}",
                        sse_reply(&events)
                    )
                } else {
                    let body = json!({"type": "error", "error": {
                        "type": "invalid_request_error",
                        "message": "\"thinking.type.enabled\" is not supported for this model. \
                            Use \"thinking.type.adaptive\" and \"output_config.effort\" to \
                            control thinking behavior.",
                    }})
                    .to_string();
                    format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                kept.lock().expect("requests lock").push(request);
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        (base_url, requests)
    }

    /// bug-0e0dd9: Claude 4.7 and later refuse manual extended thinking
    /// (`thinking.type: "enabled"` with `budget_tokens`) with a 400, and roko
    /// asked every thinking Claude model for it. A profile whose
    /// `thinking_level` is `"adaptive"` now asks for adaptive thinking at the
    /// model's effort, streamed and answered alike, so the stand-in for such
    /// a model answers; a profile that says nothing keeps its budget.
    #[tokio::test]
    async fn an_adaptive_claude_profile_asks_for_adaptive_thinking() {
        use futures::StreamExt;
        use roko_core::agent::ReasoningEffort;

        let adaptive = ModelProfile {
            slug: "claude-opus-5-5".to_string(),
            thinking_level: Some("adaptive".to_string()),
            reasoning_effort: Some(ReasoningEffort::High),
            ..thinking_opus()
        };
        let (base_url, requests) = serve_adaptive_only();
        let backend = create_tool_loop_backend_with_api_key(
            "test-key".to_string(),
            &ProviderConfig {
                base_url: Some(base_url),
                ..ProviderConfig::default()
            },
            &adaptive,
            &AgentOptions::default(),
            Box::new(ReqwestPoster::new()),
        )
        .expect("backend");
        let streamed = backend
            .stream_turn(
                &[json!({"role": "user", "content": "hi"})],
                &RenderedTools::JsonArray(json!([])),
                &SessionState::default(),
                &TurnConfig::default(),
            )
            .await;
        let sent = requests.lock().expect("requests lock").clone();
        let events: Vec<_> = streamed
            .unwrap_or_else(|error| panic!("{error}; sent {}", sent[0]["thinking"]))
            .collect()
            .await;
        let text: String = events
            .iter()
            .filter_map(|event| match event {
                Ok(StreamEvent {
                    kind: StreamEventKind::TextDelta(text),
                    ..
                }) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "ok");
        assert_eq!(sent[0]["thinking"], json!({"type": "adaptive"}));
        assert_eq!(sent[0]["output_config"], json!({"effort": "high"}));

        // The answered request asks the same, with no extended-thinking beta.
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let answered = create_tool_loop_backend_with_api_key(
            "test-key".to_string(),
            &ProviderConfig::default(),
            &adaptive,
            &AgentOptions::default(),
            Box::new(RecordingPoster {
                requests: Arc::clone(&recorded),
            }),
        )
        .expect("backend");
        answered
            .send_turn(
                &[json!({"role": "user", "content": "hi"})],
                &RenderedTools::JsonArray(json!([])),
                &SessionState::default(),
            )
            .await
            .expect("turn");
        let request = recorded.lock().expect("requests lock").remove(0);
        assert_eq!(request.body["thinking"], json!({"type": "adaptive"}));
        assert_eq!(request.body["output_config"], json!({"effort": "high"}));
        assert!(
            !request
                .headers
                .iter()
                .any(|(name, _)| name == "anthropic-beta"),
            "{:?}",
            request.headers
        );

        // A profile that says nothing of adaptive thinking keeps its budget.
        let (budgeted, beta) = sent_thinking(None).await;
        assert_eq!(
            budgeted,
            Some(json!({"type": "enabled", "budget_tokens": 32_768}))
        );
        assert!(beta.is_some());
    }

    // ─── A provider's requests and tokens a minute (gap-49a306) ──────────

    /// An Anthropic API provider `id` at `base_url` with `limits`, a model
    /// on it, and the limiter of its `[providers.<id>.limits]` a run builds
    /// for its agents, as `SharedAgentFactory` does.
    fn limited_provider(
        id: &str,
        base_url: Option<String>,
        limits: roko_core::config::provider::ProviderLimits,
    ) -> (ProviderConfig, ModelProfile, Arc<ProviderRateLimiter>) {
        let provider = ProviderConfig {
            base_url,
            limits: Some(limits),
            ..ProviderConfig::default()
        };
        let model = ModelProfile {
            provider: id.to_string(),
            slug: "claude-sonnet-4-6".to_string(),
            context_window: 200_000,
            supports_tools: true,
            ..ModelProfile::default()
        };
        let configs = HashMap::from([(id.to_string(), provider.clone())]);
        let limiter = Arc::new(ProviderRateLimiter::from_provider_configs(
            roko_core::defaults::DEFAULT_PROVIDER_RPM,
            configs.iter(),
        ));
        (provider, model, limiter)
    }

    /// Answers every request with `answer`, counting them in `sent`.
    struct RepeatPoster {
        answer: String,
        sent: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait]
    impl HttpPoster for RepeatPoster {
        async fn post_json(
            &self,
            _url: &str,
            _headers: &[(String, String)],
            _body: &[u8],
            _timeout_ms: u64,
        ) -> Result<String, HttpPostError> {
            self.sent.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(self.answer.clone())
        }
    }

    /// gap-49a306: the tokens a streamed Anthropic API call reports count
    /// toward its provider's tokens a minute on its run's limiter, as an
    /// answered call's do: the input its message started with and the output
    /// its end reported, once.
    #[tokio::test]
    async fn a_streamed_anthropic_api_call_counts_its_tokens_on_its_run_limiter() {
        use futures::StreamExt as _;

        let id = "anthropic_counted_tokens";
        let mut events = vec![message_start("msg_counted")];
        events.extend([
            json!({"type": "content_block_start", "index": 0,
                "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": 0,
                "delta": {"type": "text_delta", "text": "done"}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "message_delta",
                "delta": {"stop_reason": "end_turn", "stop_sequence": null},
                "usage": {"output_tokens": 12}}),
            json!({"type": "message_stop"}),
        ]);
        let base_url = spawn_sse_server(sse_reply(&events));
        let (provider, model, limiter) = limited_provider(
            id,
            Some(base_url),
            roko_core::config::provider::ProviderLimits {
                rpm: 600,
                tpm: 100_000,
                ..Default::default()
            },
        );
        let options = AgentOptions {
            rate_limiter: Some(Arc::clone(&limiter)),
            ..AgentOptions::default()
        };
        let backend = create_tool_loop_backend_with_api_key(
            "test-key".to_string(),
            &provider,
            &model,
            &options,
            Box::new(ReqwestPoster::new()),
        )
        .expect("backend");

        let streamed: Vec<_> = backend
            .stream_turn(
                &[json!({"role": "user", "content": "hi"})],
                &RenderedTools::JsonArray(json!([])),
                &SessionState::default(),
                &TurnConfig::default(),
            )
            .await
            .expect("stream turn")
            .collect()
            .await;
        assert!(streamed.iter().all(Result::is_ok), "{streamed:?}");
        assert_eq!(
            limiter.current_tpm(id),
            132,
            "120 in as the message started, 12 out at its end"
        );
    }

    /// gap-49a306: an Anthropic API call waits for a slot of its provider's
    /// requests a minute on its run's limiter, said on the agent's live
    /// output as queued, as an OpenAI-compatible call's wait is (gap-fd15bb).
    /// With `rpm = 120`, 120 calls go out at once and say nothing; the next
    /// waits unsent and says it is queued, then goes out when its slot comes
    /// half a second after the first, and its wait ends on the live output.
    #[tokio::test]
    async fn an_anthropic_api_call_past_its_rpm_says_it_is_queued() {
        use crate::live_output::{LiveAgentEvent, LiveOutput};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let rpm = 120;
        let (provider, model, limiter) = limited_provider(
            "anthropic_free_tier",
            None,
            roko_core::config::provider::ProviderLimits {
                rpm,
                ..Default::default()
            },
        );
        let (sink, mut said) = tokio::sync::mpsc::channel(64);
        let options = AgentOptions {
            rate_limiter: Some(limiter),
            live_output: Some(LiveOutput {
                sink,
                trusted: true,
            }),
            ..AgentOptions::default()
        };
        let sent = Arc::new(AtomicUsize::new(0));
        let answer = json!({
            "id": "msg_ok",
            "model": "claude-sonnet-4-6",
            "stop_reason": "end_turn",
            "content": [{ "type": "text", "text": "ok" }],
            "usage": { "input_tokens": 1, "output_tokens": 1 }
        })
        .to_string();
        let backend = create_tool_loop_backend_with_api_key(
            "test-key".to_string(),
            &provider,
            &model,
            &options,
            Box::new(RepeatPoster {
                answer,
                sent: Arc::clone(&sent),
            }),
        )
        .expect("backend");
        let send = |backend: Arc<dyn LlmBackend>| async move {
            backend
                .send_turn(
                    &[json!({"role": "user", "content": "hi"})],
                    &RenderedTools::JsonArray(json!([])),
                    &SessionState::default(),
                )
                .await
                .expect("turn");
        };

        tokio::time::timeout(Duration::from_secs(5), async {
            for _ in 0..rpm {
                send(Arc::clone(&backend)).await;
            }
        })
        .await
        .expect("the calls within the provider's rpm go out at once");
        assert!(said.try_recv().is_err(), "no call within rpm waited");

        let past_rpm = tokio::spawn(send(Arc::clone(&backend)));
        let first = tokio::time::timeout(Duration::from_secs(5), said.recv())
            .await
            .expect("the call past rpm says it waits")
            .expect("the live output is open");
        assert!(
            matches!(first, LiveAgentEvent::Queued { waiting: true }),
            "{first:?}"
        );
        assert_eq!(
            sent.load(Ordering::SeqCst),
            rpm as usize,
            "the call past rpm waits unsent"
        );
        tokio::time::timeout(Duration::from_secs(5), past_rpm)
            .await
            .expect("its slot comes")
            .expect("the call's task");
        assert_eq!(sent.load(Ordering::SeqCst), rpm as usize + 1);
        let mut last = first;
        while let Ok(event) = said.try_recv() {
            last = event;
        }
        assert!(
            matches!(last, LiveAgentEvent::Queued { waiting: false }),
            "the wait ends on the live output: {last:?}"
        );
    }

    // ─── A provider's calls at once (gap-954742) ─────────────────────────

    /// How long a test waits for something that must happen: it ends as
    /// soon as the thing does.
    const DEADLINE: Duration = Duration::from_secs(30);

    /// The run's `max_concurrent` permits, with one for provider `id`.
    fn one_call_at_a_time(id: &str) -> Arc<ProviderSemaphores> {
        let configs = indexmap::IndexMap::from([(
            id.to_string(),
            ProviderConfig {
                max_concurrent: Some(1),
                ..ProviderConfig::default()
            },
        )]);
        Arc::new(ProviderSemaphores::new(&configs))
    }

    /// An agent's backend on provider `id` at `base_url`, with the run's
    /// `semaphores` and, when given, the agent's live output.
    fn capped_backend(
        id: &str,
        base_url: Option<String>,
        semaphores: &Arc<ProviderSemaphores>,
        live_output: Option<crate::live_output::LiveOutput>,
        poster: Box<dyn HttpPoster>,
    ) -> Arc<dyn LlmBackend> {
        let provider = ProviderConfig {
            base_url,
            ..ProviderConfig::default()
        };
        let model = ModelProfile {
            provider: id.to_string(),
            slug: "claude-sonnet-4-6".to_string(),
            context_window: 200_000,
            supports_tools: true,
            ..ModelProfile::default()
        };
        let options = AgentOptions {
            provider_semaphores: Some(Arc::clone(semaphores)),
            live_output,
            ..AgentOptions::default()
        };
        create_tool_loop_backend_with_api_key(
            "test-key".to_string(),
            &provider,
            &model,
            &options,
            poster,
        )
        .expect("backend")
    }

    /// Holds each request until the test lets it go on `release`, saying on
    /// `arrived` that it came; then answers it with `answer`.
    struct HeldPoster {
        arrived: tokio::sync::mpsc::UnboundedSender<()>,
        release: Arc<tokio::sync::Notify>,
        answer: String,
    }

    #[async_trait]
    impl HttpPoster for HeldPoster {
        async fn post_json(
            &self,
            _url: &str,
            _headers: &[(String, String)],
            _body: &[u8],
            _timeout_ms: u64,
        ) -> Result<String, HttpPostError> {
            let _ = self.arrived.send(());
            self.release.notified().await;
            Ok(self.answer.clone())
        }
    }

    /// gap-954742: an Anthropic API call that waits for one of its provider's
    /// `max_concurrent` permits says so on the agent's live output as queued,
    /// as an OpenAI-compatible call's wait is (gap-110202), so the attempt's
    /// stall watchdog and its rung's time bound skip the wait. With one
    /// permit and a first call in flight, a second call says it is queued
    /// and waits unsent; once the first call has its answer, the second gets
    /// the permit, its wait ends on the live output, and it goes out.
    #[tokio::test]
    async fn an_anthropic_api_call_waiting_for_its_permit_says_it_is_queued() {
        use crate::live_output::{LiveAgentEvent, LiveOutput};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let id = "anthropic_one_call_at_a_time";
        let semaphores = one_call_at_a_time(id);
        let answer = json!({
            "id": "msg_ok",
            "model": "claude-sonnet-4-6",
            "stop_reason": "end_turn",
            "content": [{ "type": "text", "text": "ok" }],
            "usage": { "input_tokens": 1, "output_tokens": 1 }
        })
        .to_string();
        let (arrived, mut arrivals) = tokio::sync::mpsc::unbounded_channel();
        let release = Arc::new(tokio::sync::Notify::new());
        let first = capped_backend(
            id,
            None,
            &semaphores,
            None,
            Box::new(HeldPoster {
                arrived,
                release: Arc::clone(&release),
                answer: answer.clone(),
            }),
        );
        let sent = Arc::new(AtomicUsize::new(0));
        let (sink, mut said) = tokio::sync::mpsc::channel(64);
        let second = capped_backend(
            id,
            None,
            &semaphores,
            Some(LiveOutput {
                sink,
                trusted: true,
            }),
            Box::new(RepeatPoster {
                answer,
                sent: Arc::clone(&sent),
            }),
        );
        let send = |backend: Arc<dyn LlmBackend>| async move {
            backend
                .send_turn(
                    &[json!({"role": "user", "content": "hi"})],
                    &RenderedTools::JsonArray(json!([])),
                    &SessionState::default(),
                )
                .await
        };

        let in_flight = tokio::spawn(send(first));
        tokio::time::timeout(DEADLINE, arrivals.recv())
            .await
            .expect("the first call goes out")
            .expect("the poster is open");
        let waiting = tokio::spawn(send(second));
        let first_said = tokio::time::timeout(DEADLINE, said.recv())
            .await
            .expect("the second call says it waits for the provider's one permit")
            .expect("the live output is open");
        assert!(
            matches!(first_said, LiveAgentEvent::Queued { waiting: true }),
            "{first_said:?}"
        );
        assert_eq!(
            sent.load(Ordering::SeqCst),
            0,
            "the second call waits unsent while the first is in flight"
        );

        release.notify_one();
        in_flight
            .await
            .expect("the first call's task")
            .expect("the first call is answered");
        tokio::time::timeout(DEADLINE, waiting)
            .await
            .expect("the second call goes out once the first has its answer")
            .expect("the second call's task")
            .expect("the second call is answered");
        assert_eq!(sent.load(Ordering::SeqCst), 1);
        let mut rest = Vec::new();
        while let Ok(LiveAgentEvent::Queued { waiting }) = said.try_recv() {
            rest.push(waiting);
        }
        assert_eq!(rest.last(), Some(&false), "the wait ends: {rest:?}");
        assert!(
            rest[..rest.len() - 1].iter().all(|waiting| *waiting),
            "said queued on every look until the permit came: {rest:?}"
        );
    }

    /// A stand-in for the Messages API that holds each of its two streamed
    /// replies open: it sends a reply's start (its message and a first text)
    /// at once, and its end when the test sends on `release`. It says on
    /// `arrived` when each request has come.
    fn serve_held_streams() -> (
        String,
        tokio::sync::mpsc::UnboundedReceiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        use std::io::Write;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind the stand-in");
        let base_url = format!(
            "http://{}",
            listener.local_addr().expect("stand-in address")
        );
        let (arrived, arrivals) = tokio::sync::mpsc::unbounded_channel();
        let (release, releases) = std::sync::mpsc::channel::<()>();
        let releases = Arc::new(Mutex::new(releases));
        let chunk = |events: &[Value]| {
            let text = sse_reply(events);
            format!("{:x}\r\n{text}\r\n", text.len())
        };
        let start = chunk(&[
            message_start("msg_held"),
            json!({"type": "content_block_start", "index": 0,
                "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": 0,
                "delta": {"type": "text_delta", "text": "held"}}),
        ]);
        let end = chunk(&[
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "message_delta",
                "delta": {"stop_reason": "end_turn", "stop_sequence": null},
                "usage": {"output_tokens": 1}}),
            json!({"type": "message_stop"}),
        ]);
        std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let (arrived, releases) = (arrived.clone(), Arc::clone(&releases));
                let (start, end) = (start.clone(), end.clone());
                std::thread::spawn(move || {
                    read_request_body(&mut stream);
                    let _ = arrived.send(());
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                         Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n{start}"
                    );
                    let _ = stream.flush();
                    let _ = releases.lock().expect("releases lock").recv();
                    let _ = write!(stream, "{end}0\r\n\r\n");
                    let _ = stream.flush();
                });
            }
        });
        (base_url, arrivals, release)
    }

    /// gap-954742: a streamed Anthropic API call holds its provider's
    /// `max_concurrent` permit until its stream ends, as an
    /// OpenAI-compatible stream does, not only until the stream starts. With
    /// one permit, the permit stays taken while the first stream is open; a
    /// second streamed call waits for it, said as queued, and reaches the
    /// provider only once the first stream has ended.
    #[tokio::test]
    async fn a_streamed_anthropic_api_call_holds_its_permit_until_its_stream_ends() {
        use crate::live_output::{LiveAgentEvent, LiveOutput};
        use futures::StreamExt as _;

        let id = "anthropic_one_stream_at_a_time";
        let semaphores = one_call_at_a_time(id);
        let (base_url, mut arrivals, release) = serve_held_streams();
        let first = capped_backend(
            id,
            Some(base_url.clone()),
            &semaphores,
            None,
            Box::new(ReqwestPoster::new()),
        );
        let (sink, mut said) = tokio::sync::mpsc::channel(64);
        let second = capped_backend(
            id,
            Some(base_url),
            &semaphores,
            Some(LiveOutput {
                sink,
                trusted: true,
            }),
            Box::new(ReqwestPoster::new()),
        );
        let stream_turn = |backend: Arc<dyn LlmBackend>| async move {
            backend
                .stream_turn(
                    &[json!({"role": "user", "content": "hi"})],
                    &RenderedTools::JsonArray(json!([])),
                    &SessionState::default(),
                    &TurnConfig::default(),
                )
                .await
        };

        let mut stream = stream_turn(first).await.expect("the first call streams");
        loop {
            let event = tokio::time::timeout(DEADLINE, stream.next())
                .await
                .expect("the first stream's text comes")
                .expect("the first stream is open")
                .expect("the first stream's events are good");
            if matches!(event.kind, StreamEventKind::TextDelta(_)) {
                break;
            }
        }
        assert!(
            semaphores.try_acquire(id).is_none(),
            "the open stream holds the provider's one permit"
        );

        let waiting = tokio::spawn(async move {
            let stream = stream_turn(second).await?;
            Ok::<_, LlmError>(stream.collect::<Vec<_>>().await)
        });
        let queued = tokio::time::timeout(DEADLINE, said.recv())
            .await
            .expect("the second call says it waits for the provider's one permit")
            .expect("the live output is open");
        assert!(
            matches!(queued, LiveAgentEvent::Queued { waiting: true }),
            "{queued:?}"
        );
        tokio::time::timeout(DEADLINE, arrivals.recv())
            .await
            .expect("the first call reached the stand-in")
            .expect("the stand-in is open");
        assert!(
            arrivals.try_recv().is_err(),
            "the second call waits unsent while the first stream is open"
        );

        release.send(()).expect("end the first stream");
        let rest = tokio::time::timeout(DEADLINE, stream.collect::<Vec<_>>())
            .await
            .expect("the first stream ends");
        assert!(rest.iter().all(Result::is_ok), "{rest:?}");
        tokio::time::timeout(DEADLINE, arrivals.recv())
            .await
            .expect("the second call goes out once the first stream has ended")
            .expect("the stand-in is open");
        release.send(()).expect("end the second stream");
        let streamed = tokio::time::timeout(DEADLINE, waiting)
            .await
            .expect("the second stream ends")
            .expect("the second call's task")
            .expect("the second call streams");
        assert!(streamed.iter().all(Result::is_ok), "{streamed:?}");
        let _permit = tokio::time::timeout(DEADLINE, semaphores.acquire(id))
            .await
            .expect("the permit comes back as the second stream ends")
            .expect("the semaphore is open");
    }
}
