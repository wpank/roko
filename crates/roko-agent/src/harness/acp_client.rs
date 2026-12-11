//! Shared ACP (Agent Client Protocol) JSON-RPC 2.0 over stdio client.
//!
//! This module provides [`AcpStdioClient`], a transport-level client for
//! communicating with ACP-speaking agent subprocesses. The client manages
//! a persistent child process and provides methods for the ACP lifecycle:
//!
//! 1. `connect()` -- spawn the subprocess, perform `initialize` handshake
//! 2. `new_session()` -- create a new session (`session/new`)
//! 3. `send_prompt()` -- send a prompt (`session/prompt`)
//! 4. `cancel()` -- cancel an in-flight prompt (`session/cancel`)
//! 5. `load_session()` -- resume a previous session (`session/load`)
//! 6. `close_session()` -- close a session (`session/close`)
//! 7. `shutdown()` -- graceful shutdown
//!
//! The client is harness-agnostic: it forwards raw [`AcpNotification`]
//! values without interpreting their content. Each harness adapter
//! (Cursor, Hermes, OpenClaw) is responsible for parsing notifications
//! into domain-specific events.
//!
//! # Relationship to `ChildProcessRunner`
//!
//! `AcpStdioClient` does **NOT** use [`super::ChildProcessRunner`].
//! They solve different problems:
//!
//! - `ChildProcessRunner` is for one-shot processes (spawn, run to
//!   completion, collect output).
//! - `AcpStdioClient` is for persistent processes (spawn once, send many
//!   requests via JSON-RPC over stdin/stdout).
//!
//! The child stays alive across multiple `session/prompt` turns and is
//! only killed on explicit `shutdown()` or `Drop`.

use crate::process;
use crate::process::ResourceLimits;
use roko_core::agent::ProviderKind;
use roko_core::child_env::CredentialScrub;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufWriter};
use tokio::process::{Child, ChildStdin};
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio::task::JoinHandle;
use tokio::time::Duration;

// ---- Configuration ----------------------------------------------------------

/// Configuration for an ACP stdio client connection.
///
/// Each ACP-speaking harness provides its own constructor that fills in
/// the binary, args, and session prefix. ACP's protocol version is an
/// integer; every constructor sets `"1"`, which `connect` sends as `1`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpStdioConfig {
    /// Path or name of the binary to spawn (e.g. `"cursor"`, `"hermes"`,
    /// `"openclaw"`).
    pub command: String,

    /// Arguments to pass to the binary.
    /// Example for Cursor: `["--force", "--approve-mcps",
    /// "--workspace", "/path", "--output-format", "json", "acp"]`.
    pub args: Vec<String>,

    /// Working directory for the subprocess. If `None`, inherits the
    /// current process's cwd.
    pub cwd: Option<PathBuf>,

    /// Additional env vars to set on the child process.
    pub env: HashMap<String, String>,

    /// Protocol version to send in the `initialize` request. ACP versions
    /// are integers, so a numeric value goes out as a JSON number; anything
    /// else is sent as a string. Always a `String`.
    pub protocol_version: String,

    /// Timeout for the `initialize` handshake and `session/new`.
    pub timeout: Duration,
}

// ---- Event types ------------------------------------------------------------

/// Semantic events from an ACP agent turn.
///
/// These are the high-level events that callers care about. The
/// `AcpStdioClient` emits raw `AcpNotification` values; adapters
/// (Cursor, Hermes, OpenClaw) parse those into `AcpEvent` variants.
#[derive(Debug, Clone)]
pub enum AcpEvent {
    /// Agent output text chunk (streaming).
    Output { text: String },
    /// Agent initiated a tool call.
    ToolCall {
        id: String,
        name: String,
        arguments: serde_json::Value,
    },
    /// Progress update for an in-flight tool call.
    ToolCallUpdate { id: String, progress: String },
    /// Agent is requesting permission to use a tool.
    PermissionRequest {
        id: String,
        tool: String,
        arguments: serde_json::Value,
    },
    /// Token usage report.
    Usage {
        input_tokens: u64,
        output_tokens: u64,
    },
    /// The turn ended with this stop reason.
    StopReason(String),
}

/// A raw ACP notification from the server.
///
/// This is the transport-level representation. Adapters (Cursor, Hermes,
/// OpenClaw) convert these into their own domain-specific event enums
/// or into `AcpEvent` variants.
#[derive(Debug, Clone)]
pub struct AcpNotification {
    /// JSON-RPC method name (e.g. `"session/update"`,
    /// `"session/request_permission"`).
    pub method: String,
    /// The `params` field from the notification.
    pub params: Option<serde_json::Value>,
    /// If the server message had an `id` (server request), it is
    /// preserved here so the adapter can send a response if needed.
    pub server_request_id: Option<u64>,
}

/// Session identifier returned by `session/new`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SessionId(pub String);

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Response from the `initialize` handshake.
#[derive(Clone, Debug)]
pub struct AcpInitResponse {
    pub protocol_version: serde_json::Value,
    pub server_info: serde_json::Value,
    pub raw: serde_json::Value,
}

/// Payload for a `session/prompt` request.
#[derive(Clone, Debug)]
pub struct AcpPromptPayload {
    pub text: String,
    /// Additional fields to merge into the `params` object.
    /// Used by adapters for harness-specific prompt fields.
    pub extra_params: Option<serde_json::Value>,
}

/// Result of a `session/prompt` request (the JSON-RPC response).
#[derive(Clone, Debug)]
pub struct AcpPromptResult {
    /// The raw `result` value from the JSON-RPC response.
    pub raw: serde_json::Value,
    /// Extracted `stopReason` if present.
    pub stop_reason: Option<String>,
}

// ---- Session options --------------------------------------------------------

/// Options for `session/new`. Used by all ACP adapters.
#[derive(Debug, Clone, Default, Serialize)]
pub struct NewSessionOpts {
    /// Explicit session key. If `None`, the server assigns one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_key: Option<String>,

    /// Working directory for the session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,

    /// MCP server configuration to pass to the agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<serde_json::Value>,

    /// If true, reset any existing session state.
    #[serde(default)]
    pub reset: bool,

    /// Additional fields to merge into the `params` object.
    /// Used by adapters for harness-specific session fields.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_params: Option<serde_json::Value>,
}

// ---- Error type -------------------------------------------------------------

/// Errors from ACP operations.
#[derive(Debug, thiserror::Error)]
pub enum AcpError {
    #[error("acp `{method}` failed: {message}")]
    MethodFailed { method: String, message: String },
    #[error("acp connection lost: server exited or pipe closed")]
    Disconnected,
    #[error("acp `{method}` timed out after {elapsed:?}")]
    Timeout {
        method: String,
        elapsed: std::time::Duration,
    },
    #[error("acp protocol error: {0}")]
    Protocol(String),
    #[error("spawn failed: {0}")]
    Spawn(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

// ---- JSON-RPC wire types ----------------------------------------------------

/// Outgoing JSON-RPC 2.0 request.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct JsonRpcRequest {
    jsonrpc: &'static str,
    id: u64,
    method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    params: Option<serde_json::Value>,
}

impl JsonRpcRequest {
    fn new(id: u64, method: impl Into<String>, params: Option<serde_json::Value>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            method: method.into(),
            params,
        }
    }
}

/// Raw incoming message from an ACP server.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawServerMessage {
    id: Option<serde_json::Value>,
    method: Option<String>,
    result: Option<serde_json::Value>,
    error: Option<ServerError>,
    params: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ServerError {
    message: String,
    data: Option<serde_json::Value>,
}

impl RawServerMessage {
    fn is_response(&self) -> bool {
        self.id.is_some() && self.method.is_none()
    }

    /// The read loop takes anything neither a response nor a server request
    /// as a notification; the tests check the three kinds apart.
    #[cfg(test)]
    fn is_notification(&self) -> bool {
        self.method.is_some() && self.id.is_none()
    }

    fn is_server_request(&self) -> bool {
        self.id.is_some() && self.method.is_some()
    }

    fn numeric_id(&self) -> Option<u64> {
        self.id.as_ref().and_then(|v| v.as_u64())
    }
}

// ---- AcpStdioClient ---------------------------------------------------------

/// Capacity of the response queue. Only a few responses are ever queued: the
/// client sends one request at a time, and `recv_response` discards the stale
/// responses it passes.
const RESPONSE_QUEUE_CAPACITY: usize = 64;
/// Capacity of the notification queue. Turns read it only while a prompt runs,
/// so notifications that arrive between turns stay queued.
const NOTIFICATION_QUEUE_CAPACITY: usize = 1024;
/// Slots at the end of the notification queue that only server requests may
/// use, so a backlog of notifications cannot crowd out a request the server
/// waits on.
const SERVER_REQUEST_RESERVE: usize = 64;
/// Capacity of the turn-done queue: one entry per finished `session/prompt`.
const TURN_DONE_QUEUE_CAPACITY: usize = 16;

/// The prompt a turn reads for: the latest `session/prompt` that
/// [`AcpStdioClient::send_prompt`] sent, and its session. The client, its
/// stdout reader and the receivers it lends share it, so that a turn never
/// reads what an earlier prompt left behind, such as the late completion of a
/// prompt that timed out or the notifications that trail it.
#[derive(Debug, Default)]
struct TurnState {
    /// Id of the latest `session/prompt` request; 0 before the first.
    prompt_id: AtomicU64,
    /// Session of the latest prompt.
    session_id: parking_lot::Mutex<Option<String>>,
}

impl TurnState {
    /// Make `prompt_id`, sent in `session`, the latest prompt.
    fn begin(&self, session: &SessionId, prompt_id: u64) {
        *self.session_id.lock() = Some(session.0.clone());
        self.prompt_id.store(prompt_id, Ordering::SeqCst);
    }

    /// Whether `queued` belongs to the latest prompt: the reader queued it
    /// after the prompt was sent, and it names the prompt's session if it
    /// names a session at all.
    fn owns(&self, queued: &QueuedNotification) -> bool {
        if queued.prompt_id != self.prompt_id.load(Ordering::SeqCst) {
            return false;
        }
        let Some(session) = queued
            .notification
            .params
            .as_ref()
            .and_then(|params| params.get("sessionId"))
            .and_then(serde_json::Value::as_str)
        else {
            return true;
        };
        let latest = self.session_id.lock();
        latest.as_deref().is_none_or(|id| id == session)
    }
}

/// A notification as the stdout reader queued it, with the id of the latest
/// prompt at that moment.
#[derive(Debug)]
struct QueuedNotification {
    prompt_id: u64,
    notification: AcpNotification,
}

/// Notifications and server requests, lent to one turn at a time by
/// [`AcpStdioClient::take_notification_rx`]. It skips what earlier prompts
/// left behind: notifications queued before the latest `session/prompt` was
/// sent, and ones that name another session.
#[derive(Debug)]
pub struct AcpNotificationRx {
    queue: mpsc::Receiver<QueuedNotification>,
    turn: Arc<TurnState>,
}

impl AcpNotificationRx {
    /// The next notification for the latest prompt, or `None` once the queue
    /// is closed.
    pub async fn recv(&mut self) -> Option<AcpNotification> {
        loop {
            let queued = self.queue.recv().await?;
            if self.turn.owns(&queued) {
                return Some(queued.notification);
            }
            tracing::debug!(
                "[acp] skipping `{}` left by an earlier prompt",
                queued.notification.method
            );
        }
    }

    /// The next notification for the latest prompt that is already queued,
    /// without waiting.
    pub fn try_recv(&mut self) -> Result<AcpNotification, mpsc::error::TryRecvError> {
        loop {
            let queued = self.queue.try_recv()?;
            if self.turn.owns(&queued) {
                return Ok(queued.notification);
            }
        }
    }
}

/// Turn completions (`session/prompt` results that carry a `stopReason`),
/// lent to one turn at a time by [`AcpStdioClient::take_turn_done_rx`]. It
/// skips the completions of earlier prompts, such as one that timed out or
/// was cancelled and finished late.
#[derive(Debug)]
pub struct AcpTurnDoneRx {
    queue: mpsc::Receiver<(u64, serde_json::Value)>,
    turn: Arc<TurnState>,
}

impl AcpTurnDoneRx {
    /// The completion of the latest prompt, or `None` once the queue is
    /// closed.
    pub async fn recv(&mut self) -> Option<serde_json::Value> {
        loop {
            let (id, result) = self.queue.recv().await?;
            if id == self.turn.prompt_id.load(Ordering::SeqCst) {
                return Some(result);
            }
            tracing::debug!("[acp] skipping the completion of earlier prompt id={id}");
        }
    }
}

/// Shared ACP/JSON-RPC client over stdio.
///
/// Extracted from `CursorConnection` in `cursor_cli_agent.rs`.
/// Parameterized on `AcpStdioConfig` so the same client drives
/// Cursor, Hermes, and OpenClaw ACP servers.
///
/// This client manages its own persistent child process directly.
/// It does NOT use `ChildProcessRunner` (which is for one-shot
/// processes). The child stays alive across multiple `session/prompt`
/// turns and is killed on `shutdown()` or `Drop`.
pub struct AcpStdioClient {
    config: AcpStdioConfig,
    child: Option<Child>,
    stdin: Option<BufWriter<ChildStdin>>,
    next_id: AtomicU64,
    /// Responses to our requests, at most [`RESPONSE_QUEUE_CAPACITY`]. The
    /// stdout reader never waits on a full queue: it drops the new response
    /// with a warning.
    response_rx: Option<mpsc::Receiver<(u64, serde_json::Value)>>,
    /// Notifications and server requests (`server_request_id` set), at most
    /// [`NOTIFICATION_QUEUE_CAPACITY`], each tagged with the prompt it arrived
    /// under. The reader never waits on it. Once only
    /// [`SERVER_REQUEST_RESERVE`] slots are free it drops notifications,
    /// warning once per burst and logging the count when there is room again;
    /// it drops a server request only when the queue is completely full, and
    /// logs an error naming it.
    notification_tx: mpsc::Sender<QueuedNotification>,
    notification_rx: Option<AcpNotificationRx>,
    /// `(request id, result)` for each response that carries a `stopReason`,
    /// at most [`TURN_DONE_QUEUE_CAPACITY`]; the reader drops overflow with a
    /// warning.
    turn_done_tx: mpsc::Sender<(u64, serde_json::Value)>,
    turn_done_rx: Option<AcpTurnDoneRx>,
    /// The latest prompt, the one the lent receivers deliver for.
    turn: Arc<TurnState>,
    session_id: Option<String>,
    reader_handle: Option<JoinHandle<()>>,
    stderr_handle: Option<JoinHandle<()>>,
    resource_limits: Option<ResourceLimits>,
    /// Which inherited provider credentials the subprocess loses.
    credential_scrub: CredentialScrub,
}

impl AcpStdioClient {
    /// Create a new `AcpStdioClient` with the given config.
    ///
    /// Does NOT spawn the process. Call `connect()` to spawn and
    /// perform the `initialize` handshake.
    pub fn new(config: AcpStdioConfig) -> Self {
        let turn = Arc::new(TurnState::default());
        let (notification_tx, notification_rx) = mpsc::channel(NOTIFICATION_QUEUE_CAPACITY);
        let (turn_done_tx, turn_done_rx) = mpsc::channel(TURN_DONE_QUEUE_CAPACITY);
        Self {
            config,
            child: None,
            stdin: None,
            next_id: AtomicU64::new(1),
            response_rx: None,
            notification_tx,
            notification_rx: Some(AcpNotificationRx {
                queue: notification_rx,
                turn: Arc::clone(&turn),
            }),
            turn_done_tx,
            turn_done_rx: Some(AcpTurnDoneRx {
                queue: turn_done_rx,
                turn: Arc::clone(&turn),
            }),
            turn,
            session_id: None,
            reader_handle: None,
            stderr_handle: None,
            resource_limits: None,
            credential_scrub: CredentialScrub::default(),
        }
    }

    /// Apply OS resource limits to the persistent ACP subprocess.
    #[must_use]
    pub fn with_resource_limits(mut self, limits: ResourceLimits) -> Self {
        self.resource_limits = Some(limits);
        self
    }

    /// Replace the policy for which inherited provider credentials the
    /// subprocess loses. [`new`](Self::new) owns no provider credential; the
    /// Cursor, Hermes and OpenClaw constructors own their provider's.
    #[must_use]
    pub fn with_credential_scrub(mut self, scrub: CredentialScrub) -> Self {
        self.credential_scrub = scrub;
        self
    }

    // ---- Convenience constructors -------------------------------------------

    /// Construct a client configured for the Cursor agent ACP server.
    ///
    /// Command: `<binary> --force --approve-mcps --workspace <cwd>
    ///           --output-format json [--model <model>] acp`
    pub fn cursor(binary: impl Into<String>, cwd: PathBuf, model: Option<String>) -> Self {
        let binary = binary.into();
        let mut args = vec![
            "--force".into(),
            "--approve-mcps".into(),
            "--workspace".into(),
            cwd.to_string_lossy().into_owned(),
            "--output-format".into(),
            "json".into(),
        ];
        if let Some(ref m) = model {
            args.push("--model".into());
            args.push(m.clone());
        }
        args.push("acp".into());

        let env: HashMap<String, String> = roko_core::child_env::cargo_child_env(
            &roko_core::child_env::gate_limits(),
            roko_core::child_env::CargoChild::Agent,
        )
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect();

        Self::new(AcpStdioConfig {
            command: binary,
            args,
            cwd: Some(cwd),
            env,
            protocol_version: "1".into(),
            timeout: Duration::from_secs(90),
        })
        .with_credential_scrub(CredentialScrub::for_kind(ProviderKind::CursorCli))
    }

    /// Construct a client configured for the Hermes ACP server.
    ///
    /// Command: `<binary> acp`
    pub fn hermes(binary: impl Into<String>, cwd: PathBuf) -> Self {
        Self::new(AcpStdioConfig {
            command: binary.into(),
            args: vec!["acp".into()],
            cwd: Some(cwd),
            env: HashMap::new(),
            protocol_version: "1".into(),
            timeout: Duration::from_secs(30),
        })
        .with_credential_scrub(CredentialScrub::for_kind(ProviderKind::Hermes))
    }

    /// Construct a client configured for the OpenClaw ACP bridge.
    ///
    /// Command: `<binary> acp [--url <gateway_url>]`
    pub fn openclaw(binary: impl Into<String>, cwd: PathBuf, gateway_url: Option<String>) -> Self {
        let mut args = vec!["acp".into()];
        if let Some(ref url) = gateway_url {
            args.push("--url".into());
            args.push(url.clone());
        }

        Self::new(AcpStdioConfig {
            command: binary.into(),
            args,
            cwd: Some(cwd),
            env: HashMap::new(),
            protocol_version: "1".into(),
            timeout: Duration::from_secs(30),
        })
        .with_credential_scrub(CredentialScrub::for_kind(ProviderKind::OpenClaw))
    }

    // ---- Connection lifecycle ------------------------------------------------

    /// Spawn the ACP server subprocess and perform the `initialize` handshake.
    ///
    /// This method:
    /// 1. Builds a `tokio::process::Command` from `config`.
    /// 2. Spawns the child with piped stdin/stdout/stderr.
    /// 3. Registers the PID for orphan cleanup.
    /// 4. Spawns a stderr reader task (logs lines via `tracing::debug!`).
    /// 5. Spawns a stdout reader task (parses JSON-RPC, routes responses
    ///    to `response_rx` and notifications to `notification_tx`).
    /// 6. Sends the `initialize` JSON-RPC request.
    /// 7. Awaits the response within `config.timeout`.
    /// 8. Returns the parsed `AcpInitResponse`.
    ///
    /// # Errors
    ///
    /// Returns `AcpError::Spawn` if the binary cannot be started.
    /// Returns `AcpError::Timeout` if `initialize` does not respond
    /// within `config.timeout`.
    /// Returns `AcpError::MethodFailed` if the server returns an error.
    pub async fn connect(&mut self) -> Result<AcpInitResponse, AcpError> {
        // --- 1. Build command ---
        let mut cmd =
            process::confined_command(&self.config.command, self.resource_limits.as_ref())
                .map_err(|error| {
                    AcpError::Spawn(format!(
                        "process confinement unavailable for `{}`: {error}",
                        self.config.command
                    ))
                })?;
        cmd.args(&self.config.args);
        if let Some(ref cwd) = self.config.cwd {
            cmd.current_dir(cwd);
        }
        process::apply_credential_scrub(&mut cmd, &self.credential_scrub);
        // The ACP server runs an agent's sessions: mark it as an agent's
        // process (gap-31e8a7). The client knows no agent id, so the mark
        // names an unnamed agent unless the config's variables, applied
        // next, set one.
        cmd.env(
            roko_core::child_env::AGENT_ID_ENV,
            roko_core::child_env::UNNAMED_AGENT_ID,
        );
        for (k, v) in &self.config.env {
            cmd.env(k, v);
        }
        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        // --- 2. Process group + kill_on_drop ---
        process::set_process_group(&mut cmd);
        cmd.kill_on_drop(true);
        // --- 3. Spawn ---
        let mut child = cmd.spawn().map_err(|e| {
            AcpError::Spawn(format!("failed to spawn `{}`: {e}", self.config.command))
        })?;

        if let Some(pid) = child.id() {
            process::register_spawned_pid(pid);
        }

        // --- 4. Take stdio handles ---
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AcpError::Spawn("no stdin on child".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AcpError::Spawn("no stdout on child".into()))?;

        // --- 5. Response channel ---
        let (resp_tx, resp_rx) = mpsc::channel(RESPONSE_QUEUE_CAPACITY);

        // --- 6. Stderr reader task ---
        let stderr_handle = child.stderr.take().map(|stderr| {
            tokio::spawn(async move {
                let reader = tokio::io::BufReader::new(stderr);
                let mut lines = reader.lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if !line.trim().is_empty() {
                        if process::classify_benign_stderr(&line).is_some() {
                            tracing::trace!("[acp/stderr] {line}");
                        } else {
                            tracing::debug!("[acp/stderr] {line}");
                        }
                    }
                }
            })
        });

        // --- 7. Stdout reader task ---
        let router = ServerMessageRouter::new(
            resp_tx,
            self.notification_tx.clone(),
            self.turn_done_tx.clone(),
            Arc::clone(&self.turn),
        );
        let reader_handle = tokio::spawn(router.run(stdout));

        // --- 8. Store handles ---
        self.child = Some(child);
        self.stdin = Some(tokio::io::BufWriter::new(stdin));
        self.reader_handle = Some(reader_handle);
        self.stderr_handle = stderr_handle;
        self.response_rx = Some(resp_rx);

        // --- 9. Send `initialize` request ---
        let init_params = self.initialize_params();
        let id = self.send_request("initialize", Some(init_params)).await?;

        // --- 10. Await response ---
        let resp = tokio::time::timeout(self.config.timeout, self.recv_response(id))
            .await
            .map_err(|_| AcpError::Timeout {
                method: "initialize".into(),
                elapsed: self.config.timeout,
            })??;

        tracing::info!("[acp] initialize OK: {resp}");

        // --- 11. Parse into AcpInitResponse ---
        let init_response = AcpInitResponse {
            protocol_version: resp
                .get("protocolVersion")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
            server_info: resp
                .get("serverInfo")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
            raw: resp,
        };

        Ok(init_response)
    }

    /// Params of the `initialize` request. ACP's `protocolVersion` is an
    /// integer, so a numeric `protocol_version` goes out as a JSON number.
    fn initialize_params(&self) -> serde_json::Value {
        let protocol_version = protocol_version_json(&self.config.protocol_version);
        serde_json::json!({
            "protocolVersion": protocol_version,
            "clientInfo": {
                "name": "roko",
                "version": env!("CARGO_PKG_VERSION")
            },
            "clientCapabilities": {}
        })
    }

    // ---- Request/response primitives ----------------------------------------

    /// Send a JSON-RPC request and return the assigned ID.
    pub async fn send_request(
        &mut self,
        method: &str,
        params: Option<serde_json::Value>,
    ) -> Result<u64, AcpError> {
        if self.stdin.is_none() {
            return Err(AcpError::Disconnected);
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.write_request(id, method, params).await?;
        Ok(id)
    }

    /// Write the JSON-RPC request `id` to the server's stdin.
    async fn write_request(
        &mut self,
        id: u64,
        method: &str,
        params: Option<serde_json::Value>,
    ) -> Result<(), AcpError> {
        let req = JsonRpcRequest::new(id, method, params);
        let json = serde_json::to_string(&req)
            .map_err(|e| AcpError::Protocol(format!("serialize: {e}")))?;
        self.write_message(json).await
    }

    /// Write one JSON-RPC message, a line of JSON, to the server's stdin.
    async fn write_message(&mut self, mut json: String) -> Result<(), AcpError> {
        let stdin = self.stdin.as_mut().ok_or(AcpError::Disconnected)?;
        tracing::debug!("[acp] -> {}", &json[..json.floor_char_boundary(500)]);
        json.push('\n');
        stdin
            .write_all(json.as_bytes())
            .await
            .map_err(AcpError::Io)?;
        stdin.flush().await.map_err(AcpError::Io)?;
        Ok(())
    }

    /// Answer a server request so the agent is not left waiting: a
    /// `session/request_permission` gets the offered option that matches
    /// `allow`, or a cancelled outcome when none does, and any other method
    /// a JSON-RPC "method not found" error. A plain notification needs no
    /// answer and is left alone.
    pub async fn answer_server_request(
        &mut self,
        request: &AcpNotification,
        allow: bool,
    ) -> Result<(), AcpError> {
        match server_request_reply(request, allow) {
            Some(reply) => self.write_message(reply.to_string()).await,
            None => Ok(()),
        }
    }

    /// Wait for a response with the given ID.
    ///
    /// Discards responses with non-matching IDs (stale responses from
    /// cancelled requests). Returns `AcpError::Disconnected` if the
    /// channel is closed.
    pub async fn recv_response(&mut self, expected_id: u64) -> Result<serde_json::Value, AcpError> {
        let rx = self.response_rx.as_mut().ok_or(AcpError::Disconnected)?;
        loop {
            match rx.recv().await {
                Some((id, val)) => {
                    if id != expected_id {
                        tracing::debug!(
                            "[acp] discarding stale response id={id} (want {expected_id})"
                        );
                        continue;
                    }
                    if val.get("error").is_some() {
                        let err_msg = val["error"].as_str().unwrap_or("unknown error").to_string();
                        return Err(AcpError::MethodFailed {
                            method: format!("response(id={expected_id})"),
                            message: err_msg,
                        });
                    }
                    return Ok(val);
                }
                None => {
                    return Err(AcpError::Disconnected);
                }
            }
        }
    }

    // ---- Session lifecycle --------------------------------------------------

    /// Create a new ACP session via `session/new`.
    ///
    /// The session ID is extracted from the response and stored
    /// internally. Returns the `SessionId` for use with other methods.
    pub async fn new_session(&mut self, opts: NewSessionOpts) -> Result<SessionId, AcpError> {
        let cwd = opts
            .cwd
            .as_ref()
            .or(self.config.cwd.as_ref())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| ".".into());

        let mut params = serde_json::json!({
            "cwd": cwd,
            "mode": "agent",
            "mcpServers": opts.mcp_servers.clone().unwrap_or(serde_json::json!([])),
        });

        // Merge session key if provided.
        if let Some(ref key) = opts.session_key {
            params
                .as_object_mut()
                .expect("params was constructed as a JSON object literal")
                .insert("sessionKey".into(), serde_json::Value::String(key.clone()));
        }

        // Merge reset flag.
        if opts.reset {
            params
                .as_object_mut()
                .expect("params was constructed as a JSON object literal")
                .insert("reset".into(), serde_json::Value::Bool(true));
        }

        // Merge any extra params from the adapter.
        if let Some(extra) = opts.extra_params
            && let (Some(base), Some(ext)) = (params.as_object_mut(), extra.as_object())
        {
            for (k, v) in ext {
                base.insert(k.clone(), v.clone());
            }
        }

        let id = self.send_request("session/new", Some(params)).await?;

        let resp = tokio::time::timeout(self.config.timeout, self.recv_response(id))
            .await
            .map_err(|_| AcpError::Timeout {
                method: "session/new".into(),
                elapsed: self.config.timeout,
            })??;

        let session_id = resp
            .get("sessionId")
            .or_else(|| resp.get("session_id"))
            .or_else(|| resp.get("id"))
            .and_then(|s| s.as_str())
            .map(String::from)
            .ok_or_else(|| {
                AcpError::Protocol(format!("no sessionId in session/new response: {resp}"))
            })?;

        self.session_id = Some(session_id.clone());
        tracing::info!("[acp] session created: {session_id}");
        Ok(SessionId(session_id))
    }

    /// Send a `session/prompt` request. Returns the request ID.
    ///
    /// This prompt becomes the latest one: from here on the lent receivers
    /// deliver only its notifications and its completion.
    ///
    /// The caller must:
    /// 1. Take the notification receiver via `take_notification_rx()`.
    /// 2. Take the turn-done receiver via `take_turn_done_rx()`.
    /// 3. Use `tokio::select!` to listen for `AcpNotification` events
    ///    (streaming) and the turn-done signal (completion).
    /// 4. Optionally call `recv_response(id)` to get the final response
    ///    value (it will return immediately since the response was already
    ///    routed to `resp_tx` by the reader task).
    pub async fn send_prompt(
        &mut self,
        session: &SessionId,
        payload: AcpPromptPayload,
    ) -> Result<u64, AcpError> {
        // Check liveness.
        if let Some(child) = &mut self.child {
            if let Ok(Some(_status)) = child.try_wait() {
                return Err(AcpError::Disconnected);
            }
        } else {
            return Err(AcpError::Disconnected);
        }

        let mut params = serde_json::json!({
            "sessionId": session.0,
            "prompt": [{
                "type": "text",
                "text": payload.text,
            }],
        });

        // Merge extra params (adapter-specific fields).
        if let Some(extra) = payload.extra_params
            && let (Some(base), Some(ext)) = (params.as_object_mut(), extra.as_object())
        {
            for (k, v) in ext {
                base.insert(k.clone(), v.clone());
            }
        }

        // From here on the lent receivers deliver only this prompt's
        // notifications and completion. Mark the turn before writing, so
        // nothing the server sends for this prompt can arrive first.
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.turn.begin(session, id);
        self.write_request(id, "session/prompt", Some(params))
            .await?;
        Ok(id)
    }

    /// Cancel an in-flight prompt via `session/cancel`.
    pub async fn cancel(&mut self, session: &SessionId) -> Result<(), AcpError> {
        let id = self
            .send_request(
                "session/cancel",
                Some(serde_json::json!({ "sessionId": session.0 })),
            )
            .await?;
        let _ = tokio::time::timeout(Duration::from_secs(5), self.recv_response(id)).await;
        Ok(())
    }

    /// Resume a previous session via `session/load`.
    pub async fn load_session(
        &mut self,
        session: &SessionId,
    ) -> Result<serde_json::Value, AcpError> {
        let id = self
            .send_request(
                "session/load",
                Some(serde_json::json!({ "sessionId": session.0 })),
            )
            .await?;
        let resp = tokio::time::timeout(self.config.timeout, self.recv_response(id))
            .await
            .map_err(|_| AcpError::Timeout {
                method: "session/load".into(),
                elapsed: self.config.timeout,
            })??;
        Ok(resp)
    }

    /// Close a session via `session/close`.
    pub async fn close_session(&mut self, session: &SessionId) -> Result<(), AcpError> {
        let id = self
            .send_request(
                "session/close",
                Some(serde_json::json!({ "sessionId": session.0 })),
            )
            .await?;
        let _ = tokio::time::timeout(Duration::from_secs(5), self.recv_response(id)).await;
        Ok(())
    }

    // ---- Shutdown -----------------------------------------------------------

    /// Graceful shutdown: kill_tree handles stdin-close -> SIGTERM -> SIGKILL.
    ///
    /// After calling this, the client is in a disconnected state.
    /// You may call `connect()` again to respawn.
    pub async fn shutdown(&mut self) -> Result<(), AcpError> {
        let pid = self.child.as_ref().and_then(|c| c.id());

        if let Some(child) = &mut self.child {
            let _ = process::kill_tree(child, Duration::from_millis(process::GRACE_STDIN_CLOSE_MS))
                .await;
        }

        if let Some(pid) = pid {
            process::unregister_pid(pid);
        }

        if let Some(h) = self.reader_handle.take() {
            h.abort();
        }
        if let Some(h) = self.stderr_handle.take() {
            h.abort();
        }

        self.child = None;
        self.stdin = None;
        self.response_rx = None;
        self.session_id = None;

        Ok(())
    }

    /// Alias for `shutdown()` for compatibility with code that expects
    /// a `kill()` method (e.g. `CursorConnection::kill()`).
    pub async fn kill(&mut self) {
        let _ = self.shutdown().await;
    }

    // ---- Accessor methods ---------------------------------------------------

    /// Take ownership of the notification receiver.
    ///
    /// Only one consumer can hold this at a time. Returns `None` if
    /// already taken. The caller must return it via `return_notification_rx`
    /// when done.
    pub fn take_notification_rx(&mut self) -> Option<AcpNotificationRx> {
        self.notification_rx.take()
    }

    /// Return the notification receiver after use.
    pub fn return_notification_rx(&mut self, rx: AcpNotificationRx) {
        self.notification_rx = Some(rx);
    }

    /// Take ownership of the turn-done receiver.
    ///
    /// The reader task sends to this channel when a response with
    /// `stopReason` is received. Used by adapters to detect turn
    /// completion in their event loops.
    pub fn take_turn_done_rx(&mut self) -> Option<AcpTurnDoneRx> {
        self.turn_done_rx.take()
    }

    /// Return the turn-done receiver after use.
    pub fn return_turn_done_rx(&mut self, rx: AcpTurnDoneRx) {
        self.turn_done_rx = Some(rx);
    }

    /// Get the current session ID, if any.
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// Check if the subprocess is still alive.
    pub fn is_alive(&mut self) -> bool {
        match &mut self.child {
            Some(c) => c.try_wait().ok().flatten().is_none(),
            None => false,
        }
    }

    /// Access the config.
    pub fn config(&self) -> &AcpStdioConfig {
        &self.config
    }
}

impl Drop for AcpStdioClient {
    fn drop(&mut self) {
        // Best-effort synchronous cleanup. Dropping a JoinHandle only
        // detaches its task, so abort the reader tasks here. The child
        // process is killed by `kill_on_drop(true)` set during spawn, which
        // leaves unregistering its PID.
        if let Some(handle) = self.reader_handle.take() {
            handle.abort();
        }
        if let Some(handle) = self.stderr_handle.take() {
            handle.abort();
        }
        if let Some(pid) = self.child.as_ref().and_then(|c| c.id()) {
            process::unregister_pid(pid);
        }
    }
}

/// The JSON-RPC response to the server request `request`, or `None` for a
/// plain notification. See [`AcpStdioClient::answer_server_request`].
fn server_request_reply(request: &AcpNotification, allow: bool) -> Option<serde_json::Value> {
    let id = request.server_request_id?;
    let reply = if request.method == "session/request_permission" {
        let outcome = permission_outcome(request.params.as_ref(), allow);
        serde_json::json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}})
    } else {
        let message = format!("method not found: {}", request.method);
        let error = serde_json::json!({"code": -32601, "message": message});
        serde_json::json!({"jsonrpc": "2.0", "id": id, "error": error})
    };
    Some(reply)
}

/// ACP's `RequestPermissionOutcome` for a permission request with `params`:
/// the offered option that matches `allow`, a one-time option first, or
/// `cancelled` when none matches.
fn permission_outcome(params: Option<&serde_json::Value>, allow: bool) -> serde_json::Value {
    let (once, always) = if allow {
        ("allow_once", "allow_always")
    } else {
        ("reject_once", "reject_always")
    };
    match offered_option(params, once).or_else(|| offered_option(params, always)) {
        Some(option_id) => serde_json::json!({"outcome": "selected", "optionId": option_id}),
        None => serde_json::json!({"outcome": "cancelled"}),
    }
}

/// The `optionId` of the first option of kind `kind` among a permission
/// request's `options`.
fn offered_option<'a>(params: Option<&'a serde_json::Value>, kind: &str) -> Option<&'a str> {
    params?
        .get("options")?
        .as_array()?
        .iter()
        .find(|option| option["kind"] == kind)?
        .get("optionId")?
        .as_str()
}

/// `version` as the `initialize` request sends it: a JSON number when it is
/// numeric, as ACP versions are, and a string otherwise.
fn protocol_version_json(version: &str) -> serde_json::Value {
    match version.parse::<u64>() {
        Ok(number) => serde_json::json!(number),
        Err(_) => serde_json::json!(version),
    }
}

// ---- Stdout reader ----------------------------------------------------------

/// Routes the server's stdout lines to the client's queues. It never waits on
/// a queue, so a turn that stops reading notifications cannot hold up the
/// responses `recv_response` waits for. The [`AcpStdioClient`] fields describe
/// what each queue drops when it is full.
struct ServerMessageRouter {
    responses: mpsc::Sender<(u64, serde_json::Value)>,
    notifications: mpsc::Sender<QueuedNotification>,
    turn_done: mpsc::Sender<(u64, serde_json::Value)>,
    /// The latest prompt, which tags each queued notification.
    turn: Arc<TurnState>,
    /// Notifications dropped since the queue last took one.
    dropped_notifications: u64,
}

impl ServerMessageRouter {
    fn new(
        responses: mpsc::Sender<(u64, serde_json::Value)>,
        notifications: mpsc::Sender<QueuedNotification>,
        turn_done: mpsc::Sender<(u64, serde_json::Value)>,
        turn: Arc<TurnState>,
    ) -> Self {
        Self {
            responses,
            notifications,
            turn_done,
            turn,
            dropped_notifications: 0,
        }
    }

    /// Route each line of `stdout` until it closes.
    async fn run(mut self, stdout: impl tokio::io::AsyncRead + Unpin) {
        let mut lines = tokio::io::BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            self.route(&line);
        }
        // Process exited or stdout closed.
    }

    fn route(&mut self, line: &str) {
        if line.trim().is_empty() {
            return;
        }
        // Cut at a char boundary: a byte offset can split a character.
        let shown = &line[..line.floor_char_boundary(200)];
        tracing::trace!("[acp] <- {shown}");

        match serde_json::from_str::<RawServerMessage>(line) {
            Ok(msg) if msg.is_response() => self.route_response(msg),
            Ok(msg) => self.route_notification(&msg),
            Err(e) => {
                tracing::warn!("[acp] parse error: {e}: {shown}");
            }
        }
    }

    /// Has id, no method -> response to our request.
    fn route_response(&self, msg: RawServerMessage) {
        let id = msg.numeric_id().unwrap_or(0);
        let val = if let Some(err) = msg.error {
            let error_msg = if let Some(data) = &err.data {
                if let Some(msg_val) = data.get("message").and_then(|v| v.as_str()) {
                    format!("{} ({})", err.message, msg_val)
                } else {
                    err.message.clone()
                }
            } else {
                err.message.clone()
            };
            serde_json::json!({"error": error_msg})
        } else {
            msg.result.unwrap_or(serde_json::Value::Null)
        };

        // Detect turn completion: stopReason in the response.
        if val.get("stopReason").and_then(|s| s.as_str()).is_some()
            && let Err(TrySendError::Full(_)) = self.turn_done.try_send((id, val.clone()))
        {
            tracing::warn!("[acp] turn-done queue full; dropped the end of request id={id}");
        }
        if let Err(TrySendError::Full(_)) = self.responses.try_send((id, val)) {
            tracing::warn!("[acp] response queue full; dropped the response to id={id}");
        }
    }

    /// Notification or server request -> forward to adapter.
    fn route_notification(&mut self, msg: &RawServerMessage) {
        let notification = AcpNotification {
            method: msg.method.clone().unwrap_or_default(),
            params: msg.params.clone(),
            server_request_id: if msg.is_server_request() {
                msg.numeric_id()
            } else {
                None
            },
        };
        let queued = QueuedNotification {
            prompt_id: self.turn.prompt_id.load(Ordering::SeqCst),
            notification,
        };
        if queued.notification.server_request_id.is_none() {
            if self.notifications.capacity() <= SERVER_REQUEST_RESERVE {
                if self.dropped_notifications == 0 {
                    tracing::warn!("[acp] notification queue full; dropping notifications");
                }
                self.dropped_notifications += 1;
                return;
            }
            if self.dropped_notifications > 0 {
                tracing::warn!(
                    "[acp] notification queue has room again after dropping {} notifications",
                    self.dropped_notifications
                );
                self.dropped_notifications = 0;
            }
        }
        if let Err(TrySendError::Full(dropped)) = self.notifications.try_send(queued) {
            tracing::error!(
                "[acp] notification queue full; dropped server request `{}` (id={:?})",
                dropped.notification.method,
                dropped.notification.server_request_id
            );
        }
    }
}

// ---- Test support -----------------------------------------------------------

/// Stand-in ACP servers for the agent tests, run with `bash -c`.
#[cfg(test)]
pub(crate) mod test_servers {
    use super::{AcpStdioClient, AcpStdioConfig};
    use std::collections::HashMap;
    use tokio::time::Duration;

    /// Answers the handshake and `session/new`, then answers a prompt with
    /// twenty `session/update` notifications, "0," to "19,", followed at
    /// once by the turn's completion. Other requests get an empty result.
    pub(crate) const BURST_THEN_DONE: &str = r##"
set -u
while IFS= read -r line; do
    id="${line#*\"id\":}"
    id="${id%%,*}"
    id="${id%%\}*}"
    case "$line" in
        *'"method":"initialize"'*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1}}\n' "$id" ;;
        *'"method":"session/new"'*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"s-1"}}\n' "$id" ;;
        *'"method":"session/prompt"'*)
            for ((i = 0; i < 20; i++)); do
                printf '{"jsonrpc":"2.0","method":"session/update","params":{"text":"%s,"}}\n' "$i"
            done
            printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id" ;;
        *)
            printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
    esac
done
"##;

    /// The output an agent should report for a [`BURST_THEN_DONE`] turn.
    pub(crate) fn burst_text() -> String {
        (0..20).map(|i| format!("{i},")).collect()
    }

    /// A client whose server is the stand-in `script`, run with `bash -c`.
    pub(crate) fn client(script: &str) -> AcpStdioClient {
        AcpStdioClient::new(AcpStdioConfig {
            command: "bash".into(),
            args: vec!["-c".into(), script.into()],
            cwd: Some(std::env::temp_dir()),
            env: HashMap::new(),
            protocol_version: "1".into(),
            timeout: Duration::from_secs(10),
        })
    }
}

// ---- Tests ------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;
    use tokio::sync::mpsc;

    // -- Helpers -------------------------------------------------------------

    fn test_config() -> AcpStdioConfig {
        AcpStdioConfig {
            command: "echo".into(),
            args: vec![],
            cwd: Some(std::env::temp_dir()),
            env: HashMap::new(),
            protocol_version: "1".into(),
            timeout: std::time::Duration::from_secs(5),
        }
    }

    fn write_script(path: &std::path::Path, body: &str) {
        std::fs::write(path, body).expect("write script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(path)
                .expect("script metadata")
                .permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(path, perms).expect("chmod script");
        }
    }

    /// Mock ACP server script that responds to initialize, session/new,
    /// and session/prompt. Uses only bash builtins for portability.
    fn mock_acp_script() -> String {
        r#"#!/bin/bash
set -u
req_num=0
while IFS= read -r line; do
    [ -z "$line" ] && continue
    req_num=$((req_num + 1))
    case "$req_num" in
        1)
            id="${line##*\"id\":}"
            id="${id%%,*}"
            id="${id%%\}*}"
            printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"serverInfo":{"name":"mock-acp"}}}\n' "$id"
            ;;
        2)
            id="${line##*\"id\":}"
            id="${id%%,*}"
            id="${id%%\}*}"
            printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"test-session-001"}}\n' "$id"
            ;;
        *)
            id="${line##*\"id\":}"
            id="${id%%,*}"
            id="${id%%\}*}"
            printf '{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"text":"hello from cursor"}}}}\n'
            printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id"
            ;;
    esac
done
"#
        .to_string()
    }

    /// Extended mock that emits tool_call, tool_call_update, and
    /// permission_request notifications for richer event testing.
    fn mock_acp_script_with_tools() -> String {
        r#"#!/bin/bash
set -u
req_num=0
while IFS= read -r line; do
    [ -z "$line" ] && continue
    req_num=$((req_num + 1))
    case "$req_num" in
        1)
            id="${line##*\"id\":}"
            id="${id%%,*}"
            id="${id%%\}*}"
            printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2024-11-05","serverInfo":{"name":"mock-acp-tools"}}}\n' "$id"
            ;;
        2)
            id="${line##*\"id\":}"
            id="${id%%,*}"
            id="${id%%\}*}"
            printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"tool-session-001"}}\n' "$id"
            ;;
        *)
            id="${line##*\"id\":}"
            id="${id%%,*}"
            id="${id%%\}*}"
            # Emit a tool_call notification
            printf '{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"tool_call","title":"Read file","kind":"read"}}}\n'
            # Emit a tool_call_update notification
            printf '{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"tool_call_update","status":"completed","rawOutput":{"content":"file contents"}}}}\n'
            # Emit a text chunk
            printf '{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"text":"done reading"}}}}\n'
            # Emit the final response
            printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id"
            ;;
    esac
done
"#
        .to_string()
    }

    /// Mock that returns a JSON-RPC error on session/new.
    fn mock_acp_script_session_error() -> String {
        r#"#!/bin/bash
set -u
req_num=0
while IFS= read -r line; do
    [ -z "$line" ] && continue
    req_num=$((req_num + 1))
    case "$req_num" in
        1)
            id="${line##*\"id\":}"
            id="${id%%,*}"
            id="${id%%\}*}"
            printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"serverInfo":{"name":"mock-error"}}}\n' "$id"
            ;;
        2)
            id="${line##*\"id\":}"
            id="${id%%,*}"
            id="${id%%\}*}"
            printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32600,"message":"session limit reached"}}\n' "$id"
            ;;
        *)
            ;;
    esac
done
"#
        .to_string()
    }

    // -- Unit tests ----------------------------------------------------------

    #[tokio::test]
    async fn json_rpc_request_serialization() {
        let req = JsonRpcRequest::new(
            42,
            "session/prompt",
            Some(serde_json::json!({"test": true})),
        );
        let json = serde_json::to_string(&req).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["jsonrpc"], "2.0");
        assert_eq!(parsed["id"], 42);
        assert_eq!(parsed["method"], "session/prompt");
        assert_eq!(parsed["params"]["test"], true);
    }

    #[tokio::test]
    async fn json_rpc_request_without_params() {
        let req = JsonRpcRequest::new(1, "initialize", None);
        let json = serde_json::to_string(&req).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["jsonrpc"], "2.0");
        assert_eq!(parsed["id"], 1);
        assert_eq!(parsed["method"], "initialize");
        // params should be absent (skip_serializing_if)
        assert!(parsed.get("params").is_none());
    }

    #[tokio::test]
    async fn raw_server_message_classification() {
        // Response (has id, no method)
        let msg: RawServerMessage =
            serde_json::from_str(r#"{"id":1,"result":{"ok":true}}"#).unwrap();
        assert!(msg.is_response());
        assert!(!msg.is_notification());
        assert!(!msg.is_server_request());
        assert_eq!(msg.numeric_id(), Some(1));

        // Notification (has method, no id)
        let msg: RawServerMessage =
            serde_json::from_str(r#"{"method":"session/update","params":{"update":{}}}"#).unwrap();
        assert!(msg.is_notification());
        assert!(!msg.is_response());
        assert!(!msg.is_server_request());
        assert_eq!(msg.numeric_id(), None);

        // Server request (has both id and method)
        let msg: RawServerMessage =
            serde_json::from_str(r#"{"id":5,"method":"session/update","params":{}}"#).unwrap();
        assert!(msg.is_server_request());
        assert!(!msg.is_notification());
        assert!(!msg.is_response());
        assert_eq!(msg.numeric_id(), Some(5));
    }

    #[test]
    fn acp_methods_use_slash_notation() {
        let methods = [
            "initialize",
            "session/new",
            "session/prompt",
            "session/cancel",
            "session/load",
            "session/close",
        ];
        for m in &methods {
            if m.contains('/') {
                assert!(
                    !m.contains(char::is_uppercase),
                    "ACP method '{m}' should not contain uppercase chars"
                );
            }
        }
    }

    #[tokio::test]
    async fn request_id_correlation() {
        let (tx, rx) = mpsc::channel(RESPONSE_QUEUE_CAPACITY);
        let (notif_tx, _notif_rx) = mpsc::channel(NOTIFICATION_QUEUE_CAPACITY);
        let (td_tx, _td_rx) = mpsc::channel(TURN_DONE_QUEUE_CAPACITY);

        let mut client = AcpStdioClient {
            config: test_config(),
            child: None,
            stdin: None,
            next_id: AtomicU64::new(1),
            response_rx: Some(rx),
            notification_tx: notif_tx,
            notification_rx: None,
            turn_done_tx: td_tx,
            turn_done_rx: None,
            turn: Arc::default(),
            session_id: None,
            reader_handle: None,
            stderr_handle: None,
            resource_limits: None,
            credential_scrub: CredentialScrub::default(),
        };

        // Send responses out of order.
        tx.try_send((3, serde_json::json!({"result": "third"})))
            .unwrap();
        tx.try_send((1, serde_json::json!({"result": "first"})))
            .unwrap();
        tx.try_send((2, serde_json::json!({"result": "second"})))
            .unwrap();

        // Request ID 1 should skip ID 3 and return.
        let resp = client.recv_response(1).await.unwrap();
        assert_eq!(resp["result"], "first");
    }

    #[tokio::test]
    async fn disconnected_on_closed_channel() {
        let (tx, rx) = mpsc::channel::<(u64, serde_json::Value)>(RESPONSE_QUEUE_CAPACITY);
        let (notif_tx, _) = mpsc::channel(NOTIFICATION_QUEUE_CAPACITY);
        let (td_tx, _) = mpsc::channel(TURN_DONE_QUEUE_CAPACITY);

        let mut client = AcpStdioClient {
            config: test_config(),
            child: None,
            stdin: None,
            next_id: AtomicU64::new(1),
            response_rx: Some(rx),
            notification_tx: notif_tx,
            notification_rx: None,
            turn_done_tx: td_tx,
            turn_done_rx: None,
            turn: Arc::default(),
            session_id: None,
            reader_handle: None,
            stderr_handle: None,
            resource_limits: None,
            credential_scrub: CredentialScrub::default(),
        };

        // Drop the sender to close the channel.
        drop(tx);

        let result = client.recv_response(1).await;
        assert!(matches!(result, Err(AcpError::Disconnected)));
    }

    #[tokio::test]
    async fn error_response_handling() {
        let (tx, rx) = mpsc::channel(RESPONSE_QUEUE_CAPACITY);
        let (notif_tx, _) = mpsc::channel(NOTIFICATION_QUEUE_CAPACITY);
        let (td_tx, _) = mpsc::channel(TURN_DONE_QUEUE_CAPACITY);

        let mut client = AcpStdioClient {
            config: test_config(),
            child: None,
            stdin: None,
            next_id: AtomicU64::new(1),
            response_rx: Some(rx),
            notification_tx: notif_tx,
            notification_rx: None,
            turn_done_tx: td_tx,
            turn_done_rx: None,
            turn: Arc::default(),
            session_id: None,
            reader_handle: None,
            stderr_handle: None,
            resource_limits: None,
            credential_scrub: CredentialScrub::default(),
        };

        tx.try_send((1, serde_json::json!({"error": "auth failed"})))
            .unwrap();

        let result = client.recv_response(1).await;
        assert!(matches!(result, Err(AcpError::MethodFailed { .. })));
        if let Err(AcpError::MethodFailed { message, .. }) = result {
            assert!(message.contains("auth failed"));
        }
    }

    #[test]
    fn cursor_constructor_builds_correct_args() {
        let client = AcpStdioClient::cursor(
            "cursor",
            PathBuf::from("/workspace"),
            Some("claude-sonnet".into()),
        );
        let cfg = client.config();
        assert_eq!(cfg.command, "cursor");
        assert_eq!(cfg.protocol_version, "1");
        assert!(cfg.args.contains(&"--force".to_string()));
        assert!(cfg.args.contains(&"acp".to_string()));
        assert!(cfg.args.contains(&"--model".to_string()));
        assert!(cfg.args.contains(&"claude-sonnet".to_string()));
        assert_eq!(
            cfg.env.get("CARGO_INCREMENTAL").map(|s| s.as_str()),
            Some("0")
        );
        assert_eq!(
            cfg.env.get("CARGO_BUILD_JOBS").map(|s| s.as_str()),
            Some("2")
        );
    }

    #[test]
    fn cursor_constructor_without_model() {
        let client = AcpStdioClient::cursor("cursor", PathBuf::from("/workspace"), None);
        let cfg = client.config();
        assert!(!cfg.args.contains(&"--model".to_string()));
        // acp should be the last arg
        assert_eq!(cfg.args.last().map(|s| s.as_str()), Some("acp"));
    }

    #[test]
    fn hermes_constructor_builds_correct_args() {
        let client = AcpStdioClient::hermes("hermes", PathBuf::from("/workspace"));
        let cfg = client.config();
        assert_eq!(cfg.command, "hermes");
        assert_eq!(cfg.protocol_version, "1");
        assert_eq!(cfg.args, vec!["acp"]);
        assert!(cfg.env.is_empty());
    }

    #[test]
    fn openclaw_constructor_builds_correct_args() {
        let client = AcpStdioClient::openclaw(
            "openclaw",
            PathBuf::from("/workspace"),
            Some("ws://localhost:18789".into()),
        );
        let cfg = client.config();
        assert_eq!(cfg.command, "openclaw");
        assert_eq!(cfg.protocol_version, "1");
        assert!(cfg.args.contains(&"--url".to_string()));
        assert!(cfg.args.contains(&"ws://localhost:18789".to_string()));
    }

    #[test]
    fn openclaw_constructor_without_gateway() {
        let client = AcpStdioClient::openclaw("openclaw", PathBuf::from("/workspace"), None);
        let cfg = client.config();
        assert!(!cfg.args.contains(&"--url".to_string()));
        assert_eq!(cfg.args, vec!["acp"]);
    }

    #[test]
    fn notification_rx_take_and_return() {
        let mut client = AcpStdioClient::new(test_config());
        // First take should succeed.
        let rx = client.take_notification_rx();
        assert!(rx.is_some());
        // Second take should return None.
        assert!(client.take_notification_rx().is_none());
        // Return and take again should succeed.
        client.return_notification_rx(rx.unwrap());
        assert!(client.take_notification_rx().is_some());
    }

    #[test]
    fn turn_done_rx_take_and_return() {
        let mut client = AcpStdioClient::new(test_config());
        let rx = client.take_turn_done_rx();
        assert!(rx.is_some());
        assert!(client.take_turn_done_rx().is_none());
        client.return_turn_done_rx(rx.unwrap());
        assert!(client.take_turn_done_rx().is_some());
    }

    #[test]
    fn is_alive_without_child() {
        let mut client = AcpStdioClient::new(test_config());
        assert!(!client.is_alive());
    }

    #[test]
    fn session_id_initially_none() {
        let client = AcpStdioClient::new(test_config());
        assert!(client.session_id().is_none());
    }

    #[test]
    fn new_session_opts_default() {
        let opts = NewSessionOpts::default();
        assert!(opts.session_key.is_none());
        assert!(opts.cwd.is_none());
        assert!(opts.mcp_servers.is_none());
        assert!(!opts.reset);
        assert!(opts.extra_params.is_none());
    }

    #[test]
    fn session_id_display() {
        let sid = SessionId("test-123".into());
        assert_eq!(format!("{sid}"), "test-123");
    }

    #[test]
    fn acp_error_display() {
        let err = AcpError::Disconnected;
        assert_eq!(
            format!("{err}"),
            "acp connection lost: server exited or pipe closed"
        );

        let err = AcpError::MethodFailed {
            method: "initialize".into(),
            message: "bad version".into(),
        };
        assert_eq!(format!("{err}"), "acp `initialize` failed: bad version");

        let err = AcpError::Timeout {
            method: "session/new".into(),
            elapsed: std::time::Duration::from_secs(30),
        };
        assert!(format!("{err}").contains("session/new"));
        assert!(format!("{err}").contains("30"));
    }

    #[tokio::test]
    async fn send_prompt_without_connection_returns_disconnected() {
        let mut client = AcpStdioClient::new(test_config());
        let session = SessionId("fake".into());
        let result = client
            .send_prompt(
                &session,
                AcpPromptPayload {
                    text: "hello".into(),
                    extra_params: None,
                },
            )
            .await;
        assert!(matches!(result, Err(AcpError::Disconnected)));
    }

    #[tokio::test]
    async fn send_request_without_connection_returns_disconnected() {
        let mut client = AcpStdioClient::new(test_config());
        let result = client.send_request("initialize", None).await;
        assert!(matches!(result, Err(AcpError::Disconnected)));
    }

    #[tokio::test]
    async fn recv_response_without_connection_returns_disconnected() {
        let mut client = AcpStdioClient::new(test_config());
        let result = client.recv_response(1).await;
        assert!(matches!(result, Err(AcpError::Disconnected)));
    }

    // -- Fixture-based JSON-RPC trace tests ----------------------------------

    /// Test the reader task's message routing by verifying that raw
    /// JSON-RPC traces produce the expected channel outputs.
    #[tokio::test]
    async fn reader_task_routes_response_and_notification() {
        let (resp_tx, mut resp_rx) = mpsc::channel(RESPONSE_QUEUE_CAPACITY);
        let (notif_tx, mut notif_rx) = mpsc::channel(NOTIFICATION_QUEUE_CAPACITY);
        let (td_tx, mut td_rx) = mpsc::channel(TURN_DONE_QUEUE_CAPACITY);
        let mut router = ServerMessageRouter::new(resp_tx, notif_tx, td_tx, Arc::default());

        // These are the exact JSON-RPC lines a mock server would emit.
        let traces = vec![
            // A notification (no id)
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"text":"hi"}}}}"#,
            // A server request (has both id and method)
            r#"{"jsonrpc":"2.0","id":99,"method":"session/request_permission","params":{"tool":"bash"}}"#,
            // A response without stopReason
            r#"{"jsonrpc":"2.0","id":3,"result":{"sessionId":"s-001"}}"#,
            // A response with stopReason (triggers turn_done)
            r#"{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn","text":"done"}}"#,
        ];

        for line in &traces {
            router.route(line);
        }

        // Verify notifications.
        let n1 = notif_rx.recv().await.unwrap().notification;
        assert_eq!(n1.method, "session/update");
        assert!(n1.server_request_id.is_none()); // notification, not server request

        let n2 = notif_rx.recv().await.unwrap().notification;
        assert_eq!(n2.method, "session/request_permission");
        assert_eq!(n2.server_request_id, Some(99)); // server request

        // Verify responses.
        let (id, val) = resp_rx.recv().await.unwrap();
        assert_eq!(id, 3);
        assert_eq!(val["sessionId"], "s-001");

        let (id, val) = resp_rx.recv().await.unwrap();
        assert_eq!(id, 4);
        assert_eq!(val["stopReason"], "end_turn");

        // Verify turn_done was fired.
        let (td_id, td) = td_rx.recv().await.unwrap();
        assert_eq!(td_id, 4);
        assert_eq!(td["stopReason"], "end_turn");
    }

    /// Test that error responses are correctly formatted by the reader task.
    #[tokio::test]
    async fn reader_task_formats_error_responses() {
        let traces = vec![
            // Error without data
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32600,"message":"invalid request"}}"#,
            // Error with data.message
            r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32603,"message":"internal error","data":{"message":"disk full"}}}"#,
        ];

        let (resp_tx, mut resp_rx) = mpsc::channel(RESPONSE_QUEUE_CAPACITY);
        let (notif_tx, _notif_rx) = mpsc::channel(NOTIFICATION_QUEUE_CAPACITY);
        let (td_tx, _td_rx) = mpsc::channel(TURN_DONE_QUEUE_CAPACITY);
        let mut router = ServerMessageRouter::new(resp_tx, notif_tx, td_tx, Arc::default());

        for line in &traces {
            router.route(line);
        }

        let (id, val) = resp_rx.recv().await.unwrap();
        assert_eq!(id, 1);
        assert_eq!(val["error"], "invalid request");

        let (id, val) = resp_rx.recv().await.unwrap();
        assert_eq!(id, 2);
        assert_eq!(val["error"], "internal error (disk full)");
    }

    /// bug-97c2dc: nothing reads notifications between turns. A backlog past
    /// the queue's capacity must not hold up responses, and it must leave room
    /// for a server request.
    #[tokio::test]
    async fn notification_backlog_does_not_block_responses() {
        let (resp_tx, resp_rx) = mpsc::channel(RESPONSE_QUEUE_CAPACITY);
        let (notif_tx, mut notif_rx) = mpsc::channel(NOTIFICATION_QUEUE_CAPACITY);
        let (td_tx, _td_rx) = mpsc::channel(TURN_DONE_QUEUE_CAPACITY);
        let update = r#"{"jsonrpc":"2.0","method":"session/update","params":{}}"#;
        let mut stdout = format!("{update}\n").repeat(2 * NOTIFICATION_QUEUE_CAPACITY);
        stdout.push_str(
            r#"{"jsonrpc":"2.0","id":99,"method":"session/request_permission","params":{}}"#,
        );
        stdout.push('\n');
        stdout.push_str(r#"{"jsonrpc":"2.0","id":7,"result":{"sessionId":"s-007"}}"#);
        stdout.push('\n');

        let router = ServerMessageRouter::new(resp_tx, notif_tx, td_tx, Arc::default());
        tokio::time::timeout(Duration::from_secs(5), router.run(stdout.as_bytes()))
            .await
            .expect("the reader never waits for a turn to read notifications");

        let mut client = AcpStdioClient::new(test_config());
        client.response_rx = Some(resp_rx);
        let response = client.recv_response(7).await.unwrap();
        assert_eq!(response["sessionId"], "s-007");

        let mut notifications = 0;
        let mut server_requests = Vec::new();
        while let Ok(queued) = notif_rx.try_recv() {
            match queued.notification.server_request_id {
                Some(id) => server_requests.push(id),
                None => notifications += 1,
            }
        }
        assert_eq!(
            notifications,
            NOTIFICATION_QUEUE_CAPACITY - SERVER_REQUEST_RESERVE
        );
        assert_eq!(server_requests, [99]);
    }

    /// bug-7f15df: a turn reads only its own prompt's notifications and
    /// completion. What a timed-out prompt left behind is skipped, whether it
    /// was queued before the next prompt was sent or arrived after it.
    #[tokio::test]
    async fn acp_client_turn_skips_what_an_earlier_prompt_left() {
        let mut client = AcpStdioClient::new(test_config());
        let (resp_tx, _resp_rx) = mpsc::channel(RESPONSE_QUEUE_CAPACITY);
        let mut router = ServerMessageRouter::new(
            resp_tx,
            client.notification_tx.clone(),
            client.turn_done_tx.clone(),
            Arc::clone(&client.turn),
        );
        let mut notifications = client.take_notification_rx().unwrap();
        let mut turn_done = client.take_turn_done_rx().unwrap();
        let update = |session: Option<&str>, text: &str| {
            let mut params = serde_json::json!({"update": {"text": text}});
            if let Some(session) = session {
                params["sessionId"] = session.into();
            }
            serde_json::json!({"jsonrpc": "2.0", "method": "session/update", "params": params})
                .to_string()
        };

        // Prompt 5 in session s-old times out while its output still streams.
        client.turn.begin(&SessionId("s-old".into()), 5);
        router.route(&update(Some("s-old"), "old"));
        // The next turn sends prompt 7 in session s-new.
        client.turn.begin(&SessionId("s-new".into()), 7);
        router.route(r#"{"jsonrpc":"2.0","id":5,"result":{"stopReason":"cancelled"}}"#);
        router.route(&update(Some("s-old"), "late"));
        router.route(&update(None, "no session"));
        router.route(&update(Some("s-new"), "new"));
        router.route(r#"{"jsonrpc":"2.0","id":7,"result":{"stopReason":"end_turn"}}"#);

        let first = notifications.recv().await.unwrap();
        assert_eq!(first.params.unwrap()["update"]["text"], "no session");
        let second = notifications.recv().await.unwrap();
        assert_eq!(second.params.unwrap()["update"]["text"], "new");
        assert!(notifications.try_recv().is_err());
        let done = turn_done.recv().await.unwrap();
        assert_eq!(done["stopReason"], "end_turn");
    }

    /// Enables every tracing event, so that the macros evaluate their
    /// arguments as they do under a real subscriber.
    struct EnableAll;

    impl tracing::Subscriber for EnableAll {
        fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}
        fn event(&self, _event: &tracing::Event<'_>) {}
        fn enter(&self, _span: &tracing::span::Id) {}
        fn exit(&self, _span: &tracing::span::Id) {}
    }

    /// bug-7f15df: the reader logs a stdout line cut at a char boundary. A
    /// non-JSON line whose 200th byte falls inside a character used to panic
    /// the reader task.
    #[test]
    fn acp_client_logs_a_multibyte_line_without_panicking() {
        let (resp_tx, _resp_rx) = mpsc::channel(RESPONSE_QUEUE_CAPACITY);
        let (notif_tx, _notif_rx) = mpsc::channel(NOTIFICATION_QUEUE_CAPACITY);
        let (td_tx, _td_rx) = mpsc::channel(TURN_DONE_QUEUE_CAPACITY);
        let mut router = ServerMessageRouter::new(resp_tx, notif_tx, td_tx, Arc::default());
        // U+20AC is three bytes long in UTF-8, so byte 200 falls inside one.
        let line = "\u{20ac}".repeat(100);
        tracing::subscriber::with_default(EnableAll, || router.route(&line));
    }

    // -- Integration tests (process-based) -----------------------------------

    #[tokio::test]
    #[ignore = "flaky under high parallelism; run with --ignored"]
    async fn acp_client_full_cycle_with_mock() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let script_path = tmp.path().join("mock-acp.sh");
        write_script(&script_path, &mock_acp_script());

        let mut client = AcpStdioClient::new(AcpStdioConfig {
            command: script_path.to_str().unwrap().into(),
            args: vec![],
            cwd: Some(tmp.path().to_path_buf()),
            env: HashMap::new(),
            protocol_version: "1".into(),
            timeout: std::time::Duration::from_secs(10),
        });

        // Connect (spawns process + initialize handshake).
        let init = client.connect().await;
        assert!(init.is_ok(), "connect failed: {:?}", init.err());
        let init = init.unwrap();
        assert_eq!(init.protocol_version, serde_json::json!(1));
        assert!(client.is_alive());

        // Create session.
        let session = client.new_session(NewSessionOpts::default()).await;
        assert!(session.is_ok(), "session failed: {:?}", session.err());
        let session = session.unwrap();
        assert_eq!(session.0, "test-session-001");
        assert_eq!(client.session_id(), Some("test-session-001"));

        // Take receivers.
        let mut notif_rx = client.take_notification_rx().unwrap();
        let mut turn_done_rx = client.take_turn_done_rx().unwrap();

        // Send prompt.
        let prompt_id = client
            .send_prompt(
                &session,
                AcpPromptPayload {
                    text: "test prompt".into(),
                    extra_params: None,
                },
            )
            .await;
        assert!(prompt_id.is_ok());
        let prompt_id = prompt_id.unwrap();

        // Collect notifications and wait for turn done.
        let mut output = String::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);

        loop {
            tokio::select! {
                notif = notif_rx.recv() => {
                    match notif {
                        Some(n) => {
                            if n.method == "session/update" {
                                if let Some(params) = &n.params {
                                    if let Some(text) = params
                                        .get("update")
                                        .and_then(|u| u.get("content"))
                                        .and_then(|c| c.get("text"))
                                        .and_then(|t| t.as_str())
                                    {
                                        output.push_str(text);
                                    }
                                }
                            }
                        }
                        None => break,
                    }
                }
                resp = turn_done_rx.recv() => {
                    // Turn complete. Drain remaining notifications.
                    while let Ok(n) = notif_rx.try_recv() {
                        if n.method == "session/update" {
                            if let Some(params) = &n.params {
                                if let Some(text) = params
                                    .get("update")
                                    .and_then(|u| u.get("content"))
                                    .and_then(|c| c.get("text"))
                                    .and_then(|t| t.as_str())
                                {
                                    output.push_str(text);
                                }
                            }
                        }
                    }
                    // Verify the response has stopReason.
                    if let Some(resp_val) = resp {
                        assert_eq!(
                            resp_val.get("stopReason").and_then(|s| s.as_str()),
                            Some("end_turn")
                        );
                    }
                    break;
                }
                _ = tokio::time::sleep_until(deadline) => {
                    panic!("timed out waiting for turn completion");
                }
            }
        }

        // Return receivers.
        client.return_notification_rx(notif_rx);
        client.return_turn_done_rx(turn_done_rx);

        // Get prompt response.
        let resp = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            client.recv_response(prompt_id),
        )
        .await;
        assert!(resp.is_ok());
        let resp = resp.unwrap();
        assert!(resp.is_ok());
        let resp = resp.unwrap();
        assert_eq!(
            resp.get("stopReason").and_then(|s| s.as_str()),
            Some("end_turn")
        );

        assert_eq!(output, "hello from cursor");

        // Shutdown.
        let disc = client.shutdown().await;
        assert!(disc.is_ok());
        assert!(!client.is_alive());
        assert!(client.session_id().is_none());
    }

    #[tokio::test]
    #[ignore = "flaky under high parallelism; run with --ignored"]
    async fn acp_client_with_tool_notifications() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let script_path = tmp.path().join("mock-acp-tools.sh");
        write_script(&script_path, &mock_acp_script_with_tools());

        let mut client = AcpStdioClient::new(AcpStdioConfig {
            command: script_path.to_str().unwrap().into(),
            args: vec![],
            cwd: Some(tmp.path().to_path_buf()),
            env: HashMap::new(),
            protocol_version: "1".into(),
            timeout: std::time::Duration::from_secs(10),
        });

        let init = client.connect().await;
        assert!(init.is_ok());
        let init = init.unwrap();
        assert_eq!(init.protocol_version, serde_json::json!("2024-11-05"));

        let session = client.new_session(NewSessionOpts::default()).await.unwrap();

        let mut notif_rx = client.take_notification_rx().unwrap();
        let mut turn_done_rx = client.take_turn_done_rx().unwrap();

        let _prompt_id = client
            .send_prompt(
                &session,
                AcpPromptPayload {
                    text: "read a file".into(),
                    extra_params: None,
                },
            )
            .await
            .unwrap();

        // Collect all notification methods.
        let mut methods = Vec::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            tokio::select! {
                notif = notif_rx.recv() => {
                    match notif {
                        Some(n) => methods.push(n.method.clone()),
                        None => break,
                    }
                }
                _ = turn_done_rx.recv() => {
                    while let Ok(n) = notif_rx.try_recv() {
                        methods.push(n.method.clone());
                    }
                    break;
                }
                _ = tokio::time::sleep_until(deadline) => {
                    panic!("timed out");
                }
            }
        }

        // Should have received 3 session/update notifications.
        assert_eq!(methods.len(), 3);
        assert!(methods.iter().all(|m| m == "session/update"));

        client.return_notification_rx(notif_rx);
        client.return_turn_done_rx(turn_done_rx);
        let _ = client.shutdown().await;
    }

    #[tokio::test]
    #[ignore = "flaky under high parallelism; run with --ignored"]
    async fn acp_client_session_error() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let script_path = tmp.path().join("mock-acp-error.sh");
        write_script(&script_path, &mock_acp_script_session_error());

        let mut client = AcpStdioClient::new(AcpStdioConfig {
            command: script_path.to_str().unwrap().into(),
            args: vec![],
            cwd: Some(tmp.path().to_path_buf()),
            env: HashMap::new(),
            protocol_version: "1".into(),
            timeout: std::time::Duration::from_secs(10),
        });

        // Connect should succeed (initialize works).
        let init = client.connect().await;
        assert!(init.is_ok());

        // Session should fail (server returns error).
        let session = client.new_session(NewSessionOpts::default()).await;
        assert!(session.is_err());
        if let Err(AcpError::MethodFailed { message, .. }) = &session {
            assert!(
                message.contains("session limit reached"),
                "unexpected error message: {message}"
            );
        }

        let _ = client.shutdown().await;
    }

    // -- AcpEvent construction and coverage ----------------------------------

    #[test]
    fn acp_event_output_variant() {
        let event = AcpEvent::Output {
            text: "hello world".into(),
        };
        let debug = format!("{event:?}");
        assert!(debug.contains("Output"));
        assert!(debug.contains("hello world"));

        let cloned = event.clone();
        assert!(format!("{cloned:?}").contains("hello world"));
    }

    #[test]
    fn acp_event_tool_call_variant() {
        let event = AcpEvent::ToolCall {
            id: "tc-001".into(),
            name: "read_file".into(),
            arguments: serde_json::json!({"path": "/tmp/foo.txt"}),
        };
        let debug = format!("{event:?}");
        assert!(debug.contains("ToolCall"));
        assert!(debug.contains("tc-001"));
        assert!(debug.contains("read_file"));
    }

    #[test]
    fn acp_event_tool_call_update_variant() {
        let event = AcpEvent::ToolCallUpdate {
            id: "tc-002".into(),
            progress: "50%".into(),
        };
        let debug = format!("{event:?}");
        assert!(debug.contains("ToolCallUpdate"));
        assert!(debug.contains("50%"));
    }

    #[test]
    fn acp_event_permission_request_variant() {
        let event = AcpEvent::PermissionRequest {
            id: "pr-001".into(),
            tool: "bash".into(),
            arguments: serde_json::json!({"command": "rm -rf /"}),
        };
        let debug = format!("{event:?}");
        assert!(debug.contains("PermissionRequest"));
        assert!(debug.contains("bash"));
    }

    #[test]
    fn acp_event_usage_variant() {
        let event = AcpEvent::Usage {
            input_tokens: 1000,
            output_tokens: 500,
        };
        let debug = format!("{event:?}");
        assert!(debug.contains("Usage"));
        assert!(debug.contains("1000"));
        assert!(debug.contains("500"));
    }

    #[test]
    fn acp_event_stop_reason_variant() {
        let event = AcpEvent::StopReason("end_turn".into());
        let debug = format!("{event:?}");
        assert!(debug.contains("StopReason"));
        assert!(debug.contains("end_turn"));

        // Clone preserves value.
        let cloned = event.clone();
        assert!(format!("{cloned:?}").contains("end_turn"));
    }

    // -- AcpNotification construction ----------------------------------------

    #[test]
    fn acp_notification_construction_and_clone() {
        let notif = AcpNotification {
            method: "session/update".into(),
            params: Some(serde_json::json!({"update": {"text": "hi"}})),
            server_request_id: None,
        };
        assert_eq!(notif.method, "session/update");
        assert!(notif.params.is_some());
        assert!(notif.server_request_id.is_none());

        let cloned = notif.clone();
        assert_eq!(cloned.method, notif.method);
    }

    #[test]
    fn acp_notification_with_server_request_id() {
        let notif = AcpNotification {
            method: "session/request_permission".into(),
            params: Some(serde_json::json!({"tool": "bash"})),
            server_request_id: Some(42),
        };
        assert_eq!(notif.server_request_id, Some(42));
    }

    #[test]
    fn acp_notification_without_params() {
        let notif = AcpNotification {
            method: "session/heartbeat".into(),
            params: None,
            server_request_id: None,
        };
        assert!(notif.params.is_none());
        let debug = format!("{notif:?}");
        assert!(debug.contains("heartbeat"));
    }

    // -- AcpNotification deserialization from sample JSON ---------------------

    #[test]
    fn acp_notification_from_raw_server_message_notification() {
        let json = r#"{"method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"text":"hello"}}}}"#;
        let msg: RawServerMessage = serde_json::from_str(json).unwrap();
        assert!(msg.is_notification());
        assert!(!msg.is_response());
        assert!(!msg.is_server_request());
        assert_eq!(msg.method.as_deref(), Some("session/update"));
        assert!(msg.params.is_some());
        let binding = msg.params.unwrap();
        let text = binding["update"]["content"]["text"].as_str().unwrap();
        assert_eq!(text, "hello");
    }

    #[test]
    fn acp_notification_from_raw_server_message_server_request() {
        let json = r#"{"id":77,"method":"session/request_permission","params":{"tool":"write_file","arguments":{"path":"/tmp/out.txt"}}}"#;
        let msg: RawServerMessage = serde_json::from_str(json).unwrap();
        assert!(msg.is_server_request());
        assert!(!msg.is_notification());
        assert_eq!(msg.numeric_id(), Some(77));
        assert_eq!(msg.method.as_deref(), Some("session/request_permission"));
    }

    // -- AcpPromptPayload serialization --------------------------------------

    #[test]
    fn acp_prompt_payload_basic() {
        let payload = AcpPromptPayload {
            text: "Explain this code".into(),
            extra_params: None,
        };
        assert_eq!(payload.text, "Explain this code");
        assert!(payload.extra_params.is_none());

        // Debug is derived.
        let debug = format!("{payload:?}");
        assert!(debug.contains("Explain this code"));
    }

    #[test]
    fn acp_prompt_payload_with_extra_params() {
        let payload = AcpPromptPayload {
            text: "Fix this bug".into(),
            extra_params: Some(serde_json::json!({
                "model": "claude-opus-4",
                "temperature": 0.7
            })),
        };
        assert_eq!(payload.text, "Fix this bug");
        let extra = payload.extra_params.as_ref().unwrap();
        assert_eq!(extra["model"], "claude-opus-4");
        assert_eq!(extra["temperature"], 0.7);
    }

    #[test]
    fn acp_prompt_payload_clone() {
        let payload = AcpPromptPayload {
            text: "test".into(),
            extra_params: Some(serde_json::json!({"key": "value"})),
        };
        let cloned = payload.clone();
        assert_eq!(cloned.text, payload.text);
        assert_eq!(cloned.extra_params, payload.extra_params);
    }

    #[test]
    fn acp_prompt_payload_serializes_into_session_prompt_params() {
        // Verify that a payload builds the correct JSON-RPC params structure
        // that send_prompt would produce.
        let payload = AcpPromptPayload {
            text: "hello agent".into(),
            extra_params: Some(serde_json::json!({"maxTokens": 4096})),
        };
        let session = SessionId("sess-abc".into());

        let mut params = serde_json::json!({
            "sessionId": session.0,
            "prompt": [{
                "type": "text",
                "text": payload.text,
            }],
        });

        if let Some(extra) = payload.extra_params {
            if let (Some(base), Some(ext)) = (params.as_object_mut(), extra.as_object()) {
                for (k, v) in ext {
                    base.insert(k.clone(), v.clone());
                }
            }
        }

        assert_eq!(params["sessionId"], "sess-abc");
        assert_eq!(params["prompt"][0]["type"], "text");
        assert_eq!(params["prompt"][0]["text"], "hello agent");
        assert_eq!(params["maxTokens"], 4096);
    }

    // -- AcpInitResponse construction ----------------------------------------

    #[test]
    fn acp_init_response_from_json() {
        let raw = serde_json::json!({
            "protocolVersion": "2024-11-05",
            "serverInfo": {
                "name": "test-server",
                "version": "1.0.0"
            },
            "capabilities": {
                "streaming": true
            }
        });

        let init = AcpInitResponse {
            protocol_version: raw
                .get("protocolVersion")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
            server_info: raw
                .get("serverInfo")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
            raw: raw.clone(),
        };

        assert_eq!(init.protocol_version, "2024-11-05");
        assert_eq!(init.server_info["name"], "test-server");
        assert_eq!(init.server_info["version"], "1.0.0");
        // raw preserves all fields including capabilities
        assert_eq!(init.raw["capabilities"]["streaming"], true);
    }

    #[test]
    fn acp_init_response_with_integer_protocol_version() {
        // Cursor uses integer protocol version.
        let raw = serde_json::json!({
            "protocolVersion": 1,
            "serverInfo": {"name": "cursor"}
        });

        let init = AcpInitResponse {
            protocol_version: raw
                .get("protocolVersion")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
            server_info: raw
                .get("serverInfo")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
            raw,
        };

        assert_eq!(init.protocol_version, serde_json::json!(1));
    }

    #[test]
    fn acp_init_response_missing_fields_default_to_null() {
        let raw = serde_json::json!({});

        let init = AcpInitResponse {
            protocol_version: raw
                .get("protocolVersion")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
            server_info: raw
                .get("serverInfo")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
            raw,
        };

        assert!(init.protocol_version.is_null());
        assert!(init.server_info.is_null());
    }

    #[test]
    fn acp_init_response_clone() {
        let init = AcpInitResponse {
            protocol_version: serde_json::json!("2024-11-05"),
            server_info: serde_json::json!({"name": "test"}),
            raw: serde_json::json!({}),
        };
        let cloned = init.clone();
        assert_eq!(cloned.protocol_version, init.protocol_version);
        assert_eq!(cloned.server_info, init.server_info);
    }

    // -- AcpPromptResult construction ----------------------------------------

    #[test]
    fn acp_prompt_result_with_stop_reason() {
        let raw = serde_json::json!({
            "stopReason": "end_turn",
            "text": "Done processing.",
            "usage": {"inputTokens": 100, "outputTokens": 50}
        });

        let result = AcpPromptResult {
            raw: raw.clone(),
            stop_reason: raw
                .get("stopReason")
                .and_then(|s| s.as_str())
                .map(String::from),
        };

        assert_eq!(result.stop_reason.as_deref(), Some("end_turn"));
        assert_eq!(result.raw["text"], "Done processing.");
        assert_eq!(result.raw["usage"]["inputTokens"], 100);
    }

    #[test]
    fn acp_prompt_result_without_stop_reason() {
        let raw = serde_json::json!({"partial": true});

        let result = AcpPromptResult {
            raw: raw.clone(),
            stop_reason: raw
                .get("stopReason")
                .and_then(|s| s.as_str())
                .map(String::from),
        };

        assert!(result.stop_reason.is_none());
    }

    #[test]
    fn acp_prompt_result_clone() {
        let result = AcpPromptResult {
            raw: serde_json::json!({"stopReason": "max_tokens"}),
            stop_reason: Some("max_tokens".into()),
        };
        let cloned = result.clone();
        assert_eq!(cloned.stop_reason, result.stop_reason);
        assert_eq!(cloned.raw, result.raw);
    }

    #[test]
    fn acp_prompt_result_debug() {
        let result = AcpPromptResult {
            raw: serde_json::json!({}),
            stop_reason: Some("tool_use".into()),
        };
        let debug = format!("{result:?}");
        assert!(debug.contains("tool_use"));
    }

    // -- NewSessionOpts serialization ----------------------------------------

    #[test]
    fn new_session_opts_serialization_skips_none_fields() {
        let opts = NewSessionOpts::default();
        let json = serde_json::to_value(&opts).unwrap();
        let obj = json.as_object().unwrap();

        // Only `reset` should be present (it has #[serde(default)] but no skip).
        // session_key, cwd, mcp_servers, extra_params should be absent.
        assert!(
            !obj.contains_key("session_key"),
            "session_key should be skipped when None"
        );
        assert!(!obj.contains_key("cwd"), "cwd should be skipped when None");
        assert!(
            !obj.contains_key("mcp_servers"),
            "mcp_servers should be skipped when None"
        );
        assert!(
            !obj.contains_key("extra_params"),
            "extra_params should be skipped when None"
        );
    }

    #[test]
    fn new_session_opts_serialization_with_all_fields() {
        let opts = NewSessionOpts {
            session_key: Some("my-session".into()),
            cwd: Some(PathBuf::from("/workspace")),
            mcp_servers: Some(serde_json::json!([{"name": "git"}])),
            reset: true,
            extra_params: Some(serde_json::json!({"model": "opus"})),
        };
        let json = serde_json::to_value(&opts).unwrap();
        assert_eq!(json["session_key"], "my-session");
        assert_eq!(json["cwd"], "/workspace");
        assert_eq!(json["mcp_servers"][0]["name"], "git");
        assert_eq!(json["reset"], true);
        assert_eq!(json["extra_params"]["model"], "opus");
    }

    #[test]
    fn new_session_opts_reset_defaults_false() {
        let opts = NewSessionOpts::default();
        assert!(!opts.reset);
        let json = serde_json::to_value(&opts).unwrap();
        assert_eq!(json["reset"], false);
    }

    // -- AcpError coverage ---------------------------------------------------

    #[test]
    fn acp_error_spawn_display() {
        let err = AcpError::Spawn("binary not found: /usr/bin/cursor".into());
        let msg = format!("{err}");
        assert_eq!(msg, "spawn failed: binary not found: /usr/bin/cursor");
    }

    #[test]
    fn acp_error_protocol_display() {
        let err = AcpError::Protocol("unexpected field type".into());
        let msg = format!("{err}");
        assert_eq!(msg, "acp protocol error: unexpected field type");
    }

    #[test]
    fn acp_error_io_display() {
        let io_err = std::io::Error::new(std::io::ErrorKind::BrokenPipe, "pipe closed");
        let err = AcpError::Io(io_err);
        let msg = format!("{err}");
        assert!(msg.contains("pipe closed"));
    }

    #[test]
    fn acp_error_timeout_display() {
        let err = AcpError::Timeout {
            method: "initialize".into(),
            elapsed: std::time::Duration::from_secs(90),
        };
        let msg = format!("{err}");
        assert!(msg.contains("initialize"));
        assert!(msg.contains("timed out"));
        assert!(msg.contains("90"));
    }

    #[test]
    fn acp_error_method_failed_display() {
        let err = AcpError::MethodFailed {
            method: "session/new".into(),
            message: "quota exceeded".into(),
        };
        let msg = format!("{err}");
        assert_eq!(msg, "acp `session/new` failed: quota exceeded");
    }

    #[test]
    fn acp_error_disconnected_display() {
        let err = AcpError::Disconnected;
        let msg = format!("{err}");
        assert_eq!(msg, "acp connection lost: server exited or pipe closed");
    }

    #[test]
    fn acp_error_debug_all_variants() {
        // Ensure Debug is implemented for all variants.
        let variants: Vec<AcpError> = vec![
            AcpError::MethodFailed {
                method: "m".into(),
                message: "msg".into(),
            },
            AcpError::Disconnected,
            AcpError::Timeout {
                method: "m".into(),
                elapsed: std::time::Duration::from_millis(100),
            },
            AcpError::Protocol("p".into()),
            AcpError::Spawn("s".into()),
            AcpError::Io(std::io::Error::new(std::io::ErrorKind::Other, "test")),
        ];
        for err in &variants {
            let debug = format!("{err:?}");
            assert!(!debug.is_empty(), "Debug should produce non-empty output");
        }
    }

    #[test]
    fn acp_error_io_from_conversion() {
        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "file not found");
        let acp_err: AcpError = io_err.into();
        assert!(matches!(acp_err, AcpError::Io(_)));
        let msg = format!("{acp_err}");
        assert!(msg.contains("file not found"));
    }

    // -- SessionId -----------------------------------------------------------

    #[test]
    fn session_id_equality() {
        let a = SessionId("sess-001".into());
        let b = SessionId("sess-001".into());
        let c = SessionId("sess-002".into());
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn session_id_hash() {
        use std::collections::HashSet;
        let mut set = HashSet::new();
        set.insert(SessionId("a".into()));
        set.insert(SessionId("b".into()));
        set.insert(SessionId("a".into())); // duplicate
        assert_eq!(set.len(), 2);
    }

    #[test]
    fn session_id_display_and_debug() {
        let sid = SessionId("my-session-42".into());
        assert_eq!(format!("{sid}"), "my-session-42");
        let debug = format!("{sid:?}");
        assert!(debug.contains("my-session-42"));
    }

    // -- AcpStdioConfig serialization ----------------------------------------

    #[test]
    fn acp_stdio_config_serialization_roundtrip() {
        let config = AcpStdioConfig {
            command: "cursor".into(),
            args: vec!["--force".into(), "acp".into()],
            cwd: Some(PathBuf::from("/workspace")),
            env: {
                let mut m = HashMap::new();
                m.insert("KEY".into(), "VALUE".into());
                m
            },
            protocol_version: "1".into(),
            timeout: Duration::from_secs(30),
        };

        let json = serde_json::to_string(&config).unwrap();
        let deserialized: AcpStdioConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.command, "cursor");
        assert_eq!(deserialized.args, vec!["--force", "acp"]);
        assert_eq!(deserialized.cwd, Some(PathBuf::from("/workspace")));
        assert_eq!(
            deserialized.env.get("KEY").map(|s| s.as_str()),
            Some("VALUE")
        );
        assert_eq!(deserialized.protocol_version, "1");
        assert_eq!(deserialized.timeout, Duration::from_secs(30));
    }

    #[test]
    fn acp_stdio_config_clone() {
        let config = test_config();
        let cloned = config.clone();
        assert_eq!(cloned.command, config.command);
        assert_eq!(cloned.protocol_version, config.protocol_version);
    }

    // -- RawServerMessage edge cases -----------------------------------------

    #[test]
    fn raw_server_message_with_string_id() {
        // Some servers might send string IDs; numeric_id should return None.
        let json = r#"{"id":"abc","result":{"ok":true}}"#;
        let msg: RawServerMessage = serde_json::from_str(json).unwrap();
        assert!(msg.is_response());
        assert_eq!(msg.numeric_id(), None);
    }

    #[test]
    fn raw_server_message_empty_object() {
        let json = r#"{}"#;
        let msg: RawServerMessage = serde_json::from_str(json).unwrap();
        assert!(!msg.is_response());
        assert!(!msg.is_notification());
        assert!(!msg.is_server_request());
        assert_eq!(msg.numeric_id(), None);
    }

    #[test]
    fn raw_server_message_error_with_data() {
        let json = r#"{"id":5,"error":{"code":-32603,"message":"internal","data":{"message":"disk full","trace":"..."}}}"#;
        let msg: RawServerMessage = serde_json::from_str(json).unwrap();
        assert!(msg.is_response());
        let err = msg.error.unwrap();
        assert_eq!(err.message, "internal");
        assert!(err.data.is_some());
        assert_eq!(err.data.unwrap()["message"].as_str(), Some("disk full"));
    }

    #[test]
    fn raw_server_message_error_without_data() {
        let json = r#"{"id":1,"error":{"code":-32600,"message":"bad request"}}"#;
        let msg: RawServerMessage = serde_json::from_str(json).unwrap();
        let err = msg.error.unwrap();
        assert_eq!(err.message, "bad request");
        assert!(err.data.is_none());
    }

    // -- JsonRpcRequest edge cases -------------------------------------------

    #[test]
    fn json_rpc_request_with_complex_params() {
        let params = serde_json::json!({
            "sessionId": "sess-123",
            "prompt": [{"type": "text", "text": "hello"}],
            "nested": {"a": {"b": [1, 2, 3]}}
        });
        let req = JsonRpcRequest::new(100, "session/prompt", Some(params));
        let json = serde_json::to_string(&req).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["id"], 100);
        assert_eq!(parsed["params"]["sessionId"], "sess-123");
        assert_eq!(parsed["params"]["nested"]["a"]["b"][1], 2);
    }

    #[test]
    fn json_rpc_request_method_preserved_exactly() {
        let req = JsonRpcRequest::new(1, "custom/method-name", None);
        let json = serde_json::to_string(&req).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["method"], "custom/method-name");
    }

    #[test]
    fn json_rpc_request_id_zero() {
        let req = JsonRpcRequest::new(0, "test", None);
        let json = serde_json::to_string(&req).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["id"], 0);
    }

    #[test]
    fn json_rpc_request_id_large() {
        let req = JsonRpcRequest::new(u64::MAX, "test", None);
        let json = serde_json::to_string(&req).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["id"], u64::MAX);
    }

    // -- Protocol version parsing (used in connect) --------------------------

    #[test]
    fn protocol_version_numeric_string_parses_to_integer_json() {
        assert_eq!(protocol_version_json("1"), serde_json::json!(1));
    }

    #[test]
    fn protocol_version_date_string_stays_string() {
        let version = "2024-11-05";
        assert_eq!(protocol_version_json(version), serde_json::json!(version));
    }

    /// bug-192264: every server request gets an answer. A permission
    /// request gets the offered option that matches the decision, in ACP's
    /// response shape; another method gets "method not found"; a plain
    /// notification gets none.
    #[test]
    fn acp_permission_request_is_answered() {
        let request = AcpNotification {
            method: "session/request_permission".into(),
            params: Some(serde_json::json!({
                "sessionId": "s-1",
                "toolCall": {"toolCallId": "c-1"},
                "options": [
                    {"optionId": "yes", "name": "Allow", "kind": "allow_once"},
                    {"optionId": "never", "name": "Always reject", "kind": "reject_always"},
                ],
            })),
            server_request_id: Some(99),
        };

        let allowed = server_request_reply(&request, true).unwrap();
        let selected = serde_json::json!({"outcome": "selected", "optionId": "yes"});
        assert_eq!(
            allowed,
            serde_json::json!({"jsonrpc": "2.0", "id": 99, "result": {"outcome": selected}})
        );
        let denied = server_request_reply(&request, false).unwrap();
        assert_eq!(denied["result"]["outcome"]["optionId"], "never");

        let no_options = AcpNotification {
            params: None,
            ..request.clone()
        };
        let cancelled = server_request_reply(&no_options, true).unwrap();
        assert_eq!(
            cancelled["result"]["outcome"],
            serde_json::json!({"outcome": "cancelled"})
        );

        let other = AcpNotification {
            method: "fs/read_text_file".into(),
            ..request.clone()
        };
        let error = server_request_reply(&other, true).unwrap();
        assert_eq!(error["id"], 99);
        assert_eq!(error["error"]["code"], -32601);

        let notification = AcpNotification {
            server_request_id: None,
            ..request
        };
        assert!(server_request_reply(&notification, true).is_none());
    }

    /// bug-f6e6ae: ACP's `initialize.protocolVersion` is an integer, and a
    /// spec-validating agent rejects a date string. Every built-in client
    /// sends the integer.
    #[test]
    fn acp_clients_initialize_with_an_integer_protocol_version() {
        let cwd = PathBuf::from("/workspace");
        for client in [
            AcpStdioClient::cursor("cursor", cwd.clone(), None),
            AcpStdioClient::hermes("hermes", cwd.clone()),
            AcpStdioClient::openclaw("openclaw", cwd.clone(), None),
        ] {
            let params = client.initialize_params();
            let command = &client.config().command;
            assert_eq!(params["protocolVersion"], serde_json::json!(1), "{command}");
            assert_eq!(params["clientInfo"]["name"], "roko", "{command}");
        }
    }

    /// gap-31e8a7: the ACP server runs marked as an agent's process, an
    /// unnamed agent's unless the config's variables name it.
    #[tokio::test]
    async fn the_server_runs_marked_as_an_agents_process() {
        const ECHO_MARK: &str = r##"
IFS= read -r line
id="${line#*\"id\":}"
id="${id%%,*}"
id="${id%%\}*}"
printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"serverInfo":{"name":"%s"}}}\n' "$id" "$ROKO_AGENT_ID"
cat >/dev/null
"##;
        let unnamed = test_servers::client(ECHO_MARK);
        let mut named = test_servers::client(ECHO_MARK);
        named.config.env.insert(
            roko_core::child_env::AGENT_ID_ENV.to_string(),
            "live-a/hermes".to_string(),
        );

        for (mut client, id) in [
            (unnamed, roko_core::child_env::UNNAMED_AGENT_ID),
            (named, "live-a/hermes"),
        ] {
            let init = client.connect().await.expect("handshake");
            assert_eq!(init.server_info["name"], id);
            client.kill().await;
        }
    }

    // -- AtomicU64 ID generation ---------------------------------------------

    #[test]
    fn next_id_increments_atomically() {
        let counter = AtomicU64::new(1);
        let id1 = counter.fetch_add(1, Ordering::SeqCst);
        let id2 = counter.fetch_add(1, Ordering::SeqCst);
        let id3 = counter.fetch_add(1, Ordering::SeqCst);
        assert_eq!(id1, 1);
        assert_eq!(id2, 2);
        assert_eq!(id3, 3);
    }
}
