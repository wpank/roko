//! Tool-loop backend adapters and the factory of the OpenAI-compatible client.
//!
//! [`openai_compat_client`] configures [`OpenAiCompatBackend`], roko's one
//! OpenAI-compatible client, from a provider's config and a model's profile,
//! the same way for every OpenAI-wire kind (OpenAI-compatible, Hermes and
//! OpenClaw over HTTP, Perplexity, Cerebras). The three entry points differ only
//! in what they add: what an agent's options carry ([`observed_client`]: its
//! live output, the run's concurrency permits and the run's limiter of each
//! provider's requests and tokens a minute,
//! [`create_observed_openai_compat_backend`]), or a limiter alone
//! ([`create_openai_compat_backend_with_limiter`]).

use std::sync::Arc;

use async_trait::async_trait;
use roko_core::agent::ProviderKind;
#[cfg(test)]
use roko_core::config::DEFAULT_TTFT_TIMEOUT_MS;
use roko_core::config::schema::{ModelProfile, ProviderConfig};
use roko_core::defaults::DEFAULT_REQUEST_TIMEOUT_MS;

use crate::http::{HttpPostError, HttpPoster};
use crate::provider::openai_compat::{
    build_extra_body_params, default_base_url, max_tokens_for_model, openai_wire, resolve_api_key,
    should_use_max_completion_tokens,
};
use crate::provider::{AgentCreationError, AgentOptions, current_safety_layer};
use crate::rate_limit::ProviderRateLimiter;
use crate::tool_loop::LlmBackend;

/// Tail-latency hedging for latency-sensitive requests.
pub mod gemini_native;
pub mod hedged;
pub mod openai_compat;

pub use gemini_native::GeminiNativeBackend;
pub use hedged::HedgedBackend;
pub use openai_compat::OpenAiCompatBackend;

struct SharedHttpPoster {
    inner: Arc<dyn HttpPoster>,
}

#[async_trait]
impl HttpPoster for SharedHttpPoster {
    async fn post_json(
        &self,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
        timeout_ms: u64,
    ) -> Result<String, HttpPostError> {
        self.inner.post_json(url, headers, body, timeout_ms).await
    }
}

/// The OpenAI-compatible client for `model` on `provider`, when its kind
/// speaks the OpenAI wire ([`default_base_url`] names one for it); `None` for
/// any other kind.
///
/// Its URL is the provider's `base_url`, else the kind's default, and
/// `/chat/completions`. Every kind gets the profile's sampling, effort and
/// vendor parameters ([`build_extra_body_params`]) except Perplexity, which
/// takes none of them; Cerebras's small models also get one tool call per turn
/// and `null` content beside tool calls, which its strict API requires.
pub(crate) fn openai_compat_client(
    provider: &ProviderConfig,
    model: &ModelProfile,
    poster: Arc<dyn HttpPoster>,
) -> Result<Option<OpenAiCompatBackend>, AgentCreationError> {
    let Some(default_base_url) = default_base_url(provider.kind) else {
        return Ok(None);
    };
    let mut backend = OpenAiCompatBackend::new(resolve_api_key(provider)?, model.slug.clone())
        .with_provider_id(model.provider.clone())
        .with_base_url(
            provider
                .base_url
                .clone()
                .unwrap_or_else(|| default_base_url.to_string()),
        )
        .with_timeout_ms(provider.timeout_ms.unwrap_or(DEFAULT_REQUEST_TIMEOUT_MS))
        .with_max_tokens(max_tokens_for_model(model))
        .with_extra_headers(provider.extra_headers.clone().unwrap_or_default())
        .with_skip_session_fields(true)
        .with_use_max_completion_tokens(
            model.use_max_completion_tokens || should_use_max_completion_tokens(&model.slug),
        )
        .with_supports_vision(model.supports_vision)
        .with_ttft_timeout_ms(provider.ttft_timeout_ms)
        .with_stream_usage(provider.stream_usage.unwrap_or(true))
        .with_poster(Box::new(SharedHttpPoster { inner: poster }))
        .with_provider_kind(provider.kind)
        // OpenAI's reasoning models reason beside tools only on the
        // Responses API (gap-1ba0ac).
        .with_wire(openai_wire(provider, model));
    if provider.kind != ProviderKind::PerplexityApi {
        backend = backend.with_extra_body_params(build_extra_body_params(provider, model));
    }
    if provider.kind == ProviderKind::CerebrasApi {
        backend = backend
            .with_disable_parallel_tool_calls(true)
            .with_normalize_tool_call_content(true);
    }
    Ok(Some(backend))
}

/// `client` as an agent built from `options` calls through it. Each call says
/// on the agent's live output, as queued, while it waits for a slot at its
/// provider (bug-33a61f), so the stall watchdog and the try's time bound skip
/// the wait; holds one of the run's `max_concurrent` permits for its provider;
/// and takes its requests and tokens a minute from the run's limiter of each
/// provider's `[providers.<id>.limits]`, when the options carry one
/// (`AgentOptions::rate_limiter`), else from the process-wide default.
pub(crate) fn observed_client(
    client: OpenAiCompatBackend,
    options: &AgentOptions,
) -> OpenAiCompatBackend {
    let client = client
        .with_live_output(options.live_output.clone())
        .with_provider_semaphores(options.provider_semaphores.clone());
    match &options.rate_limiter {
        Some(rate_limiter) => client.with_rate_limiter(Arc::clone(rate_limiter)),
        None => client,
    }
}

/// Create the tool-loop backend for a resolved provider + model pair:
/// [`create_observed_openai_compat_backend`] for an agent built with default
/// options.
pub fn create_openai_compat_backend(
    provider: &ProviderConfig,
    model: &ModelProfile,
    poster: Arc<dyn HttpPoster>,
) -> Result<Arc<dyn LlmBackend>, AgentCreationError> {
    create_observed_openai_compat_backend(provider, model, poster, &AgentOptions::default())
}

/// The tool-loop backend of an agent built from `options`: the
/// OpenAI-compatible client ([`openai_compat_client`]) for an OpenAI-wire
/// kind, calling as [`observed_client`] says, and the Anthropic Messages
/// backend for the Anthropic API.
pub fn create_observed_openai_compat_backend(
    provider: &ProviderConfig,
    model: &ModelProfile,
    poster: Arc<dyn HttpPoster>,
    options: &AgentOptions,
) -> Result<Arc<dyn LlmBackend>, AgentCreationError> {
    if let Some(backend) = openai_compat_client(provider, model, Arc::clone(&poster))? {
        return Ok(Arc::new(observed_client(backend, options)));
    }
    match provider.kind {
        ProviderKind::AnthropicApi => {
            crate::provider::anthropic_api::tool_loop::create_tool_loop_backend(
                provider,
                model,
                &AgentOptions::default(),
                Box::new(SharedHttpPoster { inner: poster }),
            )
        }
        ProviderKind::GeminiApi | ProviderKind::GeminiCli => {
            Err(AgentCreationError::MissingConfig(
                "Gemini tool-loop backend is not implemented yet".into(),
            ))
        }
        _ => Err(AgentCreationError::MissingConfig(
            "CLI/ACP backends don't use LlmBackend — they own the tool loop".into(),
        )),
    }
}

/// Like [`create_openai_compat_backend`], but its calls take their requests
/// and tokens a minute from `rate_limiter`, a limiter of each provider's
/// `[providers.<id>.limits]` its caller shares between its calls (roko-acp's
/// session limiter). What rate limits taught about the calls at once each
/// provider takes stays process-wide
/// ([`OpenAiCompatBackend::with_rate_limiter`]).
pub fn create_openai_compat_backend_with_limiter(
    provider: &ProviderConfig,
    model: &ModelProfile,
    poster: Arc<dyn HttpPoster>,
    rate_limiter: Arc<ProviderRateLimiter>,
) -> Result<Arc<dyn LlmBackend>, AgentCreationError> {
    match openai_compat_client(provider, model, Arc::clone(&poster))? {
        Some(backend) => Ok(Arc::new(backend.with_rate_limiter(rate_limiter))),
        // Rate limiting for the other kinds is their backends' own.
        None => create_openai_compat_backend(provider, model, poster),
    }
}

/// Create a provider-selected backend for the shared tool-loop runtime.
///
/// This centralizes the backend choice for the runtime paths that need to
/// select between OpenAI-compatible and Gemini-native HTTP surfaces.
pub fn create_tool_loop_backend(
    provider: &ProviderConfig,
    model: &ModelProfile,
    options: &crate::provider::AgentOptions,
    poster: Arc<dyn HttpPoster>,
) -> Result<Arc<dyn LlmBackend>, AgentCreationError> {
    match provider.kind {
        ProviderKind::OpenAiCompat => create_openai_compat_backend(provider, model, poster),
        ProviderKind::GeminiApi if model.supports_tools && model.tool_format == "gemini_native" => {
            Ok(Arc::new(GeminiNativeBackend::new(
                resolve_api_key(provider)?,
                provider
                    .base_url
                    .as_deref()
                    .unwrap_or("https://generativelanguage.googleapis.com"),
                model.clone(),
                options,
                current_safety_layer().unwrap_or_else(crate::safety::SafetyLayer::with_defaults),
            )))
        }
        ProviderKind::GeminiApi => Err(AgentCreationError::MissingConfig(
            "Gemini native tool-loop backend requires gemini_native tool_format".into(),
        )),
        ProviderKind::AnthropicApi => {
            crate::provider::anthropic_api::tool_loop::create_tool_loop_backend(
                provider,
                model,
                options,
                Box::new(SharedHttpPoster { inner: poster }),
            )
        }
        ProviderKind::ClaudeCli
        | ProviderKind::CodexCli
        | ProviderKind::CursorAcp
        | ProviderKind::CursorCli
        | ProviderKind::GeminiCli => Err(AgentCreationError::MissingConfig(
            "CLI/ACP backends don't use LlmBackend — they own the tool loop".into(),
        )),
        ProviderKind::PerplexityApi | ProviderKind::CerebrasApi => {
            create_openai_compat_backend(provider, model, poster)
        }
        ProviderKind::Hermes | ProviderKind::OpenClaw => {
            // Harness adapters with HTTP transport use OpenAI-compat backend.
            create_openai_compat_backend(provider, model, poster)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translate::{BackendResponse, RenderedTools, SessionState};
    use serde_json::{Value, json};
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;
    use std::thread;
    use std::time::Duration;

    #[derive(Debug)]
    struct CapturedRequest {
        url: String,
        headers: Vec<(String, String)>,
        body: Value,
        timeout_ms: u64,
    }

    struct MockPoster {
        response: String,
        requests: Mutex<Vec<CapturedRequest>>,
    }

    impl MockPoster {
        fn new(response: String) -> Self {
            Self {
                response,
                requests: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl HttpPoster for MockPoster {
        async fn post_json(
            &self,
            url: &str,
            headers: &[(String, String)],
            body: &[u8],
            timeout_ms: u64,
        ) -> Result<String, HttpPostError> {
            let body = serde_json::from_slice(body)
                .map_err(|err| HttpPostError::transport(format!("parse request body: {err}")))?;
            self.requests
                .lock()
                .expect("requests lock")
                .push(CapturedRequest {
                    url: url.to_string(),
                    headers: headers.to_vec(),
                    body,
                    timeout_ms,
                });
            Ok(self.response.clone())
        }
    }

    fn zai_provider() -> ProviderConfig {
        ProviderConfig {
            kind: ProviderKind::OpenAiCompat,
            base_url: Some("https://api.z.ai/api/paas/v4".to_string()),
            api_key_env: Some("PATH".to_string()),
            command: None,
            args: None,
            timeout_ms: Some(90_000),
            ttft_timeout_ms: Some(DEFAULT_TTFT_TIMEOUT_MS),
            connect_timeout_ms: Some(5_000),
            extra_headers: Some(HashMap::from([(
                "X-Test-Header".to_string(),
                "present".to_string(),
            )])),
            max_concurrent: None,
            limits: None,
            require_confirmation: false,
            stream_usage: None,
            billing: None,
        }
    }

    fn glm_5_1_profile() -> ModelProfile {
        ModelProfile {
            provider: "zai".to_string(),
            slug: "glm-5.1".to_string(),
            context_window: 200_000,
            max_output: Some(131_072),
            supports_tools: true,
            supports_thinking: true,
            tool_format: "openai_json".to_string(),
            cost_input_per_m: Some(1.40),
            cost_output_per_m: Some(4.40),
            ..Default::default()
        }
    }

    fn spawn_chat_server(
        response: String,
    ) -> (String, Arc<Mutex<Option<String>>>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("server addr");
        let captured = Arc::new(Mutex::new(None));
        let captured_request = Arc::clone(&captured);

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept request");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("set read timeout");

            let mut buf = Vec::new();
            let mut header_end = None;
            let mut content_length = None;

            loop {
                let mut chunk = [0_u8; 1024];
                let n = stream.read(&mut chunk).expect("read request");
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);

                if header_end.is_none()
                    && let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    let headers = String::from_utf8_lossy(&buf[..pos + 4]);
                    content_length = headers.lines().find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    });
                }

                if let (Some(header_end), Some(content_length)) = (header_end, content_length)
                    && buf.len() >= header_end + content_length
                {
                    break;
                }
            }

            let header_end = header_end.expect("request headers");
            let content_length = content_length.expect("content length");
            let request = String::from_utf8_lossy(&buf[..header_end + content_length]).to_string();
            *captured_request.lock().expect("capture lock") = Some(request);

            let response_bytes = response.as_bytes();
            let wire = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_bytes.len(),
                response
            );
            stream.write_all(wire.as_bytes()).expect("write response");
            stream.flush().expect("flush response");
        });

        (format!("http://{}", addr), captured, handle)
    }

    #[tokio::test]
    async fn create_openai_compat_backend_builds_openai_compat_backend_for_zai() {
        let poster = Arc::new(MockPoster::new(
            json!({
                "choices": [{
                    "message": {
                        "role": "assistant",
                        "content": "done"
                    }
                }]
            })
            .to_string(),
        ));
        let provider = zai_provider();
        let model = glm_5_1_profile();

        let backend = create_openai_compat_backend(&provider, &model, poster.clone())
            .expect("create backend");
        let response = backend
            .send_turn(
                &[json!({ "role": "user", "content": "hi" })],
                &RenderedTools::JsonArray(json!([{
                    "type": "function",
                    "function": {
                        "name": "echo",
                        "description": "echo args",
                        "parameters": {
                            "type": "object",
                            "properties": {}
                        }
                    }
                }])),
                &SessionState::default(),
            )
            .await
            .expect("send turn");

        assert!(matches!(response, BackendResponse::Json(_)));

        let requests = poster.requests.lock().expect("requests lock");
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].url,
            "https://api.z.ai/api/paas/v4/chat/completions"
        );
        assert_eq!(requests[0].timeout_ms, 90_000);
        assert!(
            requests[0].headers.iter().any(|(name, value)| {
                name.eq_ignore_ascii_case("authorization") && value.starts_with("Bearer ")
            }),
            "expected authorization header"
        );
        assert!(
            requests[0].headers.iter().any(|(name, value)| {
                name.eq_ignore_ascii_case("x-test-header") && value == "present"
            }),
            "expected extra header"
        );
        assert_eq!(requests[0].body["model"], "glm-5.1");
        assert_eq!(requests[0].body["max_tokens"], 131_072);
        assert_eq!(requests[0].body["thinking"]["type"], "enabled");
        assert_eq!(requests[0].body["thinking"]["clear_thinking"], true);
        assert_eq!(requests[0].body["tool_stream"], true);
        assert_eq!(requests[0].body["tools"][0]["function"]["name"], "echo");
    }

    /// bug-02d5ad: the Hermes and OpenClaw kinds get the chat completions
    /// backend, where they used to recurse into this factory without end.
    #[tokio::test]
    async fn openai_compat_backend_for_hermes_and_openclaw_speaks_chat_completions() {
        for kind in [ProviderKind::Hermes, ProviderKind::OpenClaw] {
            let poster = Arc::new(MockPoster::new(
                json!({
                    "choices": [{
                        "message": {
                            "role": "assistant",
                            "content": "done"
                        }
                    }]
                })
                .to_string(),
            ));
            let provider = ProviderConfig {
                kind,
                ..zai_provider()
            };

            let backend =
                create_openai_compat_backend(&provider, &glm_5_1_profile(), poster.clone())
                    .expect("create backend");
            backend
                .send_turn(
                    &[json!({ "role": "user", "content": "hi" })],
                    &RenderedTools::JsonArray(json!([])),
                    &SessionState::default(),
                )
                .await
                .expect("send turn");

            let requests = poster.requests.lock().expect("requests lock");
            assert_eq!(requests.len(), 1, "{kind:?}");
            assert_eq!(
                requests[0].url, "https://api.z.ai/api/paas/v4/chat/completions",
                "{kind:?}"
            );
        }
    }

    /// backlog 2101: the factory's backend asks for usage on a streaming
    /// request, unless the provider sets `stream_usage = false`.
    #[tokio::test]
    async fn provider_stream_usage_opt_out_reaches_the_request() {
        for (stream_usage, asks) in [(None, true), (Some(false), false)] {
            let (base_url, captured, handle) = spawn_chat_server("data: [DONE]\n\n".to_string());
            let provider = ProviderConfig {
                base_url: Some(base_url),
                api_key_env: None,
                stream_usage,
                ..zai_provider()
            };
            let backend = create_openai_compat_backend(
                &provider,
                &glm_5_1_profile(),
                Arc::new(MockPoster::new(String::new())),
            )
            .expect("create backend");
            let _events = backend
                .stream_turn(
                    &[json!({ "role": "user", "content": "hi" })],
                    &RenderedTools::JsonArray(json!([])),
                    &SessionState::default(),
                    &crate::tool_loop::TurnConfig::default(),
                )
                .await
                .expect("stream turn");
            handle.join().expect("server thread");

            let request = captured
                .lock()
                .expect("capture lock")
                .clone()
                .expect("captured request");
            let (_, body) = request.split_once("\r\n\r\n").expect("request body");
            let body: Value = serde_json::from_str(body).expect("request body json");
            assert_eq!(body["stream"], true, "{stream_usage:?}");
            assert_eq!(
                body.pointer("/stream_options/include_usage") == Some(&Value::Bool(true)),
                asks,
                "{stream_usage:?}: {body}"
            );
        }
    }

    #[tokio::test]
    async fn create_tool_loop_backend_routes_gemini_native_models_to_generate_content() {
        let response = json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{ "text": "native ok" }]
                },
                "finishReason": "STOP"
            }]
        })
        .to_string();
        let (base_url, captured, handle) = spawn_chat_server(response);
        let expected_base_url = base_url.clone();
        let provider = ProviderConfig {
            kind: ProviderKind::GeminiApi,
            base_url: Some(base_url),
            api_key_env: None,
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
        };
        let model = ModelProfile {
            provider: "gemini".to_string(),
            slug: "gemini-2.5-pro".to_string(),
            context_window: 1_048_576,
            compact_at_tokens: None,
            max_output: Some(65_536),
            supports_tools: true,
            supports_thinking: true,
            supports_vision: false,
            supports_web_search: false,
            supports_mcp_tools: false,
            supports_partial: false,
            supports_grounding: false,
            supports_code_execution: false,
            supports_caching: false,
            provider_routing: None,
            tool_format: "gemini_native".to_string(),
            cost_input_per_m: None,
            cost_output_per_m: None,
            cost_input_per_m_high: None,
            cost_output_per_m_high: None,
            cost_cache_read_per_m: None,
            cost_cache_write_per_m: None,
            thinking_level: Some("low".to_string()),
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
        };
        let backend = create_tool_loop_backend(
            &provider,
            &model,
            &crate::provider::AgentOptions::default(),
            Arc::new(MockPoster::new("{}".to_string())),
        )
        .expect("create gemini tool-loop backend");

        let response = backend
            .send_turn(
                &[json!({ "role": "user", "content": "hi" })],
                &RenderedTools::JsonArray(json!([])),
                &SessionState::default(),
            )
            .await
            .expect("send turn");

        assert!(matches!(response, BackendResponse::Json(_)));

        let request = captured
            .lock()
            .expect("capture lock")
            .clone()
            .expect("captured request");
        assert!(
            request.starts_with("POST /v1beta/models/gemini-2.5-pro:generateContent HTTP/1.1"),
            "unexpected request line: {request}"
        );
        assert!(
            request.contains(&expected_base_url.replace("http://", "host: ")),
            "expected host header for {expected_base_url}: {request}"
        );
        assert!(
            request.contains("\"text\":\"hi\""),
            "expected prompt payload in request: {request}"
        );

        handle.join().expect("server thread");
    }

    // ─── A provider's requests and tokens a minute (gap-fd15bb) ───────────

    /// [`zai_provider`] at an endpoint of its own, `endpoint`, with `limits`.
    /// What a rate limit teaches about an endpoint's calls at once is
    /// process-wide, so no other test's refusals hold these calls.
    fn provider_at(
        endpoint: &str,
        limits: Option<roko_core::config::provider::ProviderLimits>,
    ) -> ProviderConfig {
        ProviderConfig {
            base_url: Some(format!("http://{endpoint}.invalid/v1")),
            extra_headers: None,
            limits,
            ..zai_provider()
        }
    }

    /// [`glm_5_1_profile`] on the provider `id`.
    fn profile_on(id: &str) -> ModelProfile {
        ModelProfile {
            provider: id.to_string(),
            ..glm_5_1_profile()
        }
    }

    /// The limiter of `provider`'s limits a run builds for its agents, as
    /// `SharedAgentFactory` does, with `provider` configured as `id`.
    fn run_limiter(id: &str, provider: &ProviderConfig) -> Arc<ProviderRateLimiter> {
        let configs = HashMap::from([(id.to_string(), provider.clone())]);
        Arc::new(ProviderRateLimiter::from_provider_configs(
            roko_core::defaults::DEFAULT_PROVIDER_RPM,
            configs.iter(),
        ))
    }

    /// Options of an agent whose live output goes to the returned receiver,
    /// with the run's `rate_limiter`, if any.
    fn observed_options(
        rate_limiter: Option<Arc<ProviderRateLimiter>>,
    ) -> (
        AgentOptions,
        tokio::sync::mpsc::Receiver<crate::live_output::LiveAgentEvent>,
    ) {
        let (sink, said) = tokio::sync::mpsc::channel(64);
        let options = AgentOptions {
            rate_limiter,
            live_output: Some(crate::live_output::LiveOutput {
                sink,
                trusted: true,
            }),
            ..AgentOptions::default()
        };
        (options, said)
    }

    fn answer() -> String {
        json!({
            "choices": [{
                "message": { "role": "assistant", "content": "done" }
            }],
            "usage": { "prompt_tokens": 100, "completion_tokens": 20 }
        })
        .to_string()
    }

    async fn send(backend: &dyn LlmBackend) {
        backend
            .send_turn(
                &[json!({ "role": "user", "content": "hi" })],
                &RenderedTools::JsonArray(json!([])),
                &SessionState::default(),
            )
            .await
            .expect("send turn");
    }

    /// Send `calls` calls through `backend`, which all go out at once: none
    /// waits for a slot, so none says so on the agent's live output (`said`).
    async fn calls_go_out_at_once(
        backend: &dyn LlmBackend,
        said: &mut tokio::sync::mpsc::Receiver<crate::live_output::LiveAgentEvent>,
        calls: u32,
    ) {
        tokio::time::timeout(Duration::from_secs(5), async {
            for _ in 0..calls {
                send(backend).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{calls} calls go out at once"));
        assert!(said.try_recv().is_err(), "no call waited for a slot");
    }

    /// Send `rpm` calls through `backend`, which go out at once, and one
    /// more, which waits for its slot, said on the agent's live output
    /// (`said`) as queued, then goes out when its slot comes, `60 / rpm`
    /// seconds after the first. The `rpm` calls take a few milliseconds.
    async fn the_call_past_rpm_waits_queued(
        backend: Arc<dyn LlmBackend>,
        poster: &MockPoster,
        said: &mut tokio::sync::mpsc::Receiver<crate::live_output::LiveAgentEvent>,
        rpm: u32,
    ) {
        use crate::live_output::LiveAgentEvent;

        calls_go_out_at_once(backend.as_ref(), said, rpm).await;
        let past_rpm = tokio::spawn(async move { send(backend.as_ref()).await });
        let first = tokio::time::timeout(Duration::from_secs(5), said.recv())
            .await
            .expect("the call past them says it waits")
            .expect("the live output is open");
        assert!(
            matches!(first, LiveAgentEvent::Queued { waiting: true }),
            "{first:?}"
        );
        let sent = || poster.requests.lock().expect("requests lock").len();
        assert_eq!(sent(), rpm as usize, "the call past them waits unsent");
        tokio::time::timeout(Duration::from_secs(5), past_rpm)
            .await
            .expect("its slot comes")
            .expect("the call's task");
        assert_eq!(sent(), rpm as usize + 1);
        let mut last = first;
        while let Ok(event) = said.try_recv() {
            last = event;
        }
        assert!(
            matches!(last, LiveAgentEvent::Queued { waiting: false }),
            "the wait ends on the live output: {last:?}"
        );
    }

    /// gap-fd15bb: an OpenAI-compatible call takes its requests a minute from
    /// its run's limiter of the provider's `[providers.<id>.limits]`, not
    /// from the process-wide default of 60. A provider configured with
    /// `rpm = 30`, as a free tier is, takes 30 calls at once and holds the
    /// 31st, said on the agent's live output as queued, until its slot comes
    /// two seconds after the first; one configured with `rpm = 600` takes 100
    /// at once.
    #[tokio::test]
    async fn an_openai_compatible_call_takes_its_providers_configured_rpm() {
        for (id, endpoint, rpm) in [
            ("free_tier_api", "free-tier", 30),
            ("big_account_api", "big-account", 600),
        ] {
            let provider = provider_at(
                endpoint,
                Some(roko_core::config::provider::ProviderLimits {
                    rpm,
                    ..Default::default()
                }),
            );
            let (options, mut said) = observed_options(Some(run_limiter(id, &provider)));
            let poster = Arc::new(MockPoster::new(answer()));
            let backend = create_observed_openai_compat_backend(
                &provider,
                &profile_on(id),
                poster.clone(),
                &options,
            )
            .expect("create backend");

            if rpm < roko_core::defaults::DEFAULT_PROVIDER_RPM {
                the_call_past_rpm_waits_queued(backend, &poster, &mut said, rpm).await;
            } else {
                calls_go_out_at_once(backend.as_ref(), &mut said, 100).await;
            }
        }
    }

    /// gap-fd15bb: a provider without `limits` takes the default 60 requests a
    /// minute, from its run's limiter, and from the process-wide default when
    /// its agent was built outside a run: the 61st call waits for its slot,
    /// said on the agent's live output as queued, and goes out a second
    /// later.
    #[tokio::test]
    async fn an_openai_compatible_provider_without_limits_takes_the_default_rpm() {
        for (id, endpoint, in_a_run) in [
            ("default_rpm_in_a_run_api", "default-rpm-in-a-run", true),
            (
                "default_rpm_outside_a_run_api",
                "default-rpm-outside",
                false,
            ),
        ] {
            let provider = provider_at(endpoint, None);
            let (options, mut said) =
                observed_options(in_a_run.then(|| run_limiter(id, &provider)));
            let poster = Arc::new(MockPoster::new(answer()));
            let backend = create_observed_openai_compat_backend(
                &provider,
                &profile_on(id),
                poster.clone(),
                &options,
            )
            .expect("create backend");

            the_call_past_rpm_waits_queued(
                backend,
                &poster,
                &mut said,
                roko_core::defaults::DEFAULT_PROVIDER_RPM,
            )
            .await;
        }
    }

    /// gap-fd15bb: the tokens an OpenAI-compatible call reports, answered
    /// whole or streamed, count toward its provider's tokens a minute on its
    /// run's limiter.
    #[tokio::test]
    async fn an_openai_compatible_call_counts_its_tokens_on_its_run_limiter() {
        use futures::StreamExt as _;

        let id = "counted_tokens_api";
        let provider = provider_at(
            "counted-tokens",
            Some(roko_core::config::provider::ProviderLimits {
                rpm: 600,
                tpm: 100_000,
                ..Default::default()
            }),
        );
        let limiter = run_limiter(id, &provider);
        let (options, _said) = observed_options(Some(Arc::clone(&limiter)));
        let answered = create_observed_openai_compat_backend(
            &provider,
            &profile_on(id),
            Arc::new(MockPoster::new(answer())),
            &options,
        )
        .expect("create backend");
        send(answered.as_ref()).await;
        assert_eq!(limiter.current_tpm(id), 120, "100 in, 20 out");

        let chunks = [
            json!({ "choices": [{ "delta": { "content": "done" }, "finish_reason": "stop" }] }),
            json!({ "choices": [], "usage": { "prompt_tokens": 30, "completion_tokens": 5 } }),
        ];
        let sse: String = chunks
            .iter()
            .map(|chunk| format!("data: {chunk}\n\n"))
            .chain(std::iter::once("data: [DONE]\n\n".to_string()))
            .collect();
        let (base_url, _request, handle) = spawn_chat_server(sse);
        let streaming = ProviderConfig {
            base_url: Some(format!("{base_url}/counted-tokens/v1")),
            ..provider
        };
        let streamed = create_observed_openai_compat_backend(
            &streaming,
            &profile_on(id),
            Arc::new(MockPoster::new(String::new())),
            &options,
        )
        .expect("create backend");
        let events: Vec<_> = streamed
            .stream_turn(
                &[json!({ "role": "user", "content": "hi" })],
                &RenderedTools::JsonArray(json!([])),
                &SessionState::default(),
                &crate::tool_loop::TurnConfig::default(),
            )
            .await
            .expect("stream turn")
            .collect()
            .await;
        handle.join().expect("server thread");
        assert!(events.iter().all(Result::is_ok), "{events:?}");
        assert_eq!(limiter.current_tpm(id), 155, "and 30 in, 5 out");
    }
}
