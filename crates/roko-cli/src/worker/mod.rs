//! Worker mode: thin HTTP server that executes agent templates.
//!
//! Started by `roko worker`, typically inside a deployed container.
//! Reads its configuration from environment variables:
//! - `ROKO_TEMPLATE_JSON`: Base64-encoded [`AgentTemplate`] JSON
//! - `ROKO_WORKER_TOKEN`: the task token `POST /task` and `GET /status` need
//!   as `Authorization: Bearer <token>`
//! - `ROKO_CONTROL_PLANE_URL`: Optional callback URL for result reporting
//! - `ROKO_DEPLOYMENT_ID`: Opaque callback-routing identifier
//! - `ROKO_WORKER_CALLBACK_TOKEN`: Shared secret sent as `X-Roko-Worker-Token` on callbacks
//! - `ROKO_WORKER_WORKSPACE_DIR`, `ROKO_WORKER_GITHUB_MCP_COMMAND`,
//!   `ROKO_WORKER_GITHUB_MCP_ARGS`, `ROKO_WORKER_GITHUB_TOKEN`: what the
//!   `code-implementer` template's cloud flow uses ([`cloud::CloudSettings`])
//! - `PORT`: Listen port (Railway injects this)
//!
//! A task runs a plan on the worker, and the plan's authored verify commands
//! run there, with the worker's provider keys within reach. So the worker is
//! closed by default (SR2-01): off loopback it does not start without a task
//! token, and its `/task` and `/status` admit only a caller that sends it
//! ([`handler::build_router`]); `/health` stays open for the platform's health
//! check. On loopback it may run without one, for local use, and its startup
//! line says that any local caller is then admitted. A task's params name its
//! work, never a command or a path: those come from the worker's own
//! environment.

pub mod cloud;
pub mod handler;

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use tokio::net::TcpListener;
use tracing::info;

use crate::serve::deploy::WORKER_TOKEN_ENV;
use crate::serve::templates::AgentTemplate;

/// Shared state for the worker server.
pub struct WorkerState {
    /// The decoded agent template.
    pub template: AgentTemplate,
    /// Optional control plane URL for callbacks.
    pub control_plane_url: Option<String>,
    /// Opaque callback-routing ID supplied by the control plane.
    pub deployment_id: Option<String>,
    /// Shared secret sent as `X-Roko-Worker-Token` with every callback request.
    /// Validated by the control plane's `receive_callback` handler.
    pub callback_token: Option<String>,
    /// The bearer token `POST /task` and `GET /status` need. `None` only on a
    /// loopback address (`listener_task_token`), where every local caller is
    /// admitted.
    pub task_token: Option<String>,
    /// What the worker's own environment sets for the cloud flow.
    pub cloud: cloud::CloudSettings,
    /// Server start time.
    pub started_at: std::time::Instant,
    /// Last task status (for /status endpoint).
    pub last_task: tokio::sync::RwLock<Option<handler::TaskResult>>,
}

/// Entry point for `roko worker`: serve the template on `bind`, at `port`
/// unless `PORT` names another.
///
/// # Errors
///
/// Fails when the template variable is missing or malformed, when the address
/// cannot be bound, or when it is not loopback and no task token is set.
pub async fn run_worker(bind: &str, port: u16) -> Result<()> {
    // Decode template from env
    let template_b64 =
        std::env::var("ROKO_TEMPLATE_JSON").context("ROKO_TEMPLATE_JSON env var is required")?;
    let template_bytes = BASE64
        .decode(template_b64.as_bytes())
        .context("ROKO_TEMPLATE_JSON is not valid base64")?;
    let template: AgentTemplate = serde_json::from_slice(&template_bytes)
        .context("ROKO_TEMPLATE_JSON does not contain valid AgentTemplate JSON")?;

    info!(template = %template.name, "decoded agent template");

    // PORT env overrides the arg (Railway injects PORT)
    let effective_port = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(port);

    // The address the listener got, not the one asked for, decides whether a
    // task token is needed: `localhost` may resolve to anything.
    let listener = TcpListener::bind((bind, effective_port))
        .await
        .with_context(|| format!("bind worker address {bind}:{effective_port}"))?;
    let local = listener.local_addr().context("read the worker's address")?;
    let task_token = listener_task_token(local, nonempty_env(WORKER_TOKEN_ENV))?;

    let cloud = cloud::CloudSettings::from_env();
    if template.name == "code-implementer" {
        if cloud.github_token.is_some() {
            info!("a task that carries no github_token uses the worker's ROKO_WORKER_GITHUB_TOKEN");
        } else {
            info!("a task must carry github_token: the worker has no ROKO_WORKER_GITHUB_TOKEN");
        }
    }

    let line = startup_line(local, &template.name, task_token.is_some());
    let state = Arc::new(WorkerState {
        template,
        control_plane_url: std::env::var("ROKO_CONTROL_PLANE_URL").ok(),
        deployment_id: std::env::var("ROKO_DEPLOYMENT_ID").ok(),
        callback_token: std::env::var("ROKO_WORKER_CALLBACK_TOKEN").ok(),
        task_token,
        cloud,
        started_at: std::time::Instant::now(),
        last_task: tokio::sync::RwLock::new(None),
    });

    let app = handler::build_router(state);
    // Printed, so it shows whatever the log filter, and logged.
    println!("{line}");
    info!("{line}");

    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            info!("worker shutting down");
        })
        .await
        .context("worker server error")?;

    Ok(())
}

/// `name`'s value, unless it is unset or blank.
fn nonempty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

/// The task token a worker listening on `local` requires: `task_token`.
/// Off loopback there must be one; on loopback there may be none, and then
/// every local caller is admitted.
fn listener_task_token(local: SocketAddr, task_token: Option<String>) -> Result<Option<String>> {
    if task_token.is_none() && !local.ip().is_loopback() {
        bail!(
            "roko worker will not listen on {local} without a task token: anyone who reaches it \
             could run tasks. Set {WORKER_TOKEN_ENV} (roko deploy sets one for each worker it \
             starts), or pass --bind 127.0.0.1 to run on loopback without one"
        );
    }
    Ok(task_token)
}

/// The line the worker prints when it starts: where it listens, its
/// template, and whether a caller of `POST /task` and `GET /status` needs the
/// task token. It never holds the token.
fn startup_line(local: SocketAddr, template: &str, needs_token: bool) -> String {
    let access = if needs_token {
        format!(
            "POST /task and GET /status need {WORKER_TOKEN_ENV} as Authorization: Bearer <token>"
        )
    } else {
        format!(
            "no {WORKER_TOKEN_ENV}: POST /task and GET /status admit every caller on this \
             machine (loopback only)"
        )
    };
    format!("roko worker listening on http://{local} (template {template}); {access}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SR2-01: off loopback the worker does not start without a task token;
    /// on loopback it may.
    #[test]
    fn the_worker_needs_a_task_token_off_loopback() {
        for public in ["0.0.0.0:8080", "[::]:8080", "203.0.113.7:8080"] {
            let local = public.parse().expect("address");
            let error = listener_task_token(local, None)
                .expect_err(public)
                .to_string();
            assert!(
                error.contains("ROKO_WORKER_TOKEN") && error.contains("--bind 127.0.0.1"),
                "{error}"
            );
            let token = listener_task_token(local, Some("rkwt_t".to_string())).expect(public);
            assert_eq!(token.as_deref(), Some("rkwt_t"));
        }
        for loopback in ["127.0.0.1:8080", "[::1]:8080"] {
            let local = loopback.parse().expect("address");
            assert_eq!(listener_task_token(local, None).expect(loopback), None);
        }
    }

    /// The startup line says whether a caller needs the token.
    #[test]
    fn the_startup_line_says_whether_tasks_need_the_token() {
        let open = startup_line(
            "127.0.0.1:8080".parse().expect("address"),
            "code-implementer",
            false,
        );
        assert!(
            open.contains("http://127.0.0.1:8080") && open.contains("no ROKO_WORKER_TOKEN"),
            "{open}"
        );
        let closed = startup_line(
            "0.0.0.0:8080".parse().expect("address"),
            "code-implementer",
            true,
        );
        assert!(
            closed.contains("Authorization: Bearer") && closed.contains("ROKO_WORKER_TOKEN"),
            "{closed}"
        );
    }
}
