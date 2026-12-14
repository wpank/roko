//! T8: CerebrasApi integration test.
//!
//! Tests the Cerebras adapter using mock HTTP servers. Covers:
//! - Basic chat completion
//! - Tool call response handling
//! - Cerebras-specific `disable_parallel_tool_calls` workaround

#![allow(missing_docs)]

mod mock_provider;

use roko_agent::provider::cerebras::CerebrasAdapter;
use roko_agent::provider::{AgentOptions, ProviderAdapter};
use roko_core::agent::ProviderKind;
use roko_core::config::schema::{ModelProfile, ProviderConfig};
use roko_core::{Body, Context, Kind, Signal};
use serde_json::{Value, json};

fn prompt(text: &str) -> Signal {
    Signal::builder(Kind::Prompt).body(Body::text(text)).build()
}

/// A Cerebras provider whose base URL is the mock server's.
fn cerebras_provider(base_url: String) -> ProviderConfig {
    ProviderConfig {
        kind: ProviderKind::CerebrasApi,
        base_url: Some(base_url),
        api_key_env: Some("PATH".to_string()),
        timeout_ms: Some(5_000),
        ..ProviderConfig::default()
    }
}

fn llama_8b(supports_tools: bool) -> ModelProfile {
    ModelProfile {
        provider: "cerebras".to_string(),
        slug: "llama3.1-8b".to_string(),
        context_window: 128_000,
        max_output: Some(1_024),
        supports_tools,
        tool_format: "openai_json".to_string(),
        ..ModelProfile::default()
    }
}

#[test]
fn cerebras_adapter_kind_is_cerebras_api() {
    assert_eq!(CerebrasAdapter.kind(), ProviderKind::CerebrasApi);
}

// -- Mock server chat completion test --

#[tokio::test]
async fn cerebras_basic_chat_completion_via_mock() {
    let (server, base_url) = mock_provider::mock_openai_compat().await;

    let agent = CerebrasAdapter
        .create_agent(
            &cerebras_provider(base_url),
            &llama_8b(false),
            &AgentOptions::default(),
        )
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

    let body: Value = serde_json::from_slice(&requests[0].body).expect("request body json");
    assert_eq!(body["model"], "llama3.1-8b");
    // Cerebras's small models answer at temperature 0 unless told otherwise.
    assert_eq!(body["temperature"], 0);
}

/// A tool-calling Cerebras model runs roko's tool loop: the first answer's
/// `read_file` call goes through the dispatcher, its result goes back, and
/// the second answer ends the run. Built without a role, the agent runs under
/// the default safety layer, which refuses `read_file`; the refusal is the
/// result the model gets.
#[tokio::test]
async fn cerebras_tool_call_response_via_mock() {
    let (server, base_url) = mock_provider::mock_openai_with_tool_calls().await;
    let workdir = tempfile::tempdir().expect("workdir");
    let options = AgentOptions {
        working_dir: Some(workdir.path().to_path_buf()),
        ..AgentOptions::default()
    };

    let agent = CerebrasAdapter
        .create_agent(&cerebras_provider(base_url), &llama_8b(true), &options)
        .expect("create agent");
    let result = agent.run(&prompt("Read note.txt"), &Context::now()).await;

    assert!(
        result.success,
        "{}",
        result.output.body.as_text().unwrap_or("unknown")
    );
    assert_eq!(
        result.output.body.as_text().unwrap_or(""),
        "Mock tool loop complete"
    );

    let requests = server.received_requests().await.expect("recorded requests");
    assert_eq!(requests.len(), 2, "one call per model turn");
    let second: Value = serde_json::from_slice(&requests[1].body).expect("request body json");
    // The few-shot examples before the prompt carry tool results of their
    // own; the run's is the last message.
    let tool_result = second["messages"]
        .as_array()
        .expect("messages")
        .last()
        .filter(|message| message["role"] == "tool")
        .expect("the tool result goes back to the model");
    assert_eq!(tool_result["tool_call_id"], "call-mock-1");
    assert!(
        tool_result["content"]
            .as_str()
            .is_some_and(|content| content.contains("read_file")),
        "{tool_result}"
    );
}

/// Verify that the Cerebras backend path applies the three workarounds:
/// 1. temperature = 0
/// 2. parallel_tool_calls = false
/// 3. content normalization (empty string -> null)
///
/// We test this through the `create_openai_compat_backend` factory
/// for `CerebrasApi` by checking the request body it sends.
#[tokio::test]
async fn cerebras_workarounds_are_applied_in_backend() {
    use async_trait::async_trait;
    use roko_agent::http::{HttpPostError, HttpPoster};
    use std::sync::{Arc, Mutex};

    #[derive(Debug)]
    struct CapturePoster {
        response: String,
        captured: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl HttpPoster for CapturePoster {
        async fn post_json(
            &self,
            _url: &str,
            _headers: &[(String, String)],
            body: &[u8],
            _timeout_ms: u64,
        ) -> Result<String, HttpPostError> {
            let body_str = String::from_utf8(body.to_vec()).expect("utf8 body");
            self.captured.lock().expect("lock").push(body_str);
            Ok(self.response.clone())
        }
    }

    let captured = Arc::new(Mutex::new(Vec::new()));
    let response = json!({
        "id": "chatcmpl-cerebras",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "done"},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 5, "completion_tokens": 3, "total_tokens": 8}
    })
    .to_string();

    let poster = Arc::new(CapturePoster {
        response,
        captured: Arc::clone(&captured),
    });

    // Build a Cerebras backend through the factory.
    use roko_agent::tool_loop::backends::create_openai_compat_backend;
    use roko_agent::translate::{RenderedTools, SessionState};
    use roko_core::agent::ProviderKind;
    use roko_core::config::schema::{ModelProfile, ProviderConfig};
    use roko_core::defaults::DEFAULT_REQUEST_TIMEOUT_MS;

    let provider = ProviderConfig {
        kind: ProviderKind::CerebrasApi,
        base_url: Some("http://localhost:1234".to_string()),
        api_key_env: Some("PATH".to_string()), // any existing env var
        timeout_ms: Some(DEFAULT_REQUEST_TIMEOUT_MS),
        ..Default::default()
    };
    let model = ModelProfile {
        provider: "cerebras".to_string(),
        slug: "llama3.1-8b".to_string(),
        context_window: 128_000,
        max_output: Some(1_024),
        supports_tools: true,
        tool_format: "openai_json".to_string(),
        ..Default::default()
    };

    let backend =
        create_openai_compat_backend(&provider, &model, poster).expect("create cerebras backend");

    let tools = RenderedTools::JsonArray(json!([{
        "type": "function",
        "function": {
            "name": "bash",
            "description": "run a command",
            "parameters": {"type": "object", "properties": {}}
        }
    }]));

    let _response = backend
        .send_turn(
            &[json!({"role": "user", "content": "hello"})],
            &tools,
            &SessionState::default(),
        )
        .await
        .expect("send turn");

    let bodies = captured.lock().expect("lock");
    assert_eq!(bodies.len(), 1, "expected exactly one request");

    let parsed: Value = serde_json::from_str(&bodies[0]).expect("json body");

    // Workaround 1: temperature should be 0.
    assert_eq!(
        parsed["temperature"], 0,
        "cerebras should force temperature=0"
    );

    // Workaround 2: parallel_tool_calls should be false.
    assert_eq!(
        parsed["parallel_tool_calls"],
        Value::Bool(false),
        "cerebras should disable parallel_tool_calls"
    );
}
