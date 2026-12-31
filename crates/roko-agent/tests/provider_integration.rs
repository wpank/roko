#![allow(dead_code, missing_docs)]

mod mock_provider;

use std::sync::{Arc, Mutex};

use roko_agent::AgentResult;
use roko_agent::provider::{AgentOptions, adapter_for_kind, create_agent_for_model};
use roko_core::agent::ProviderKind;
use roko_core::config::DEFAULT_TTFT_TIMEOUT_MS;
use roko_core::config::schema::{ModelProfile, ProviderConfig, RokoConfig};
use roko_core::{Body, Context, Kind, Signal};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::Duration;

fn prompt(text: &str) -> Signal {
    Signal::builder(Kind::Prompt).body(Body::text(text)).build()
}

/// The user message's text among a request body's `messages`.
fn user_message(body: &Value) -> &Value {
    let messages = body["messages"].as_array().expect("messages");
    &messages
        .iter()
        .find(|message| message["role"] == "user")
        .expect("a user message")["content"]
}

#[tokio::test]
async fn mock_provider_openai_compat_responds_to_chat_completion_requests() {
    let (server, base_url) = mock_provider::mock_openai_compat().await;

    let provider = ProviderConfig {
        kind: ProviderKind::OpenAiCompat,
        base_url: Some(base_url),
        api_key_env: Some("PATH".to_string()),
        timeout_ms: Some(5_000),
        ..ProviderConfig::default()
    };
    let model = ModelProfile {
        provider: "zai".to_string(),
        slug: "glm-5.1".to_string(),
        context_window: 200_000,
        tool_format: "openai_json".to_string(),
        ..ModelProfile::default()
    };
    let agent = adapter_for_kind(ProviderKind::OpenAiCompat)
        .create_agent(&provider, &model, &AgentOptions::default())
        .expect("create agent");
    let result = agent
        .run(&prompt("Reply with the single word pong."), &Context::now())
        .await;

    assert!(
        result.success,
        "{}",
        result.output.body.as_text().unwrap_or("unknown")
    );
    assert_eq!(result.output.body.as_text().unwrap_or(""), "Mock response");
    assert_eq!(result.usage.input_tokens, 10);
    assert_eq!(result.usage.output_tokens, 5);

    let requests = server.received_requests().await.expect("recorded requests");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].url.path(), "/chat/completions");

    let request_body: Value =
        serde_json::from_slice(&requests[0].body).expect("captured request body json");
    assert_eq!(request_body["model"], "glm-5.1");
    assert_eq!(
        user_message(&request_body),
        "Reply with the single word pong."
    );
}

fn zai_provider_config(base_url: impl Into<String>) -> ProviderConfig {
    ProviderConfig {
        kind: ProviderKind::OpenAiCompat,
        base_url: Some(base_url.into()),
        api_key_env: Some("ZAI_API_KEY".to_string()),
        command: None,
        args: None,
        timeout_ms: Some(1_500),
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

fn glm_5_1_model() -> ModelProfile {
    ModelProfile {
        provider: "zai".to_string(),
        slug: "glm-5.1".to_string(),
        context_window: 200_000,
        max_output: Some(1_024),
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
        tool_format: "openai_json".to_string(),
        cost_input_per_m: None,
        cost_output_per_m: None,
        cost_input_per_m_high: None,
        cost_output_per_m_high: None,
        cost_cache_read_per_m: None,
        cost_cache_write_per_m: None,
        thinking_level: None,
        max_tools: None,
        tokenizer_ratio: None,
        ..Default::default()
    }
}

fn zai_config(base_url: impl Into<String>) -> RokoConfig {
    let mut config = RokoConfig::default();
    config
        .providers
        .insert("zai".to_string(), zai_provider_config(base_url));
    config.models.insert("glm-5-1".to_string(), glm_5_1_model());
    config
}

fn ollama_provider_config(base_url: impl Into<String>) -> ProviderConfig {
    ProviderConfig {
        kind: ProviderKind::OpenAiCompat,
        base_url: Some(base_url.into()),
        api_key_env: Some("PATH".to_string()),
        command: None,
        args: None,
        timeout_ms: Some(1_500),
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

fn ollama_local_model() -> ModelProfile {
    ModelProfile {
        provider: "ollama".to_string(),
        slug: "llama3.1:8b".to_string(),
        context_window: 128_000,
        max_output: Some(2_048),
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
        tokenizer_ratio: None,
        ..Default::default()
    }
}

fn ollama_local_config(base_url: impl Into<String>) -> RokoConfig {
    let mut config = RokoConfig::default();
    config
        .providers
        .insert("ollama".to_string(), ollama_provider_config(base_url));
    config
        .models
        .insert("ollama-local".to_string(), ollama_local_model());
    config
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

/// One run of a model without tools, `slug`, on an OpenAI-compatible provider
/// whose `base_url` is the test server's address followed by `base_path`:
/// the agent's result and the raw request the server received.
async fn no_tools_run(base_path: &str, slug: &str) -> (AgentResult, String) {
    let response = serde_json::json!({
        "id": "chatcmpl-test",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "pong"},
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": 11,
            "completion_tokens": 7,
            "total_tokens": 18
        }
    })
    .to_string();
    let (base_url, captured, handle) = spawn_chat_server(response);
    let provider = ProviderConfig {
        api_key_env: Some("PATH".to_string()),
        ..zai_provider_config(format!("{base_url}{base_path}"))
    };
    let model = ModelProfile {
        slug: slug.to_string(),
        supports_tools: false,
        ..glm_5_1_model()
    };
    let agent = adapter_for_kind(ProviderKind::OpenAiCompat)
        .create_agent(&provider, &model, &AgentOptions::default())
        .expect("create agent");
    let result = agent
        .run(&prompt("Reply with the single word pong."), &Context::now())
        .await;
    handle.join().expect("server thread");
    let request = captured
        .lock()
        .expect("capture lock")
        .take()
        .expect("captured request");
    (result, request)
}

/// An OpenAI-compatible provider is called at its `base_url` and
/// `/chat/completions`, the base carrying the API's version path as each
/// provider documents it (gap-38e879): z.ai's `/api/paas/v4`, OpenRouter's
/// `/api/v1`, Moonshot's `/v1` (a trailing slash changes nothing).
#[tokio::test]
async fn openai_compatible_providers_are_called_at_their_base_url_chat_completions() {
    for (base_path, slug) in [
        ("/api/paas/v4", "glm-5.1"),
        ("/api/v1", "z-ai/glm-5.1"),
        ("/v1/", "kimi-k2.5"),
    ] {
        let (result, request) = no_tools_run(base_path, slug).await;
        assert!(
            result.success,
            "{slug}: {}",
            result.output.body.as_text().unwrap_or("unknown")
        );
        assert_eq!(result.output.body.as_text().unwrap_or(""), "pong");
        assert_eq!(result.usage.input_tokens, 11);
        assert_eq!(result.usage.output_tokens, 7);

        let expected = format!(
            "POST {}/chat/completions HTTP/1.1",
            base_path.trim_end_matches('/')
        );
        assert_eq!(request.lines().next(), Some(expected.as_str()), "{slug}");
        let headers = request.split("\r\n\r\n").next().unwrap_or_default();
        assert!(
            headers.lines().any(|line| {
                let line = line.to_ascii_lowercase();
                line.starts_with("authorization: bearer ")
            }),
            "{slug}: {headers}"
        );
        assert!(
            headers
                .to_ascii_lowercase()
                .contains("content-type: application/json"),
            "{slug}: {headers}"
        );
        let body: Value =
            serde_json::from_str(request.split("\r\n\r\n").nth(1).expect("request body"))
                .expect("request json");
        assert_eq!(body["model"], slug);
        assert_eq!(user_message(&body), "Reply with the single word pong.");
    }
}

#[tokio::test]
async fn ollama_local_via_factory_uses_mock_server() {
    let response = serde_json::json!({
        "id": "chatcmpl-test",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "ollama-ok"},
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": 8,
            "completion_tokens": 4,
            "total_tokens": 12
        }
    })
    .to_string();
    let (base_url, captured, handle) = spawn_chat_server(response);
    let config = ollama_local_config(base_url);
    let workspace = tempfile::tempdir().expect("tempdir");
    let options = AgentOptions {
        timeout_ms: Some(2_500),
        name: "ollama-local-agent".to_string(),
        immune_root: Some(workspace.path().to_path_buf()),
        ..Default::default()
    };

    let agent = create_agent_for_model(&config, "ollama-local", options)
        .expect("create ollama-local agent");
    assert_eq!(agent.name(), "ollama-local-agent");

    let result = agent
        .run(&prompt("hello from ollama"), &Context::now())
        .await;
    assert!(
        result.success,
        "{}",
        result.output.body.as_text().unwrap_or("unknown")
    );
    assert_eq!(result.output.body.as_text().unwrap_or(""), "ollama-ok");
    assert_eq!(result.usage.input_tokens, 8);
    assert_eq!(result.usage.output_tokens, 4);

    let request = captured
        .lock()
        .expect("capture lock")
        .take()
        .expect("captured request");
    assert!(
        request.starts_with("POST /chat/completions HTTP/1.1"),
        "unexpected request line: {}",
        request.lines().next().unwrap_or("")
    );

    let body = request.split("\r\n\r\n").nth(1).expect("request body");
    let parsed: serde_json::Value = serde_json::from_str(body).expect("json request body");
    assert_eq!(parsed["model"], "llama3.1:8b");
    assert_eq!(parsed["messages"][1]["content"], "hello from ollama");

    handle.join().expect("server thread");
}

#[cfg(feature = "integration")]
mod live {
    use super::*;

    #[tokio::test]
    #[ignore = "live: a paid Z.AI call; requires ZAI_API_KEY; run with --ignored"]
    async fn glm_zai_direct_live_http() {
        if std::env::var_os("ZAI_API_KEY").is_none() {
            eprintln!("skipping Z.AI live integration test: ZAI_API_KEY is not set");
            return;
        }

        let config = zai_config("https://api.z.ai/api/paas/v4");
        let workspace = tempfile::tempdir().expect("tempdir");
        let options = AgentOptions {
            timeout_ms: Some(120_000),
            name: "glm-zai-live".to_string(),
            immune_root: Some(workspace.path().to_path_buf()),
            ..Default::default()
        };

        let agent = create_agent_for_model(&config, "glm-5-1", options).expect("create agent");
        assert_eq!(agent.name(), "glm-zai-live");

        let result = agent
            .run(&prompt("Reply with the single word pong."), &Context::now())
            .await;
        assert!(
            result.success,
            "{}",
            result.output.body.as_text().unwrap_or("unknown")
        );

        let output = result
            .output
            .body
            .as_text()
            .unwrap_or("")
            .trim()
            .to_lowercase();
        assert!(!output.is_empty(), "expected non-empty response from Z.AI");
        assert!(
            output.contains("pong"),
            "expected the live response to mention pong, got: {output}"
        );
    }
}
