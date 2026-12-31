//! Cloud deployment CRUD, task proxy, and callback endpoints.
//!
//! A deployment is torn down, and its logs read, by the backend that made it
//! ([`backend_of`], bug-6274fc): serve's default, or one its request built for
//! itself (a `backend` it named, or the caller's own Railway token), which the
//! deployment keeps in memory only, since it may hold the caller's token. Every
//! change to a deployment's record is written to `.roko/deployments.json`,
//! which a serve reads back when it starts (bug-5919a2).

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Deserialize;
use serde_json::{Value, json};
use tracing::{error, info};
use validator::Validate;

use roko_core::defaults::{
    DEFAULT_DEPLOYMENT_STATUS_POLL_INITIAL_MS, DEFAULT_DEPLOYMENT_STATUS_POLL_MAX_MS,
};

use crate::deploy::{DeployBackend, DeploySpec, Deployment, DeploymentStatus, OwnBackend};
use crate::error::ApiError;
use crate::events::ServerEvent;
use crate::extract::{ApiJson, RequestPayload, ValidJson, validate_with_validator};
use crate::state::AppState;
use crate::templates::TemplateRegistry;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/deployments",
            post(create_deployment).get(list_deployments),
        )
        .route(
            "/deployments/{id}",
            get(get_deployment).delete(teardown_deployment),
        )
        .route("/deployments/{id}/logs", get(get_logs))
        .route("/deployments/{id}/task", post(proxy_task))
        .route("/deployments/{id}/callback", post(receive_callback))
}

// ---- Request/Response types ------------------------------------------------

#[derive(Deserialize, Validate)]
struct CreateDeploymentRequest {
    /// Template name to deploy.
    #[validate(
        length(min = 1),
        custom(function = "crate::extract::validate_non_blank")
    )]
    template: String,
    /// Parameters to interpolate into the template.
    #[serde(default)]
    params: HashMap<String, String>,
    /// Override the deploy backend ("railway-api" or "manual").
    /// If omitted, uses the default from config.
    #[serde(default)]
    backend: Option<String>,
    /// Per-request Railway API token. Alternative to the `X-Railway-Token` header.
    /// Enables dashboard users to bring their own Railway token without storing it
    /// in the server config.
    #[serde(default)]
    railway_token: Option<String>,
}

impl RequestPayload for CreateDeploymentRequest {
    fn validate_payload(&self) -> Result<(), ApiError> {
        validate_with_validator(self)
    }
}

#[derive(Deserialize)]
struct LogsQuery {
    #[serde(default = "default_tail")]
    tail: usize,
}

const fn default_tail() -> usize {
    100
}

// ---- Handlers --------------------------------------------------------------

/// `POST /api/deployments` — create a new cloud deployment from a template.
#[allow(clippy::too_many_lines)]
async fn create_deployment(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    ValidJson(req): ValidJson<CreateDeploymentRequest>,
) -> Result<impl IntoResponse, ApiError> {
    // Look up template
    let templates = state.templates.read().await;
    let template = templates
        .get(&req.template)
        .ok_or_else(|| ApiError::not_found(format!("template '{}' not found", req.template)))?
        .clone();
    drop(templates);

    // Render prompt with params and encode template as base64 JSON
    let rendered_prompt = TemplateRegistry::render_prompt(&template, &req.params);
    let mut deploy_template = template.clone();
    deploy_template.system_prompt = rendered_prompt;

    let template_json = serde_json::to_vec(&deploy_template)
        .map_err(|e| ApiError::internal(format!("serialize template: {e}")))?;
    let template_b64 = BASE64.encode(&template_json);

    // Build env vars
    let mut env_vars = HashMap::new();
    env_vars.insert("ROKO_TEMPLATE_JSON".to_string(), template_b64);

    // Pass through ANTHROPIC_API_KEY if set
    if let Ok(key) = std::env::var("ANTHROPIC_API_KEY") {
        env_vars.insert("ANTHROPIC_API_KEY".to_string(), key);
    }

    // Generate callback routing and authentication material before handing the
    // environment to the backend. A provider deployment ID does not exist yet,
    // so the worker uses this opaque callback ID while status/teardown continue
    // to use the provider-assigned deployment ID. The task token goes the other
    // way: the worker admits `POST /task` only with it (`proxy_task` sends it).
    let callback_id = uuid::Uuid::new_v4().to_string();
    let callback_token = uuid::Uuid::new_v4().to_string();
    let task_token = crate::deploy::mint_worker_token();
    env_vars.insert("ROKO_DEPLOYMENT_ID".to_string(), callback_id.clone());
    env_vars.insert(
        "ROKO_WORKER_CALLBACK_TOKEN".to_string(),
        callback_token.clone(),
    );
    env_vars.insert(
        crate::deploy::WORKER_TOKEN_ENV.to_string(),
        task_token.clone(),
    );

    // Read all config values we need from one config snapshot.
    let (control_url, image, region) = {
        let rc = state.load_roko_config();
        let url = format!("http://{}:{}", rc.server.bind, rc.server.port);
        let img = rc
            .deploy
            .worker_image
            .clone()
            .unwrap_or_else(|| "roko-worker:latest".to_string());
        let rgn = rc.deploy.default_region.clone();
        (url, img, rgn)
    };
    env_vars.insert("ROKO_CONTROL_PLANE_URL".to_string(), control_url);

    let service_name = format!("roko-worker-{}", req.template);

    let spec = DeploySpec {
        name: service_name.clone(),
        image,
        env_vars: env_vars.clone(),
        region,
    };

    // Per-user Railway token: header takes priority, then body field, then config.
    let user_railway_token = headers
        .get("x-railway-token")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or_else(|| req.railway_token.clone());

    // A backend of the request's own when it names one or carries a per-user
    // token, else serve's default. The deployment keeps its own backend, in
    // memory only, for its teardown and logs (bug-6274fc).
    let own_backend: Option<Arc<dyn DeployBackend>> =
        if req.backend.is_some() || user_railway_token.is_some() {
            let rc = state.load_roko_config();
            let backend_name = req.backend.as_deref().unwrap_or(&rc.deploy.backend);
            let token = user_railway_token
                .as_deref()
                .or(rc.deploy.railway_api_token.as_deref());
            let b = crate::deploy::create_backend(
                backend_name,
                token,
                rc.deploy.project_id.as_deref(),
                rc.deploy.environment_id.as_deref(),
            )
            .map_err(|e| ApiError::bad_request(format!("invalid backend '{backend_name}': {e}")))?;
            Some(Arc::from(b))
        } else {
            None
        };
    let backend = own_backend
        .clone()
        .unwrap_or_else(|| Arc::clone(&state.deploy_backend));

    // Deploy
    let mut deployment = backend
        .deploy(&spec)
        .await
        .map_err(|e| ApiError::internal(format!("deploy failed: {e}")))?;

    // Keep the plaintext only in memory. Persist its one-way verifier so a
    // control-plane restart does not silently disable callback authentication.
    deployment.callback_id = Some(callback_id);
    deployment.callback_token_hash = Some(callback_token_hash(&callback_token));
    deployment.callback_token = Some(callback_token);
    deployment.task_token = Some(task_token);
    deployment.own_backend = own_backend.is_some();
    deployment.backend = own_backend.map(OwnBackend);

    let dep_id = deployment.id.clone();
    let dep_name = deployment.name.clone();

    // Store deployment
    state
        .deployments
        .write()
        .await
        .insert(dep_id.clone(), deployment.clone());

    // Persist + emit event.
    persist_deployments(&state).await;
    state.event_bus.publish(ServerEvent::DeploymentCreated {
        id: dep_id.clone(),
        name: dep_name,
    });

    // Spawn background task to poll status until terminal
    let backend = Arc::clone(&backend);
    let event_bus = state.event_bus.clone();
    let state_for_poll = Arc::clone(&state);
    let poll_id = dep_id.clone();

    tokio::spawn(async move {
        let mut interval_ms: u64 = DEFAULT_DEPLOYMENT_STATUS_POLL_INITIAL_MS;
        let max_interval_ms: u64 = DEFAULT_DEPLOYMENT_STATUS_POLL_MAX_MS;

        loop {
            tokio::time::sleep(std::time::Duration::from_millis(interval_ms)).await;

            match backend.status(&poll_id).await {
                Ok(status) => {
                    let is_terminal = status.is_terminal();

                    // Update stored deployment
                    let mut deps = state_for_poll.deployments.write().await;
                    if let Some(dep) = deps.get_mut(&poll_id) {
                        if let DeploymentStatus::Ready { ref url } = status {
                            dep.url = Some(url.clone());
                        }
                        dep.status = status.clone();
                    }
                    drop(deps);

                    // Persist after every status change.
                    persist_deployments(&state_for_poll).await;

                    match &status {
                        DeploymentStatus::Ready { url } => {
                            info!(%poll_id, %url, "deployment ready");
                            event_bus.publish(ServerEvent::DeploymentReady {
                                id: poll_id.clone(),
                                url: url.clone(),
                            });

                            // Auto-register the deployed agent.
                            let dep_name = {
                                let deps = state_for_poll.deployments.read().await;
                                deps.get(&poll_id)
                                    .map(|d| d.name.clone())
                                    .unwrap_or_else(|| poll_id.clone())
                            };
                            auto_register_deployed_agent(&state_for_poll, &poll_id, url, &dep_name)
                                .await;
                        }
                        DeploymentStatus::Failed { reason } => {
                            error!(%poll_id, %reason, "deployment failed");
                            event_bus.publish(ServerEvent::DeploymentFailed {
                                id: poll_id.clone(),
                                reason: reason.clone(),
                            });
                        }
                        _ => {}
                    }

                    if is_terminal {
                        break;
                    }
                }
                Err(e) => {
                    error!(%poll_id, error = %e, "status poll failed");
                }
            }

            // Exponential backoff
            interval_ms = (interval_ms * 2).min(max_interval_ms);
        }
    });

    Ok((
        axum::http::StatusCode::CREATED,
        Json(json!({
            "id": dep_id,
            "name": service_name,
            "status": "creating",
        })),
    ))
}

/// `GET /api/deployments` — list all deployments.
async fn list_deployments(
    State(state): State<Arc<AppState>>,
) -> Result<impl IntoResponse, ApiError> {
    let deps = state.deployments.read().await;
    let list: Vec<Value> = deps
        .values()
        .map(|d| {
            json!({
                "id": d.id,
                "name": d.name,
                "status": d.status,
                "url": d.url,
                "created_at": d.created_at.to_rfc3339(),
            })
        })
        .collect();
    drop(deps);
    Ok(Json(json!({ "deployments": list })))
}

/// `GET /api/deployments/:id` — get deployment details.
async fn get_deployment(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let deps = state.deployments.read().await;
    let dep = deps
        .get(&id)
        .ok_or_else(|| ApiError::not_found("deployment not found"))?;
    let result = json!({
        "id": dep.id,
        "name": dep.name,
        "status": dep.status,
        "url": dep.url,
        "created_at": dep.created_at.to_rfc3339(),
    });
    drop(deps);
    Ok(Json(result))
}

/// `DELETE /api/deployments/:id` — tear down a deployment, with the backend
/// that made it ([`backend_of`]); one torn down already is left as it is.
async fn teardown_deployment(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    // The record as serve keeps it: the backend tears the deployment down by
    // what it recorded at deploy time, such as its Railway service.
    let deployment = state
        .deployments
        .read()
        .await
        .get(&id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("deployment not found"))?;
    if matches!(deployment.status, DeploymentStatus::TornDown) {
        return Ok(Json(json!({ "id": id, "status": "torn_down" })));
    }

    backend_of(&state, &deployment, "tear it down")?
        .teardown(&deployment)
        .await
        .map_err(|e| ApiError::internal(format!("teardown failed: {e}")))?;

    // Update the status, and write it down: a serve that restarts reads the
    // worker torn down, not live (bug-5919a2).
    {
        let mut deps = state.deployments.write().await;
        if let Some(dep) = deps.get_mut(&id) {
            dep.status = DeploymentStatus::TornDown;
        }
    }
    persist_deployments(&state).await;

    state
        .event_bus
        .publish(ServerEvent::DeploymentTornDown { id: id.clone() });

    Ok(Json(json!({ "id": id, "status": "torn_down" })))
}

/// The backend that made `deployment`, which alone may tear it down or read
/// its logs (bug-6274fc): serve's default, or the one its request built for
/// itself while this serve holds it. Serve's default would act on another
/// Railway account than the caller's, or, as the manual backend, on nothing
/// at all. A serve that has restarted since the deploy no longer holds a
/// request's own backend, so it refuses; `to` says what the caller asked.
fn backend_of(
    state: &AppState,
    deployment: &Deployment,
    to: &str,
) -> Result<Arc<dyn DeployBackend>, ApiError> {
    match &deployment.backend {
        Some(OwnBackend(backend)) => Ok(Arc::clone(backend)),
        None if !deployment.own_backend => Ok(Arc::clone(&state.deploy_backend)),
        None => Err(ApiError::conflict(format!(
            "this worker was deployed with a backend of its request's own (a backend the request \
             named, or the caller's own Railway token), which serve keeps in memory only, and \
             serve has restarted since: {to} where the worker runs, such as its Railway project"
        ))),
    }
}

/// `GET /api/deployments/:id/logs` — fetch a deployment's logs, with the
/// backend that made it ([`backend_of`]).
async fn get_logs(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<LogsQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let deployment = state
        .deployments
        .read()
        .await
        .get(&id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("deployment not found"))?;

    let logs = backend_of(&state, &deployment, "read its logs")?
        .logs(&id, query.tail)
        .await
        .map_err(|e| ApiError::internal(format!("logs failed: {e}")))?;

    Ok(Json(json!({ "id": id, "logs": logs })))
}

/// `POST /api/deployments/:id/task` — proxy a task to the deployed worker,
/// with the worker's task token as the bearer token its `/task` requires.
async fn proxy_task(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> Result<impl IntoResponse, ApiError> {
    // Get the deployment URL and the worker's task token.
    let (worker_url, task_token) = {
        let deps = state.deployments.read().await;
        let dep = deps
            .get(&id)
            .ok_or_else(|| ApiError::not_found("deployment not found"))?;
        let url = dep
            .url
            .as_ref()
            .ok_or_else(|| ApiError::bad_request("deployment is not ready yet (no URL)"))?
            .clone();
        let task_token = dep.task_token.clone().ok_or_else(|| {
            ApiError::conflict(
                "serve does not hold this worker's task token: it keeps the token in memory \
                 only, and has restarted since it deployed the worker; redeploy the worker",
            )
        })?;
        drop(deps);
        (format!("{url}/task"), task_token)
    };

    let task_id = uuid::Uuid::new_v4().to_string();

    state.event_bus.publish(ServerEvent::WorkerTaskStarted {
        deployment_id: id.clone(),
        task_id: task_id.clone(),
    });
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .unwrap_or_default();
    let resp = client
        .post(&worker_url)
        .bearer_auth(&task_token)
        .json(&body)
        .send()
        .await
        .map_err(|e| ApiError::internal(format!("proxy to worker failed: {e}")))?;

    let status_code = resp.status();
    let resp_body: Value = resp
        .json()
        .await
        .unwrap_or_else(|_| json!({"error": "failed to parse worker response"}));

    let success = status_code.is_success();
    state.event_bus.publish(ServerEvent::WorkerTaskCompleted {
        deployment_id: id,
        task_id,
        success,
    });

    Ok(Json(resp_body))
}

fn callback_token_hash(token: &str) -> String {
    crate::routes::middleware::hash_api_key(token)
}

/// Authenticate a worker callback and return the canonical provider deployment
/// ID on success.
///
/// Route-created workers use a per-deployment verifier. The process-wide token
/// is a compatibility path for workers created by the standalone deploy CLI,
/// whose deployments are not registered in this [`AppState`].
pub(crate) async fn authenticate_worker_callback_token(
    state: &AppState,
    callback_id: &str,
    supplied: &str,
) -> Option<String> {
    let (canonical_id, expected_hash) = {
        let deps = state.deployments.read().await;
        let deployment = deps.get(callback_id).or_else(|| {
            deps.values()
                .find(|deployment| deployment.callback_id.as_deref() == Some(callback_id))
        });
        let canonical_id = deployment.map(|deployment| deployment.id.clone());
        let deployment_hash = deployment.and_then(|deployment| {
            deployment.callback_token_hash.clone().or_else(|| {
                deployment
                    .callback_token
                    .as_deref()
                    .map(callback_token_hash)
            })
        });
        let fallback_hash = state
            .worker_callback_token
            .as_deref()
            .map(callback_token_hash);
        (
            canonical_id.unwrap_or_else(|| callback_id.to_string()),
            deployment_hash.or(fallback_hash),
        )
    };

    let expected_hash = expected_hash?;
    let supplied_hash = callback_token_hash(supplied);
    crate::routes::middleware::constant_time_eq(supplied_hash.as_bytes(), expected_hash.as_bytes())
        .then_some(canonical_id)
}

/// `POST /api/deployments/:id/callback` — receive results from a worker callback.
///
/// The worker must present its callback token via `X-Roko-Worker-Token`. The
/// per-deployment token is generated during `create_deployment` and injected
/// into the worker environment as `ROKO_WORKER_CALLBACK_TOKEN`.
async fn receive_callback(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<Value>,
) -> Result<impl IntoResponse, ApiError> {
    // Prefer the deployment-scoped verifier. The process-wide token supports
    // workers launched by `roko server deploy`, which are not registered in
    // this in-memory deployment catalog. Missing auth configuration is never
    // treated as permission to accept an unauthenticated callback.
    let supplied = headers
        .get("X-Roko-Worker-Token")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let Some(canonical_deployment_id) =
        authenticate_worker_callback_token(&state, &id, supplied).await
    else {
        return Err(ApiError::unauthorized(
            "invalid or missing worker callback token",
        ));
    };

    let success = body
        .get("success")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    info!(%id, %success, "received worker callback");

    state.event_bus.publish(ServerEvent::WorkerTaskCompleted {
        deployment_id: canonical_deployment_id,
        task_id: body
            .get("task_id")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string(),
        success,
    });

    Ok(Json(json!({ "received": true })))
}

// ── Persistence ─────────────────────────────────────────────────────

/// Save all deployments to `.roko/deployments.json`, replacing the file
/// atomically ([`roko_core::io::atomic_write_bytes_async`]).
async fn persist_deployments(state: &Arc<AppState>) {
    let deps = state.deployments.read().await;
    let entries: Vec<_> = deps.values().collect();
    let path = roko_fs::RokoLayout::for_project(&state.workdir).deployments_path();
    match serde_json::to_vec_pretty(&entries) {
        Ok(json) => {
            if let Err(err) = roko_core::io::atomic_write_bytes_async(&path, &json).await {
                tracing::warn!(path = %path.display(), error = %err, "failed to persist deployments");
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "failed to serialize deployments for persistence");
        }
    }
}

/// Load deployments from `.roko/deployments.json` on startup.
pub async fn load_persisted_deployments(state: &Arc<AppState>) {
    let path = roko_fs::RokoLayout::for_project(&state.workdir).deployments_path();
    let content = match tokio::fs::read_to_string(&path).await {
        Ok(c) => c,
        Err(_) => return,
    };
    let entries: Vec<crate::deploy::Deployment> = match serde_json::from_str(&content) {
        Ok(e) => e,
        Err(e) => {
            tracing::warn!(error = %e, "failed to parse deployments.json");
            return;
        }
    };
    let mut deps = state.deployments.write().await;
    for dep in entries {
        deps.entry(dep.id.clone()).or_insert(dep);
    }
    tracing::info!(count = deps.len(), "loaded persisted deployments");
}

// ── Auto-registration ───────────────────────────────────────────────

/// Register a deployed agent when its deployment reaches Ready status.
///
/// Creates a discovered agent entry with the deployment URL as the REST
/// endpoint, issues an agent token, and creates an API key — both passed
/// as env vars to the Railway service.
async fn auto_register_deployed_agent(
    state: &Arc<AppState>,
    deployment_id: &str,
    deployment_url: &str,
    deployment_name: &str,
) {
    let agent_id = format!("deploy:{deployment_name}");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    // Register in discovery.
    let mut agents = state.discovered_agents.write().await;
    let entry = agents
        .entry(agent_id.clone())
        .or_insert_with(|| crate::state::DiscoveredAgent {
            agent_id: agent_id.clone(),
            label: Some(deployment_name.to_string()),
            registered_at: now,
            status: "deployed".to_string(),
            ..Default::default()
        });

    // Set endpoints from deployment URL.
    entry.endpoints.rest = Some(deployment_url.to_string());
    entry.last_seen_at = now;
    entry.status = "deployed".to_string();
    drop(agents);

    // Issue agent token.
    if let Some(issued) = state.rotate_agent_token(&agent_id).await {
        tracing::info!(
            %deployment_id,
            %agent_id,
            expires_at = %issued.expires_at,
            "issued agent token for deployed agent"
        );
    }

    tracing::info!(
        %deployment_id,
        %agent_id,
        url = %deployment_url,
        "auto-registered deployed agent"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::error::Error;

    use anyhow::{Result, anyhow};
    use async_trait::async_trait;
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use axum::routing::post;
    use tempfile::{TempDir, tempdir};
    use tokio::net::TcpListener;
    use tokio::sync::Mutex;
    use tower::ServiceExt;

    use crate::runtime::NoOpRuntime;
    use crate::templates::{AgentTemplate, TemplateOutputFormat};

    struct RecordingDeployBackend {
        next_url: Option<String>,
        deployed_specs: Mutex<Vec<DeploySpec>>,
    }

    impl RecordingDeployBackend {
        fn with_url(next_url: Option<String>) -> Self {
            Self {
                next_url,
                deployed_specs: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl DeployBackend for RecordingDeployBackend {
        async fn deploy(&self, spec: &DeploySpec) -> Result<Deployment> {
            self.deployed_specs.lock().await.push(spec.clone());

            Ok(Deployment {
                id: "dep-1".to_string(),
                name: spec.name.clone(),
                status: DeploymentStatus::Ready {
                    url: self
                        .next_url
                        .clone()
                        .unwrap_or_else(|| "http://worker.invalid".to_string()),
                },
                url: self.next_url.clone(),
                created_at: chrono::Utc::now(),
                service_id: None,
                callback_id: None,
                callback_token: None,
                callback_token_hash: None,
                task_token: None,
                own_backend: false,
                backend: None,
            })
        }

        async fn status(&self, deployment_id: &str) -> Result<DeploymentStatus> {
            Ok(DeploymentStatus::Ready {
                url: self
                    .next_url
                    .clone()
                    .unwrap_or_else(|| format!("http://worker.invalid/{deployment_id}")),
            })
        }

        async fn teardown(&self, _deployment: &Deployment) -> Result<()> {
            Ok(())
        }

        async fn logs(&self, deployment_id: &str, tail: usize) -> Result<Vec<String>> {
            Ok(vec![format!("log line for {deployment_id} tail={tail}")])
        }
    }

    /// What the mock worker received: each task's `Authorization` header, and
    /// its body.
    type RecordedTasks = Arc<Mutex<Vec<(Option<String>, Value)>>>;

    async fn record_task(
        State(recorded): State<RecordedTasks>,
        headers: HeaderMap,
        Json(payload): Json<Value>,
    ) -> Json<Value> {
        let authorization = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        recorded.lock().await.push((authorization, payload.clone()));
        Json(json!({
            "forwarded": true,
            "received": payload,
        }))
    }

    async fn spawn_mock_worker_server()
    -> Result<(String, RecordedTasks, tokio::task::JoinHandle<()>)> {
        let recorded = RecordedTasks::default();
        let router = Router::new()
            .route("/task", post(record_task))
            .with_state(Arc::clone(&recorded));
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|err| anyhow!("failed to bind mock worker listener: {err}"))?;
        let addr = listener
            .local_addr()
            .map_err(|err| anyhow!("failed to read mock worker address: {err}"))?;
        let handle = tokio::spawn(async move {
            if let Err(err) = axum::serve(listener, router).await {
                panic!("mock worker server stopped unexpectedly: {err}");
            }
        });
        Ok((format!("http://{addr}"), recorded, handle))
    }

    fn test_template(name: &str, prompt: &str) -> AgentTemplate {
        AgentTemplate {
            name: name.to_string(),
            description: format!("template for {name}"),
            model: "claude-sonnet-4-5".to_string(),
            role: "implementer".to_string(),
            system_prompt: prompt.to_string(),
            max_turns: 3,
            output_format: TemplateOutputFormat::Markdown,
            mcp_servers: Vec::new(),
            allowed_tools: Vec::new(),
            denied_tools: Vec::new(),
            provider: None,
        }
    }

    fn test_state(backend: Arc<dyn DeployBackend>) -> Result<(TempDir, Arc<AppState>)> {
        let dir = tempdir().map_err(|err| anyhow!("failed to create tempdir: {err}"))?;
        let state = Arc::new(
            AppState::new(
                dir.path().to_path_buf(),
                Arc::new(NoOpRuntime),
                roko_core::config::schema::RokoConfig::default(),
                backend,
            )
            .expect("AppState::new"),
        );
        Ok((dir, state))
    }

    async fn insert_template(state: &Arc<AppState>, template: AgentTemplate) -> Result<()> {
        state
            .templates
            .write()
            .await
            .insert(template)
            .map_err(|err| anyhow!("failed to insert template into registry: {err}"))?;
        Ok(())
    }

    fn router(state: Arc<AppState>) -> Router {
        Router::new().nest("/api", routes()).with_state(state)
    }

    async fn json_body(response: axum::response::Response) -> Result<Value> {
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .map_err(|err| anyhow!("failed to read response body bytes: {err}"))?;
        serde_json::from_slice(&bytes)
            .map_err(|err| anyhow!("failed to parse JSON response body: {err}"))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn deployments_create_returns_id() -> std::result::Result<(), Box<dyn Error>> {
        let recording_backend = Arc::new(RecordingDeployBackend::with_url(Some(
            "http://worker.invalid".to_string(),
        )));
        let backend: Arc<dyn DeployBackend> = recording_backend.clone();
        let (_dir, state) = test_state(backend)?;
        insert_template(&state, test_template("reviewer", "Review {{subject}}")).await?;
        let app = router(Arc::clone(&state));

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/deployments")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "template": "reviewer",
                            "params": { "subject": "batch T18" }
                        })
                        .to_string(),
                    ))
                    .map_err(|err| anyhow!("failed to build deployments create request: {err}"))?,
            )
            .await
            .map_err(|err| anyhow!("deployments create request failed: {err}"))?;

        assert_eq!(
            response.status(),
            StatusCode::CREATED,
            "POST /api/deployments should return 201 Created for a successful deployment"
        );

        let payload = json_body(response).await?;
        assert_eq!(
            payload["id"], "dep-1",
            "POST /api/deployments should return the created deployment id"
        );
        assert_eq!(
            payload["status"], "creating",
            "POST /api/deployments should report the new deployment as creating"
        );

        let specs = recording_backend.deployed_specs.lock().await;
        let spec = specs
            .first()
            .ok_or_else(|| anyhow!("deployment backend should receive one spec"))?;
        let callback_id = spec
            .env_vars
            .get("ROKO_DEPLOYMENT_ID")
            .ok_or_else(|| anyhow!("worker env must include a pre-generated callback id"))?;
        let callback_token = spec
            .env_vars
            .get("ROKO_WORKER_CALLBACK_TOKEN")
            .ok_or_else(|| anyhow!("worker env must include a callback token"))?;
        assert!(!callback_id.is_empty(), "callback id must not be empty");
        assert!(
            !callback_token.is_empty(),
            "callback token must not be empty"
        );

        let deployments = state.deployments.read().await;
        let deployment = deployments
            .get("dep-1")
            .ok_or_else(|| anyhow!("created deployment should be retained"))?;
        assert_eq!(
            deployment.callback_id.as_deref(),
            Some(callback_id.as_str())
        );
        assert_eq!(
            deployment.callback_token_hash.as_deref(),
            Some(callback_token_hash(callback_token).as_str()),
            "persistable verifier must match the token injected into the worker"
        );
        assert_eq!(
            deployment.callback_token.as_deref(),
            Some(callback_token.as_str()),
            "plaintext token should remain available only in memory"
        );
        // SR2-01: the worker gets a task token of its own, which serve keeps
        // to send with each task it proxies.
        let task_token = spec
            .env_vars
            .get(crate::deploy::WORKER_TOKEN_ENV)
            .ok_or_else(|| anyhow!("worker env must include a task token"))?;
        assert!(task_token.starts_with("rkwt_"), "{task_token}");
        assert_ne!(task_token, callback_token, "one token per direction");
        assert_eq!(deployment.task_token.as_deref(), Some(task_token.as_str()));
        // bug-6274fc: serve's default backend made it, so it keeps none of
        // its own.
        assert!(!deployment.own_backend && deployment.backend.is_none());
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn deployments_list_after_create() -> std::result::Result<(), Box<dyn Error>> {
        let backend: Arc<dyn DeployBackend> = Arc::new(RecordingDeployBackend::with_url(Some(
            "http://worker.invalid".to_string(),
        )));
        let (_dir, state) = test_state(backend)?;
        insert_template(&state, test_template("reviewer", "Review {{subject}}")).await?;
        let app = router(Arc::clone(&state));

        let create_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/deployments")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "template": "reviewer",
                            "params": { "subject": "batch T18" }
                        })
                        .to_string(),
                    ))
                    .map_err(|err| anyhow!("failed to build deployment create request: {err}"))?,
            )
            .await
            .map_err(|err| anyhow!("deployment create request failed: {err}"))?;
        assert_eq!(
            create_response.status(),
            StatusCode::CREATED,
            "setup create request should succeed before listing deployments"
        );

        let list_response = app
            .oneshot(
                Request::builder()
                    .uri("/api/deployments")
                    .body(Body::empty())
                    .map_err(|err| anyhow!("failed to build deployments list request: {err}"))?,
            )
            .await
            .map_err(|err| anyhow!("deployments list request failed: {err}"))?;
        assert_eq!(
            list_response.status(),
            StatusCode::OK,
            "GET /api/deployments should return 200 OK after a deployment is created"
        );

        let payload = json_body(list_response).await?;
        let deployments = payload["deployments"].as_array().ok_or_else(|| {
            anyhow!("deployments list response should contain a deployments array")
        })?;
        assert!(
            deployments
                .iter()
                .any(|deployment| deployment["id"] == "dep-1"),
            "GET /api/deployments should include the id of the deployment created earlier"
        );
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn deployments_get_logs_missing_returns_404() -> std::result::Result<(), Box<dyn Error>> {
        let backend: Arc<dyn DeployBackend> = Arc::new(RecordingDeployBackend::with_url(Some(
            "http://worker.invalid".to_string(),
        )));
        let (_dir, state) = test_state(backend)?;
        let app = router(state);

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/deployments/unknown/logs")
                    .body(Body::empty())
                    .map_err(|err| anyhow!("failed to build deployment logs request: {err}"))?,
            )
            .await
            .map_err(|err| anyhow!("deployment logs request failed: {err}"))?;

        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "GET /api/deployments/unknown/logs should return 404 for an unknown deployment id"
        );

        let payload = json_body(response).await?;
        assert_eq!(
            payload["code"], "not_found",
            "missing deployment logs should return the structured not_found error code"
        );
        Ok(())
    }

    /// A ready deployment of the mock worker at `worker_url`, holding
    /// `task_token` as serve does in memory.
    fn ready_worker(worker_url: &str, task_token: Option<&str>) -> Deployment {
        Deployment {
            id: "dep-1".to_string(),
            name: "roko-worker-reviewer".to_string(),
            status: DeploymentStatus::Ready {
                url: worker_url.to_string(),
            },
            url: Some(worker_url.to_string()),
            created_at: chrono::Utc::now(),
            service_id: None,
            callback_id: None,
            callback_token: None,
            callback_token_hash: None,
            task_token: task_token.map(str::to_string),
            own_backend: false,
            backend: None,
        }
    }

    fn proxied_task() -> Result<Request<Body>> {
        Request::builder()
            .method("POST")
            .uri("/api/deployments/dep-1/task")
            .header("content-type", "application/json")
            .body(Body::from(json!({ "task": "ship tests" }).to_string()))
            .map_err(|err| anyhow!("failed to build worker proxy request: {err}"))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn deployments_task_proxy_forwards() -> std::result::Result<(), Box<dyn Error>> {
        let backend: Arc<dyn DeployBackend> = Arc::new(RecordingDeployBackend::with_url(Some(
            "http://worker.invalid".to_string(),
        )));
        let (_dir, state) = test_state(backend)?;
        let (worker_url, recorded, worker_handle) = spawn_mock_worker_server().await?;

        state.deployments.write().await.insert(
            "dep-1".to_string(),
            ready_worker(&worker_url, Some("rkwt_task-token-of-dep-1")),
        );

        let app = router(state);
        let response = app
            .oneshot(proxied_task()?)
            .await
            .map_err(|err| anyhow!("worker proxy request failed: {err}"))?;

        assert_eq!(
            response.status(),
            StatusCode::OK,
            "POST /api/deployments/:id/task should succeed when the worker endpoint accepts the payload"
        );

        let payload = json_body(response).await?;
        assert_eq!(
            payload["forwarded"], true,
            "POST /api/deployments/:id/task should return the worker response payload"
        );
        assert_eq!(
            payload["received"]["task"], "ship tests",
            "POST /api/deployments/:id/task should forward the original task payload to the worker"
        );

        let forwarded_payloads = recorded.lock().await;
        assert_eq!(
            forwarded_payloads.len(),
            1,
            "mock worker should record exactly one forwarded task request"
        );
        let (authorization, payload) = &forwarded_payloads[0];
        assert_eq!(
            payload["task"], "ship tests",
            "mock worker should record the forwarded task body without mutation"
        );
        assert_eq!(
            authorization.as_deref(),
            Some("Bearer rkwt_task-token-of-dep-1"),
            "SR2-01: serve sends the worker's task token, which its /task requires"
        );
        drop(forwarded_payloads);
        worker_handle.abort();
        Ok(())
    }

    /// SR2-01: a deployment whose task token serve no longer holds (it keeps
    /// it in memory only, so after a restart) is not proxied, and the worker
    /// receives nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn deployments_task_proxy_needs_the_worker_s_task_token()
    -> std::result::Result<(), Box<dyn Error>> {
        let backend: Arc<dyn DeployBackend> = Arc::new(RecordingDeployBackend::with_url(None));
        let (_dir, state) = test_state(backend)?;
        let (worker_url, recorded, worker_handle) = spawn_mock_worker_server().await?;
        state
            .deployments
            .write()
            .await
            .insert("dep-1".to_string(), ready_worker(&worker_url, None));

        let response = router(state)
            .oneshot(proxied_task()?)
            .await
            .map_err(|err| anyhow!("worker proxy request failed: {err}"))?;

        assert_eq!(response.status(), StatusCode::CONFLICT);
        let payload = json_body(response).await?;
        assert!(
            payload.to_string().contains("redeploy the worker"),
            "{payload}"
        );
        assert!(
            recorded.lock().await.is_empty(),
            "nothing reached the worker"
        );
        worker_handle.abort();
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn deployments_callback_accepted() -> std::result::Result<(), Box<dyn Error>> {
        let backend: Arc<dyn DeployBackend> = Arc::new(RecordingDeployBackend::with_url(Some(
            "http://worker.invalid".to_string(),
        )));
        let (_dir, state) = test_state(backend)?;

        let token = "test-callback-token".to_string();
        state.deployments.write().await.insert(
            "dep-1".to_string(),
            Deployment {
                id: "dep-1".to_string(),
                name: "roko-worker-reviewer".to_string(),
                status: DeploymentStatus::Ready {
                    url: "http://worker.invalid".to_string(),
                },
                url: Some("http://worker.invalid".to_string()),
                created_at: chrono::Utc::now(),
                service_id: None,
                callback_id: Some("callback-dep-1".to_string()),
                callback_token: Some(token.clone()),
                callback_token_hash: Some(callback_token_hash(&token)),
                task_token: None,
                own_backend: false,
                backend: None,
            },
        );
        let app = router(Arc::clone(&state));

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/deployments/callback-dep-1/callback")
                    .header("content-type", "application/json")
                    .header("x-roko-worker-token", token.as_str())
                    .body(Body::from(
                        json!({
                            "task_id": "task-123",
                            "success": true
                        })
                        .to_string(),
                    ))
                    .map_err(|err| anyhow!("failed to build deployment callback request: {err}"))?,
            )
            .await
            .map_err(|err| anyhow!("deployment callback request failed: {err}"))?;

        assert_eq!(
            response.status(),
            StatusCode::OK,
            "POST /api/deployments/:id/callback should return 200 OK for a valid worker callback"
        );

        let payload = json_body(response).await?;
        assert_eq!(
            payload["received"], true,
            "POST /api/deployments/:id/callback should acknowledge that the callback was recorded"
        );

        assert_eq!(
            completed_worker_tasks(&state),
            [("dep-1".to_string(), "task-123".to_string(), true)],
            "a worker callback says the deployment's task completed, and how"
        );
        Ok(())
    }

    /// The `(deployment_id, task_id, success)` of each `WorkerTaskCompleted`
    /// `state`'s bus carries.
    fn completed_worker_tasks(state: &AppState) -> Vec<(String, String, bool)> {
        state
            .event_bus
            .replay_from(0)
            .into_iter()
            .filter_map(|envelope| match envelope.payload {
                ServerEvent::WorkerTaskCompleted {
                    deployment_id,
                    task_id,
                    success,
                } => Some((deployment_id, task_id, success)),
                _ => None,
            })
            .collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn deployments_callback_requires_auth() -> std::result::Result<(), Box<dyn Error>> {
        let token = "test-callback-secret-abc123";

        let backend: Arc<dyn DeployBackend> = Arc::new(RecordingDeployBackend::with_url(Some(
            "http://worker.invalid".to_string(),
        )));
        let (_dir, state) = test_state(backend)?;
        state.deployments.write().await.insert(
            "dep-1".to_string(),
            Deployment {
                id: "dep-1".to_string(),
                name: "roko-worker-reviewer".to_string(),
                status: DeploymentStatus::Ready {
                    url: "http://worker.invalid".to_string(),
                },
                url: Some("http://worker.invalid".to_string()),
                created_at: chrono::Utc::now(),
                service_id: None,
                callback_id: Some("callback-dep-1".to_string()),
                callback_token: None,
                callback_token_hash: Some(callback_token_hash(token)),
                task_token: None,
                own_backend: false,
                backend: None,
            },
        );
        let app = router(Arc::clone(&state));

        // 1. No token header → 401.
        let response_no_token = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/deployments/callback-dep-1/callback")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "task_id": "t1", "success": true }).to_string(),
                    ))
                    .map_err(|e| anyhow!("build request: {e}"))?,
            )
            .await
            .map_err(|e| anyhow!("request failed: {e}"))?;
        assert_eq!(
            response_no_token.status(),
            StatusCode::UNAUTHORIZED,
            "callback without token must be rejected with 401"
        );

        // 2. Wrong token → 401.
        let response_bad_token = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/deployments/callback-dep-1/callback")
                    .header("content-type", "application/json")
                    .header("X-Roko-Worker-Token", "wrong-token")
                    .body(Body::from(
                        json!({ "task_id": "t2", "success": true }).to_string(),
                    ))
                    .map_err(|e| anyhow!("build request: {e}"))?,
            )
            .await
            .map_err(|e| anyhow!("request failed: {e}"))?;
        assert_eq!(
            response_bad_token.status(),
            StatusCode::UNAUTHORIZED,
            "callback with wrong token must be rejected with 401"
        );

        // 3. Correct token → 200.
        let response_ok = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/deployments/callback-dep-1/callback")
                    .header("content-type", "application/json")
                    .header("X-Roko-Worker-Token", token)
                    .body(Body::from(
                        json!({ "task_id": "t3", "success": true }).to_string(),
                    ))
                    .map_err(|e| anyhow!("build request: {e}"))?,
            )
            .await
            .map_err(|e| anyhow!("request failed: {e}"))?;
        assert_eq!(
            response_ok.status(),
            StatusCode::OK,
            "callback with correct token must be accepted"
        );
        let completed = completed_worker_tasks(&state);
        assert_eq!(
            completed
                .iter()
                .map(|(_, task, _)| task.as_str())
                .collect::<Vec<_>>(),
            ["t3"],
            "a refused callback says nothing completed"
        );
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn deployments_callback_worker_token_passes_full_auth_stack()
    -> std::result::Result<(), Box<dyn Error>> {
        let token = "deployment-scoped-worker-token";
        let mut config = roko_core::config::schema::RokoConfig::default();
        config.serve.auth.enabled = true;
        config.serve.auth.api_key = "user-api-key".to_string();
        let api_auth = config.serve.auth.clone();
        let dir = tempdir()?;
        let backend: Arc<dyn DeployBackend> = Arc::new(RecordingDeployBackend::with_url(Some(
            "http://worker.invalid".to_string(),
        )));
        let state = Arc::new(AppState::new(
            dir.path().to_path_buf(),
            Arc::new(NoOpRuntime),
            config,
            backend,
        )?);
        state.deployments.write().await.insert(
            "provider-dep-1".to_string(),
            Deployment {
                id: "provider-dep-1".to_string(),
                name: "roko-worker-reviewer".to_string(),
                status: DeploymentStatus::Ready {
                    url: "http://worker.invalid".to_string(),
                },
                url: Some("http://worker.invalid".to_string()),
                created_at: chrono::Utc::now(),
                service_id: None,
                callback_id: Some("callback-dep-1".to_string()),
                callback_token: None,
                callback_token_hash: Some(callback_token_hash(token)),
                task_token: None,
                own_backend: false,
                backend: None,
            },
        );
        let app = crate::routes::build_router(Arc::clone(&state), &[], api_auth);

        for supplied in [None, Some("wrong-token")] {
            let mut request = Request::builder()
                .method("POST")
                .uri("/api/deployments/callback-dep-1/callback")
                .header("content-type", "application/json");
            if let Some(supplied) = supplied {
                request = request.header("X-Roko-Worker-Token", supplied);
            }
            let response = app
                .clone()
                .oneshot(request.body(Body::from(r#"{"success":true}"#))?)
                .await?;
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "missing or wrong worker credentials must be rejected before mutation"
            );
        }

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/deployments/callback-dep-1/callback")
                    .header("content-type", "application/json")
                    .header("X-Roko-Worker-Token", token)
                    .body(Body::from(r#"{"success":true}"#))?,
            )
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get("X-Auth-Method")
                .and_then(|value| value.to_str().ok()),
            Some("worker_token"),
            "the global API auth stack must recognize the scoped worker credential"
        );
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn callback_verifier_survives_deployment_persistence()
    -> std::result::Result<(), Box<dyn Error>> {
        let token = "restart-safe-worker-token";
        let backend: Arc<dyn DeployBackend> = Arc::new(RecordingDeployBackend::with_url(Some(
            "http://worker.invalid".to_string(),
        )));
        let (_dir, state) = test_state(backend)?;
        state.deployments.write().await.insert(
            "provider-dep-1".to_string(),
            Deployment {
                id: "provider-dep-1".to_string(),
                name: "roko-worker-reviewer".to_string(),
                status: DeploymentStatus::Ready {
                    url: "http://worker.invalid".to_string(),
                },
                url: Some("http://worker.invalid".to_string()),
                created_at: chrono::Utc::now(),
                service_id: None,
                callback_id: Some("callback-dep-1".to_string()),
                callback_token: Some(token.to_string()),
                callback_token_hash: Some(callback_token_hash(token)),
                task_token: Some("rkwt_never-on-disk".to_string()),
                own_backend: false,
                backend: None,
            },
        );
        persist_deployments(&state).await;
        let on_disk = std::fs::read_to_string(
            roko_fs::RokoLayout::for_project(&state.workdir).deployments_path(),
        )?;
        assert!(
            !on_disk.contains("rkwt_never-on-disk") && !on_disk.contains(token),
            "no plaintext token is persisted: {on_disk}"
        );

        state.deployments.write().await.clear();
        load_persisted_deployments(&state).await;
        {
            let deployments = state.deployments.read().await;
            let reloaded = deployments
                .get("provider-dep-1")
                .ok_or_else(|| anyhow!("deployment should reload from persistence"))?;
            assert_eq!(reloaded.callback_id.as_deref(), Some("callback-dep-1"));
            assert!(
                reloaded.callback_token.is_none(),
                "plaintext callback token must not be persisted"
            );
            assert!(
                reloaded.task_token.is_none(),
                "plaintext task token must not be persisted"
            );
            assert_eq!(
                reloaded.callback_token_hash.as_deref(),
                Some(callback_token_hash(token).as_str()),
                "one-way callback verifier must survive restart"
            );
        }

        let response = router(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/deployments/callback-dep-1/callback")
                    .header("content-type", "application/json")
                    .header("X-Roko-Worker-Token", token)
                    .body(Body::from(r#"{"success":true}"#))?,
            )
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        Ok(())
    }

    /// bug-d42109: `DELETE /api/deployments/{id}` tears a Railway worker down
    /// by deleting the service its deployment runs in, against a stand-in
    /// for Railway's API.
    #[tokio::test(flavor = "multi_thread")]
    async fn deleting_a_railway_deployment_deletes_its_service()
    -> std::result::Result<(), Box<dyn Error>> {
        let (url, railway) = crate::deploy::railway_api::stand_in::spawn().await;
        let backend = Arc::new(
            crate::deploy::railway_api::RailwayApiBackend::new(
                "railway-token".to_string(),
                Some("project".to_string()),
                Some("environment".to_string()),
            )
            .with_api_url(url),
        );
        let deployment = backend
            .deploy(&DeploySpec {
                name: "roko-worker-reviewer".to_string(),
                image: "roko-worker:latest".to_string(),
                env_vars: HashMap::new(),
                region: None,
            })
            .await?;
        let id = deployment.id.clone();
        let (_dir, state) = test_state(backend)?;
        state
            .deployments
            .write()
            .await
            .insert(id.clone(), deployment);

        let response = router(Arc::clone(&state))
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/deployments/{id}"))
                    .body(Body::empty())?,
            )
            .await?;
        let status = response.status();
        let body = json_body(response).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(
            railway.lock().expect("stand-in lock").services.is_empty(),
            "the worker's service is gone"
        );
        assert!(matches!(
            state.deployments.read().await[&id].status,
            DeploymentStatus::TornDown
        ));
        Ok(())
    }

    /// A Railway backend that calls the stand-in at `url` with `token`, in
    /// the stand-in's project and environment.
    fn railway_backend(token: &str, url: &str) -> crate::deploy::railway_api::RailwayApiBackend {
        crate::deploy::railway_api::RailwayApiBackend::new(
            token.to_string(),
            Some("project".to_string()),
            Some("environment".to_string()),
        )
        .with_api_url(url)
    }

    /// The worker `POST /api/deployments` asks a backend for.
    fn reviewer_worker() -> DeploySpec {
        DeploySpec {
            name: "roko-worker-reviewer".to_string(),
            image: "roko-worker:latest".to_string(),
            env_vars: HashMap::new(),
            region: None,
        }
    }

    /// `method uri`, with no body.
    fn bare_request(method: &str, uri: &str) -> Result<Request<Body>> {
        Request::builder()
            .method(method)
            .uri(uri)
            .body(Body::empty())
            .map_err(|err| anyhow!("failed to build {method} {uri}: {err}"))
    }

    /// Deploy a worker with `backend` into `state` as `create_deployment`
    /// leaves a deployment its request's own backend made: marked, holding
    /// that backend, and written to `deployments.json`. Its id.
    async fn deploy_with_own_backend(
        state: &Arc<AppState>,
        backend: Arc<dyn DeployBackend>,
    ) -> Result<String> {
        let mut deployment = backend.deploy(&reviewer_worker()).await?;
        deployment.own_backend = true;
        deployment.backend = Some(OwnBackend(backend));
        let id = deployment.id.clone();
        state
            .deployments
            .write()
            .await
            .insert(id.clone(), deployment);
        persist_deployments(state).await;
        Ok(id)
    }

    /// bug-5919a2: a teardown is written to `deployments.json`, so a serve
    /// that restarts reads the worker torn down, not live; and a DELETE of a
    /// torn-down deployment asks its backend nothing more.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_torn_down_deployment_stays_torn_down_after_a_reload()
    -> std::result::Result<(), Box<dyn Error>> {
        let (url, railway) = crate::deploy::railway_api::stand_in::spawn().await;
        let backend = Arc::new(railway_backend("serve-token", &url));
        let deployment = backend.deploy(&reviewer_worker()).await?;
        let id = deployment.id.clone();
        let (_dir, state) = test_state(backend)?;
        state
            .deployments
            .write()
            .await
            .insert(id.clone(), deployment);
        persist_deployments(&state).await;
        let uri = format!("/api/deployments/{id}");

        let response = router(Arc::clone(&state))
            .oneshot(bare_request("DELETE", &uri)?)
            .await?;
        assert_eq!(response.status(), StatusCode::OK);

        // A restart: serve reads its deployments from the file again.
        state.deployments.write().await.clear();
        load_persisted_deployments(&state).await;
        let status = state.deployments.read().await[&id].status.clone();
        assert!(
            matches!(status, DeploymentStatus::TornDown),
            "read back as {status:?}"
        );

        let again = router(Arc::clone(&state))
            .oneshot(bare_request("DELETE", &uri)?)
            .await?;
        let code = again.status();
        let body = json_body(again).await?;
        assert_eq!(code, StatusCode::OK, "{body}");
        assert_eq!(body["status"], "torn_down", "{body}");
        let deletes = railway
            .lock()
            .expect("stand-in lock")
            .operations
            .iter()
            .filter(|(operation, _)| operation == "ServiceDelete")
            .count();
        assert_eq!(deletes, 1, "the second DELETE asked Railway again");
        Ok(())
    }

    /// bug-6274fc: a worker deployed with a backend of its request's own,
    /// here the caller's own Railway token, has its logs read and is torn
    /// down with that backend; serve's own token is never sent.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_deployment_is_torn_down_with_the_backend_that_made_it()
    -> std::result::Result<(), Box<dyn Error>> {
        let (url, railway) = crate::deploy::railway_api::stand_in::spawn().await;
        let (_dir, state) = test_state(Arc::new(railway_backend("serve-token", &url)))?;
        let callers = Arc::new(railway_backend("caller-token", &url));
        let id = deploy_with_own_backend(&state, callers).await?;

        let logs = router(Arc::clone(&state))
            .oneshot(bare_request("GET", &format!("/api/deployments/{id}/logs"))?)
            .await?;
        let status = logs.status();
        let body = json_body(logs).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["logs"], json!([format!("{id} started")]), "{body}");

        let torn_down = router(Arc::clone(&state))
            .oneshot(bare_request("DELETE", &format!("/api/deployments/{id}"))?)
            .await?;
        let status = torn_down.status();
        let body = json_body(torn_down).await?;
        assert_eq!(status, StatusCode::OK, "{body}");

        let railway = railway.lock().expect("stand-in lock");
        assert!(
            railway.services.is_empty(),
            "the worker's service is gone: {railway:?}"
        );
        let asked: Vec<(&str, &str)> = railway
            .tokens
            .iter()
            .map(|(operation, token)| (operation.as_str(), token.as_str()))
            .collect();
        for operation in ["DeploymentLogs", "ServiceDelete"] {
            assert!(
                asked.contains(&(operation, "caller-token")),
                "{operation} with the caller's token: {asked:?}"
            );
        }
        assert!(
            asked.iter().all(|(_, token)| *token == "caller-token"),
            "serve's own token was sent: {asked:?}"
        );
        Ok(())
    }

    /// bug-6274fc: serve keeps a worker's own backend in memory only, so once
    /// it has restarted it refuses to tear the worker down or read its logs,
    /// rather than ask Railway with serve's own token.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_restarted_serve_refuses_a_worker_it_holds_no_backend_for()
    -> std::result::Result<(), Box<dyn Error>> {
        let (url, railway) = crate::deploy::railway_api::stand_in::spawn().await;
        let (_dir, state) = test_state(Arc::new(railway_backend("serve-token", &url)))?;
        let callers = Arc::new(railway_backend("caller-token", &url));
        let id = deploy_with_own_backend(&state, callers).await?;
        // A restart: serve reads its deployments from the file again.
        state.deployments.write().await.clear();
        load_persisted_deployments(&state).await;
        let asked = railway.lock().expect("stand-in lock").tokens.len();

        for (method, uri) in [
            ("GET", format!("/api/deployments/{id}/logs")),
            ("DELETE", format!("/api/deployments/{id}")),
        ] {
            let response = router(Arc::clone(&state))
                .oneshot(bare_request(method, &uri)?)
                .await?;
            let status = response.status();
            let body = json_body(response).await?;
            assert_eq!(status, StatusCode::CONFLICT, "{method} {uri}: {body}");
            assert!(body.to_string().contains("in memory only"), "{body}");
        }
        let after = railway.lock().expect("stand-in lock").tokens.len();
        assert_eq!(after, asked, "Railway was asked nothing more");
        let status = state.deployments.read().await[&id].status.clone();
        assert!(
            !matches!(status, DeploymentStatus::TornDown),
            "a refused teardown leaves the worker as it was: {status:?}"
        );
        Ok(())
    }
}
