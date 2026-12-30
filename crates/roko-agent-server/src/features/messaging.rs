//! Messaging and stream routes.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
};
use futures::StreamExt;
use roko_agent::{
    chat_types::{ChatRequest, FinishReason, RequestOptions, ToolChoice},
    tool_loop::StreamEventKind,
    translate::SessionState,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::state::{AgentState, MessageContext, SidecarDispatchError};

/// Stream events buffered between the dispatcher and the socket. When the
/// socket falls behind, the dispatcher waits for room instead of queueing
/// without limit.
const STREAM_EVENT_CAPACITY: usize = 256;

/// Messaging routes.
pub fn router() -> Router<Arc<AgentState>> {
    Router::new()
        .route("/message", post(message))
        .route("/stream", get(stream))
}

#[derive(Debug, Deserialize)]
struct MessageRequest {
    prompt: String,
    #[serde(default)]
    context: MessageContext,
}

async fn message(
    State(state): State<Arc<AgentState>>,
    Json(request): Json<MessageRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let response = state
        .dispatch_prompt(&request.prompt)
        .await
        .map_err(|error| dispatch_failed(&error))?;

    Ok(Json(json!({
        "response": response.content,
        "reasoning": response.reasoning,
        "usage": response.usage,
        "session": session_json(&response.session),
        "finish_reason": finish_reason_json(Some(response.finish_reason)),
        "signal_id": format!("signal-{}", Uuid::new_v4()),
        "context": request.context,
    })))
}

async fn stream(State(state): State<Arc<AgentState>>, ws: WebSocketUpgrade) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_stream(socket, state))
}

async fn handle_stream(mut socket: WebSocket, state: Arc<AgentState>) {
    while let Some(message) = socket.next().await {
        match message {
            Ok(Message::Text(text)) => {
                state.metrics().record_message();
                if stream_prompt(&mut socket, &state, text.as_str())
                    .await
                    .is_err()
                {
                    break;
                }
            }
            Ok(Message::Close(_)) | Err(_) => break,
            _ => {}
        }
    }
}

fn missing_dispatcher() -> (StatusCode, Json<Value>) {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({
            "error": "agent has no configured dispatcher"
        })),
    )
}

fn dispatch_failed(error: &SidecarDispatchError) -> (StatusCode, Json<Value>) {
    match error {
        SidecarDispatchError::NotConfigured => missing_dispatcher(),
        SidecarDispatchError::DispatchFailed(_) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": error.to_string(),
            })),
        ),
        // The day's spend ceiling refused the turn before the agent was
        // called (gap-48fca4): nothing to retry until the day turns.
        SidecarDispatchError::SpendCeiling(reason) => (
            StatusCode::PAYMENT_REQUIRED,
            Json(json!({
                "error": reason,
            })),
        ),
    }
}

fn message_request(prompt: &str, stream: bool) -> ChatRequest {
    ChatRequest {
        messages: vec![
            serde_json::from_value(json!({
                "role": "user",
                "content": prompt,
            }))
            .unwrap_or_else(|error| panic!("valid message request: {error}")),
        ],
        model_slug: String::new(),
        tools: Vec::new(),
        tool_choice: ToolChoice::Auto,
        max_tokens: None,
        temperature: None,
        top_p: None,
        stop: None,
        stream,
        options: RequestOptions::default(),
    }
}

fn session_json(session: &SessionState) -> Value {
    json!({
        "session_id": session.session_id,
        "thread_id": session.thread_id,
        "conversation_id": session.conversation_id,
    })
}

fn finish_reason_json(finish_reason: Option<FinishReason>) -> Value {
    finish_reason.map_or(Value::Null, |reason| Value::from(reason.as_str()))
}

async fn send_socket_payload(socket: &mut WebSocket, payload: Value) -> Result<(), ()> {
    socket
        .send(Message::Text(payload.to_string().into()))
        .await
        .map_err(|_| ())
}

#[allow(clippy::too_many_lines)]
async fn stream_prompt(
    socket: &mut WebSocket,
    state: &Arc<AgentState>,
    prompt: &str,
) -> Result<(), ()> {
    let Some(dispatcher) = state.message_dispatcher() else {
        return send_socket_payload(
            socket,
            json!({
                "error": "agent has no configured dispatcher",
                "done": true,
            }),
        )
        .await;
    };

    let request = message_request(prompt, true);
    let (event_tx, mut event_rx) = mpsc::channel(STREAM_EVENT_CAPACITY);
    let stream_task =
        tokio::spawn(async move { dispatcher.dispatch_streaming(request, event_tx).await });

    while let Some(event) = event_rx.recv().await {
        let payload = match &event.kind {
            StreamEventKind::ReasoningDelta(reasoning) => json!({
                "reasoning": reasoning,
                "done": false,
            }),
            StreamEventKind::TextDelta(content) => json!({
                "chunk": content,
                "done": false,
            }),
            StreamEventKind::ToolCallStart { id, name } => json!({
                "tool_call": {
                    "id": id,
                    "name": name,
                },
                "done": false,
            }),
            StreamEventKind::ToolCallDelta { id, json_fragment } => json!({
                "tool_call_delta": {
                    "id": id,
                    "arguments_delta": json_fragment,
                },
                "done": false,
            }),
            StreamEventKind::ToolCallEnd { id, name, args } => json!({
                "tool_call_end": {
                    "id": id,
                    "name": name,
                    "arguments": args,
                },
                "done": false,
            }),
            StreamEventKind::Usage(usage) => json!({
                "usage": usage,
                "done": false,
            }),
            StreamEventKind::ToolResult { .. } => {
                // Tool results are dispatched by the ToolLoop, not surfaced
                // through the agent-server message stream.
                continue;
            }
            StreamEventKind::Done { finish_reason } => {
                if finish_reason.starts_with("error:") {
                    json!({
                        "error": &finish_reason[7..],
                        "done": true,
                    })
                } else {
                    continue;
                }
            }
        };

        send_socket_payload(socket, payload).await?;
    }

    let response = stream_task.await.map_err(|error| {
        tracing::warn!("message stream task failed: {error}");
    });
    match response {
        Ok(Ok(response)) => {
            send_socket_payload(
                socket,
                json!({
                    "done": true,
                    "session": session_json(&response.session),
                    "usage": response.usage,
                    "finish_reason": finish_reason_json(Some(response.finish_reason)),
                }),
            )
            .await
        }
        Ok(Err(error)) => {
            let payload = match error {
                SidecarDispatchError::NotConfigured => json!({
                    "error": "agent has no configured dispatcher",
                    "done": true,
                }),
                SidecarDispatchError::DispatchFailed(_) => json!({
                    "error": error.to_string(),
                    "done": true,
                }),
                SidecarDispatchError::SpendCeiling(reason) => json!({
                    "error": reason,
                    "done": true,
                }),
            };
            send_socket_payload(socket, payload).await
        }
        Err(()) => {
            send_socket_payload(
                socket,
                json!({
                    "error": "dispatch failed: stream task join failed",
                    "done": true,
                }),
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use async_trait::async_trait;
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use futures::SinkExt;
    use roko_agent::chat_types::{ChatResponse, FinishReason};
    use roko_agent::tool_loop::{StreamEvent, StreamEventKind};
    use tokio::{net::TcpListener, task::JoinHandle};
    use tokio_tungstenite::{
        MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message as ClientMessage,
    };
    use tower::ServiceExt;

    use crate::state::{DispatchLike, SidecarDispatchError};

    #[derive(Clone)]
    struct MockDispatcher {
        response: ChatResponse,
        stream_chunks: Vec<String>,
        error: Option<SidecarDispatchError>,
    }

    #[async_trait]
    impl DispatchLike for MockDispatcher {
        async fn dispatch(
            &self,
            _request: ChatRequest,
        ) -> Result<ChatResponse, SidecarDispatchError> {
            match &self.error {
                Some(error) => Err(error.clone()),
                None => Ok(self.response.clone()),
            }
        }

        async fn dispatch_streaming(
            &self,
            _request: ChatRequest,
            event_tx: mpsc::Sender<StreamEvent>,
        ) -> Result<ChatResponse, SidecarDispatchError> {
            if let Some(error) = &self.error {
                return Err(error.clone());
            }

            for chunk in &self.stream_chunks {
                let event = StreamEvent::now(StreamEventKind::TextDelta(chunk.clone()));
                let _ = event_tx.send(event).await;
            }
            let done = StreamEvent::now(StreamEventKind::Done {
                finish_reason: "stop".to_string(),
            });
            let _ = event_tx.send(done).await;
            Ok(self.response.clone())
        }
    }

    fn chat_response(content: &str) -> ChatResponse {
        ChatResponse {
            content: content.to_string(),
            finish_reason: FinishReason::Stop,
            ..Default::default()
        }
    }

    /// A sidecar whose log, which each message appends to, is `log` in
    /// `dir`: a temp directory the test keeps until it ends.
    fn test_state(dir: &Path, dispatcher: Option<Arc<dyn DispatchLike>>) -> Arc<AgentState> {
        let mut state = AgentState::new(
            "agent-1".to_string(),
            None,
            "0.1.0".to_string(),
            vec!["messaging".to_string()],
            None,
            None,
            None,
        )
        .with_log_path(dir.join("log"));
        if let Some(dispatcher) = dispatcher {
            state = state.with_message_dispatcher(dispatcher);
        }
        Arc::new(state)
    }

    fn message_request_json(body: Value) -> Request<Body> {
        Request::builder()
            .uri("/message")
            .method("POST")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .expect("request")
    }

    async fn response_json(response: axum::response::Response) -> Value {
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        serde_json::from_slice(&body).expect("json")
    }

    async fn spawn_ws_server(state: Arc<AgentState>) -> (std::net::SocketAddr, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let app = router().with_state(state);
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });
        (addr, handle)
    }

    async fn next_ws_json(
        socket: &mut WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
    ) -> Value {
        loop {
            match socket.next().await {
                Some(Ok(ClientMessage::Text(text))) => {
                    return serde_json::from_str(&text).expect("ws json");
                }
                Some(Ok(_)) => continue,
                Some(Err(error)) => panic!("websocket error: {error}"),
                None => panic!("websocket closed"),
            }
        }
    }

    #[tokio::test]
    async fn message_with_mock_dispatcher_returns_real_content() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = test_state(
            dir.path(),
            Some(Arc::new(MockDispatcher {
                response: chat_response("Hello, test"),
                stream_chunks: Vec::new(),
                error: None,
            })),
        );
        let response = router()
            .with_state(state)
            .oneshot(message_request_json(json!({ "prompt": "ping" })))
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::OK);
        let payload = response_json(response).await;
        assert_eq!(payload["response"], json!("Hello, test"));
        assert_ne!(payload["response"], json!("agent-1: ping"));
    }

    #[tokio::test]
    async fn message_without_dispatcher_returns_503() {
        let dir = tempfile::tempdir().expect("tempdir");
        let response = router()
            .with_state(test_state(dir.path(), None))
            .oneshot(message_request_json(json!({ "prompt": "ping" })))
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let payload = response_json(response).await;
        assert!(
            payload["error"]
                .as_str()
                .expect("error string")
                .contains("no configured dispatcher")
        );
    }

    #[tokio::test]
    async fn message_dispatch_error_returns_502() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = test_state(
            dir.path(),
            Some(Arc::new(MockDispatcher {
                response: ChatResponse::default(),
                stream_chunks: Vec::new(),
                error: Some(SidecarDispatchError::DispatchFailed("boom".to_string())),
            })),
        );
        let response = router()
            .with_state(state)
            .oneshot(message_request_json(json!({ "prompt": "ping" })))
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let payload = response_json(response).await;
        assert!(
            payload["error"]
                .as_str()
                .expect("error string")
                .contains("dispatch failed")
        );
    }

    #[tokio::test]
    async fn message_preserves_context() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = test_state(
            dir.path(),
            Some(Arc::new(MockDispatcher {
                response: chat_response("Hello, test"),
                stream_chunks: Vec::new(),
                error: None,
            })),
        );
        let response = router()
            .with_state(state)
            .oneshot(message_request_json(json!({
                "prompt": "ping",
                "context": { "thread": "xyz" }
            })))
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::OK);
        let payload = response_json(response).await;
        assert_eq!(payload["context"]["thread"], json!("xyz"));
    }

    #[tokio::test]
    async fn stream_with_mock_dispatcher_streams_chunks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = test_state(
            dir.path(),
            Some(Arc::new(MockDispatcher {
                response: chat_response("Hello, world"),
                stream_chunks: vec!["Hello".to_string(), ", ".to_string(), "world".to_string()],
                error: None,
            })),
        );
        let (addr, handle) = spawn_ws_server(state).await;
        let url = format!("ws://{addr}/stream");
        let (mut socket, _) = connect_async(&url).await.expect("connect websocket");

        socket
            .send(ClientMessage::Text("hi".to_string().into()))
            .await
            .expect("send websocket prompt");

        let first = tokio::time::timeout(Duration::from_secs(5), next_ws_json(&mut socket))
            .await
            .expect("first frame");
        let second = tokio::time::timeout(Duration::from_secs(5), next_ws_json(&mut socket))
            .await
            .expect("second frame");
        let third = tokio::time::timeout(Duration::from_secs(5), next_ws_json(&mut socket))
            .await
            .expect("third frame");
        let done = tokio::time::timeout(Duration::from_secs(5), next_ws_json(&mut socket))
            .await
            .expect("done frame");

        assert_eq!(first["chunk"], json!("Hello"));
        assert_eq!(second["chunk"], json!(", "));
        assert_eq!(third["chunk"], json!("world"));
        assert_eq!(done["done"], json!(true));

        socket.close(None).await.expect("close websocket");
        handle.abort();
    }

    /// bug-97c2dc: the stream channel is bounded. A dispatcher that sends more
    /// events than it holds waits for room, and every event arrives in order.
    #[tokio::test]
    async fn stream_delivers_more_events_than_the_channel_holds() {
        let chunks: Vec<String> = (0..2 * STREAM_EVENT_CAPACITY)
            .map(|i| format!("chunk-{i}"))
            .collect();
        let dir = tempfile::tempdir().expect("tempdir");
        let state = test_state(
            dir.path(),
            Some(Arc::new(MockDispatcher {
                response: chat_response("done"),
                stream_chunks: chunks.clone(),
                error: None,
            })),
        );
        let (addr, handle) = spawn_ws_server(state).await;
        let url = format!("ws://{addr}/stream");
        let (mut socket, _) = connect_async(&url).await.expect("connect websocket");

        socket
            .send(ClientMessage::Text("hi".to_string().into()))
            .await
            .expect("send websocket prompt");

        for chunk in &chunks {
            let frame = tokio::time::timeout(Duration::from_secs(5), next_ws_json(&mut socket))
                .await
                .expect("chunk frame");
            assert_eq!(frame["chunk"], json!(chunk));
        }
        let done = tokio::time::timeout(Duration::from_secs(5), next_ws_json(&mut socket))
            .await
            .expect("done frame");
        assert_eq!(done["done"], json!(true));

        socket.close(None).await.expect("close websocket");
        handle.abort();
    }

    // ─── The day's spend ceiling (gap-48fca4) ───────────────────────────

    /// A dispatcher that answers "ok" with `usage` and counts its turns.
    struct CountingDispatcher {
        calls: Arc<std::sync::atomic::AtomicUsize>,
        usage: roko_agent::Usage,
    }

    impl CountingDispatcher {
        fn answer(&self) -> ChatResponse {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            ChatResponse {
                usage: self.usage,
                ..chat_response("ok")
            }
        }
    }

    #[async_trait]
    impl DispatchLike for CountingDispatcher {
        async fn dispatch(
            &self,
            _request: ChatRequest,
        ) -> Result<ChatResponse, SidecarDispatchError> {
            Ok(self.answer())
        }

        async fn dispatch_streaming(
            &self,
            _request: ChatRequest,
            event_tx: mpsc::Sender<StreamEvent>,
        ) -> Result<ChatResponse, SidecarDispatchError> {
            let answer = self.answer();
            let done = StreamEvent::now(StreamEventKind::Done {
                finish_reason: "stop".to_string(),
            });
            let _ = event_tx.send(done).await;
            Ok(answer)
        }
    }

    /// A workspace whose costs log holds `spent_usd` of priced spend for
    /// today and for tomorrow: the turn reads the clock's day, which may be
    /// tomorrow by then (CONTRIBUTING, "The clock").
    fn workspace_spent(spent_usd: f64) -> tempfile::TempDir {
        let workspace = tempfile::tempdir().expect("workspace");
        let learn = workspace.path().join(".roko").join("learn");
        std::fs::create_dir_all(&learn).expect("create .roko/learn");
        let now = chrono::Utc::now();
        let rows: String = [now, now + chrono::Duration::days(1)]
            .iter()
            .map(|at| {
                json!({
                    "timestamp": at.to_rfc3339(),
                    "model": "claude-sonnet-4-6", "provider": "claude_cli",
                    "role": "implementer", "plan_id": "earlier-plan", "task_id": "T1",
                    "complexity_band": "focused", "input_tokens": 1000, "output_tokens": 200,
                    "cached_tokens": 0, "cost_usd": spent_usd, "duration_ms": 1000,
                    "success": true, "session_id": "", "priced": true,
                })
                .to_string()
                    + "\n"
            })
            .collect();
        if spent_usd > 0.0 {
            std::fs::write(learn.join("costs.jsonl"), rows).expect("costs log");
        }
        workspace
    }

    /// A sidecar in `workspace` held to `max_daily_usd`, whose dispatcher
    /// answers with `usage` and counts its turns in `calls`.
    fn held_state(
        workspace: &Path,
        max_daily_usd: f32,
        usage: roko_agent::Usage,
        calls: &Arc<std::sync::atomic::AtomicUsize>,
    ) -> Arc<AgentState> {
        let budget = roko_core::config::BudgetConfig {
            max_daily_usd,
            ..roko_core::config::BudgetConfig::default()
        };
        let state = AgentState::new(
            "agent-1".to_string(),
            None,
            "0.1.0".to_string(),
            vec!["messaging".to_string()],
            None,
            None,
            None,
        )
        .with_log_path(workspace.join("log"))
        .with_message_dispatcher(Arc::new(CountingDispatcher {
            calls: Arc::clone(calls),
            usage,
        }))
        .with_spend(crate::spend::SidecarSpend::for_workspace(
            workspace,
            &budget,
            "claude-sonnet-4-6",
            "claude-cli",
        ));
        Arc::new(state)
    }

    /// gap-48fca4: once today's spend reached `[budget] max_daily_usd`, a
    /// sidecar turn is refused before its agent is called: `POST /message`
    /// answers `402` with the stop's reason, and a `/stream` turn ends with
    /// it as its error.
    #[tokio::test]
    async fn a_spent_day_refuses_a_sidecar_message() {
        let workspace = workspace_spent(1.0);
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let state = held_state(workspace.path(), 1.0, roko_agent::Usage::default(), &calls);

        let response = router()
            .with_state(Arc::clone(&state))
            .oneshot(message_request_json(json!({ "prompt": "ping" })))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::PAYMENT_REQUIRED);
        let payload = response_json(response).await;
        let error = payload["error"].as_str().expect("error string");
        assert!(error.contains("daily budget exhausted"), "{payload}");
        assert!(error.contains("budget.max_daily_usd"), "{payload}");

        let (addr, handle) = spawn_ws_server(state).await;
        let (mut socket, _) = connect_async(&format!("ws://{addr}/stream"))
            .await
            .expect("connect websocket");
        socket
            .send(ClientMessage::Text("hi".to_string().into()))
            .await
            .expect("send websocket prompt");
        let frame = tokio::time::timeout(Duration::from_secs(5), next_ws_json(&mut socket))
            .await
            .expect("a frame");
        assert_eq!(frame["done"], json!(true), "{frame}");
        assert!(
            frame["error"]
                .as_str()
                .is_some_and(|error| error.contains("daily budget exhausted")),
            "{frame}"
        );
        socket.close(None).await.expect("close websocket");
        handle.abort();

        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "the agent was never called"
        );
    }

    /// gap-48fca4: a sidecar turn on an unspent day writes its cost row to
    /// the workspace's costs log, role `sidecar`, where the day's ceiling
    /// reads it.
    #[tokio::test]
    async fn a_sidecar_turn_writes_its_cost_row() {
        let workspace = workspace_spent(0.0);
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let usage = roko_agent::Usage {
            input_tokens: 1_000,
            output_tokens: 200,
            cost_usd: 0.25,
            ..roko_agent::Usage::default()
        };
        let state = held_state(workspace.path(), 1.0, usage, &calls);

        let response = router()
            .with_state(state)
            .oneshot(message_request_json(json!({ "prompt": "ping" })))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);

        let log = std::fs::read_to_string(workspace.path().join(".roko/learn/costs.jsonl"))
            .expect("the costs log");
        let rows: Vec<Value> = log
            .lines()
            .map(|line| serde_json::from_str(line).expect("a cost row"))
            .collect();
        assert_eq!(rows.len(), 1, "{rows:?}");
        let row = &rows[0];
        assert_eq!(row["role"], json!(crate::spend::SIDECAR_ROLE), "{row}");
        assert_eq!(row["model"], json!("claude-sonnet-4-6"), "{row}");
        assert_eq!(row["session_id"], json!("agent-1"), "{row}");
        assert_eq!(row["cost_usd"], json!(0.25), "{row}");
        assert_eq!(row["priced"], json!(true), "{row}");
        assert_eq!(row["input_tokens"], json!(1_000), "{row}");
    }
}
