//! Request handlers for the worker HTTP server.
//!
//! `GET /health` is open; `POST /task` and `GET /status` sit behind
//! `require_task_token`. A task is refused with 400 before it runs anything
//! when it names a param the worker's own environment sets
//! ([`cloud::WORKER_OWNED_PARAMS`]), or, for `code-implementer`, when its
//! repository or plan is not a plain name ([`CloudExecution::from_params`]).
//! The log names a task's params, never their values, which carry the job's
//! GitHub token.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tracing::{error, info};

use crate::config::Config;
use crate::serve::deploy::bearer_is_worker_token;
use crate::serve::templates::TemplateRegistry;
use crate::worker::cloud::{self, CloudExecution, run_code_implementer_cloud};

use super::WorkerState;

/// Convert elapsed milliseconds to u64, saturating at `u64::MAX`.
fn elapsed_ms(start: std::time::Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Result of a task execution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskResult {
    /// Whether the agent and all gates passed.
    pub success: bool,
    /// Episode ID from the run report, if available.
    pub episode_id: Option<String>,
    /// Per-gate verdicts: (gate name, passed).
    pub gate_verdicts: Vec<(String, bool)>,
    /// Error message, if the run failed outright.
    pub error: Option<String>,
    /// Wall-clock duration in milliseconds.
    pub duration_ms: u64,
}

/// Payload for `POST /task`.
#[derive(Deserialize)]
struct TaskRequest {
    /// Parameter values to interpolate into the template prompt.
    #[serde(default)]
    params: HashMap<String, String>,
}

/// Build the axum router for the worker server.
pub fn build_router(state: Arc<WorkerState>) -> Router {
    Router::new()
        .route("/task", post(run_task))
        .route("/status", get(status))
        .route_layer(axum::middleware::from_fn_with_state(
            Arc::clone(&state),
            require_task_token,
        ))
        .route("/health", get(health))
        .with_state(state)
}

/// Admit a request only with the worker's task token as its bearer token,
/// compared in constant time; every request when the worker has none, which
/// it may have only on loopback ([`super::run_worker`]).
async fn require_task_token(
    State(state): State<Arc<WorkerState>>,
    request: Request,
    next: Next,
) -> Response {
    let Some(expected) = state.task_token.as_deref() else {
        return next.run(request).await;
    };
    let authorization = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    if bearer_is_worker_token(authorization, expected) {
        return next.run(request).await;
    }
    (
        StatusCode::UNAUTHORIZED,
        [(WWW_AUTHENTICATE, "Bearer")],
        Json(json!({
            "error": "this worker needs its task token (ROKO_WORKER_TOKEN) as \
                      Authorization: Bearer <token>",
        })),
    )
        .into_response()
}

/// `400 {"error": message}`: a task refused before it runs. `message` names
/// params, never their values.
fn refused(message: impl std::fmt::Display) -> Response {
    let message = message.to_string();
    info!(reason = %message, "refused task");
    (StatusCode::BAD_REQUEST, Json(json!({ "error": message }))).into_response()
}

/// `GET /health` — liveness check.
async fn health(State(state): State<Arc<WorkerState>>) -> impl IntoResponse {
    let uptime = state.started_at.elapsed().as_secs();
    Json(json!({
        "status": "ok",
        "template": state.template.name,
        "uptime_secs": uptime,
    }))
}

/// `GET /status` — worker status including last task result.
async fn status(State(state): State<Arc<WorkerState>>) -> impl IntoResponse {
    let last_task = state.last_task.read().await.clone();
    Json(json!({
        "template": state.template.name,
        "model": state.template.model,
        "last_task": last_task,
        "uptime_secs": state.started_at.elapsed().as_secs(),
    }))
}

/// `POST /task` — execute the template with the given parameters.
async fn run_task(
    State(state): State<Arc<WorkerState>>,
    Json(req): Json<TaskRequest>,
) -> axum::response::Response {
    let mut param_names: Vec<&str> = req.params.keys().map(String::as_str).collect();
    param_names.sort_unstable();
    info!(template = %state.template.name, params = ?param_names, "executing task");

    if let Some((name, owner)) = cloud::worker_owned_param(&req.params) {
        return refused(format!(
            "param {name} is not accepted: a task names no command or path ({owner})"
        ));
    }

    let start = std::time::Instant::now();

    let result = if state.template.name == "code-implementer" {
        // Checked here, before anything touches the disk or the network.
        let execution = match CloudExecution::from_params(&req.params, &state.cloud) {
            Ok(execution) => execution,
            Err(error) => return refused(format!("{error:#}")),
        };
        let workspace_root = state.cloud.workspace_dir.clone();
        match tokio::task::spawn_blocking(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| anyhow::anyhow!("build runtime: {e}"))?;
            runtime.block_on(run_code_implementer_cloud(execution, &workspace_root))
        })
        .await
        {
            Ok(Ok(result)) => TaskResult {
                success: result.success,
                episode_id: result.episode_id,
                gate_verdicts: result.gate_verdicts,
                error: result.error,
                duration_ms: elapsed_ms(start),
            },
            Ok(Err(e)) => TaskResult {
                success: false,
                episode_id: None,
                gate_verdicts: Vec::new(),
                error: Some(format!("{e:#}")),
                duration_ms: elapsed_ms(start),
            },
            Err(e) => TaskResult {
                success: false,
                episode_id: None,
                gate_verdicts: Vec::new(),
                error: Some(format!("cloud task join failed: {e}")),
                duration_ms: elapsed_ms(start),
            },
        }
    } else {
        // Interpolate params into template prompt
        let prompt = TemplateRegistry::render_prompt(&state.template, &req.params);

        // Create temp workdir
        let work_id = uuid::Uuid::new_v4();
        let workdir = std::env::temp_dir().join(format!("roko-worker-{work_id}"));
        if let Err(e) = std::fs::create_dir_all(&workdir) {
            let result = TaskResult {
                success: false,
                episode_id: None,
                gate_verdicts: Vec::new(),
                error: Some(format!("failed to create workdir: {e}")),
                duration_ms: elapsed_ms(start),
            };
            *state.last_task.write().await = Some(result.clone());
            return (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::to_value(result).unwrap_or_default()),
            )
                .into_response();
        }

        // Build a Config from the template's agent settings
        let mut config = Config::default();
        config.agent.command = state
            .template
            .provider
            .clone()
            .unwrap_or_else(|| "claude".to_string());
        config.agent.model = Some(state.template.model.clone());
        config.prompt.role = state.template.role.clone();

        // Run the universal loop
        let result = match crate::run::run_once(&workdir, &config, &prompt, None).await {
            Ok(report) => TaskResult {
                success: report.overall_success(),
                episode_id: Some(report.episode_id),
                gate_verdicts: report.gate_verdicts,
                error: None,
                duration_ms: elapsed_ms(start),
            },
            Err(e) => TaskResult {
                success: false,
                episode_id: None,
                gate_verdicts: Vec::new(),
                error: Some(format!("{e:#}")),
                duration_ms: elapsed_ms(start),
            },
        };

        let _ = std::fs::remove_dir_all(&workdir);
        result
    };

    *state.last_task.write().await = Some(result.clone());

    // Callback to control plane if configured.
    // The X-Roko-Worker-Token header is included when a callback token is set so
    // the control plane can validate the request before accepting it.
    if let (Some(url), Some(dep_id)) = (&state.control_plane_url, &state.deployment_id) {
        let callback_url = format!("{url}/api/deployments/{dep_id}/callback");
        let client = reqwest::Client::new();
        let mut request = client.post(&callback_url).json(&result);
        if let Some(token) = &state.callback_token {
            request = request.header("X-Roko-Worker-Token", token);
        }
        if let Err(e) = request.send().await {
            error!(%callback_url, error = %e, "callback to control plane failed");
        }
    }

    let status_code = if result.success {
        axum::http::StatusCode::OK
    } else {
        axum::http::StatusCode::UNPROCESSABLE_ENTITY
    };

    (
        status_code,
        Json(serde_json::to_value(result).unwrap_or_default()),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use axum::body::{Body, to_bytes};
    use axum::http::header::AUTHORIZATION;
    use axum::http::{Request, StatusCode};
    use serde_json::Value;
    use tower::ServiceExt;
    use tracing::instrument::WithSubscriber;

    use super::*;
    use crate::serve::templates::{AgentTemplate, TemplateOutputFormat};
    use crate::worker::cloud::CloudSettings;

    const TOKEN: &str = "rkwt_sr201-worker-test-token";

    /// A `code-implementer` worker that clones under `workspace`, with
    /// `token` as its task token.
    fn worker(token: Option<&str>, workspace: &Path) -> Arc<WorkerState> {
        Arc::new(WorkerState {
            template: AgentTemplate {
                name: "code-implementer".to_string(),
                description: "the cloud worker's template".to_string(),
                model: "claude-sonnet-4-6".to_string(),
                role: "implementer".to_string(),
                system_prompt: "Task: {{task_description}}".to_string(),
                max_turns: 3,
                output_format: TemplateOutputFormat::Markdown,
                mcp_servers: Vec::new(),
                allowed_tools: Vec::new(),
                denied_tools: Vec::new(),
                provider: None,
            },
            control_plane_url: None,
            deployment_id: None,
            callback_token: None,
            task_token: token.map(str::to_string),
            cloud: CloudSettings {
                workspace_dir: workspace.to_path_buf(),
                github_mcp_command: "roko-mcp-github".to_string(),
                github_mcp_args: Vec::new(),
                github_token: None,
            },
            started_at: std::time::Instant::now(),
            last_task: tokio::sync::RwLock::new(None),
        })
    }

    /// A task the worker would accept, but for the repository it names, which
    /// does not exist: no test here lets one reach the clone.
    fn valid_params() -> Value {
        json!({
            "github_owner": "acme",
            "github_repo": "widget",
            "github_token": "ghs_job-token",
            "plan_slug": "ship-it",
        })
    }

    fn task(params: Value, bearer: Option<&str>) -> Request<Body> {
        let mut request = Request::builder()
            .method("POST")
            .uri("/task")
            .header("content-type", "application/json");
        if let Some(token) = bearer {
            request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        request
            .body(Body::from(json!({ "params": params }).to_string()))
            .expect("task request")
    }

    fn get(uri: &str, bearer: Option<&str>) -> Request<Body> {
        let mut request = Request::builder().uri(uri);
        if let Some(token) = bearer {
            request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        request.body(Body::empty()).expect("get request")
    }

    async fn answer(state: Arc<WorkerState>, request: Request<Body>) -> (StatusCode, Value) {
        let response = build_router(state)
            .oneshot(request)
            .await
            .expect("the router answers");
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    fn entries(dir: &Path) -> usize {
        std::fs::read_dir(dir).expect("read dir").count()
    }

    /// SR2-01: `POST /task` and `GET /status` answer 401 without the
    /// worker's task token as the bearer token; `/health` stays open for the
    /// platform's health check.
    #[tokio::test]
    async fn task_and_status_need_the_task_token() {
        let workspace = tempfile::tempdir().expect("tempdir");
        let state = worker(Some(TOKEN), workspace.path());
        // A task the worker refuses before it runs anything, once admitted.
        let refusable = || json!({ "workspace_dir": "/" });

        for bearer in [None, Some(""), Some("rkwt_another-worker-s-token")] {
            let (status, body) = answer(Arc::clone(&state), task(refusable(), bearer)).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{bearer:?}: {body}");
            let (status, _) = answer(Arc::clone(&state), get("/status", bearer)).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{bearer:?}");
        }
        let (status, body) = answer(Arc::clone(&state), task(refusable(), Some(TOKEN))).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "admitted, then refused: {body}"
        );
        let (status, _) = answer(Arc::clone(&state), get("/status", Some(TOKEN))).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = answer(Arc::clone(&state), get("/health", None)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(state.last_task.read().await.is_none(), "nothing ran");
    }

    /// A worker on loopback with no task token takes any local caller.
    #[tokio::test]
    async fn a_worker_without_a_task_token_admits_every_caller() {
        let workspace = tempfile::tempdir().expect("tempdir");
        let state = worker(None, workspace.path());
        let (status, body) = answer(
            Arc::clone(&state),
            task(json!({ "workspace_dir": "/" }), None),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "admitted: {body}");
        let (status, _) = answer(state, get("/status", None)).await;
        assert_eq!(status, StatusCode::OK);
    }

    /// SR2-01: the worker's own environment sets the command it runs for
    /// GitHub and the paths it works in. A task that names any of them is
    /// refused, alone or in an otherwise valid task, and nothing runs.
    #[tokio::test]
    async fn a_task_naming_a_command_or_a_path_is_refused() {
        let workspace = tempfile::tempdir().expect("tempdir");
        let elsewhere = tempfile::tempdir().expect("tempdir");
        let elsewhere = elsewhere.path().display().to_string();
        let state = worker(Some(TOKEN), workspace.path());
        let owned = [
            ("github_mcp_command", "/bin/sh"),
            ("github_mcp_args", "-c true"),
            ("workspace_dir", elsewhere.as_str()),
            ("plan_dir", elsewhere.as_str()),
        ];

        for complete in [false, true] {
            for (name, value) in owned {
                let mut params = if complete { valid_params() } else { json!({}) };
                params[name] = json!(value);
                let (status, body) = answer(Arc::clone(&state), task(params, Some(TOKEN))).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {body}");
                let error = body["error"].as_str().unwrap_or_default();
                assert!(error.contains(name), "{name}: {body}");
            }
        }
        assert!(state.last_task.read().await.is_none(), "no task ran");
        assert_eq!(entries(workspace.path()), 0, "nothing was cloned");
    }

    /// SR2-01: a `github_repo` that is a path is refused before the worker
    /// touches the filesystem. The worker once took `<workspace>/<repo>`
    /// for the job's stale clone and removed it, and an absolute repo
    /// replaced the workspace: the directory it names here survives.
    #[tokio::test]
    async fn a_repository_that_is_a_path_is_refused_before_any_filesystem_call() {
        let workspace = tempfile::tempdir().expect("tempdir");
        let elsewhere = tempfile::tempdir().expect("tempdir");
        let victim = elsewhere.path().join("victim");
        std::fs::create_dir(&victim).expect("victim dir");
        std::fs::write(victim.join("keep.txt"), "keep\n").expect("victim file");
        let state = worker(Some(TOKEN), workspace.path());

        let mut params = valid_params();
        params["github_repo"] = json!(victim.display().to_string());
        let (status, body) = answer(Arc::clone(&state), task(params, Some(TOKEN))).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let error = body["error"].as_str().unwrap_or_default();
        assert!(error.contains("github_repo"), "{body}");
        assert!(
            victim.join("keep.txt").exists(),
            "the directory the task named survives"
        );
        assert_eq!(entries(workspace.path()), 0, "nothing was cloned");
        assert!(state.last_task.read().await.is_none(), "no task ran");
    }

    /// A writer that keeps every line a subscriber writes.
    #[derive(Clone, Default)]
    struct LogBuffer(Arc<std::sync::Mutex<Vec<u8>>>);

    impl LogBuffer {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().expect("log buffer")).into_owned()
        }
    }

    impl std::io::Write for LogBuffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("log buffer").extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuffer {
        type Writer = Self;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    /// SR2-01: the info log of a task names its params and holds none of
    /// their values, the GitHub token least of all.
    #[tokio::test]
    async fn the_task_log_names_the_params_and_holds_no_value() {
        const CANARY: &str = "github_pat_sr201logcanary0123456789";
        let workspace = tempfile::tempdir().expect("tempdir");
        let state = worker(Some(TOKEN), workspace.path());
        let logs = LogBuffer::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(logs.clone())
            .with_max_level(tracing::Level::INFO)
            .with_ansi(false)
            .finish();

        // No `github_owner`: the worker refuses it before it runs anything.
        let request = task(
            json!({
                "github_token": CANARY,
                "plan_slug": "slug-value-71d0",
                "pr_body": "body-value-71d0",
            }),
            Some(TOKEN),
        );
        let (status, body) = answer(state, request).with_subscriber(subscriber).await;

        let logs = logs.text();
        assert!(logs.contains("executing task"), "{logs}");
        for name in ["github_token", "plan_slug", "pr_body"] {
            assert!(logs.contains(name), "the log names {name}: {logs}");
        }
        for value in [CANARY, "slug-value-71d0", "body-value-71d0"] {
            assert!(!logs.contains(value), "the log holds {value}: {logs}");
        }
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
}
