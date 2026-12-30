//! Client-side helpers for connecting to a live `roko-serve` workspace server.
//!
//! # Discovery
//!
//! [`discover_workspace_server`] reads the server's endpoint advertisement
//! (`.roko/runtime/serve.json`) and accepts it only when the server is ours
//! and alive ([`crate::serve_lifecycle::check_workspace_serve`], gap-fb1594):
//!
//! 1. The PID it records is alive and holds the workspace lock
//!    (`.roko/runtime/roko.lock`, which records the holder's PID). A crashed
//!    server leaves a stale endpoint whose PID is gone or no longer the holder.
//! 2. `GET {url}/health` answers within one second with the `instance_id` the
//!    endpoint records, so another project's server on the same port never
//!    counts. A non-responsive server must never capture a CLI run.
//!
//! # Client
//!
//! [`WorkspaceServerClient`] wraps a `reqwest::Client` and provides
//! typed methods for the plan-execution API:
//!
//! - [`WorkspaceServerClient::submit_plan_run`]
//! - [`WorkspaceServerClient::cancel_plan_run`]
//! - [`WorkspaceServerClient::pause_plan_run`]
//! - [`WorkspaceServerClient::resume_plan_run`]
//! - [`WorkspaceServerClient::plan_run_finished`]
//!
//! # Agent chat over HTTP
//!
//! [`HttpChatBackend`] is the chat's one HTTP client: `roko agent chat` with
//! an agent that runs elsewhere sends each message to the agent's sidecar, or
//! to roko serve, which passes it on. Serve may answer with a background run
//! id instead of a reply; [`wait_for_run`] waits for that run, and every wait
//! ends: on a non-2xx answer, or at the agent timeout. A reply's usage is what
//! the agent reported, `None` when it reported none, never a guess.
//! [`extract_clean_text`] turns a reply that is still the Claude CLI's
//! stream-json into its text; the agent sidecar's dispatcher uses it too.

use std::path::Path;
use std::time::Duration;

use reqwest::header::HeaderMap;
use reqwest::{Client, Response};
use serde_json::Value;
use tracing::debug;

use roko_serve::endpoint::ServeEndpoint;

use crate::execution_control::{CommandAckReceiver, ExecutionCommandSender};

// ---------------------------------------------------------------------------
// Error type
// ---------------------------------------------------------------------------

/// A typed error returned by [`WorkspaceServerClient`] methods.
#[derive(Debug, thiserror::Error)]
pub enum ServeClientError {
    /// Another plan run is already active in this workspace (HTTP 409).
    #[error("a plan run is already active in this workspace — wait for it to finish or cancel it")]
    AlreadyActive,

    /// The server rejected the request due to a missing or invalid credential
    /// (HTTP 401 or 403).
    #[error(
        "the workspace server rejected the request ({status}): {detail}\n\
         hint: supply a key with ROKO_API_KEY, ROKO__SERVE__AUTH__API_KEY in .roko/.env \
         (`roko config set serve.auth.api_key <key>`), or `roko login`"
    )]
    Unauthorized {
        /// HTTP status code (401 or 403).
        status: u16,
        /// Server-provided detail, if any.
        detail: String,
    },

    /// Any other HTTP or network error.
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

// ---------------------------------------------------------------------------
// Background chat runs
// ---------------------------------------------------------------------------

/// What `GET /api/run/{id}/status` says of a background run.
#[derive(Debug, Default, serde::Deserialize)]
pub struct RunStatus {
    /// Whether the run has ended.
    #[serde(default)]
    pub finished: bool,
    /// Its status word (`completed`, `failed`, ...).
    #[serde(default)]
    pub status: String,
    /// What the agent answered.
    #[serde(default)]
    pub output_text: Option<String>,
    /// Why it failed.
    #[serde(default)]
    pub error: Option<String>,
    /// The model that answered.
    #[serde(default)]
    pub model: Option<String>,
    /// Input tokens, when serve knows them.
    #[serde(default)]
    pub input_tokens: Option<u64>,
    /// Output tokens, when serve knows them.
    #[serde(default)]
    pub output_tokens: Option<u64>,
}

/// Poll `GET {base}/api/run/{run_id}/status` every 500 ms until the run
/// finishes, and return what serve says of it.
///
/// # Errors
///
/// A request that fails, an answer that is not 2xx (serve answers 404 for a
/// run it does not know, as after a restart), a body that does not decode, or
/// `timeout` passing first. Each ends the wait: a poll must never go on
/// forever.
pub async fn wait_for_run(
    client: &Client,
    base: &str,
    run_id: &str,
    timeout: Duration,
) -> anyhow::Result<RunStatus> {
    use anyhow::Context as _;

    let url = format!("{}/api/run/{run_id}/status", base.trim_end_matches('/'));
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let response = client
            .get(&url)
            .send()
            .await
            .with_context(|| format!("GET {url}"))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            anyhow::bail!("run {run_id}: {status}: {}", error_detail(&body));
        }
        let run: RunStatus = response
            .json()
            .await
            .with_context(|| format!("decode {url}"))?;
        if run.finished {
            return Ok(run);
        }
        if tokio::time::Instant::now() >= deadline {
            anyhow::bail!("run {run_id} did not finish within {} s", timeout.as_secs());
        }
    }
}

/// The `error` field of a JSON error body, or the body itself.
fn error_detail(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| value.get("error")?.as_str().map(str::to_string))
        .unwrap_or_else(|| body.trim().to_string())
}

// ---------------------------------------------------------------------------
// Agent chat over HTTP
// ---------------------------------------------------------------------------

/// Where [`HttpChatBackend`] sends an agent's chat messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatEndpoint {
    /// The agent's own sidecar: `POST {url}/message` with `{"prompt": ..}`.
    Sidecar(String),
    /// roko serve, which passes the message on to the agent:
    /// `POST {url}/api/agents/{id}/message` with `{"message": ..}`.
    Serve(String),
}

impl ChatEndpoint {
    /// The endpoint's base URL.
    #[must_use]
    pub fn url(&self) -> &str {
        match self {
            Self::Sidecar(url) | Self::Serve(url) => url,
        }
    }
}

/// An agent's answer to one chat message.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatReply {
    /// What the agent answered.
    pub text: String,
    /// The reasoning the agent showed, when it sent any.
    pub reasoning: Option<String>,
    /// The model that answered, when the agent said.
    pub model: Option<String>,
    /// Input tokens, when the agent reported them.
    pub input_tokens: Option<u64>,
    /// Output tokens, when the agent reported them.
    pub output_tokens: Option<u64>,
}

/// What a sidecar or roko serve answers to a chat message: a reply, or a
/// background run id to wait for (serve only), with the usage it reported.
#[derive(Debug, Default, serde::Deserialize)]
struct MessageAnswer {
    #[serde(default)]
    response: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
}

/// The chat's HTTP client for one agent that runs elsewhere.
#[derive(Debug, Clone)]
pub struct HttpChatBackend {
    client: Client,
    agent_id: String,
    endpoint: ChatEndpoint,
    reachable: bool,
    timeout: Duration,
}

impl HttpChatBackend {
    /// Reach `agent_id` from `workdir`: through its sidecar in the
    /// workspace's registry (`.roko/runtime/agents.json`), else through the
    /// sidecar roko serve at `serve_url` knows of, each only when it answers
    /// its health check; else through roko serve itself. Serve is then asked
    /// on every message even when it did not answer at start
    /// ([`Self::reachable`] says whether it did). Requests carry the API key
    /// the CLI resolves for serve, when there is one.
    ///
    /// # Errors
    ///
    /// The HTTP client cannot be built.
    pub async fn connect(agent_id: &str, serve_url: &str, workdir: &Path) -> anyhow::Result<Self> {
        use anyhow::Context as _;

        let credential =
            crate::auth::resolve_api_key(&roko_core::config::ServeAuthConfig::default(), None);
        let mut builder = Client::builder();
        if let Some(credential) = &credential {
            builder = builder.default_headers(credential.headers());
        }
        let client = builder.build().context("build HTTP client")?;
        let (endpoint, reachable) = find_chat_endpoint(&client, agent_id, serve_url, workdir).await;
        Ok(Self::new(client, agent_id, endpoint, reachable))
    }

    /// A client for `agent_id` at `endpoint`, waiting at most the default
    /// agent timeout for a reply.
    #[must_use]
    pub fn new(client: Client, agent_id: &str, endpoint: ChatEndpoint, reachable: bool) -> Self {
        Self {
            client,
            agent_id: agent_id.to_string(),
            endpoint,
            reachable,
            timeout: Duration::from_secs(roko_core::config::timeouts::DEFAULT_AGENT_TIMEOUT_SECS),
        }
    }

    /// The agent this client talks to.
    #[must_use]
    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }

    /// Where its messages go.
    #[must_use]
    pub fn endpoint(&self) -> &ChatEndpoint {
        &self.endpoint
    }

    /// Whether the endpoint answered its health check when the chat started.
    #[must_use]
    pub fn reachable(&self) -> bool {
        self.reachable
    }

    /// Send `message` and return the agent's reply. A reply that is the
    /// Claude CLI's stream-json comes back as its text
    /// ([`extract_clean_text`]); a background run serve answered with is
    /// waited for ([`wait_for_run`]).
    ///
    /// # Errors
    ///
    /// The request fails or is answered with a non-2xx status (its JSON
    /// `error` is the message), the answer has neither a reply nor a run id,
    /// a sidecar answers with a run id (only serve can be asked about a run),
    /// the wait fails or times out, or the run failed.
    pub async fn send(&self, message: &str) -> anyhow::Result<ChatReply> {
        use anyhow::Context as _;

        let (url, body) = match &self.endpoint {
            ChatEndpoint::Sidecar(base) => (
                format!("{}/message", base.trim_end_matches('/')),
                serde_json::json!({ "prompt": message }),
            ),
            ChatEndpoint::Serve(base) => (
                format!(
                    "{}/api/agents/{}/message",
                    base.trim_end_matches('/'),
                    self.agent_id
                ),
                serde_json::json!({ "message": message }),
            ),
        };
        let response = self
            .client
            .post(&url)
            .json(&body)
            .timeout(self.timeout)
            .send()
            .await
            .with_context(|| format!("POST {url}"))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            anyhow::bail!("{status}: {}", error_detail(&body));
        }
        let answer: MessageAnswer = response
            .json()
            .await
            .with_context(|| format!("decode the answer of POST {url}"))?;

        if let Some(text) = answer.response.filter(|text| !text.trim().is_empty()) {
            return Ok(ChatReply {
                text: extract_clean_text(&text),
                reasoning: answer.reasoning.filter(|text| !text.trim().is_empty()),
                model: answer.model.filter(|model| !model.is_empty()),
                input_tokens: answer.input_tokens,
                output_tokens: answer.output_tokens,
            });
        }
        let Some(run_id) = answer.run_id.filter(|id| !id.trim().is_empty()) else {
            anyhow::bail!("the answer to POST {url} has neither a reply nor a run id");
        };
        let ChatEndpoint::Serve(base) = &self.endpoint else {
            anyhow::bail!(
                "the sidecar answered with background run {run_id}; only roko serve can be asked \
                 about a run"
            );
        };
        let run = wait_for_run(&self.client, base, &run_id, self.timeout).await?;
        let failed = run.status.eq_ignore_ascii_case("failed");
        if let Some(error) = run.error.filter(|error| !error.trim().is_empty()) {
            anyhow::bail!("agent error: {error}");
        }
        if failed {
            anyhow::bail!("agent error: run {run_id} failed");
        }
        Ok(ChatReply {
            text: run.output_text.unwrap_or_default(),
            reasoning: None,
            model: run.model.filter(|model| !model.is_empty()),
            input_tokens: run.input_tokens,
            output_tokens: run.output_tokens,
        })
    }
}

/// Where to reach `agent_id`, and whether it answered at start
/// ([`HttpChatBackend::connect`]).
async fn find_chat_endpoint(
    client: &Client,
    agent_id: &str,
    serve_url: &str,
    workdir: &Path,
) -> (ChatEndpoint, bool) {
    if let Some(sidecar) = registered_sidecar(agent_id, workdir) {
        if sidecar_answers(client, &sidecar).await {
            return (ChatEndpoint::Sidecar(sidecar), true);
        }
        tracing::warn!(agent_id, sidecar, "agent registered but not reachable");
    }
    // An agent that registered with serve on a port of its own is known only
    // to serve.
    if let Some(sidecar) = sidecar_known_to_serve(client, agent_id, serve_url).await
        && sidecar_answers(client, &sidecar).await
    {
        return (ChatEndpoint::Sidecar(sidecar), true);
    }
    let reachable = answers_health(client, &serve_health_url(serve_url)).await;
    if !reachable {
        tracing::warn!(
            agent_id,
            "neither the agent's sidecar nor roko serve is reachable; start the agent with \
             `roko agent serve --agent-id {agent_id}` or serve with `roko serve`"
        );
    }
    (ChatEndpoint::Serve(serve_url.to_string()), reachable)
}

/// The URL of `agent_id`'s sidecar in the workspace's registry
/// (`.roko/runtime/agents.json`).
fn registered_sidecar(agent_id: &str, workdir: &Path) -> Option<String> {
    let entries = crate::agents_registry::read(workdir)
        .inspect_err(|error| {
            tracing::warn!(
                error = format!("{error:#}"),
                "cannot read the sidecar registry"
            );
        })
        .ok()?;
    entries
        .iter()
        .find(|entry| entry.name == agent_id)
        .map(crate::agents_registry::AgentEntry::url)
}

/// The sidecar URL roko serve's `GET /api/agents/{id}` records.
async fn sidecar_known_to_serve(
    client: &Client,
    agent_id: &str,
    serve_url: &str,
) -> Option<String> {
    let url = format!("{}/api/agents/{agent_id}", serve_url.trim_end_matches('/'));
    let response = client
        .get(&url)
        .timeout(Duration::from_secs(2))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body: Value = response.json().await.ok()?;
    body.get("rest_endpoint")
        .or_else(|| body.get("sidecar_url"))
        .and_then(Value::as_str)
        .filter(|url| !url.is_empty())
        .map(String::from)
}

/// Whether a sidecar answers its health check (`/health`, else serve's
/// `/api/health`).
async fn sidecar_answers(client: &Client, base: &str) -> bool {
    answers_health(client, &sidecar_health_url(base)).await
        || answers_health(client, &serve_health_url(base)).await
}

/// Whether `GET url` answers 2xx within two seconds.
async fn answers_health(client: &Client, url: &str) -> bool {
    client
        .get(url)
        .timeout(Duration::from_secs(2))
        .send()
        .await
        .is_ok_and(|response| response.status().is_success())
}

/// roko serve's health URL (`/api/health`).
fn serve_health_url(base: &str) -> String {
    format!("{}/api/health", base.trim_end_matches('/'))
}

/// An agent sidecar's health URL (`/health`).
fn sidecar_health_url(base: &str) -> String {
    format!("{}/health", base.trim_end_matches('/'))
}

/// The text of a reply that may still be the Claude CLI's output: plain text
/// as it is; a JSON object's `result` or `content` text, or its content
/// blocks' text; a JSON array of content blocks; stream-json lines' result
/// and assistant text, with tool output inline (truncated); anything else as
/// it is.
#[must_use]
pub fn extract_clean_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.starts_with('{') && !trimmed.starts_with('[') {
        return raw.to_string();
    }

    if let Ok(object) = serde_json::from_str::<Value>(trimmed) {
        // The Claude CLI's result: `{ "result": "..." }`.
        if let Some(text) = object
            .get("result")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            return text.to_string();
        }
        // A sidecar's wrapping: `{ "content": "..." }`.
        if let Some(text) = object
            .get("content")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            return text.to_string();
        }
        // Content blocks: `{ "content": [{"type":"text","text":"..."}] }`.
        if let Some(blocks) = object.get("content").and_then(Value::as_array) {
            let text = text_blocks(blocks);
            if !text.is_empty() {
                return text;
            }
        }
    }

    if let Ok(blocks) = serde_json::from_str::<Vec<Value>>(trimmed) {
        let text = text_blocks(&blocks);
        if !text.is_empty() {
            return text;
        }
    }

    // Stream-json: one JSON object per line (`system`, `assistant`, `tool`,
    // `result`, ...).
    if trimmed.contains('\n') {
        let mut parts = Vec::new();
        for line in trimmed
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            let Ok(object) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            match object.get("type").and_then(Value::as_str) {
                Some("result") => {
                    if let Some(text) = object
                        .get("result")
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                    {
                        parts.push(text.to_string());
                    }
                }
                Some("assistant") => {
                    if let Some(blocks) =
                        object.pointer("/message/content").and_then(Value::as_array)
                    {
                        let text = text_blocks(blocks);
                        if !text.is_empty() {
                            parts.push(text);
                        }
                    }
                }
                Some("tool") => {
                    let content = object
                        .get("content")
                        .and_then(Value::as_str)
                        .or_else(|| object.get("output").and_then(Value::as_str));
                    if let Some(content) = content.filter(|content| !content.is_empty()) {
                        let tool = object.get("tool").and_then(Value::as_str).unwrap_or("tool");
                        let limit = roko_core::defaults::DEFAULT_TOOL_OUTPUT_TRUNCATE_AT;
                        if content.len() > limit {
                            let mut end = limit;
                            while !content.is_char_boundary(end) {
                                end -= 1;
                            }
                            parts.push(format!("[{tool}] {}...[truncated]", &content[..end]));
                        } else {
                            parts.push(format!("[{tool}] {content}"));
                        }
                    }
                }
                _ => {
                    if let Some(text) = object
                        .get("result")
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                        .or_else(|| {
                            object
                                .get("content")
                                .and_then(Value::as_str)
                                .filter(|text| !text.is_empty())
                        })
                    {
                        parts.push(text.to_string());
                    }
                }
            }
        }
        if !parts.is_empty() {
            return parts.join("");
        }
    }

    raw.to_string()
}

/// The text of Anthropic content blocks, joined.
fn text_blocks(blocks: &[Value]) -> String {
    blocks
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("")
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

/// Discover a live `roko-serve` process in `workdir`.
///
/// Reads the endpoint advertisement from `.roko/runtime/serve.json` and
/// returns it only when the server is ours and alive: its PID is alive and
/// holds the workspace lock, and `GET {url}/health` answers within one second
/// as that server ([`crate::serve_lifecycle::running_workspace_serve`]).
///
/// Returns `None` for any failure; logs a `debug!` message explaining why the
/// endpoint was rejected so callers can diagnose without noise on the happy
/// path.
///
/// A crashed server must never capture a CLI run — therefore every check must
/// pass before `Some` is returned.
#[must_use]
pub fn discover_workspace_server(workdir: &Path) -> Option<ServeEndpoint> {
    let check = crate::serve_lifecycle::check_workspace_serve(workdir);
    if check.state == crate::serve_lifecycle::ServeState::Running {
        let endpoint = check.endpoint?;
        debug!(
            url = %endpoint.url,
            pid = endpoint.pid,
            "workspace server discovered and healthy"
        );
        return Some(endpoint);
    }
    debug!(
        workdir = %workdir.display(),
        state = check.state.as_str(),
        "no live workspace server; rejecting endpoint"
    );
    None
}

// ---------------------------------------------------------------------------
// Typed API responses
// ---------------------------------------------------------------------------

/// Returned by [`WorkspaceServerClient::submit_plan_run`].
#[derive(Debug, Clone)]
pub struct SubmittedRun {
    /// Opaque run identifier assigned by the server.
    pub id: String,
    /// Dependency-ordered list of plan ids that will be executed.
    pub order: Vec<String>,
    /// Effective parallelism ceiling for this run.
    pub max_parallel_plans: usize,
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

/// A synchronous HTTP client for a `roko-serve` workspace server.
///
/// Constructed from a discovered [`ServeEndpoint`] and an optional API key
/// resolved via [`crate::auth::resolve_api_key`].
///
/// All methods are blocking.
#[derive(Clone)]
pub struct WorkspaceServerClient {
    client: Client,
    base_url: String,
    headers: HeaderMap,
}

/// Read the launch token written by `roko serve` at startup.
///
/// The file lives at `workdir/.roko/runtime/serve.token` and is written as
/// 0600 by the server process.  Returns `None` when the file is absent,
/// unreadable, or empty.
fn read_launch_token(workdir: &Path) -> Option<String> {
    let token_path = roko_fs::RokoLayout::for_project(&workdir)
        .runtime_dir()
        .join("serve.token");
    match std::fs::read_to_string(&token_path) {
        Ok(content) => {
            let trimmed = content.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        }
        Err(_) => None,
    }
}

/// The credentials a client may send to `workdir`'s serve, in the order
/// [`WorkspaceServerClient`] tries them: a resolved API key, then the launch
/// token in `.roko/runtime/serve.token` as a bearer token.
fn credentials(resolved: Option<crate::auth::ResolvedApiKey>, workdir: &Path) -> Vec<HeaderMap> {
    let mut credentials: Vec<HeaderMap> = resolved.iter().map(|key| key.headers()).collect();
    if let Some(token) = read_launch_token(workdir) {
        credentials.push(crate::auth::auth_headers_with_method(
            &token,
            crate::auth::AuthMethod::Bearer,
        ));
    }
    credentials
}

/// The credentials for `workdir`'s serve, in the order a client tries them
/// ([`WorkspaceServerClient::new`]), resolved from the workspace's
/// `[serve.auth]` config. Empty when there is none.
#[must_use]
pub fn workspace_credentials(workdir: &Path) -> Vec<HeaderMap> {
    let auth = roko_core::config::loader::load_config_unified(workdir)
        .map(|config| config.serve.auth)
        .unwrap_or_default();
    credentials(crate::auth::resolve_api_key(&auth, None), workdir)
}

impl WorkspaceServerClient {
    /// Create a new client for `endpoint`, resolving auth credentials from
    /// `auth_config`, with `workdir` used as a fallback for the launch token.
    ///
    /// Auth is resolved in this order:
    /// 1. [`crate::auth::resolve_api_key`] — tries `ROKO_API_KEY`, then
    ///    `serve.auth.api_key` (from `ROKO__SERVE__AUTH__API_KEY`), then stored
    ///    `roko login` credentials.
    /// 2. `.roko/runtime/serve.token` in `workdir` — the launch token written
    ///    by `roko serve` at startup (0600, same trust boundary as `hub.sock`).
    ///    Sent as `Authorization: Bearer <token>`.
    ///
    /// Missing auth is not an error at construction time; the server will
    /// reject individual requests with 401/403.
    #[must_use]
    pub fn new(
        endpoint: &ServeEndpoint,
        auth_config: &roko_core::config::ServeAuthConfig,
        workdir: &Path,
    ) -> Self {
        let resolved = crate::auth::resolve_api_key(auth_config, None);
        Self::new_with_resolved(endpoint, resolved, workdir)
    }

    /// Internal constructor that accepts a pre-resolved key so tests can
    /// exercise the launch-token fallback without touching the environment.
    pub(crate) fn new_with_resolved(
        endpoint: &ServeEndpoint,
        resolved: Option<crate::auth::ResolvedApiKey>,
        workdir: &Path,
    ) -> Self {
        let headers = credentials(resolved, workdir)
            .into_iter()
            .next()
            .unwrap_or_default();

        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_default();

        Self {
            client,
            base_url: endpoint.url.trim_end_matches('/').to_string(),
            headers,
        }
    }

    /// `POST /api/plans/execute` — start a plan run on the workspace server.
    ///
    /// # Parameters
    ///
    /// - `target`: workspace-relative directory or plan-ids list target.  Pass
    ///   `None` to run all plans under the workspace plans root.
    /// - `resume`: when `true`, the server resumes from the last checkpoint.
    /// - `max_parallel_plans`: concurrency ceiling; `None` uses the server's
    ///   `[conductor] max_parallel_plans` default.
    ///
    /// # Errors
    ///
    /// - [`ServeClientError::AlreadyActive`] when HTTP 409 is returned.
    /// - [`ServeClientError::Unauthorized`] when HTTP 401 or 403 is returned.
    pub async fn submit_plan_run(
        &self,
        target: Option<&str>,
        resume: bool,
        max_parallel_plans: Option<usize>,
    ) -> std::result::Result<SubmittedRun, ServeClientError> {
        let mut body = serde_json::json!({ "resume": resume });
        if let Some(t) = target {
            body["target"] = serde_json::Value::String(t.to_string());
        }
        if let Some(n) = max_parallel_plans {
            body["max_parallel_plans"] = serde_json::Value::Number(n.into());
        }

        let url = format!("{}/api/plans/execute", self.base_url);
        let resp = self
            .client
            .post(&url)
            .headers(self.headers.clone())
            .json(&body)
            .send()
            .await
            .map_err(|e| ServeClientError::Other(anyhow::anyhow!("HTTP request failed: {e}")))?;

        self.handle_auth_error(&resp)?;

        if resp.status().as_u16() == 409 {
            return Err(ServeClientError::AlreadyActive);
        }

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let body_text = resp.text().await.unwrap_or_default();
            return Err(ServeClientError::Other(anyhow::anyhow!(
                "POST /api/plans/execute returned {status}: {body_text}"
            )));
        }

        let json: Value = resp
            .json()
            .await
            .map_err(|e| ServeClientError::Other(anyhow::anyhow!("parse response JSON: {e}")))?;

        let id = json["id"]
            .as_str()
            .ok_or_else(|| ServeClientError::Other(anyhow::anyhow!("response missing 'id' field")))?
            .to_string();

        let order = json["order"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();

        let max_parallel_plans = json["max_parallel_plans"].as_u64().unwrap_or(1) as usize;

        Ok(SubmittedRun {
            id,
            order,
            max_parallel_plans,
        })
    }

    /// `POST /api/plans/{run_id}/cancel` — cancel an active plan run.
    ///
    /// # Errors
    ///
    /// Returns an error if the request fails or the server returns an error
    /// status other than 404 (which is treated as "already finished").
    pub async fn cancel_plan_run(&self, run_id: &str) -> std::result::Result<(), ServeClientError> {
        let url = format!("{}/api/plans/{run_id}/cancel", self.base_url);
        let resp = self
            .client
            .post(&url)
            .headers(self.headers.clone())
            .send()
            .await
            .map_err(|e| ServeClientError::Other(anyhow::anyhow!("HTTP request failed: {e}")))?;

        self.handle_auth_error(&resp)?;

        // 404 means the run already finished — treat as success.
        if resp.status().as_u16() == 404 {
            return Ok(());
        }

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let body_text = resp.text().await.unwrap_or_default();
            return Err(ServeClientError::Other(anyhow::anyhow!(
                "POST /api/plans/{run_id}/cancel returned {status}: {body_text}"
            )));
        }

        Ok(())
    }

    /// `POST /api/plans/{run_id}/pause` — pause an active plan run. The server
    /// holds it (decision 1206): no new task starts until resume, and running
    /// attempts finish.
    ///
    /// # Errors
    ///
    /// Returns an error if the request fails or the server returns an error
    /// status.
    pub async fn pause_plan_run(&self, run_id: &str) -> std::result::Result<(), ServeClientError> {
        self.post_run_action(run_id, "pause").await
    }

    /// `POST /api/plans/{run_id}/resume` — resume a held plan run.
    ///
    /// # Errors
    ///
    /// Returns an error if the request fails or the server returns an error
    /// status.
    pub async fn resume_plan_run(&self, run_id: &str) -> std::result::Result<(), ServeClientError> {
        self.post_run_action(run_id, "resume").await
    }

    /// `POST /api/plans/{run_id}/{action}`, failing on an error status.
    async fn post_run_action(
        &self,
        run_id: &str,
        action: &str,
    ) -> std::result::Result<(), ServeClientError> {
        let url = format!("{}/api/plans/{run_id}/{action}", self.base_url);
        let resp = self
            .client
            .post(&url)
            .headers(self.headers.clone())
            .send()
            .await
            .map_err(|e| ServeClientError::Other(anyhow::anyhow!("HTTP request failed: {e}")))?;

        self.handle_auth_error(&resp)?;

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let body_text = resp.text().await.unwrap_or_default();
            return Err(ServeClientError::Other(anyhow::anyhow!(
                "POST /api/plans/{run_id}/{action} returned {status}: {body_text}"
            )));
        }

        Ok(())
    }

    /// `GET /api/plans/{run_id}/status` — check whether a run has finished.
    ///
    /// Returns `true` when:
    /// - The server returns HTTP 404 (run not found — it has been cleaned up
    ///   after completion).
    /// - The status response body includes `"finished": true`.
    ///
    /// Returns `false` when the run is still in progress.
    ///
    /// # Errors
    ///
    /// Returns an error on network failures or unexpected server errors.
    pub async fn plan_run_finished(
        &self,
        run_id: &str,
    ) -> std::result::Result<bool, ServeClientError> {
        let url = format!("{}/api/plans/{run_id}/status", self.base_url);
        let resp = self
            .client
            .get(&url)
            .headers(self.headers.clone())
            .send()
            .await
            .map_err(|e| ServeClientError::Other(anyhow::anyhow!("HTTP request failed: {e}")))?;

        self.handle_auth_error(&resp)?;

        // 404 → run has been cleaned up, treat as finished.
        if resp.status().as_u16() == 404 {
            return Ok(true);
        }

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let body_text = resp.text().await.unwrap_or_default();
            return Err(ServeClientError::Other(anyhow::anyhow!(
                "GET /api/plans/{run_id}/status returned {status}: {body_text}"
            )));
        }

        let json: Value = resp
            .json()
            .await
            .map_err(|e| ServeClientError::Other(anyhow::anyhow!("parse status JSON: {e}")))?;

        // The server sets "finished" when handle.is_finished() is true.
        let finished = json["finished"].as_bool().unwrap_or(false);
        Ok(finished)
    }

    // -----------------------------------------------------------------------
    // Helpers
    // -----------------------------------------------------------------------

    /// Check a response for 401/403 and convert to [`ServeClientError::Unauthorized`].
    ///
    /// The response is consumed only on error; on success it is returned
    /// unchanged.
    fn handle_auth_error(&self, resp: &Response) -> std::result::Result<(), ServeClientError> {
        let status = resp.status().as_u16();
        if status == 401 || status == 403 {
            return Err(ServeClientError::Unauthorized {
                status,
                detail: format!("server returned HTTP {status}"),
            });
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Shared-lock helper
// ---------------------------------------------------------------------------

/// Acquire the shared (read-only) workspace lock, **unless** a live
/// `roko-serve` process already owns the workspace.
///
/// When a server is running, it is the exclusive writer and performs all
/// mutations atomically.  Read-only commands (dashboard, plan list/show/
/// validate/index --check, plan status) can safely attach without acquiring a
/// lock — the server guarantees consistency. Where the workspace has no lock
/// file the shared lock creates none and holds nothing (bug-1f4ca6).
///
/// # Return value
///
/// - `Ok(None)` — a live server owns the workspace; no lock is needed.
/// - `Ok(Some(guard))` — no server found; returns the shared lock as usual.
/// - `Err(…)` — no server found but the shared-lock acquisition failed (another
///   non-server exclusive writer holds the lock).
pub fn read_lock_unless_served(
    workdir: &Path,
) -> anyhow::Result<Option<crate::workspace_lock::WorkspaceLockGuard>> {
    if discover_workspace_server(workdir).is_some() {
        // Server owns the workspace — skip locking entirely.
        return Ok(None);
    }
    let guard = crate::workspace_lock::acquire_workspace_lock_shared(
        roko_fs::RokoLayout::for_project(&workdir).root(),
    )?;
    Ok(Some(guard))
}

// ---------------------------------------------------------------------------
// Server-mode plan runner
// ---------------------------------------------------------------------------

/// Run a plan via a live `roko-serve` workspace server.
///
/// Called from `PlanCmd::Run` when [`discover_workspace_server`] finds a
/// healthy server.  The caller must have already validated the plan set and
/// handled `--dry-run`.
///
/// # Refused flags
///
/// The following flags cannot be forwarded to the server; if any are set this
/// function returns an error naming them and identifying the server that owns
/// the workspace:
///
/// `--max-retries`, `--max-tasks`, `--budget-override`, `--no-budget`,
/// `--model`, `--dangerously-skip-permissions`, `--log-file`,
/// `--worktree-per-task` and `--no-worktree-per-task` (the server's
/// `[runner] worktree_per_task` decides), `--rich-topology`, and an explicit
/// `--resume-plan` path.
///
/// # Protocol
///
/// 1. Validate refused flags.
/// 2. Connect the hub mirror via
///    [`crate::state_hub_ipc::try_connect_hub_ipc`] — fail if unavailable,
///    naming the socket path.
/// 3. Submit with [`WorkspaceServerClient::submit_plan_run`] and print
///    `submitted to roko serve at <url> as run <id>`.
/// 4. Follow the run: TUI when stdout is a TTY and `--tui` is set;
///    otherwise print one line per notable event.
/// 5. On Ctrl-C / SIGTERM, call [`WorkspaceServerClient::cancel_plan_run`]
///    once, print a cancellation notice, and exit non-zero.
#[allow(clippy::too_many_arguments)]
pub async fn run_plan_via_server(
    wd: &Path,
    plans_dir: &Path,
    endpoint: &ServeEndpoint,
    // Run options
    fresh: bool,
    no_tui: bool,
    json: bool,
    max_parallel_plans: Option<usize>,
    // Flags that the server cannot honour — checked here and refused if set
    refused_max_retries: Option<u32>,
    refused_max_tasks: usize,
    refused_budget_override: Option<f64>,
    refused_no_budget: bool,
    refused_model: Option<String>,
    refused_dangerously_skip_permissions: bool,
    refused_log_file: Option<std::path::PathBuf>,
    refused_worktree_per_task: bool,
    refused_rich_topology: bool,
    refused_resume_plan_path: Option<std::path::PathBuf>,
) -> anyhow::Result<i32> {
    use std::io::IsTerminal as _;

    // ── 1. Refuse server-incompatible flags ───────────────────────────────
    let mut refused: Vec<&'static str> = Vec::new();
    if refused_max_retries.is_some() {
        refused.push("--max-retries");
    }
    if refused_max_tasks != 0 {
        refused.push("--max-tasks");
    }
    if refused_budget_override.is_some() {
        refused.push("--budget-override");
    }
    if refused_no_budget {
        refused.push("--no-budget");
    }
    if refused_model.is_some() {
        refused.push("--model");
    }
    if refused_dangerously_skip_permissions {
        refused.push("--dangerously-skip-permissions");
    }
    if refused_log_file.is_some() {
        refused.push("--log-file");
    }
    if refused_worktree_per_task {
        // The server's `[runner] worktree_per_task` decides (gap-4ec59f).
        refused.push("--[no-]worktree-per-task (the server's config decides)");
    }
    if refused_rich_topology {
        refused.push("--rich-topology");
    }
    if refused_resume_plan_path.is_some() {
        refused.push("--resume-plan");
    }

    if !refused.is_empty() {
        anyhow::bail!(
            "{} cannot be used when a server (PID {} at {}) owns this workspace; \
             submit the run without these flags or stop the server first",
            refused.join(", "),
            endpoint.pid,
            endpoint.url,
        );
    }

    // ── 2. Connect hub mirror ─────────────────────────────────────────────
    let socket_path = roko_fs::RokoLayout::for_project(&wd)
        .runtime_dir()
        .join("hub.sock");
    let mirror = match crate::state_hub_ipc::try_connect_hub_ipc(wd).await {
        Some(m) => m,
        None => {
            anyhow::bail!(
                "cannot connect to server hub IPC at {}; \
                 ensure roko serve is running and the socket exists",
                socket_path.display()
            );
        }
    };

    // ── Build HTTP client ─────────────────────────────────────────────────
    // For workspace-local server connections we skip globally-stored `roko login`
    // credentials: they may belong to a different (remote) server and would
    // silently shadow the workspace's own launch token.
    // Precedence: ROKO_API_KEY env var → .roko/runtime/serve.token (launch token).
    let resolved_for_local: Option<crate::auth::ResolvedApiKey> =
        std::env::var(crate::auth::ROKO_API_KEY_ENV)
            .ok()
            .filter(|k| !k.trim().is_empty())
            .map(|k| crate::auth::ResolvedApiKey {
                key: k.trim().to_string(),
                source: crate::auth::ApiKeySource::EnvVar,
                method: crate::auth::AuthMethod::ApiKey,
            });
    let serve_client = WorkspaceServerClient::new_with_resolved(endpoint, resolved_for_local, wd);

    // ── 3. Submit the plan run ────────────────────────────────────────────
    let target = plans_dir
        .strip_prefix(wd)
        .map(|rel| rel.to_string_lossy().into_owned())
        .ok();
    let resume = !fresh;

    let submitted = serve_client
        .submit_plan_run(target.as_deref(), resume, max_parallel_plans)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    // The run view names the server in its header instead (gap-2c87f0).
    if json || (!no_tui && std::io::stdout().is_terminal()) {
        println!(
            "submitted to roko serve at {} as run {}",
            endpoint.url, submitted.id
        );
    }

    let run_id = submitted.id.clone();
    let server_url = endpoint.url.clone();
    let order: Vec<String> = submitted.order.clone();
    let order_set: std::collections::HashSet<String> = order.iter().cloned().collect();

    // ── 4. Follow the run ─────────────────────────────────────────────────
    let final_outcome = if !no_tui && std::io::stdout().is_terminal() {
        follow_run_tui(wd, &mirror, &run_id, &order_set, &serve_client).await?
    } else if json {
        follow_run_text(true, &mirror, &run_id, &order_set, &serve_client).await?
    } else {
        follow_run_view(wd, plans_dir, &mirror, &run_id, &order_set, &serve_client).await?
    };

    // ── JSON summary ──────────────────────────────────────────────────────
    if json {
        println!(
            "{}",
            serde_json::json!({
                "run_id": run_id,
                "server_url": server_url,
                "order": order,
                "outcome": final_outcome,
            })
        );
    }

    Ok(if final_outcome == "succeeded" { 0 } else { 1 })
}

// ---------------------------------------------------------------------------
// Follow helpers
// ---------------------------------------------------------------------------

/// Follow a server-managed plan run on the TUI, exiting when the run ends or
/// when Ctrl-C / SIGTERM arrives (in which case the run is cancelled).
/// A client TUI's pause acknowledgement: the server holds the run.
const SERVER_PAUSED: &str = "paused: no new task starts until resume; running attempts finish";

/// A client TUI's resume acknowledgement.
const SERVER_RESUMED: &str = "resumed: tasks start again";

/// The command channel of a client TUI following `run_id` (gap-1555ac).
/// Pause, resume and cancel go to the server that owns the run. It has no
/// retry, repair, skip or approval endpoint for such a run, so those are
/// rejected, saying so.
fn server_command_bridge(
    client: WorkspaceServerClient,
    run_id: &str,
) -> (ExecutionCommandSender, CommandAckReceiver) {
    use crate::execution_control::{CommandAckStatus, ExecutionCommandKind};

    let run = run_id.to_string();
    crate::execution_control::spawn_command_bridge(run_id, move |command| {
        let (client, run) = (client.clone(), run.clone());
        async move {
            let (result, done) = match command.kind {
                ExecutionCommandKind::Pause => (client.pause_plan_run(&run).await, SERVER_PAUSED),
                ExecutionCommandKind::Resume => {
                    (client.resume_plan_run(&run).await, SERVER_RESUMED)
                }
                ExecutionCommandKind::Cancel => (client.cancel_plan_run(&run).await, "cancelled"),
                other => {
                    let reason = format!("{other} is not available for a server-owned run");
                    return (CommandAckStatus::Rejected, Some(reason));
                }
            };
            match result {
                Ok(()) => (CommandAckStatus::Completed, Some(done.to_string())),
                Err(error) => (CommandAckStatus::Failed, Some(error.to_string())),
            }
        }
    })
}

async fn follow_run_tui(
    wd: &Path,
    mirror: &crate::state_hub::SharedStateHub,
    run_id: &str,
    order_set: &std::collections::HashSet<String>,
    serve_client: &WorkspaceServerClient,
) -> anyhow::Result<String> {
    let (shutdown_tx, shutdown_rx) = std::sync::mpsc::channel::<()>();

    // Subscribe to events and track run completion in a background task.
    let outcome_cell = std::sync::Arc::new(std::sync::Mutex::new("unknown".to_string()));
    let outcome_cell_bg = outcome_cell.clone();
    let shutdown_tx_bg = shutdown_tx.clone();
    let mut sub = mirror.subscribe_events_from(0);
    let order_set_bg = order_set.clone();

    tokio::spawn(async move {
        let mut run_started = false;
        loop {
            match sub.live.recv().await {
                Ok(envelope) => match &envelope.payload {
                    roko_core::DashboardEvent::PlanSetLoaded { plans } => {
                        if plans.iter().any(|p| order_set_bg.contains(&p.plan_id)) {
                            run_started = true;
                        }
                    }
                    roko_core::DashboardEvent::PlanStarted { plan_id, .. } => {
                        if order_set_bg.contains(plan_id) {
                            run_started = true;
                        }
                    }
                    roko_core::DashboardEvent::RunCompleted { outcome, .. } => {
                        if run_started {
                            if let Ok(mut g) = outcome_cell_bg.lock() {
                                *g = outcome.clone();
                            }
                            let _ = shutdown_tx_bg.send(());
                            break;
                        }
                    }
                    _ => {}
                },
                Err(_) => break,
            }
        }
    });

    // Spawn the TUI on a blocking thread. Its pause and cancel keys reach the
    // server (gap-1555ac).
    let mirror_tui = mirror.clone();
    let wd_buf = wd.to_path_buf();
    let (commands, acks) = server_command_bridge(serve_client.clone(), run_id);
    let tui_handle = std::thread::Builder::new()
        .name("roko-serve-client-tui".to_string())
        .spawn(move || {
            crate::tui::App::new_connected_with_page(&wd_buf, None, &mirror_tui)
                .with_execution_command_sender(commands, acks)
                .with_exit_on_plan_completion()
                .with_host_termination_signals()
                .with_shutdown_receiver(shutdown_rx)
                .run()
        })
        .map_err(|e| anyhow::anyhow!("spawn serve-client TUI thread: {e}"))?;

    // Wait for TUI exit or Ctrl-C.
    let run_id_owned = run_id.to_string();
    let cancelled = tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            let _ = shutdown_tx.send(());
            let _ = serve_client.cancel_plan_run(&run_id_owned).await;
            eprintln!("run {run_id_owned} cancelled");
            true
        }
        _ = tokio::task::spawn_blocking(move || tui_handle.join()) => {
            false
        }
    };
    if cancelled {
        return Ok("cancelled".to_string());
    }

    let outcome = outcome_cell
        .lock()
        .map_or_else(|_| "unknown".to_string(), |g| g.clone());
    Ok(outcome)
}

/// Follow a server-managed plan run in text mode (no TUI), printing one line
/// per notable event and exiting when the run completes or is cancelled.
/// Follow a server-managed run with the run view (gap-2c87f0): a header and
/// a line per task on a terminal, or a line per event in a pipe, then the
/// run's summary on stdout, as a local run ends.
async fn follow_run_view(
    wd: &Path,
    plans_dir: &Path,
    mirror: &crate::state_hub::SharedStateHub,
    run_id: &str,
    order_set: &std::collections::HashSet<String>,
    serve_client: &WorkspaceServerClient,
) -> anyhow::Result<String> {
    use crate::graph_execution::run_view::{Outcome, RunHeader, RunModel, RunView, Summary};
    use std::io::Write as _;

    let style = crate::term_style::Style::stderr();
    let plans: Vec<_> = crate::runner::plan_loader::load_plans(plans_dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|plan| order_set.contains(&plan.id))
        .collect();
    let mut header = RunHeader::for_plans(&plans, plans_dir, wd, 0, None, style);
    header.note = Some("on roko serve".to_string());
    let started = std::time::Instant::now();
    let view = RunView::start_replaying(mirror, header, style);
    let outcome = follow_run_text(true, mirror, run_id, order_set, serve_client).await?;
    let model = view.finish().await;

    let shown = plans_dir
        .strip_prefix(wd)
        .unwrap_or(plans_dir)
        .display()
        .to_string();
    let failed_plan = model.as_ref().and_then(|model| {
        model
            .tasks
            .iter()
            .find(|task| task.state == crate::graph_execution::run_view::TaskState::Failed)
            .map(|task| task.plan_id.clone())
    });
    let (run_outcome, next) = match outcome.as_str() {
        "succeeded" => (Outcome::Done, Some(format!("roko plan status {shown}"))),
        "unverified" => (
            Outcome::NotChecked,
            Some(format!("roko plan status {shown}")),
        ),
        "cancelled" | "interrupted" => (
            Outcome::Stopped("it was stopped".to_string()),
            Some(format!("roko run {shown} --resume-plan")),
        ),
        _ => (
            Outcome::Failed,
            Some(format!(
                "roko diagnose {}",
                failed_plan
                    .unwrap_or_else(|| plans.first().map_or(shown.clone(), |plan| plan.id.clone()))
            )),
        ),
    };
    let reason = match &run_outcome {
        Outcome::Done => None,
        Outcome::Stopped(cause) => Some(format!("{cause}; what passed is kept")),
        Outcome::NotChecked => Some("some of the work had no check run on it".to_string()),
        Outcome::Failed => model.as_ref().and_then(RunModel::first_failure),
    };
    let summary = Summary {
        outcome: run_outcome,
        reason,
        tasks: model.as_ref().map_or((0, 0), RunModel::progress),
        checks: model.as_ref().map_or((0, 0), RunModel::checks),
        elapsed: started.elapsed(),
        spent_usd: model.as_ref().map_or(0.0, RunModel::spent),
        cap_usd: None,
        delivered: None,
        notes: Vec::new(),
        next,
    };
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out);
    for line in crate::graph_execution::run_view::summary_lines(
        &summary,
        crate::term_style::Style::stdout(),
    ) {
        let _ = writeln!(out, "{line}");
    }
    Ok(outcome)
}

/// Follow a server-managed run in plain lines, one per notable event;
/// `quiet` prints none (the run view or `--json` speaks instead).
async fn follow_run_text(
    quiet: bool,
    mirror: &crate::state_hub::SharedStateHub,
    run_id: &str,
    order_set: &std::collections::HashSet<String>,
    serve_client: &WorkspaceServerClient,
) -> anyhow::Result<String> {
    let mut sub = mirror.subscribe_events_from(0);
    let mut run_started = false;
    let mut final_outcome = "unknown".to_string();
    let run_id_owned = run_id.to_string();

    // Shared flag for whether we resolved the outcome via polling.
    let poll_interval = tokio::time::Duration::from_secs(2);

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                let _ = serve_client.cancel_plan_run(&run_id_owned).await;
                eprintln!("run {run_id_owned} cancelled");
                return Ok("cancelled".to_string());
            }

            msg = sub.live.recv() => {
                match msg {
                    Ok(envelope) => {
                        let print_line = !quiet;
                        match &envelope.payload {
                            roko_core::DashboardEvent::PlanSetLoaded { plans } => {
                                if plans.iter().any(|p| order_set.contains(&p.plan_id)) {
                                    run_started = true;
                                    if print_line {
                                        println!("plan set loaded ({} plans)", plans.len());
                                    }
                                }
                            }
                            roko_core::DashboardEvent::PlanStarted { plan_id, .. } => {
                                if order_set.contains(plan_id) {
                                    run_started = true;
                                }
                                if print_line {
                                    println!("plan started: {plan_id}");
                                }
                            }
                            roko_core::DashboardEvent::TaskStarted {
                                plan_id,
                                task_id,
                                title,
                                ..
                            } => {
                                if print_line {
                                    println!("task started: {plan_id}/{task_id} {title}");
                                }
                            }
                            roko_core::DashboardEvent::TaskCompleted {
                                plan_id,
                                task_id,
                                outcome,
                            } => {
                                if print_line {
                                    println!(
                                        "task completed: {plan_id}/{task_id} [{outcome}]"
                                    );
                                }
                            }
                            roko_core::DashboardEvent::PlanCompleted {
                                plan_id,
                                success,
                                outcome,
                            } => {
                                if print_line {
                                    // A plan a stop cut off says so (bug-8f1297).
                                    let ended = match outcome.as_deref() {
                                        Some(stop @ ("cancelled" | "interrupted")) => stop,
                                        _ if *success => "ok",
                                        _ => "failed",
                                    };
                                    println!("plan completed: {plan_id} [{ended}]");
                                }
                            }
                            roko_core::DashboardEvent::RunCompleted { outcome, .. } => {
                                if run_started {
                                    final_outcome = outcome.clone();
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        // Missed some events due to slow consumer; continue.
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        // Hub closed — server process ended; fall back to polling.
                        break;
                    }
                }
            }

            // Fallback: poll the server every 2 s in case events were missed.
            _ = tokio::time::sleep(poll_interval) => {
                let run_id_poll = run_id_owned.clone();
                match serve_client.plan_run_finished(&run_id_poll).await {
                    Ok(true) => {
                        // Finished but we didn't see RunCompleted — best-effort outcome.
                        if final_outcome == "unknown" {
                            final_outcome = "succeeded".to_string();
                        }
                        break;
                    }
                    Ok(false) => { /* still running */ }
                    Err(e) => {
                        tracing::debug!(error = %e, "polling plan_run_finished failed");
                    }
                }
            }
        }
    }

    Ok(final_outcome)
}

// ---------------------------------------------------------------------------
// Test helpers
// ---------------------------------------------------------------------------

#[cfg(test)]
impl WorkspaceServerClient {
    /// Expose the resolved request headers for unit-test assertions.
    pub(crate) fn headers_for_test(&self) -> &HeaderMap {
        &self.headers
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::fs;

    use reqwest::header::AUTHORIZATION;

    use super::*;

    fn make_endpoint(pid: u32, url: &str) -> ServeEndpoint {
        ServeEndpoint {
            pid,
            url: url.to_string(),
            workdir: std::path::PathBuf::new(),
            started_at: "2026-09-28T00:00:00Z".to_string(),
            ..Default::default()
        }
    }

    fn write_serve_json(workdir: &Path, endpoint: &ServeEndpoint) {
        roko_serve::endpoint::write_endpoint(workdir, endpoint).unwrap();
    }

    fn write_lock_pid(workdir: &Path, pid: u32) {
        let runtime_dir = workdir.join(".roko").join("runtime");
        fs::create_dir_all(&runtime_dir).unwrap();
        fs::write(runtime_dir.join("roko.lock"), format!("{pid}\n")).unwrap();
    }

    // ---- discover_workspace_server ----------------------------------------

    /// No serve.json → None.
    #[test]
    fn missing_endpoint_file_gives_none() {
        let dir = tempfile::tempdir().unwrap();
        assert!(discover_workspace_server(dir.path()).is_none());
    }

    /// serve.json present but lock file absent → None (PID check fails).
    #[test]
    fn missing_lock_file_gives_none() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = make_endpoint(12345, "http://127.0.0.1:19999");
        write_serve_json(dir.path(), &endpoint);
        // No lock file written.
        assert!(discover_workspace_server(dir.path()).is_none());
    }

    /// serve.json PID does not match lock file PID → None.
    #[test]
    fn pid_mismatch_gives_none() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = make_endpoint(12345, "http://127.0.0.1:19999");
        write_serve_json(dir.path(), &endpoint);
        // Write a different PID into the lock.
        write_lock_pid(dir.path(), 99999);
        assert!(discover_workspace_server(dir.path()).is_none());
    }

    /// gap-fb1594: the serve that holds the workspace and answers `/health`
    /// with its own instance id is discovered; one whose `/health` names
    /// another instance (another project's serve on that port) is not.
    #[test]
    fn discovery_needs_the_serve_to_answer_as_itself() {
        let dir = tempfile::tempdir().unwrap();
        let _lock =
            crate::workspace_lock::acquire_workspace_lock(&dir.path().join(".roko")).unwrap();
        let health = crate::serve_lifecycle::test_support::FakeHealth::answering("instance-a");
        let mut endpoint = make_endpoint(std::process::id(), &health.url());
        endpoint.instance_id = "instance-a".to_string();
        write_serve_json(dir.path(), &endpoint);
        assert_eq!(
            discover_workspace_server(dir.path()),
            Some(endpoint.clone())
        );

        endpoint.instance_id = "instance-b".to_string();
        write_serve_json(dir.path(), &endpoint);
        assert!(discover_workspace_server(dir.path()).is_none());
    }

    /// PIDs match but server is not listening (unreachable URL) → None.
    #[test]
    fn unreachable_url_gives_none() {
        let dir = tempfile::tempdir().unwrap();
        // Use an unroutable address so the health probe fails immediately.
        let endpoint = make_endpoint(12345, "http://192.0.2.1:19999");
        write_serve_json(dir.path(), &endpoint);
        write_lock_pid(dir.path(), 12345);
        assert!(discover_workspace_server(dir.path()).is_none());
    }

    // ---- WorkspaceServerClient helpers ------------------------------------

    /// Confirms that `SubmittedRun` carries the id and order fields from
    /// JSON deserialization (compile-time struct shape test).
    #[test]
    fn submitted_run_fields_exist() {
        let run = SubmittedRun {
            id: "abc".to_string(),
            order: vec!["a".to_string(), "b".to_string()],
            max_parallel_plans: 2,
        };
        assert_eq!(run.id, "abc");
        assert_eq!(run.order, ["a", "b"]);
        assert_eq!(run.max_parallel_plans, 2);
    }

    /// `ServeClientError::AlreadyActive` formats a useful message.
    #[test]
    fn already_active_error_message_is_helpful() {
        let err = ServeClientError::AlreadyActive;
        let msg = err.to_string();
        assert!(msg.contains("already active"), "unhelpful message: {msg}");
    }

    /// `ServeClientError::Unauthorized` includes the status and a hint.
    #[test]
    fn unauthorized_error_includes_hint() {
        let err = ServeClientError::Unauthorized {
            status: 401,
            detail: "missing key".to_string(),
        };
        let msg = err.to_string();
        assert!(
            msg.contains("ROKO_API_KEY") || msg.contains("roko login"),
            "unhelpful: {msg}"
        );
    }

    // ---- read_launch_token ---------------------------------------------------

    /// Absent token file → None.
    #[test]
    fn missing_token_file_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_launch_token(dir.path()).is_none());
    }

    /// Empty token file → None.
    #[test]
    fn empty_token_file_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path().join(".roko").join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        fs::write(runtime.join("serve.token"), "   \n").unwrap();
        assert!(read_launch_token(dir.path()).is_none());
    }

    /// Token file with content → trimmed string.
    #[test]
    fn present_token_file_returns_trimmed_token() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path().join(".roko").join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        fs::write(runtime.join("serve.token"), "abc123\n").unwrap();
        assert_eq!(read_launch_token(dir.path()).unwrap(), "abc123");
    }

    // ---- WorkspaceServerClient auth fallback --------------------------------

    /// With a token file present and `resolve_api_key` returning `None`
    /// (simulated by passing `None` directly), the client sends
    /// `Authorization: Bearer <token>`.
    #[test]
    fn launch_token_used_as_bearer_when_no_key_resolvable() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path().join(".roko").join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        fs::write(runtime.join("serve.token"), "launch-tok-xyz").unwrap();

        let endpoint = make_endpoint(42, "http://127.0.0.1:19999");
        // Pass None directly to bypass resolve_api_key entirely — this is the
        // "no key resolvable" scenario the task requires.
        let client = WorkspaceServerClient::new_with_resolved(&endpoint, None, dir.path());
        let headers = client.headers_for_test();

        let auth_value = headers
            .get(AUTHORIZATION)
            .expect("Authorization header should be set when serve.token exists");
        assert_eq!(
            auth_value.to_str().unwrap(),
            "Bearer launch-tok-xyz",
            "expected Bearer header from serve.token"
        );
        assert!(
            !headers.contains_key("X-Api-Key"),
            "X-Api-Key should not be set when using launch token"
        );
    }

    /// When a resolved key is supplied, the launch token is NOT used.
    #[test]
    fn resolved_key_takes_precedence_over_launch_token() {
        use crate::auth::{ApiKeySource, AuthMethod, ResolvedApiKey};

        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path().join(".roko").join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        fs::write(runtime.join("serve.token"), "launch-tok-xyz").unwrap();

        let endpoint = make_endpoint(42, "http://127.0.0.1:19999");
        let resolved = Some(ResolvedApiKey {
            key: "configured-key".to_string(),
            source: ApiKeySource::Config,
            method: AuthMethod::ApiKey,
        });
        let client = WorkspaceServerClient::new_with_resolved(&endpoint, resolved, dir.path());
        let headers = client.headers_for_test();

        // Configured key wins → X-Api-Key header is set.
        let api_key = headers
            .get("X-Api-Key")
            .expect("X-Api-Key should be set when a resolved key is supplied");
        assert_eq!(api_key.to_str().unwrap(), "configured-key");
        assert!(
            !headers.contains_key(AUTHORIZATION),
            "Authorization (Bearer) should not be set when X-Api-Key is used"
        );
    }

    // -- agent chat over HTTP ----------------------------------------------

    #[test]
    fn run_status_defaults_deserialize() {
        let status: RunStatus = serde_json::from_value(serde_json::json!({ "finished": true }))
            .expect("decode run status");
        assert!(status.finished);
        assert!(status.status.is_empty());
        assert!(status.output_text.is_none());
        assert!(status.error.is_none());
    }

    #[test]
    fn message_answers_decode_a_background_run_and_a_direct_reply() {
        let run: MessageAnswer = serde_json::from_value(serde_json::json!({ "run_id": "run-123" }))
            .expect("decode run answer");
        assert_eq!(run.run_id.as_deref(), Some("run-123"));
        assert!(run.response.is_none());

        let direct: MessageAnswer = serde_json::from_value(serde_json::json!({
            "response": "done",
            "reasoning": "looked at the diff"
        }))
        .expect("decode direct answer");
        assert!(direct.run_id.is_none());
        assert_eq!(direct.response.as_deref(), Some("done"));
        assert_eq!(direct.reasoning.as_deref(), Some("looked at the diff"));
    }

    #[test]
    fn health_urls_strip_a_trailing_slash() {
        assert_eq!(
            serve_health_url("http://localhost:6677/"),
            "http://localhost:6677/api/health"
        );
        assert_eq!(
            serve_health_url("http://localhost:6677"),
            "http://localhost:6677/api/health"
        );
        assert_eq!(
            sidecar_health_url("http://127.0.0.1:8081/"),
            "http://127.0.0.1:8081/health"
        );
    }

    #[test]
    fn sidecar_lookup_reads_the_registry_and_adds_the_scheme() {
        let dir = tempfile::tempdir().unwrap();
        let path = crate::agents_registry::registry_path(dir.path());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"[{"name":"bare","pid":1,"bind":"127.0.0.1:8081","domain":"general","started_at":"2026-01-01T00:00:00Z"}]"#,
        )
        .unwrap();
        assert_eq!(
            registered_sidecar("bare", dir.path()).as_deref(),
            Some("http://127.0.0.1:8081")
        );
        assert_eq!(registered_sidecar("other", dir.path()), None);
    }

    #[test]
    fn extract_clean_text_reads_plain_text_json_and_stream_json() {
        assert_eq!(extract_clean_text("hello world"), "hello world");
        assert_eq!(
            extract_clean_text(r#"{"result": "The answer is 42"}"#),
            "The answer is 42"
        );
        assert_eq!(extract_clean_text(r#"{"content": "Hi there"}"#), "Hi there");
        assert_eq!(
            extract_clean_text(
                r#"[{"type":"text","text":"Hello"},{"type":"text","text":" world"}]"#
            ),
            "Hello world"
        );
        assert_eq!(
            extract_clean_text("{\"result\": \"part1\"}\n{\"result\": \"part2\"}"),
            "part1part2"
        );
        // The Claude CLI's `--output-format stream-json`.
        let stream = r#"{"type":"system","subtype":"init","cwd":"/tmp","session_id":"abc"}
{"type":"assistant","message":{"model":"claude-sonnet-4-6","content":[{"type":"text","text":"Hello! How can I help?"}]}}
{"input_tokens":10,"cache_creation_input_tokens":0}
{"type":"result","subtype":"success","is_error":false,"result":"Hello! How can I help?","duration_ms":2000}"#;
        assert_eq!(
            extract_clean_text(stream),
            "Hello! How can I help?Hello! How can I help?"
        );
        let result_only = r#"{"type":"system","subtype":"init","cwd":"/tmp"}
{"type":"result","subtype":"success","result":"Hi there."}"#;
        assert_eq!(extract_clean_text(result_only), "Hi there.");
        // JSON in no known shape comes back as it is.
        assert_eq!(extract_clean_text(r#"{"foo": "bar"}"#), r#"{"foo": "bar"}"#);
    }

    /// A stand-in for roko serve: its message route answers with `message`,
    /// and its run status route with `status` and `run`.
    async fn serve_stand_in(message: Value, status: axum::http::StatusCode, run: Value) -> String {
        use axum::Json;
        use axum::routing::{get, post};

        let app = axum::Router::new()
            .route(
                "/api/agents/{id}/message",
                post(move || {
                    let message = message.clone();
                    async move { Json(message) }
                }),
            )
            .route(
                "/api/run/{id}/status",
                get(move || {
                    let run = run.clone();
                    async move { (status, Json(run)) }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn chat_through(url: &str) -> HttpChatBackend {
        HttpChatBackend::new(
            Client::new(),
            "agent-1",
            ChatEndpoint::Serve(url.to_string()),
            true,
        )
    }

    /// MISC-04: a run serve answers 404 for, as a restarted serve does,
    /// ends the turn with that error instead of being polled every 500 ms
    /// forever.
    #[tokio::test]
    async fn a_run_serve_forgot_fails_the_turn_instead_of_polling_forever() {
        let url = serve_stand_in(
            serde_json::json!({ "run_id": "run-1" }),
            axum::http::StatusCode::NOT_FOUND,
            serde_json::json!({ "error": "run not found" }),
        )
        .await;
        let outcome =
            tokio::time::timeout(Duration::from_secs(10), chat_through(&url).send("hi")).await;
        let error = match outcome {
            Ok(Err(error)) => error,
            Ok(Ok(_)) => panic!("a 404 status poll is no reply"),
            Err(_) => panic!("still polling after 10 s a run serve answers 404 for"),
        };
        assert!(format!("{error:#}").contains("404"), "{error:#}");
    }

    /// MISC-04: a reply that reports no usage has no token counts, rather
    /// than counts guessed from its length, and no model.
    #[tokio::test]
    async fn a_reply_without_usage_has_no_token_counts() {
        let url = serve_stand_in(
            serde_json::json!({ "run_id": "run-1" }),
            axum::http::StatusCode::OK,
            serde_json::json!({ "finished": true, "status": "completed", "output_text": "hi there" }),
        )
        .await;
        let reply = chat_through(&url).send("hello").await.expect("reply");
        assert_eq!(reply.text, "hi there");
        assert_eq!(reply.model, None);
        assert_eq!((reply.input_tokens, reply.output_tokens), (None, None));

        let direct = serve_stand_in(
            serde_json::json!({ "response": "{\"result\": \"done\"}", "input_tokens": 12 }),
            axum::http::StatusCode::OK,
            Value::Null,
        )
        .await;
        let reply = chat_through(&direct).send("hello").await.expect("reply");
        assert_eq!(reply.text, "done");
        assert_eq!((reply.input_tokens, reply.output_tokens), (Some(12), None));
    }

    /// A run that failed is the turn's error, with what serve said of it.
    #[tokio::test]
    async fn a_failed_run_is_the_turns_error() {
        let url = serve_stand_in(
            serde_json::json!({ "run_id": "run-1" }),
            axum::http::StatusCode::OK,
            serde_json::json!({ "finished": true, "status": "failed", "error": "provider down" }),
        )
        .await;
        let error = chat_through(&url).send("hello").await.unwrap_err();
        assert_eq!(format!("{error:#}"), "agent error: provider down");
    }
}
