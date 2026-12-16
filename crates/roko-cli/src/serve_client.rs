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
//! # Background chat runs
//!
//! [`wait_for_run`] is how both chat front ends that talk to serve (`roko
//! agent chat`'s line mode and its inline UI) wait for a message serve
//! answered with a run id instead of a reply.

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
/// lock — the server guarantees consistency.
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
                            } => {
                                if print_line {
                                    println!(
                                        "plan completed: {plan_id} [{}]",
                                        if *success { "ok" } else { "failed" }
                                    );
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
}
