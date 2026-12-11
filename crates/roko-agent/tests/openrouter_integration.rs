#![allow(missing_docs)]

//! OpenRouter through the OpenAI-compatible client: the request goes to the
//! provider's `base_url` and `/chat/completions` with the provider's extra
//! headers, and a model's `provider_routing` rides in the body as
//! OpenRouter's `provider` object.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use roko_agent::http::{HttpPostError, HttpPoster};
use roko_agent::tool_loop::backends::create_openai_compat_backend;
use roko_agent::translate::openai::parse_glm_metadata;
use roko_agent::translate::{BackendResponse, ChatResponse, RenderedTools, SessionState};
use roko_core::agent::ProviderKind;
use roko_core::config::schema::{ModelProfile, ProviderConfig, ProviderRouting};
use serde_json::{Value, json};

#[derive(Debug, Clone)]
struct RecordedRequest {
    url: String,
    headers: Vec<(String, String)>,
    body: String,
    timeout_ms: u64,
}

#[derive(Debug)]
struct MockPoster {
    response: String,
    captured: Arc<Mutex<Option<RecordedRequest>>>,
}

impl MockPoster {
    fn new(response: impl Into<String>) -> (Arc<Self>, Arc<Mutex<Option<RecordedRequest>>>) {
        let captured = Arc::new(Mutex::new(None));
        let poster = Arc::new(Self {
            response: response.into(),
            captured: Arc::clone(&captured),
        });
        (poster, captured)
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
        let request = RecordedRequest {
            url: url.to_string(),
            headers: headers.to_vec(),
            body: String::from_utf8(body.to_vec()).expect("request body is utf8"),
            timeout_ms,
        };
        *self.captured.lock().expect("capture lock") = Some(request);
        Ok(self.response.clone())
    }
}

fn openrouter_provider() -> ProviderConfig {
    ProviderConfig {
        kind: ProviderKind::OpenAiCompat,
        base_url: Some("https://openrouter.ai/api/v1".to_string()),
        api_key_env: Some("PATH".to_string()),
        timeout_ms: Some(120_000),
        extra_headers: Some(HashMap::from([
            (
                "HTTP-Referer".to_string(),
                "https://github.com/nunchi/roko".to_string(),
            ),
            ("X-Title".to_string(), "roko-agent".to_string()),
        ])),
        ..ProviderConfig::default()
    }
}

fn glm_on_openrouter() -> ModelProfile {
    ModelProfile {
        provider: "openrouter".to_string(),
        slug: "z-ai/glm-5.1".to_string(),
        context_window: 200_000,
        max_output: Some(1_024),
        tool_format: "openai_json".to_string(),
        provider_routing: Some(ProviderRouting {
            sort: Some("price".to_string()),
            order: Some(vec!["z-ai".to_string(), "moonshotai".to_string()]),
            allow_fallbacks: Some(true),
            max_price: None,
            require_parameters: None,
        }),
        ..ModelProfile::default()
    }
}

/// One call through the OpenRouter provider's client, answered with
/// `response`: the provider's answer and the request it was sent.
async fn openrouter_call(response: &Value) -> (Value, RecordedRequest) {
    let (poster, captured) = MockPoster::new(response.to_string());
    let backend =
        create_openai_compat_backend(&openrouter_provider(), &glm_on_openrouter(), poster)
            .expect("create backend");
    let answer = backend
        .send_turn(
            &[json!({"role": "user", "content": "Reply with the single word pong."})],
            &RenderedTools::JsonArray(json!([])),
            &SessionState::default(),
        )
        .await
        .expect("send turn");
    let BackendResponse::Json(answer) = answer else {
        panic!("a chat completions answer is JSON");
    };
    let request = captured
        .lock()
        .expect("capture lock")
        .clone()
        .expect("captured request");
    (answer, request)
}

fn pong(model: &str) -> Value {
    json!({
        "id": "chatcmpl-test",
        "model": model,
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "pong"},
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": 15,
            "completion_tokens": 8,
            "total_tokens": 23
        }
    })
}

#[tokio::test]
async fn openrouter_glm() {
    let (answer, request) = openrouter_call(&pong("z-ai/glm-5.1")).await;
    assert_eq!(answer["choices"][0]["message"]["content"], "pong");

    assert_eq!(request.url, "https://openrouter.ai/api/v1/chat/completions");
    assert_eq!(request.timeout_ms, 120_000);

    let parsed: Value = serde_json::from_str(&request.body).expect("request json");
    assert_eq!(parsed["model"], "z-ai/glm-5.1");
    assert_eq!(
        parsed["provider"],
        json!({
            "sort": "price",
            "order": ["z-ai", "moonshotai"],
            "allow_fallbacks": true
        })
    );
    assert!(
        request
            .headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("HTTP-Referer")
                && value == "https://github.com/nunchi/roko")
    );
    assert!(
        request
            .headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("X-Title") && value == "roko-agent")
    );
    assert!(
        request
            .headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("authorization")
                && value.starts_with("Bearer "))
    );
}

/// OpenRouter may serve the request on a fallback model; the answer names
/// the one that served it.
#[tokio::test]
async fn openrouter_fallback() {
    let response = pong("z-ai/glm-5");
    let (answer, request) = openrouter_call(&response).await;
    assert_eq!(answer["choices"][0]["message"]["content"], "pong");

    let chat_response = ChatResponse {
        metadata: parse_glm_metadata(&answer),
        ..Default::default()
    };
    assert_eq!(
        chat_response.metadata.model_used.as_deref(),
        Some("z-ai/glm-5")
    );
    assert_eq!(request.url, "https://openrouter.ai/api/v1/chat/completions");
}
