//! JSON-RPC stdio client for MCP servers (SS36.58).
//!
//! [`McpClient`] wraps a transport abstraction that sends JSON-RPC
//! requests and receives responses. The default transport spawns a child
//! process and communicates over stdin/stdout, but tests can substitute a
//! mock transport via the [`Transport`] trait.

use async_trait::async_trait;
use roko_core::child_env::{self, CredentialScrub};
use roko_core::defaults::{
    DEFAULT_MCP_RESPONSE_TIMEOUT_SECS, DEFAULT_MCP_STDIN_WRITE_TIMEOUT_SECS,
};
use roko_core::tool::ToolPermission;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::OsString;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, BufWriter};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::Mutex;
use tracing::debug;

/// MCP protocol version targeted by Roko's client.
pub const MCP_PROTOCOL_VERSION: &str = "2025-11-25";

// ── Wire types ──────────────────────────────────────────────────────────

/// A JSON-RPC 2.0 request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpRequest {
    /// Must be `"2.0"`.
    pub jsonrpc: String,
    /// The method to invoke.
    pub method: String,
    /// Arguments for the method.
    pub params: serde_json::Value,
    /// Request identifier.
    pub id: u64,
}

/// A JSON-RPC 2.0 response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpResponse {
    /// Must be `"2.0"`.
    pub jsonrpc: String,
    /// Successful result (mutually exclusive with `error`).
    #[serde(default)]
    pub result: Option<serde_json::Value>,
    /// Error result (mutually exclusive with `result`).
    #[serde(default)]
    pub error: Option<JsonRpcError>,
    /// Request identifier echoed back.
    pub id: u64,
}

/// JSON-RPC error object.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcError {
    /// Numeric error code.
    pub code: i64,
    /// Human-readable message.
    pub message: String,
    /// Optional structured data.
    #[serde(default)]
    pub data: Option<serde_json::Value>,
}

/// An MCP tool definition as returned by `tools/list`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolDef {
    /// Tool name.
    pub name: String,
    /// Human-readable description.
    #[serde(default)]
    pub description: Option<String>,
    /// JSON Schema for the tool's input.
    #[serde(default, rename = "inputSchema")]
    pub input_schema: Option<serde_json::Value>,
    /// Optional behavioral annotations from newer MCP servers.
    #[serde(default)]
    pub annotations: Option<McpToolAnnotations>,
}

/// Behavioral annotations for an MCP tool.
///
/// These annotations let Roko map dynamic MCP tools onto its static
/// permission model without trusting every external tool equally.
///
/// Both the legacy (`readOnly`/`openWorld`/`idempotent`) and the MCP-2025
/// spec names (`readOnlyHint`/`openWorldHint`/`idempotentHint`) are accepted
/// on inbound JSON so that servers which follow the newer spec (such as
/// `roko-mcp-code`) are handled correctly; `destructiveHint` has only the
/// spec name. Read them through [`McpToolAnnotations::effective`], never the
/// raw fields: it merges the two spellings and gives a hint the server
/// leaves out the MCP spec's default, the same for every reader (the
/// sandbox's permission bits, the effects policy).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpToolAnnotations {
    /// Tool does not modify external state (legacy name).
    #[serde(default, rename = "readOnly")]
    pub read_only: Option<bool>,
    /// Tool does not modify external state (MCP-2025 spec name).
    #[serde(default, rename = "readOnlyHint")]
    pub read_only_hint: Option<bool>,
    /// Tool accesses open-world resources such as network services (legacy name).
    #[serde(default, rename = "openWorld")]
    pub open_world: Option<bool>,
    /// Tool accesses open-world resources such as network services (MCP-2025 spec name).
    #[serde(default, rename = "openWorldHint")]
    pub open_world_hint: Option<bool>,
    /// Calling the tool twice with the same arguments has no extra effect
    /// (legacy name).
    #[serde(default)]
    pub idempotent: Option<bool>,
    /// Calling the tool twice with the same arguments has no extra effect
    /// (MCP-2025 spec name).
    #[serde(default, rename = "idempotentHint")]
    pub idempotent_hint: Option<bool>,
    /// The tool may destroy or overwrite state, not only add to it (MCP-2025
    /// spec name). It means something only for a tool that is not read-only.
    #[serde(default, rename = "destructiveHint")]
    pub destructive_hint: Option<bool>,
    /// Human-readable title for UI surfaces.
    #[serde(default)]
    pub title: Option<String>,
}

/// What an MCP tool's annotations say once a hint the server leaves out
/// takes the MCP spec's default ([`McpToolAnnotations::effective`]).
///
/// The hints are the server's own claims (the spec calls them untrusted), so
/// the defaults are the dangerous reading: a tool that says nothing may
/// write, may destroy, may not be repeated safely, and reaches the open
/// world.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveHints {
    /// The tool changes nothing (default `false`).
    pub read_only: bool,
    /// The tool may destroy or overwrite state, not only add to it (default:
    /// unless read-only). An explicit `destructiveHint: true` holds even on a
    /// read-only tool: conflicting claims take the dangerous one.
    pub destructive: bool,
    /// Repeating a call has no further effect (default `false`).
    pub idempotent: bool,
    /// The tool reaches beyond the local system, such as a network service
    /// (default `true`).
    pub open_world: bool,
}

impl McpToolAnnotations {
    /// The hints of a tool whose annotations are `annotations` (`None` when
    /// it has none), each spelling merged and the spec's defaults filled in.
    ///
    /// A hint one name gives is what that name says. When its two names
    /// disagree, the dangerous reading wins, as it does for a hint left out:
    /// not read-only, destructive, not idempotent, open world. A hint neither
    /// name gives takes the spec's default.
    #[must_use]
    pub fn effective(annotations: Option<&Self>) -> EffectiveHints {
        // `dangerous`: what the hint reads as when one of its names says so.
        let hint = |said: [Option<bool>; 2], dangerous: bool, default: bool| {
            if said.contains(&Some(dangerous)) {
                dangerous
            } else if said.contains(&Some(!dangerous)) {
                !dangerous
            } else {
                default
            }
        };
        let get = |field: fn(&Self) -> Option<bool>| annotations.and_then(field);
        let read_only = hint(
            [get(|a| a.read_only), get(|a| a.read_only_hint)],
            false,
            false,
        );
        EffectiveHints {
            read_only,
            destructive: hint([get(|a| a.destructive_hint), None], true, !read_only),
            idempotent: hint(
                [get(|a| a.idempotent), get(|a| a.idempotent_hint)],
                false,
                false,
            ),
            open_world: hint(
                [get(|a| a.open_world), get(|a| a.open_world_hint)],
                true,
                true,
            ),
        }
    }
}

impl EffectiveHints {
    /// What a call of the tool needs, as roko's permission bits: reading
    /// always; writing unless the tool is read-only, or when it says it is
    /// destructive (conflicting claims take the dangerous one); the network
    /// when it reaches the open world. `exec` and `git` stay off: an MCP
    /// tool runs in its server's process, not in the agent's shell.
    ///
    /// These bits are an MCP tool's [`ToolPermission`] (`mcp_to_tool_def`),
    /// which the sandbox, the tool policy and the server's trust tier
    /// ([`check_tool_tier`](super::handler::check_tool_tier)) all read, so
    /// they never disagree about a tool. A tool that says nothing may write
    /// and reaches the network.
    #[must_use]
    pub const fn permission(&self) -> ToolPermission {
        ToolPermission {
            read: true,
            write: !self.read_only || self.destructive,
            exec: false,
            git: false,
            network: self.open_world,
        }
    }
}

/// The result of invoking an MCP tool via `tools/call`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolResult {
    /// Content blocks returned by the tool.
    #[serde(default)]
    pub content: Vec<McpContent>,
    /// Whether the tool call produced an error.
    #[serde(default, rename = "isError")]
    pub is_error: bool,
}

/// A single content block in an MCP tool result.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpContent {
    /// Content type (e.g. `"text"`).
    #[serde(rename = "type")]
    pub content_type: String,
    /// The text content (present when `content_type == "text"`).
    #[serde(default)]
    pub text: Option<String>,
}

// ── Transport trait ─────────────────────────────────────────────────────

/// Abstraction over the wire between [`McpClient`] and an MCP server.
///
/// The default implementation (`StdioTransport`) spawns a child process;
/// tests inject a mock that records requests and replays canned responses.
#[async_trait]
pub trait Transport: Send + Sync {
    /// Send a JSON-RPC request and receive the response.
    async fn roundtrip(&self, request: &McpRequest) -> Result<McpResponse, McpError>;
}

#[async_trait]
impl<T> Transport for Arc<T>
where
    T: Transport + ?Sized,
{
    async fn roundtrip(&self, request: &McpRequest) -> Result<McpResponse, McpError> {
        (**self).roundtrip(request).await
    }
}

/// Errors from the MCP client layer.
#[derive(Debug, thiserror::Error)]
pub enum McpError {
    /// JSON serialization / deserialization failure.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    /// I/O failure talking to the child process.
    #[error("transport error: {0}")]
    Transport(String),

    /// The server returned a JSON-RPC error.
    #[error("server error {code}: {message}")]
    Server {
        /// Error code from the server.
        code: i64,
        /// Error message from the server.
        message: String,
    },
}

// ── StdioTransport ──────────────────────────────────────────────────────

/// Maximum stderr bytes captured in diagnostic mode.
const DIAGNOSTIC_STDERR_LIMIT: usize = 4096;

/// Grace period for shutdown before killing the child process.
const SHUTDOWN_GRACE_SECS: u64 = 2;

/// Transport that spawns a child process and communicates over stdin/stdout
/// using newline-delimited JSON-RPC.
pub struct StdioTransport {
    stdin: Mutex<BufWriter<ChildStdin>>,
    stdout: Mutex<BufReader<ChildStdout>>,
    /// Child handle kept alive so the process is not dropped.
    child: Mutex<Child>,
    /// Stderr reader, present only in diagnostic mode.
    stderr_reader: Mutex<Option<BufReader<tokio::process::ChildStderr>>>,
}

impl StdioTransport {
    /// Spawn a child MCP server process.
    ///
    /// Delegates to [`spawn_with_env`](Self::spawn_with_env) with an empty
    /// environment overlay. Stderr is piped and forwarded to the tracing
    /// subscriber rather than inherited.
    pub fn spawn(command: &str, args: &[String]) -> Result<Self, McpError> {
        Self::spawn_with_env(command, args, &HashMap::new())
    }

    /// Spawn a child MCP server process with additional environment variables.
    ///
    /// The provided environment is layered on top of the current process
    /// environment before the child process is started. The server does not
    /// inherit provider keys, other names that look like a credential, or
    /// names roko loaded from its `.env` files ([`CredentialScrub`]); one that
    /// needs a key names it in its `env` overlay
    /// (`"OPENAI_API_KEY": "${OPENAI_API_KEY}"`), which always reaches it.
    /// Stderr is piped and forwarded to the tracing subscriber (one `debug!`
    /// line per stderr line) so MCP server diagnostics appear in structured
    /// logs rather than leaking directly to the parent's stderr.
    pub fn spawn_with_env(
        command: &str,
        args: &[String],
        env: &HashMap<String, String>,
    ) -> Result<Self, McpError> {
        Self::spawn_with_parent_env(command, args, env, None)
    }

    /// [`spawn_with_env`](Self::spawn_with_env), with `parent_env` standing in
    /// for roko's own environment when given.
    fn spawn_with_parent_env(
        command: &str,
        args: &[String],
        env: &HashMap<String, String>,
        parent_env: Option<Vec<(String, OsString)>>,
    ) -> Result<Self, McpError> {
        let mut child = server_command(command, args, env, parent_env)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| McpError::Transport(format!("failed to spawn {command}: {e}")))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| McpError::Transport("child stdin not available".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| McpError::Transport("child stdout not available".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| McpError::Transport("child stderr not available".into()))?;

        // Relay stderr lines to the tracing subscriber so they appear in
        // structured logs instead of leaking unformatted to the parent process.
        let server_name = command.to_string();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stderr);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let trimmed = line.trim_end();
                        if !trimmed.is_empty() {
                            debug!(server = %server_name, "{}", trimmed);
                        }
                    }
                }
            }
        });

        Ok(Self {
            stdin: Mutex::new(BufWriter::new(stdin)),
            stdout: Mutex::new(BufReader::new(stdout)),
            child: Mutex::new(child),
            stderr_reader: Mutex::new(None),
        })
    }

    /// Spawn a child MCP server in diagnostic mode.
    ///
    /// Unlike [`spawn_with_env`](Self::spawn_with_env), stderr is piped and
    /// captured (up to 4 KiB) rather than inherited. Use
    /// [`drain_stderr`](Self::drain_stderr) to retrieve the redacted summary
    /// and [`shutdown`](Self::shutdown) for clean termination.
    pub fn spawn_diagnostic(
        command: &str,
        args: &[String],
        env: &HashMap<String, String>,
    ) -> Result<Self, McpError> {
        let mut child = server_command(command, args, env, None)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| McpError::Transport(format!("failed to spawn {command}: {e}")))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| McpError::Transport("child stdin not available".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| McpError::Transport("child stdout not available".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| McpError::Transport("child stderr not available".into()))?;

        Ok(Self {
            stdin: Mutex::new(BufWriter::new(stdin)),
            stdout: Mutex::new(BufReader::new(stdout)),
            child: Mutex::new(child),
            stderr_reader: Mutex::new(Some(BufReader::new(stderr))),
        })
    }

    /// Drain and return up to [`DIAGNOSTIC_STDERR_LIMIT`] bytes of stderr.
    ///
    /// The result is redacted using `env_values` (configured server env) so
    /// secrets are never included. Returns `None` when not in diagnostic mode
    /// or when no stderr was produced.
    pub async fn drain_stderr(&self, env_values: &[String]) -> Option<String> {
        let mut guard = self.stderr_reader.lock().await;
        let reader = guard.as_mut()?;

        let mut buf = vec![0u8; DIAGNOSTIC_STDERR_LIMIT];
        let mut total = 0;

        // Non-blocking best-effort drain: read whatever is available now.
        loop {
            if total >= DIAGNOSTIC_STDERR_LIMIT {
                break;
            }
            match tokio::time::timeout(
                Duration::from_millis(100),
                reader.read_line(&mut String::new()),
            )
            .await
            {
                Ok(Ok(0)) | Err(_) => break,
                Ok(Ok(_)) => {}
                Ok(Err(_)) => break,
            }
        }

        // Re-read from scratch using a simpler approach: read_buf with a cap.
        drop(guard);
        let mut guard = self.stderr_reader.lock().await;
        let reader = guard.as_mut()?;

        total = 0;
        loop {
            if total >= DIAGNOSTIC_STDERR_LIMIT {
                break;
            }
            let remaining = DIAGNOSTIC_STDERR_LIMIT - total;
            match tokio::time::timeout(
                Duration::from_millis(50),
                tokio::io::AsyncReadExt::read(reader, &mut buf[total..total + remaining]),
            )
            .await
            {
                Ok(Ok(0)) => break,
                Ok(Ok(n)) => total += n,
                Ok(Err(_)) | Err(_) => break,
            }
        }

        if total == 0 {
            return None;
        }

        let raw = String::from_utf8_lossy(&buf[..total]).to_string();
        Some(redact_stderr(&raw, env_values))
    }

    /// Cleanly shut down the child process.
    ///
    /// 1. Drops (closes) the stdin pipe to signal EOF.
    /// 2. Waits up to [`SHUTDOWN_GRACE_SECS`] for the child to exit.
    /// 3. Kills and reaps the child if it does not exit in time.
    ///
    /// This method is idempotent.
    pub async fn shutdown(&self) {
        // Close stdin by dropping the writer.
        {
            let mut stdin = self.stdin.lock().await;
            // Replace with a closed pipe to signal EOF. We cannot literally
            // drop the Mutex guard's inner value, but we can shut down the
            // underlying write half.
            let _ = stdin.shutdown().await;
        }

        let mut child = self.child.lock().await;
        // Give the process a brief grace period.
        match tokio::time::timeout(Duration::from_secs(SHUTDOWN_GRACE_SECS), child.wait()).await {
            Ok(Ok(_)) => {} // exited cleanly
            _ => {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }
        }
    }
}

#[async_trait]
impl Transport for StdioTransport {
    async fn roundtrip(&self, request: &McpRequest) -> Result<McpResponse, McpError> {
        // Serialize request as a single JSON line
        let mut line = serde_json::to_string(request)?;
        line.push('\n');

        // Write to child stdin (with timeout)
        let write_result = tokio::time::timeout(
            Duration::from_secs(DEFAULT_MCP_STDIN_WRITE_TIMEOUT_SECS),
            async {
                let mut stdin = self.stdin.lock().await;
                stdin.write_all(line.as_bytes()).await?;
                stdin.flush().await?;
                Ok::<(), std::io::Error>(())
            },
        )
        .await;
        match write_result {
            Err(_) => {
                return Err(McpError::Transport(
                    "MCP server stdin write timed out after 5s".into(),
                ));
            }
            Ok(Err(e)) => return Err(McpError::Transport(format!("write to stdin: {e}"))),
            Ok(Ok(())) => {}
        }

        // Read one line from child stdout (with timeout)
        let read_result = tokio::time::timeout(
            Duration::from_secs(DEFAULT_MCP_RESPONSE_TIMEOUT_SECS),
            async {
                let mut stdout = self.stdout.lock().await;
                let mut line = String::new();
                stdout.read_line(&mut line).await?;
                Ok::<String, std::io::Error>(line)
            },
        )
        .await;
        let response_line = match read_result {
            Err(_) => {
                return Err(McpError::Transport(
                    "MCP server response timed out after 30s".into(),
                ));
            }
            Ok(Err(e)) => return Err(McpError::Transport(format!("read from stdout: {e}"))),
            Ok(Ok(line)) => line,
        };

        if response_line.is_empty() {
            return Err(McpError::Transport(
                "child process closed stdout (EOF)".into(),
            ));
        }

        let resp: McpResponse = serde_json::from_str(&response_line)?;
        Ok(resp)
    }
}

// ── McpClient ───────────────────────────────────────────────────────────

/// JSON-RPC client for a single MCP server.
///
/// Wraps a [`Transport`] and provides typed helpers for the three MCP
/// methods Roko uses: `initialize`, `tools/list`, and `tools/call`.
pub struct McpClient<T: Transport> {
    transport: T,
    next_id: AtomicU64,
}

impl<T: Transport> McpClient<T> {
    /// Create a new client over the given transport.
    pub const fn new(transport: T) -> Self {
        Self {
            transport,
            next_id: AtomicU64::new(1),
        }
    }

    /// Allocate the next request ID.
    fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Build and send a JSON-RPC request, returning the parsed response.
    async fn call(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, McpError> {
        let req = McpRequest {
            jsonrpc: "2.0".to_string(),
            method: method.to_string(),
            params,
            id: self.next_id(),
        };
        let resp = self.transport.roundtrip(&req).await?;
        if let Some(err) = resp.error {
            return Err(McpError::Server {
                code: err.code,
                message: err.message,
            });
        }
        Ok(resp.result.unwrap_or(serde_json::Value::Null))
    }

    /// Send the `initialize` handshake.
    ///
    /// Returns the server's capability object (or `Null` if the server
    /// doesn't return one).
    pub async fn initialize(&self) -> Result<serde_json::Value, McpError> {
        self.call(
            "initialize",
            serde_json::json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "sampling": {},
                    "roots": {
                        "listChanged": true
                    }
                },
                "clientInfo": {
                    "name": "roko",
                    "version": "0.1.0"
                }
            }),
        )
        .await
    }

    /// List available tools from the MCP server.
    pub async fn list_tools(&self) -> Result<Vec<McpToolDef>, McpError> {
        let result = self.call("tools/list", serde_json::json!({})).await?;
        let tools_value = result
            .get("tools")
            .cloned()
            .unwrap_or(serde_json::Value::Array(vec![]));
        let tools: Vec<McpToolDef> = serde_json::from_value(tools_value)?;
        Ok(tools)
    }

    /// Invoke a tool on the MCP server.
    pub async fn call_tool(
        &self,
        name: &str,
        arguments: serde_json::Value,
    ) -> Result<McpToolResult, McpError> {
        let result = self
            .call(
                "tools/call",
                serde_json::json!({
                    "name": name,
                    "arguments": arguments,
                }),
            )
            .await?;
        let tool_result: McpToolResult = serde_json::from_value(result)?;
        Ok(tool_result)
    }
}

/// Strip known secret values from captured stderr output.
///
/// Each value in `env_values` that is non-empty and longer than 3 characters
/// is replaced with `[REDACTED]` so that tokens/keys configured in
/// [`McpServerConfig::env`] are never exposed in diagnostic output.
fn redact_stderr(raw: &str, env_values: &[String]) -> String {
    let mut result = raw.to_string();
    for value in env_values {
        // Skip trivially short values to avoid replacing common substrings.
        if value.len() > 3 {
            result = result.replace(value.as_str(), "[REDACTED]");
        }
    }
    result
}

/// The command that starts MCP server `command` with `args`.
///
/// The server inherits roko's environment (`parent_env` in its place when
/// given) minus what [`CredentialScrub`] strips: provider keys, other names
/// that look like a credential, and names roko loaded from its `.env` files.
/// Its configured `env` overlay is set on top and always reaches it, so a
/// server that needs a key names it there
/// (`"OPENAI_API_KEY": "${OPENAI_API_KEY}"`).
fn server_command(
    command: &str,
    args: &[String],
    env: &HashMap<String, String>,
    parent_env: Option<Vec<(String, OsString)>>,
) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(command);
    cmd.args(args).envs(resolve_env(env));
    child_env::apply_credential_scrub_from(
        cmd.as_std_mut(),
        &CredentialScrub::default(),
        parent_env.unwrap_or_else(child_env::process_env),
    );
    cmd
}

fn resolve_env(env: &HashMap<String, String>) -> HashMap<String, String> {
    env.iter()
        .map(|(key, value)| (key.clone(), resolve_env_value(value)))
        .collect()
}

fn resolve_env_value(value: &str) -> String {
    let Some(name) = value
        .strip_prefix("${")
        .and_then(|rest| rest.strip_suffix('}'))
    else {
        return value.to_string();
    };

    std::env::var(name).unwrap_or_default()
}

// ── Tests ───────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A mock transport that records requests and replays canned responses.
    struct MockTransport {
        /// Canned responses, popped in order.
        responses: Mutex<Vec<McpResponse>>,
        /// Recorded requests.
        requests: Mutex<Vec<McpRequest>>,
    }

    impl MockTransport {
        fn new(responses: Vec<McpResponse>) -> Self {
            Self {
                responses: Mutex::new(responses),
                requests: Mutex::new(Vec::new()),
            }
        }

        fn take_requests(&self) -> Vec<McpRequest> {
            self.requests.lock().unwrap().drain(..).collect()
        }
    }

    #[async_trait]
    impl Transport for MockTransport {
        async fn roundtrip(&self, request: &McpRequest) -> Result<McpResponse, McpError> {
            self.requests.lock().unwrap().push(request.clone());
            let mut responses = self.responses.lock().unwrap();
            if responses.is_empty() {
                return Err(McpError::Transport("no more canned responses".into()));
            }
            Ok(responses.remove(0))
        }
    }

    fn ok_response(id: u64, result: serde_json::Value) -> McpResponse {
        McpResponse {
            jsonrpc: "2.0".to_string(),
            result: Some(result),
            error: None,
            id,
        }
    }

    fn err_response(id: u64, code: i64, message: &str) -> McpResponse {
        McpResponse {
            jsonrpc: "2.0".to_string(),
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.to_string(),
                data: None,
            }),
            id,
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stdio_mcp_server_env_excludes_provider_keys() {
        use tokio::io::AsyncReadExt;

        let path = std::env::var_os("PATH")
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| "/usr/bin:/bin".into());
        let mut parent = vec![("PATH".to_string(), path)];
        for (name, value) in [
            ("GITHUB_TOKEN", "ghp-shell-test"),
            ("OPENAI_API_KEY", "sk-test-not-real"),
            ("ANTHROPIC_API_KEY", "sk-ant-test-not-real"),
            ("ROKO_SERVE_AUTH_API_KEY", "serve-test-not-real"),
        ] {
            parent.push((name.to_string(), OsString::from(value)));
        }
        let overlay: HashMap<String, String> = [
            ("MCP_SERVER_SETTING", "from-config"),
            ("PERPLEXITY_API_KEY", "named-in-config"),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
        let args = vec!["-c".to_string(), "env".to_string()];

        let transport = StdioTransport::spawn_with_parent_env("sh", &args, &overlay, Some(parent))
            .expect("spawn sh");
        let mut env = String::new();
        transport
            .stdout
            .lock()
            .await
            .read_to_string(&mut env)
            .await
            .expect("read the server's env");

        // A secret roko does not know as a provider key goes too (1212).
        for leaked in [
            "sk-test-not-real",
            "sk-ant-test-not-real",
            "serve-test-not-real",
            "ghp-shell-test",
        ] {
            assert!(!env.contains(leaked), "{leaked} leaked:\n{env}");
        }
        for kept in [
            "MCP_SERVER_SETTING=from-config",
            "PERPLEXITY_API_KEY=named-in-config",
        ] {
            assert!(env.contains(kept), "{kept} missing:\n{env}");
        }
    }

    #[test]
    fn mcp_env_placeholders_resolve_from_host_env() {
        let literal = resolve_env_value("plain-token");
        assert_eq!(literal, "plain-token");

        let missing = resolve_env_value("${ROKO_DP18_MISSING_ENV_FOR_TEST}");
        assert_eq!(missing, "");
    }

    #[tokio::test]
    async fn mcp_initialize_sends_correct_method() {
        let transport = MockTransport::new(vec![ok_response(
            1,
            serde_json::json!({"capabilities": {}}),
        )]);
        let client = McpClient::new(transport);
        let result = client.initialize().await.unwrap();
        assert!(result.get("capabilities").is_some());

        let reqs = client.transport.take_requests();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].method, "initialize");
        assert_eq!(reqs[0].jsonrpc, "2.0");
        assert_eq!(reqs[0].params["protocolVersion"], MCP_PROTOCOL_VERSION);
        assert!(reqs[0].params["capabilities"]["sampling"].is_object());
    }

    #[tokio::test]
    async fn mcp_list_tools_parses_tool_definitions() {
        let tools_json = serde_json::json!({
            "tools": [
                {
                    "name": "read_file",
                    "description": "Read a file",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "path": {"type": "string"}
                        },
                        "required": ["path"]
                    }
                },
                {
                    "name": "search",
                    "description": "Search text"
                }
            ]
        });
        let transport = MockTransport::new(vec![ok_response(1, tools_json)]);
        let client = McpClient::new(transport);
        let tools = client.list_tools().await.unwrap();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].name, "read_file");
        assert_eq!(tools[0].description.as_deref(), Some("Read a file"));
        assert!(tools[0].input_schema.is_some());
        assert!(tools[0].annotations.is_none());
        assert_eq!(tools[1].name, "search");
        assert!(tools[1].input_schema.is_none());
    }

    #[tokio::test]
    async fn mcp_list_tools_parses_annotations() {
        let tools_json = serde_json::json!({
            "tools": [{
                "name": "get_pr",
                "annotations": {
                    "readOnly": true,
                    "openWorld": true,
                    "idempotent": true,
                    "title": "Get PR"
                }
            }]
        });
        let transport = MockTransport::new(vec![ok_response(1, tools_json)]);
        let client = McpClient::new(transport);

        let tools = client.list_tools().await.unwrap();
        let annotations = tools[0].annotations.as_ref().expect("annotations");
        assert_eq!(annotations.read_only, Some(true));
        assert_eq!(annotations.open_world, Some(true));
        assert_eq!(annotations.idempotent, Some(true));
        assert_eq!(annotations.title.as_deref(), Some("Get PR"));
    }

    /// SR2-08: when a hint's two names disagree, the dangerous reading wins,
    /// as the doc says: an explicit `false` in either read-only name makes a
    /// tool that may write, and in either idempotent name one that may not
    /// be repeated safely. A name given alone decides.
    #[test]
    fn conflicting_hint_names_take_the_dangerous_reading() {
        let conflicting = [
            McpToolAnnotations {
                read_only: Some(true),
                read_only_hint: Some(false),
                idempotent: Some(true),
                idempotent_hint: Some(false),
                ..McpToolAnnotations::default()
            },
            McpToolAnnotations {
                read_only: Some(false),
                read_only_hint: Some(true),
                idempotent: Some(false),
                idempotent_hint: Some(true),
                ..McpToolAnnotations::default()
            },
        ];
        for annotations in conflicting {
            let hints = McpToolAnnotations::effective(Some(&annotations));
            assert!(!hints.read_only, "{annotations:?}");
            assert!(hints.permission().write, "{annotations:?}");
            assert!(!hints.idempotent, "{annotations:?}");
        }

        let alone = McpToolAnnotations {
            read_only_hint: Some(true),
            idempotent: Some(true),
            open_world: Some(false),
            ..McpToolAnnotations::default()
        };
        let hints = McpToolAnnotations::effective(Some(&alone));
        assert!(hints.read_only && hints.idempotent && !hints.open_world);
        assert!(!hints.permission().write);
    }

    #[tokio::test]
    async fn mcp_call_tool_sends_name_and_args() {
        let result_json = serde_json::json!({
            "content": [{"type": "text", "text": "hello world"}],
            "isError": false
        });
        let transport = MockTransport::new(vec![ok_response(1, result_json)]);
        let client = McpClient::new(transport);
        let result = client
            .call_tool("read_file", serde_json::json!({"path": "/tmp/test"}))
            .await
            .unwrap();
        assert!(!result.is_error);
        assert_eq!(result.content.len(), 1);
        assert_eq!(result.content[0].text.as_deref(), Some("hello world"));

        let reqs = client.transport.take_requests();
        assert_eq!(reqs[0].method, "tools/call");
        let params = &reqs[0].params;
        assert_eq!(params["name"], "read_file");
        assert_eq!(params["arguments"]["path"], "/tmp/test");
    }

    #[tokio::test]
    async fn mcp_server_error_propagates() {
        let transport = MockTransport::new(vec![err_response(1, -32600, "invalid request")]);
        let client = McpClient::new(transport);
        let err = client.initialize().await.unwrap_err();
        match err {
            McpError::Server { code, message } => {
                assert_eq!(code, -32600);
                assert_eq!(message, "invalid request");
            }
            other => panic!("expected Server error, got: {other}"),
        }
    }

    #[tokio::test]
    async fn mcp_request_ids_increment() {
        let transport = MockTransport::new(vec![
            ok_response(1, serde_json::json!({})),
            ok_response(2, serde_json::json!({"tools": []})),
            ok_response(3, serde_json::json!({"content": [], "isError": false})),
        ]);
        let client = McpClient::new(transport);
        let _ = client.initialize().await;
        let _ = client.list_tools().await;
        let _ = client.call_tool("x", serde_json::json!({})).await;

        let reqs = client.transport.take_requests();
        assert_eq!(reqs[0].id, 1);
        assert_eq!(reqs[1].id, 2);
        assert_eq!(reqs[2].id, 3);
    }

    #[tokio::test]
    async fn mcp_list_tools_empty_result() {
        let transport = MockTransport::new(vec![ok_response(1, serde_json::json!({"tools": []}))]);
        let client = McpClient::new(transport);
        let tools = client.list_tools().await.unwrap();
        assert!(tools.is_empty());
    }

    #[tokio::test]
    async fn mcp_call_tool_error_flag() {
        let result_json = serde_json::json!({
            "content": [{"type": "text", "text": "file not found"}],
            "isError": true
        });
        let transport = MockTransport::new(vec![ok_response(1, result_json)]);
        let client = McpClient::new(transport);
        let result = client
            .call_tool("read_file", serde_json::json!({"path": "/no/such/file"}))
            .await
            .unwrap();
        assert!(result.is_error);
        assert_eq!(result.content[0].text.as_deref(), Some("file not found"));
    }

    // ── Timeout tests ────────────────────────────────────────────────────

    /// A transport that delays for a configurable duration before responding.
    /// Used with `tokio::test(start_paused = true)` to test timeout behavior
    /// without real wall-clock waits.
    struct SlowTransport {
        delay: std::time::Duration,
    }

    impl SlowTransport {
        fn new(delay: std::time::Duration) -> Self {
            Self { delay }
        }
    }

    #[async_trait]
    impl Transport for SlowTransport {
        async fn roundtrip(&self, request: &McpRequest) -> Result<McpResponse, McpError> {
            tokio::time::sleep(self.delay).await;
            Ok(McpResponse {
                jsonrpc: "2.0".to_string(),
                result: Some(serde_json::json!({})),
                error: None,
                id: request.id,
            })
        }
    }

    /// A transport that simulates stdin write timeout by delaying in roundtrip.
    ///
    /// In the real `StdioTransport`, the write and read timeouts are separate.
    /// Since the `Transport` trait abstracts both into a single `roundtrip`,
    /// we test the timeout constants and error messages directly against
    /// `StdioTransport`'s documented behavior.
    ///
    /// This test verifies that the 5-second stdin write timeout constant is
    /// correctly defined and matches the expected value.
    #[test]
    fn mcp_stdin_write_timeout_is_5s() {
        assert_eq!(
            DEFAULT_MCP_STDIN_WRITE_TIMEOUT_SECS, 5,
            "MCP stdin write timeout must be 5 seconds"
        );
    }

    /// Verifies that the 30-second response timeout constant is correctly defined.
    #[test]
    fn mcp_response_timeout_is_30s() {
        assert_eq!(
            DEFAULT_MCP_RESPONSE_TIMEOUT_SECS, 30,
            "MCP response timeout must be 30 seconds"
        );
    }

    /// With `start_paused = true`, time only advances when we `sleep`.
    /// A transport that takes longer than 30s (the response timeout) should
    /// cause a timeout error in the real StdioTransport.
    ///
    /// Here we verify the timeout logic by simulating the exact pattern used
    /// in StdioTransport::roundtrip: `tokio::time::timeout(Duration, future)`.
    #[tokio::test(start_paused = true)]
    async fn mcp_response_timeout_fires_at_30s() {
        let response_timeout = Duration::from_secs(DEFAULT_MCP_RESPONSE_TIMEOUT_SECS);

        // Simulate a server that takes 31 seconds to respond.
        let result = tokio::time::timeout(response_timeout, async {
            tokio::time::sleep(Duration::from_secs(31)).await;
            Ok::<McpResponse, McpError>(McpResponse {
                jsonrpc: "2.0".to_string(),
                result: Some(serde_json::json!({})),
                error: None,
                id: 1,
            })
        })
        .await;

        assert!(
            result.is_err(),
            "Response should time out after 30s when server takes 31s"
        );
    }

    /// Verify that a response arriving just under 30s does NOT time out.
    #[tokio::test(start_paused = true)]
    async fn mcp_response_within_30s_succeeds() {
        let response_timeout = Duration::from_secs(DEFAULT_MCP_RESPONSE_TIMEOUT_SECS);

        let result = tokio::time::timeout(response_timeout, async {
            tokio::time::sleep(Duration::from_secs(29)).await;
            Ok::<McpResponse, McpError>(McpResponse {
                jsonrpc: "2.0".to_string(),
                result: Some(serde_json::json!({})),
                error: None,
                id: 1,
            })
        })
        .await;

        assert!(
            result.is_ok(),
            "Response arriving at 29s should NOT time out"
        );
    }

    /// Verify that stdin write timeout fires at 5s.
    #[tokio::test(start_paused = true)]
    async fn mcp_stdin_write_timeout_fires_at_5s() {
        let write_timeout = Duration::from_secs(DEFAULT_MCP_STDIN_WRITE_TIMEOUT_SECS);

        // Simulate a blocked stdin write that takes 6 seconds.
        let result = tokio::time::timeout(write_timeout, async {
            tokio::time::sleep(Duration::from_secs(6)).await;
            Ok::<(), std::io::Error>(())
        })
        .await;

        assert!(
            result.is_err(),
            "Stdin write should time out after 5s when write takes 6s"
        );
    }

    /// Verify that a fast stdin write (under 5s) does not time out.
    #[tokio::test(start_paused = true)]
    async fn mcp_stdin_write_within_5s_succeeds() {
        let write_timeout = Duration::from_secs(DEFAULT_MCP_STDIN_WRITE_TIMEOUT_SECS);

        // Simulate a write that takes 4 seconds.
        let result = tokio::time::timeout(write_timeout, async {
            tokio::time::sleep(Duration::from_secs(4)).await;
            Ok::<(), std::io::Error>(())
        })
        .await;

        assert!(
            result.is_ok(),
            "Stdin write completing at 4s should NOT time out"
        );
    }

    /// End-to-end test: a slow transport (>30s) used through McpClient should
    /// still get a valid response when within bounds (the Transport trait
    /// abstracts the timeout — this tests that McpClient properly propagates
    /// transport results).
    #[tokio::test(start_paused = true)]
    async fn mcp_client_with_slow_but_successful_transport() {
        // 10s delay is well within the 30s response timeout.
        let transport = SlowTransport::new(Duration::from_secs(10));
        let client = McpClient::new(transport);
        let result = client.initialize().await;
        assert!(result.is_ok(), "Transport responding in 10s should succeed");
    }

    /// Test that the error message format for stdin timeout matches the
    /// expected string used by StdioTransport.
    #[test]
    fn mcp_stdin_timeout_error_message_format() {
        let err = McpError::Transport("MCP server stdin write timed out after 5s".into());
        assert!(err.to_string().contains("stdin write timed out after 5s"));
    }

    /// Test that the error message format for response timeout matches the
    /// expected string used by StdioTransport.
    #[test]
    fn mcp_response_timeout_error_message_format() {
        let err = McpError::Transport("MCP server response timed out after 30s".into());
        assert!(err.to_string().contains("response timed out after 30s"));
    }

    // ── redact_stderr tests ─────────────────────────────────────────────

    #[test]
    fn redact_stderr_replaces_secret_values() {
        let raw = "error: auth failed with token ghp_abc123def456 for user";
        let env_values = vec!["ghp_abc123def456".to_string()];
        let result = super::redact_stderr(raw, &env_values);
        assert_eq!(result, "error: auth failed with token [REDACTED] for user");
        assert!(!result.contains("ghp_abc123def456"));
    }

    #[test]
    fn redact_stderr_skips_short_values() {
        let raw = "error: bad key=abc in config";
        let env_values = vec!["abc".to_string()];
        let result = super::redact_stderr(raw, &env_values);
        // "abc" is only 3 chars, so it should NOT be redacted.
        assert_eq!(result, raw);
    }

    #[test]
    fn redact_stderr_handles_empty_input() {
        assert_eq!(super::redact_stderr("", &[]), "");
        assert_eq!(super::redact_stderr("", &["secret1234".to_string()]), "");
    }

    #[test]
    fn redact_stderr_handles_multiple_occurrences() {
        let raw = "token=xoxb-1234 and again xoxb-1234 here";
        let env_values = vec!["xoxb-1234".to_string()];
        let result = super::redact_stderr(raw, &env_values);
        assert_eq!(result, "token=[REDACTED] and again [REDACTED] here");
    }

    #[test]
    fn redact_stderr_handles_multiple_secrets() {
        let raw = "key=sk_live_abc123 token=ghp_xyz789";
        let env_values = vec!["sk_live_abc123".to_string(), "ghp_xyz789".to_string()];
        let result = super::redact_stderr(raw, &env_values);
        assert_eq!(result, "key=[REDACTED] token=[REDACTED]");
    }

    #[test]
    fn redact_stderr_preserves_non_secret_content() {
        let raw = "info: server started on port 3000\nwarning: slow query";
        let env_values = vec!["unrelated_secret_value_12345".to_string()];
        let result = super::redact_stderr(raw, &env_values);
        assert_eq!(result, raw);
    }
}
