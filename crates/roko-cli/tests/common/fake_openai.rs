//! A fake OpenAI-compatible chat provider, for plan-run tests that need
//! roko's own tool loop.
//!
//! A Claude CLI agent runs its tools itself; an OpenAI-compatible model
//! reaches roko's agent tools (`bash`, `run_tests`, ...) through roko's tool
//! loop, which is where the tool audit (`.roko/tool_audit.jsonl`), the tool
//! traces (`.roko/traces/`) and the git guard of roko's own tools live.
//! [`spawn_chat_server`] plays a fixed list of tool-call turns on a free local
//! port, and [`use_fake_openai`] points a [`ScriptedPlanWorkspace`]'s agent at
//! it.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::ScriptedPlanWorkspace;

/// A tool call a fake model makes: its id, the tool's name and the JSON
/// arguments.
pub type FakeToolCall = (&'static str, &'static str, String);

/// A fake model's `bash` call that runs `command`.
pub fn bash_call(id: &'static str, command: &str) -> FakeToolCall {
    (
        id,
        "bash",
        serde_json::json!({ "command": command }).to_string(),
    )
}

/// An OpenAI-compatible chat server on a free local port that plays `turns`,
/// one per model reply: a request gets the calls of the first turn that its
/// tool results do not answer yet, and a final answer once they answer every
/// turn. A streaming request is answered with server-sent events, one tool
/// call per chunk as the providers send them. Each request is appended to
/// `requests`. Returns the base URL; the server thread lives as long as the
/// test.
pub fn spawn_chat_server(
    turns: Vec<Vec<FakeToolCall>>,
    requests: Arc<Mutex<Vec<String>>>,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake provider");
    let base_url = format!("http://{}", listener.local_addr().expect("address"));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let request = read_http_request(&mut stream);
            let streaming = request.contains("\"stream\":true");
            // The tool results not yet matched to a turn.
            let mut results = request.matches("\"role\":\"tool\"").count();
            let tool_calls: &[FakeToolCall] = turns
                .iter()
                .find(|calls| {
                    let unanswered = results == 0;
                    results = results.saturating_sub(calls.len());
                    unanswered
                })
                .map(Vec::as_slice)
                .unwrap_or_default();
            requests.lock().expect("request log").push(request);
            let answered = tool_calls.is_empty();
            let finish_reason = if answered { "stop" } else { "tool_calls" };
            let usage = serde_json::json!({ "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 });
            let (content_type, body) = if streaming {
                let mut chunks = Vec::new();
                if answered {
                    chunks.push(serde_json::json!({ "choices": [{ "index": 0, "delta": { "role": "assistant", "content": "done" } }] }));
                } else {
                    for (index, (id, name, arguments)) in tool_calls.iter().enumerate() {
                        chunks.push(serde_json::json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [{
                            "index": index, "id": id, "type": "function",
                            "function": { "name": name, "arguments": arguments }
                        }] } }] }));
                    }
                }
                chunks.push(serde_json::json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": finish_reason }] }));
                chunks.push(serde_json::json!({ "choices": [], "usage": usage }));
                let mut body: String = chunks
                    .iter()
                    .map(|chunk| format!("data: {chunk}\n\n"))
                    .collect();
                body.push_str("data: [DONE]\n\n");
                ("text/event-stream", body)
            } else {
                let message = if answered {
                    serde_json::json!({ "role": "assistant", "content": "done" })
                } else {
                    let calls: Vec<Value> = tool_calls
                        .iter()
                        .map(|(id, name, arguments)| {
                            serde_json::json!({ "id": id, "type": "function",
                                "function": { "name": name, "arguments": arguments } })
                        })
                        .collect();
                    serde_json::json!({ "role": "assistant", "content": null, "tool_calls": calls })
                };
                let body = serde_json::json!({
                    "id": "chatcmpl-c2",
                    "object": "chat.completion",
                    "choices": [{ "index": 0, "message": message, "finish_reason": finish_reason }],
                    "usage": usage,
                });
                ("application/json", body.to_string())
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    base_url
}

/// One HTTP request's head and body, read up to its `Content-Length`.
fn read_http_request(stream: &mut std::net::TcpStream) -> String {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 8192];
    loop {
        let Ok(read) = stream.read(&mut chunk) else {
            break;
        };
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        let text = String::from_utf8_lossy(&buffer);
        if let Some(head_end) = text.find("\r\n\r\n") {
            let length = text[..head_end]
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            if buffer.len() >= head_end + 4 + length {
                break;
            }
        }
    }
    String::from_utf8_lossy(&buffer).into_owned()
}

/// The contents of the tool results in `requests`, the HTTP requests a fake
/// chat server received.
pub fn tool_results(requests: &[String]) -> Vec<String> {
    let mut results = Vec::new();
    for request in requests {
        let Some((_, body)) = request.split_once("\r\n\r\n") else {
            continue;
        };
        let Ok(body) = serde_json::from_str::<Value>(body) else {
            continue;
        };
        for message in body["messages"].as_array().into_iter().flatten() {
            if message["role"] == "tool" {
                results.push(match &message["content"] {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                });
            }
        }
    }
    results
}

/// Point `workspace`'s agent at the fake OpenAI-compatible server at
/// `base_url`, model `fake-openai`, whose API key roko reads from the
/// environment variable `api_key_env`. The caller commits the change.
pub fn use_fake_openai(workspace: &ScriptedPlanWorkspace, base_url: &str, api_key_env: &str) {
    let config_path = workspace.repo.join("roko.toml");
    let mut config = fs::read_to_string(&config_path).expect("read roko.toml");
    config = config.replace(
        "agent.default_model = \"scripted\"",
        "agent.default_model = \"fake-openai\"",
    );
    config.push_str(&format!(
        "providers.fake-openai.kind = \"openai_compat\"\n\
         providers.fake-openai.base_url = \"{base_url}/v1\"\n\
         providers.fake-openai.api_key_env = \"{api_key_env}\"\n\
         models.fake-openai.provider = \"fake-openai\"\n\
         models.fake-openai.slug = \"fake-model\"\n\
         models.fake-openai.context_window = 128000\n\
         models.fake-openai.supports_tools = true\n"
    ));
    fs::write(&config_path, config).expect("write roko.toml");
}
