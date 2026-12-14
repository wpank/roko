//! `PerplexityChatAgent` — Perplexity Sonar chat completions with search extensions.
//!
//! Calls `{base_url}/chat/completions` through roko's OpenAI-compatible client
//! ([`OpenAiCompatLlmBackend`], with its shared rate limiter, concurrency
//! permits and HTTP failure classifier), Perplexity's search parameters in the
//! request body, and preserves citations, search results, and annotations in
//! the output signal's `"pplx_meta"` tag (JSON-serialised [`PerplexityMetadata`]).
//!
//! [`PerplexityMetadata`]: crate::perplexity::types::PerplexityMetadata

use crate::agent::{Agent, AgentResult};
use crate::openai_compat_backend::OpenAiCompatLlmBackend;
use crate::perplexity::types::SearchOptions;
use crate::perplexity::wire::{answer_error, parse_pplx_meta, search_body};
use crate::tool_loop::LlmBackend;
use crate::translate::openai::parse_usage_observation;
use crate::translate::{BackendResponse, RenderedTools, SessionState};
use crate::usage::UsageObservation;
use async_trait::async_trait;
use roko_core::{Body, Context, Kind, Provenance, Signal};
use serde_json::{Value, json};
use std::time::Instant;

/// Perplexity Sonar chat agent with search-grounded completions, for a model
/// that calls no tools.
///
/// - Sends Perplexity search options (`search_domain_filter`,
///   `search_recency_filter`, `web_search_options`, etc.) with the request.
/// - Parses `citations`, `search_results`, and per-message `annotations`
///   from the response and stores them in the output signal's `"pplx_meta"` tag.
pub struct PerplexityChatAgent {
    /// The OpenAI-compatible client the call goes through.
    client: OpenAiCompatLlmBackend,
    model_slug: String,
    system_prompt: Option<String>,
    name: String,
}

impl PerplexityChatAgent {
    /// An agent whose call goes through `client`, configured for the model
    /// `model_slug` on Perplexity.
    #[must_use]
    pub fn new(
        client: OpenAiCompatLlmBackend,
        model_slug: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        Self {
            client,
            model_slug: model_slug.into(),
            system_prompt: None,
            name: name.into(),
        }
    }

    /// Override Perplexity search options (domain filters, recency, mode, etc.).
    #[must_use]
    pub fn with_search_options(self, options: SearchOptions) -> Self {
        Self {
            client: self.client.with_extra_body_params(search_body(&options)),
            ..self
        }
    }

    /// Set the system prompt injected before user messages.
    #[must_use]
    pub fn with_system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.system_prompt = Some(prompt.into());
        self
    }

    /// The request's messages: the system prompt, when set, and the prompt.
    fn messages(&self, prompt_text: &str) -> Vec<Value> {
        let mut messages: Vec<Value> = Vec::new();
        if let Some(ref sys) = self.system_prompt {
            messages.push(json!({ "role": "system", "content": sys }));
        }
        messages.push(json!({ "role": "user", "content": prompt_text }));
        messages
    }

    fn failure(&self, input: &Signal, reason: String, started: &Instant) -> AgentResult {
        let wall_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let output = input
            .derive(Kind::AgentOutput, Body::text(reason))
            .provenance(Provenance::agent(&self.name))
            .tag("agent", &self.name)
            .tag("failed", "true")
            .build();
        AgentResult::fail(output).with_usage_obs(UsageObservation {
            wall_ms,
            ..Default::default()
        })
    }
}

#[async_trait]
impl Agent for PerplexityChatAgent {
    async fn run(&self, input: &Signal, _ctx: &Context) -> AgentResult {
        let started = Instant::now();

        let prompt_text = match input.body.as_text() {
            Ok(s) => s.to_string(),
            Err(_) => match serde_json::to_string(&input.body) {
                Ok(s) => s,
                Err(e) => {
                    return self.failure(
                        input,
                        format!("input body not readable as text or json: {e}"),
                        &started,
                    );
                }
            },
        };

        let answer = self
            .client
            .send_turn(
                &self.messages(&prompt_text),
                &RenderedTools::JsonArray(json!([])),
                &SessionState::default(),
            )
            .await;
        let parsed = match answer {
            Ok(BackendResponse::Json(parsed)) => parsed,
            Ok(_) => {
                return self.failure(input, "answer was not JSON".to_string(), &started);
            }
            Err(error) => return self.failure(input, error.to_string(), &started),
        };

        if let Some(error) = answer_error(&parsed) {
            return self.failure(input, error, &started);
        }

        let content = parsed
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str);
        let content = match content {
            Some(c) => c.to_string(),
            None => {
                return self.failure(
                    input,
                    "response missing choices[0].message.content".to_string(),
                    &started,
                );
            }
        };

        let pplx_meta = parse_pplx_meta(&parsed);
        let meta_json = serde_json::to_string(&pplx_meta).unwrap_or_default();

        let wall_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let mut usage_obs = parse_usage_observation(&parsed);
        usage_obs.wall_ms = wall_ms;

        let out_signal = input
            .derive(Kind::AgentOutput, Body::text(&content))
            .provenance(Provenance::agent(&self.name))
            .tag("agent", &self.name)
            .tag("model", &self.model_slug)
            .tag("pplx_meta", &meta_json)
            .build();

        AgentResult::ok(out_signal).with_usage_obs(usage_obs)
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

#[cfg(test)]
#[allow(clippy::disallowed_types)]
mod tests {
    use super::*;
    use crate::PerplexityMetadata;
    use crate::http::{HttpPostError, HttpPoster};
    use std::sync::{Arc, Mutex};

    /// The OpenAI-compatible client for `model_slug` at `base_url`, posting
    /// through `poster`.
    fn client(
        poster: Box<dyn HttpPoster>,
        base_url: &str,
        model_slug: &str,
    ) -> OpenAiCompatLlmBackend {
        OpenAiCompatLlmBackend::new("pplx-key", model_slug)
            .with_base_url(base_url)
            .with_poster(poster)
    }

    #[derive(Clone, Debug, Default)]
    struct Captured {
        url: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    struct MockPoster {
        captured: Arc<Mutex<Option<Captured>>>,
        response: Result<String, HttpPostError>,
    }

    impl MockPoster {
        fn ok(body: impl Into<String>) -> (Self, Arc<Mutex<Option<Captured>>>) {
            let captured = Arc::new(Mutex::new(None));
            (
                Self {
                    captured: captured.clone(),
                    response: Ok(body.into()),
                },
                captured,
            )
        }

        fn err(msg: impl Into<String>) -> (Self, Arc<Mutex<Option<Captured>>>) {
            let captured = Arc::new(Mutex::new(None));
            let m: String = msg.into();
            let err = m
                .strip_prefix("http ")
                .and_then(|rest| {
                    let (code, tail) = rest.split_once(':')?;
                    let code: u16 = code.trim().parse().ok()?;
                    Some(HttpPostError::http(code, tail.trim_start()))
                })
                .unwrap_or_else(|| HttpPostError::transport(m));
            (
                Self {
                    captured: captured.clone(),
                    response: Err(err),
                },
                captured,
            )
        }
    }

    #[async_trait]
    impl HttpPoster for MockPoster {
        async fn post_json(
            &self,
            url: &str,
            headers: &[(String, String)],
            body: &[u8],
            _timeout_ms: u64,
        ) -> Result<String, HttpPostError> {
            *self.captured.lock().expect("lock mock captured") = Some(Captured {
                url: url.to_string(),
                headers: headers.to_vec(),
                body: body.to_vec(),
            });
            self.response.clone()
        }
    }

    fn prompt(text: &str) -> Signal {
        Signal::builder(Kind::Prompt).body(Body::text(text)).build()
    }

    fn agent_with(poster: Box<dyn HttpPoster>) -> PerplexityChatAgent {
        PerplexityChatAgent::new(
            client(poster, "https://api.perplexity.ai", "sonar"),
            "sonar",
            "perplexity:sonar",
        )
    }

    fn canned_ok(content: &str) -> String {
        json!({
            "id": "resp-test",
            "model": "sonar",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": content },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 }
        })
        .to_string()
    }

    fn canned_with_citations(content: &str) -> String {
        json!({
            "id": "resp-cite",
            "model": "sonar",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": content,
                    "annotations": [
                        {
                            "start_index": 0,
                            "end_index": 10,
                            "title": "Paper Title",
                            "url": "https://example.com/paper"
                        }
                    ]
                },
                "finish_reason": "stop"
            }],
            "citations": [
                "https://example.com/paper",
                "https://example.com/other"
            ],
            "search_results": [
                {
                    "url": "https://example.com/paper",
                    "title": "Paper Title",
                    "content": "Abstract text here",
                    "date": "2024-01-01",
                    "last_updated": null
                }
            ],
            "related_questions": ["What is this about?"],
            "usage": { "prompt_tokens": 20, "completion_tokens": 10, "total_tokens": 30 }
        })
        .to_string()
    }

    // ── Core behaviour ────────────────────────────────────────────────────────

    #[tokio::test]
    async fn perplexity_chat_agent_successful_response_produces_agent_output() {
        let (mock, _) = MockPoster::ok(canned_ok("hello from perplexity"));
        let agent = agent_with(Box::new(mock));
        let result = agent.run(&prompt("hi"), &Context::now()).await;
        assert!(result.success);
        assert_eq!(result.output.kind, Kind::AgentOutput);
        assert_eq!(
            result.output.body.as_text().expect("text body"),
            "hello from perplexity"
        );
        assert_eq!(result.output.tag("model"), Some("sonar"));
    }

    #[tokio::test]
    async fn perplexity_chat_agent_citations_preserved_in_pplx_meta_tag() {
        let (mock, _) = MockPoster::ok(canned_with_citations("answer with citations"));
        let agent = agent_with(Box::new(mock));
        let result = agent
            .run(&prompt("research question"), &Context::now())
            .await;
        assert!(result.success);

        let meta_json = result
            .output
            .tag("pplx_meta")
            .expect("pplx_meta tag must be present");

        let meta: PerplexityMetadata =
            serde_json::from_str(meta_json).expect("pplx_meta must be valid JSON");

        assert_eq!(meta.citations.len(), 2);
        assert_eq!(meta.citations[0], "https://example.com/paper");
        assert_eq!(meta.citations[1], "https://example.com/other");
    }

    #[tokio::test]
    async fn perplexity_chat_agent_search_results_preserved_in_pplx_meta_tag() {
        let (mock, _) = MockPoster::ok(canned_with_citations("answer"));
        let agent = agent_with(Box::new(mock));
        let result = agent.run(&prompt("q"), &Context::now()).await;
        assert!(result.success);

        let meta: PerplexityMetadata =
            serde_json::from_str(result.output.tag("pplx_meta").expect("pplx_meta tag"))
                .expect("valid JSON");

        assert_eq!(meta.search_results.len(), 1);
        assert_eq!(meta.search_results[0].title, "Paper Title");
        assert_eq!(meta.search_results[0].url, "https://example.com/paper");
        assert_eq!(meta.search_results[0].date, Some("2024-01-01".to_string()));
        assert!(meta.search_results[0].last_updated.is_none());
    }

    #[tokio::test]
    async fn perplexity_chat_agent_annotations_preserved_in_pplx_meta_tag() {
        let (mock, _) = MockPoster::ok(canned_with_citations("answer"));
        let agent = agent_with(Box::new(mock));
        let result = agent.run(&prompt("q"), &Context::now()).await;
        assert!(result.success);

        let meta: PerplexityMetadata =
            serde_json::from_str(result.output.tag("pplx_meta").expect("pplx_meta tag"))
                .expect("valid JSON");

        assert_eq!(meta.annotations.len(), 1);
        assert_eq!(meta.annotations[0].start_index, 0);
        assert_eq!(meta.annotations[0].end_index, 10);
        assert_eq!(meta.annotations[0].title, "Paper Title");
    }

    #[tokio::test]
    async fn perplexity_chat_agent_empty_pplx_meta_when_no_citations() {
        let (mock, _) = MockPoster::ok(canned_ok("plain answer"));
        let agent = agent_with(Box::new(mock));
        let result = agent.run(&prompt("q"), &Context::now()).await;
        assert!(result.success);

        let meta: PerplexityMetadata =
            serde_json::from_str(result.output.tag("pplx_meta").expect("pplx_meta tag"))
                .expect("valid JSON");

        assert!(meta.citations.is_empty());
        assert!(meta.search_results.is_empty());
        assert!(meta.annotations.is_empty());
    }

    #[tokio::test]
    async fn perplexity_chat_agent_usage_is_parsed() {
        use crate::usage::UsageSource;

        let (mock, _) = MockPoster::ok(canned_ok("ok"));
        let agent = agent_with(Box::new(mock));
        let result = agent.run(&prompt("x"), &Context::now()).await;
        assert!(result.success);
        assert_eq!(result.usage.input_tokens, 10);
        assert_eq!(result.usage.output_tokens, 5);

        let obs = result.usage_obs.expect("usage_obs populated");
        assert_eq!(obs.source, UsageSource::ProviderReported);
        assert_eq!(obs.input_tokens, Some(10));
        assert_eq!(obs.output_tokens, Some(5));
    }

    #[tokio::test]
    async fn perplexity_chat_agent_missing_usage_block_keeps_observation_unknown() {
        use crate::usage::UsageSource;

        let body = json!({
            "id": "resp-no-usage",
            "model": "sonar",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "ok" },
                "finish_reason": "stop"
            }]
        })
        .to_string();
        let (mock, _) = MockPoster::ok(body);
        let agent = agent_with(Box::new(mock));
        let result = agent.run(&prompt("x"), &Context::now()).await;
        assert!(result.success);

        let obs = result.usage_obs.expect("usage_obs populated");
        assert_eq!(obs.source, UsageSource::Unknown);
        assert_eq!(obs.input_tokens, None);
        assert_eq!(obs.output_tokens, None);
        assert_eq!(obs.cache_read_tokens, None);
    }

    #[tokio::test]
    async fn perplexity_chat_agent_explicit_zero_usage_kept_distinct_from_unknown() {
        use crate::usage::UsageSource;

        let body = json!({
            "id": "resp-zero-usage",
            "model": "sonar",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "ok" },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0 }
        })
        .to_string();
        let (mock, _) = MockPoster::ok(body);
        let agent = agent_with(Box::new(mock));
        let result = agent.run(&prompt("x"), &Context::now()).await;
        assert!(result.success);

        let obs = result.usage_obs.expect("usage_obs populated");
        assert_eq!(obs.source, UsageSource::ProviderReported);
        assert_eq!(obs.input_tokens, Some(0));
        assert_eq!(obs.output_tokens, Some(0));
    }

    // ── Search option injection ────────────────────────────────────────────────

    #[tokio::test]
    async fn perplexity_chat_agent_search_options_injected_into_request_body() {
        let (mock, captured) = MockPoster::ok(canned_ok("ok"));
        let opts = SearchOptions {
            search_recency_filter: Some("week".to_string()),
            search_mode: Some("academic".to_string()),
            search_context_size: Some("high".to_string()),
            return_images: Some(false),
            ..Default::default()
        };
        let agent = PerplexityChatAgent::new(
            client(Box::new(mock), "https://api.perplexity.ai", "sonar-pro"),
            "sonar-pro",
            "perplexity:sonar-pro",
        )
        .with_search_options(opts);

        let _ = agent.run(&prompt("x"), &Context::now()).await;
        let c = captured.lock().expect("lock").clone().expect("captured");
        let body: Value = serde_json::from_slice(&c.body).expect("body is json");

        assert_eq!(body["model"], "sonar-pro");
        assert_eq!(body["search_recency_filter"], "week");
        assert_eq!(body["search_mode"], "academic");
        assert_eq!(body["web_search_options"]["search_context_size"], "high");
        assert_eq!(body["return_images"], false);
    }

    #[tokio::test]
    async fn perplexity_chat_agent_domain_filter_injected() {
        let (mock, captured) = MockPoster::ok(canned_ok("ok"));
        let opts = SearchOptions {
            search_domain_filter: Some(vec!["arxiv.org".to_string(), "nature.com".to_string()]),
            ..Default::default()
        };
        let agent = PerplexityChatAgent::new(
            client(Box::new(mock), "https://api.perplexity.ai", "sonar"),
            "sonar",
            "perplexity:sonar",
        )
        .with_search_options(opts);

        let _ = agent.run(&prompt("x"), &Context::now()).await;
        let c = captured.lock().expect("lock").clone().expect("captured");
        let body: Value = serde_json::from_slice(&c.body).expect("body is json");
        let filter = body["search_domain_filter"].as_array().expect("array");
        assert_eq!(filter.len(), 2);
        assert_eq!(filter[0], "arxiv.org");
        assert_eq!(filter[1], "nature.com");
    }

    #[tokio::test]
    async fn perplexity_chat_agent_system_prompt_injected_as_first_message() {
        let (mock, captured) = MockPoster::ok(canned_ok("ok"));
        let agent = PerplexityChatAgent::new(
            client(Box::new(mock), "https://api.perplexity.ai", "sonar"),
            "sonar",
            "perplexity:sonar",
        )
        .with_system_prompt("You are a research assistant.");

        let _ = agent.run(&prompt("x"), &Context::now()).await;
        let c = captured.lock().expect("lock").clone().expect("captured");
        let body: Value = serde_json::from_slice(&c.body).expect("body is json");
        let msgs = body["messages"].as_array().expect("messages");
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0]["role"], "system");
        assert_eq!(msgs[0]["content"], "You are a research assistant.");
        assert_eq!(msgs[1]["role"], "user");
    }

    #[tokio::test]
    async fn perplexity_chat_agent_no_system_prompt_sends_single_user_message() {
        let (mock, captured) = MockPoster::ok(canned_ok("ok"));
        let agent = agent_with(Box::new(mock));
        let _ = agent.run(&prompt("hello"), &Context::now()).await;
        let c = captured.lock().expect("lock").clone().expect("captured");
        let body: Value = serde_json::from_slice(&c.body).expect("body is json");
        let msgs = body["messages"].as_array().expect("messages");
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["role"], "user");
        assert_eq!(msgs[0]["content"], "hello");
    }

    // ── Error handling ────────────────────────────────────────────────────────

    /// A 401 reads as an auth failure, classified by the client's one HTTP
    /// failure rule.
    #[tokio::test]
    async fn perplexity_chat_agent_http_401_is_failure() {
        let (mock, _) = MockPoster::err("http 401: unauthorized");
        let agent = agent_with(Box::new(mock));
        let result = agent.run(&prompt("x"), &Context::now()).await;
        assert!(!result.success);
        assert_eq!(result.output.tag("failed"), Some("true"));
        let text = result.output.body.as_text().expect("text");
        assert!(
            text.contains(crate::provider::error_classify::AUTH_FAILURE_MARKER),
            "{text}"
        );
    }

    #[tokio::test]
    async fn perplexity_chat_agent_api_error_object_is_failure() {
        let body = json!({
            "error": { "message": "model not found", "type": "not_found" }
        })
        .to_string();
        let (mock, _) = MockPoster::ok(body);
        let agent = agent_with(Box::new(mock));
        let result = agent.run(&prompt("x"), &Context::now()).await;
        assert!(!result.success);
        assert!(
            result
                .output
                .body
                .as_text()
                .expect("text")
                .contains("model not found")
        );
    }

    #[tokio::test]
    async fn perplexity_chat_agent_malformed_json_is_failure() {
        let (mock, _) = MockPoster::ok("not { valid json");
        let agent = agent_with(Box::new(mock));
        let result = agent.run(&prompt("x"), &Context::now()).await;
        assert!(!result.success);
        assert!(
            result
                .output
                .body
                .as_text()
                .expect("text")
                .contains("parse response")
        );
    }

    #[tokio::test]
    async fn perplexity_chat_agent_missing_choices_is_failure() {
        let body = json!({ "id": "x", "model": "sonar" }).to_string();
        let (mock, _) = MockPoster::ok(body);
        let agent = agent_with(Box::new(mock));
        let result = agent.run(&prompt("x"), &Context::now()).await;
        assert!(!result.success);
        assert!(
            result
                .output
                .body
                .as_text()
                .expect("text")
                .contains("missing choices")
        );
    }

    // ── Wire details ──────────────────────────────────────────────────────────

    #[tokio::test]
    async fn perplexity_chat_agent_bearer_header_is_set() {
        let (mock, captured) = MockPoster::ok(canned_ok("ok"));
        let agent = agent_with(Box::new(mock));
        let _ = agent.run(&prompt("x"), &Context::now()).await;
        let c = captured.lock().expect("lock").clone().expect("captured");
        let auth = c
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("Authorization"))
            .map(|(_, v)| v.clone())
            .expect("Authorization header");
        assert_eq!(auth, "Bearer pplx-key");
    }

    #[tokio::test]
    async fn perplexity_chat_agent_endpoint_uses_base_url() {
        for base_url in ["https://api.perplexity.ai", "https://api.perplexity.ai/"] {
            let (mock, captured) = MockPoster::ok(canned_ok("ok"));
            let agent = PerplexityChatAgent::new(
                client(Box::new(mock), base_url, "sonar"),
                "sonar",
                "perplexity:sonar",
            );
            let _ = agent.run(&prompt("x"), &Context::now()).await;
            let c = captured.lock().expect("lock").clone().expect("captured");
            assert_eq!(c.url, "https://api.perplexity.ai/chat/completions");
        }
    }

    #[test]
    fn perplexity_chat_agent_name_is_returned() {
        let agent = PerplexityChatAgent::new(
            OpenAiCompatLlmBackend::new("k", "sonar"),
            "sonar",
            "my-pplx-agent",
        );
        assert_eq!(agent.name(), "my-pplx-agent");
        assert!(!agent.supports_streaming());
    }
}
