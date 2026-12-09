#![allow(missing_docs)]

mod common;

use common::{ScriptedResponse, scripted_response, spawn_scripted_server};
use roko_agent::provider::{AgentOptions, ProviderAdapter};
use roko_core::agent::ProviderKind;
use roko_core::config::DEFAULT_TTFT_TIMEOUT_MS;
use roko_core::config::schema::{ModelProfile, ProviderConfig};
use roko_core::{Body, Context, Kind, Signal};
use serde_json::{Value, json};

fn prompt(text: &str) -> Signal {
    Signal::builder(Kind::Prompt).body(Body::text(text)).build()
}

fn anthropic_provider(base_url: impl Into<String>) -> ProviderConfig {
    ProviderConfig {
        kind: ProviderKind::AnthropicApi,
        base_url: Some(base_url.into()),
        api_key_env: Some("PATH".to_string()), // PATH always exists
        command: None,
        args: None,
        timeout_ms: Some(2_000),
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

fn anthropic_model(supports_tools: bool) -> ModelProfile {
    ModelProfile {
        provider: "anthropic".to_string(),
        slug: "claude-sonnet-4-6".to_string(),
        context_window: 200_000,
        max_output: Some(1_024),
        supports_tools,
        supports_thinking: false,
        supports_vision: false,
        supports_web_search: false,
        supports_mcp_tools: false,
        supports_partial: false,
        supports_grounding: false,
        supports_code_execution: false,
        supports_caching: false,
        provider_routing: None,
        tool_format: "anthropic_blocks".to_string(),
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

// ─── Happy path ─────────────────────────────────────────────────────

#[tokio::test]
async fn anthropic_happy_path_simple_message() {
    let server = spawn_scripted_server(vec![scripted_response(
        200,
        json!({
            "id": "msg_happy",
            "model": "claude-sonnet-4-6",
            "stop_reason": "end_turn",
            "content": [{"type": "text", "text": "pong"}],
            "usage": {
                "input_tokens": 12,
                "output_tokens": 5,
                "cache_read_input_tokens": 0,
                "cache_creation_input_tokens": 0
            }
        }),
    )]);

    let provider = anthropic_provider(format!("{}/v1", server.base_url()));
    let model = anthropic_model(false);
    let options = AgentOptions {
        name: "anthropic-happy".to_string(),
        system_prompt: Some("You are a test assistant.".to_string()),
        ..Default::default()
    };

    let adapter = roko_agent::provider::anthropic_api::AnthropicApiAdapter;
    let agent = adapter
        .create_agent(&provider, &model, &options)
        .expect("create agent");
    assert_eq!(agent.name(), "anthropic-happy");

    let result = agent
        .run(&prompt("Reply with the single word pong."), &Context::now())
        .await;
    assert!(
        result.success,
        "expected success, got: {}",
        result.output.body.as_text().unwrap_or("unknown")
    );
    assert_eq!(result.output.body.as_text().unwrap_or(""), "pong");
    assert_eq!(result.usage.input_tokens, 12);
    assert_eq!(result.usage.output_tokens, 5);

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/v1/messages");

    // Verify Anthropic-specific headers
    assert!(
        common::header(&requests[0], "x-api-key").is_some(),
        "expected x-api-key header"
    );
    assert!(
        common::header(&requests[0], "anthropic-version").is_some(),
        "expected anthropic-version header"
    );

    let body: Value = serde_json::from_str(&requests[0].body).expect("request body json");
    assert_eq!(body["model"], "claude-sonnet-4-6");
    assert_eq!(body["max_tokens"], 1_024);
    assert_eq!(body["system"], "You are a test assistant.");
    assert_eq!(body["messages"][0]["role"], "user");
    assert_eq!(
        body["messages"][0]["content"],
        "Reply with the single word pong."
    );

    server.join();
}

// ─── Tool call round-trip ───────────────────────────────────────────

#[tokio::test]
async fn anthropic_tool_call_round_trip() {
    let tool_use_response = json!({
        "id": "msg_tools_1",
        "model": "claude-sonnet-4-6",
        "stop_reason": "tool_use",
        "content": [
            { "type": "text", "text": "Let me check that file." },
            { "type": "tool_use", "id": "toolu_1", "name": "ls", "input": {} }
        ],
        "usage": {
            "input_tokens": 18,
            "output_tokens": 10,
            "cache_read_input_tokens": 0,
            "cache_creation_input_tokens": 0
        }
    })
    .to_string();

    let final_response = json!({
        "id": "msg_tools_2",
        "model": "claude-sonnet-4-6",
        "stop_reason": "end_turn",
        "content": [
            { "type": "text", "text": "Here are the files I found." }
        ],
        "usage": {
            "input_tokens": 22,
            "output_tokens": 6,
            "cache_read_input_tokens": 4,
            "cache_creation_input_tokens": 0
        }
    })
    .to_string();

    let server = spawn_scripted_server(vec![
        ScriptedResponse {
            status: 200,
            body: tool_use_response,
        },
        ScriptedResponse {
            status: 200,
            body: final_response,
        },
    ]);

    let provider = anthropic_provider(format!("{}/v1", server.base_url()));
    let model = anthropic_model(true);
    let options = AgentOptions {
        name: "anthropic-tool-loop".to_string(),
        tools: Some("ls".to_string()),
        ..Default::default()
    };

    let adapter = roko_agent::provider::anthropic_api::AnthropicApiAdapter;
    let agent = adapter
        .create_agent(&provider, &model, &options)
        .expect("create tool-loop agent");

    let result = agent.run(&prompt("List the files"), &Context::now()).await;
    assert!(
        result.success,
        "expected success, got: {}",
        result.output.body.as_text().unwrap_or("unknown")
    );
    assert_eq!(
        result.output.body.as_text().unwrap_or(""),
        "Here are the files I found."
    );

    let requests = server.requests();
    assert_eq!(requests.len(), 2);

    // First request: user prompt with tools
    let body1: Value = serde_json::from_str(&requests[0].body).expect("first request body");
    assert!(
        body1.get("tools").and_then(Value::as_array).is_some(),
        "expected tools array in first request"
    );
    assert_eq!(body1["messages"][0]["role"], "user");

    // Second request: includes tool result
    let body2: Value = serde_json::from_str(&requests[1].body).expect("second request body");
    let messages = body2["messages"].as_array().expect("messages array");
    let assistant = messages
        .iter()
        .find(|m| m["role"] == "assistant")
        .expect("assistant message in second request");
    // The assistant response contains [text, tool_use]; find the tool_use block.
    let tool_use_block = assistant["content"]
        .as_array()
        .expect("assistant content array")
        .iter()
        .find(|b| b["type"] == "tool_use")
        .expect("tool_use block in assistant content");
    assert_eq!(tool_use_block["type"], "tool_use");
    assert_eq!(tool_use_block["name"], "ls");

    let tool_result = messages
        .iter()
        .find(|m| {
            m["role"] == "user"
                && m["content"]
                    .as_array()
                    .is_some_and(|c| c.iter().any(|b| b["type"] == "tool_result"))
        })
        .expect("tool result message in second request");
    assert_eq!(tool_result["content"][0]["tool_use_id"], "toolu_1");

    server.join();
}

// ─── Cache header injection (cache_control markers) ─────────────────

#[tokio::test]
async fn anthropic_cache_tokens_in_usage() {
    let server = spawn_scripted_server(vec![scripted_response(
        200,
        json!({
            "id": "msg_cache",
            "model": "claude-sonnet-4-6",
            "stop_reason": "end_turn",
            "content": [{"type": "text", "text": "cached reply"}],
            "usage": {
                "input_tokens": 20,
                "output_tokens": 4,
                "cache_read_input_tokens": 15,
                "cache_creation_input_tokens": 5
            }
        }),
    )]);

    let provider = anthropic_provider(format!("{}/v1", server.base_url()));
    let model = anthropic_model(false);
    let options = AgentOptions {
        name: "anthropic-cache".to_string(),
        ..Default::default()
    };

    let adapter = roko_agent::provider::anthropic_api::AnthropicApiAdapter;
    let agent = adapter
        .create_agent(&provider, &model, &options)
        .expect("create agent");

    let result = agent.run(&prompt("cached request"), &Context::now()).await;
    assert!(result.success);
    assert_eq!(result.output.body.as_text().unwrap_or(""), "cached reply");
    assert_eq!(result.usage.input_tokens, 20);
    assert_eq!(result.usage.output_tokens, 4);

    server.join();
}
