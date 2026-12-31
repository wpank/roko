//! Pluggable deploy backends for creating worker instances.
//!
//! The [`DeployBackend`] trait abstracts over different deployment targets
//! (Railway's GraphQL API, manual Dockerfile bundles). The [`create_backend`]
//! factory reads config to pick the right implementation.
//!
//! A worker (`roko worker`) and whatever deploys or calls it share two secrets,
//! one per direction, both minted fresh for each worker at deploy time:
//!
//! - the callback token (`ROKO_WORKER_CALLBACK_TOKEN`), which the worker sends
//!   as `X-Roko-Worker-Token` with its result, and serve checks against the
//!   verifier it persists ([`Deployment::callback_token_hash`]);
//! - the task token ([`WORKER_TOKEN_ENV`]), which the caller sends as
//!   `Authorization: Bearer` with every `POST /task` and `GET /status`, and the
//!   worker checks ([`bearer_is_worker_token`]). Off loopback the worker does
//!   not start without one (SR2-01): its `/task` runs a plan, and the plan's
//!   verify commands, on the worker.
//!
//! Serve keeps the plaintext of both in memory only, never on disk.

pub mod manual;
pub mod railway_api;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// The variable `roko worker` reads its task token from.
///
/// Whatever deploys a worker sets it to a token of that worker's own
/// ([`mint_worker_token`]), so that one worker's token admits nobody to
/// another; whatever calls the worker sends it as `Authorization: Bearer
/// <token>`.
pub const WORKER_TOKEN_ENV: &str = "ROKO_WORKER_TOKEN";

/// A fresh worker task token: `rkwt_` and two random v4 UUIDs, 244 random bits.
#[must_use]
pub fn mint_worker_token() -> String {
    format!(
        "rkwt_{}{}",
        uuid::Uuid::new_v4().as_simple(),
        uuid::Uuid::new_v4().as_simple()
    )
}

/// Whether the `Authorization` header value `authorization` carries `expected`
/// as its bearer token, compared in constant time.
#[must_use]
pub fn bearer_is_worker_token(authorization: Option<&str>, expected: &str) -> bool {
    authorization
        .and_then(crate::routes::middleware::extract_bearer_token)
        .is_some_and(|supplied| {
            crate::routes::middleware::constant_time_eq(supplied.as_bytes(), expected.as_bytes())
        })
}

/// Specification for deploying a worker.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeploySpec {
    /// Human-readable service name.
    pub name: String,
    /// Docker image to deploy.
    pub image: String,
    /// Environment variables to set on the service.
    pub env_vars: HashMap<String, String>,
    /// Target region (optional).
    pub region: Option<String>,
}

/// Runtime configuration for cloud execution workers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudExecutionConfig {
    /// Workspace directory used for cloning and working copies.
    #[serde(default = "default_cloud_workspace_dir")]
    pub workspace_dir: PathBuf,
    /// GitHub token used for cloning and pushing.
    #[serde(default)]
    pub github_token: String,
    /// Maximum number of tasks to run in parallel.
    #[serde(default = "default_cloud_max_parallel")]
    pub max_parallel: usize,
    /// Cost budget in cents.
    #[serde(default = "default_cloud_cost_budget_cents")]
    pub cost_budget_cents: u64,
    /// Maximum allowed execution time in seconds.
    #[serde(default = "default_cloud_timeout_secs")]
    pub timeout_secs: u64,
}

fn default_cloud_workspace_dir() -> PathBuf {
    PathBuf::from("/tmp/roko-workspace")
}

const fn default_cloud_max_parallel() -> usize {
    2
}

const fn default_cloud_cost_budget_cents() -> u64 {
    5_000
}

const fn default_cloud_timeout_secs() -> u64 {
    3_600
}

impl Default for CloudExecutionConfig {
    fn default() -> Self {
        Self {
            workspace_dir: default_cloud_workspace_dir(),
            github_token: String::new(),
            max_parallel: default_cloud_max_parallel(),
            cost_budget_cents: default_cloud_cost_budget_cents(),
            timeout_secs: default_cloud_timeout_secs(),
        }
    }
}

/// A live or completed deployment.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Deployment {
    /// Unique deployment ID.
    pub id: String,
    /// Service name.
    pub name: String,
    /// Current status.
    pub status: DeploymentStatus,
    /// Public URL (available when Ready).
    pub url: Option<String>,
    /// When the deployment was created.
    pub created_at: DateTime<Utc>,
    /// The provider's service the deployment runs in, when its backend has
    /// one: the Railway service `serviceCreate` made, which tearing the
    /// deployment down deletes (bug-d42109). `None` for a backend without
    /// services, and in a record written without it, whose service the
    /// Railway backend looks up from the deployment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_id: Option<String>,
    /// Opaque control-plane ID used by the worker callback URL.
    ///
    /// This is generated before the backend starts the worker, unlike `id`,
    /// which is allocated by the deployment provider. It is not a credential.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_id: Option<String>,
    /// In-memory callback credential. The worker presents this token via
    /// `X-Roko-Worker-Token` when posting to the `/callback` endpoint.
    /// Never serialized to disk.
    #[serde(skip)]
    pub callback_token: Option<String>,
    /// SHA-256 verifier for `callback_token`.
    ///
    /// Persisting the verifier lets callbacks remain authenticated after a
    /// control-plane restart without persisting the bearer credential itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_token_hash: Option<String>,
    /// The worker's task token ([`WORKER_TOKEN_ENV`]), which serve sends as
    /// `Authorization: Bearer` with each task it proxies to the worker. Kept in
    /// memory only, never serialized: a serve that restarted since the deploy
    /// no longer holds it, and cannot proxy to that worker until it is
    /// redeployed.
    #[serde(skip)]
    pub task_token: Option<String>,
    /// Whether a backend of its request's own made the deployment (a
    /// `backend` the request named, or the caller's own Railway token)
    /// rather than serve's default. Only that backend tears it down or reads
    /// its logs (bug-6274fc), and serve keeps it in memory only
    /// ([`Self::backend`]), so a serve that has restarted since refuses both
    /// rather than use its default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own_backend: bool,
    /// The backend that made the deployment when [`Self::own_backend`],
    /// while the serve that made it runs. Never serialized: it may hold the
    /// caller's Railway token.
    #[serde(skip)]
    pub backend: Option<OwnBackend>,
}

/// The backend a [`Deployment`] made by a backend of its request's own keeps
/// in memory ([`Deployment::backend`]). Its `Debug` shows no credential.
#[derive(Clone)]
pub struct OwnBackend(pub Arc<dyn DeployBackend>);

impl std::fmt::Debug for OwnBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OwnBackend(..)")
    }
}

/// Status of a deployment.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DeploymentStatus {
    /// Service is being created.
    Creating,
    /// Image is being built.
    Building,
    /// Service is deploying.
    Deploying,
    /// Service is live and reachable.
    Ready {
        /// Public URL where the service is accessible.
        url: String,
    },
    /// Deployment failed.
    Failed {
        /// Human-readable failure reason.
        reason: String,
    },
    /// Service has been torn down.
    TornDown,
}

impl DeploymentStatus {
    /// Returns true if this is a terminal state.
    pub const fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Ready { .. } | Self::Failed { .. } | Self::TornDown
        )
    }
}

/// Abstraction over deployment targets.
#[async_trait]
pub trait DeployBackend: Send + Sync {
    /// Create and start a new deployment.
    async fn deploy(&self, spec: &DeploySpec) -> Result<Deployment>;

    /// Check the current status of a deployment.
    async fn status(&self, deployment_id: &str) -> Result<DeploymentStatus>;

    /// Tear down (delete) a deployment, given its record as serve keeps it.
    async fn teardown(&self, deployment: &Deployment) -> Result<()>;

    /// Fetch recent logs from a deployment.
    async fn logs(&self, deployment_id: &str, tail: usize) -> Result<Vec<String>>;
}

/// Factory function: create a deploy backend from config.
///
/// # Errors
///
/// Returns an error if `backend_name` is unknown, or if the `railway-api`
/// backend is selected without the required API token.
pub fn create_backend(
    backend_name: &str,
    api_token: Option<&str>,
    project_id: Option<&str>,
    environment_id: Option<&str>,
) -> Result<Box<dyn DeployBackend>> {
    match backend_name {
        "railway-api" => {
            let token = api_token
                .ok_or_else(|| anyhow::anyhow!("railway-api backend requires railway_api_token"))?;
            Ok(Box::new(railway_api::RailwayApiBackend::new(
                token.to_string(),
                project_id.map(str::to_owned),
                environment_id.map(str::to_owned),
            )))
        }
        "manual" | "" => Ok(Box::new(manual::ManualBackend::default())),
        other => anyhow::bail!(
            "unknown deploy backend: {other} (the backends are railway-api and manual)"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SR2-01: each worker gets a token of its own, and a caller is admitted
    /// only with that token as its bearer.
    #[test]
    fn a_worker_admits_only_its_own_bearer_token() {
        let token = mint_worker_token();
        assert!(
            token.starts_with("rkwt_") && token.len() == 5 + 64,
            "{token}"
        );
        assert_ne!(token, mint_worker_token(), "every worker gets its own");

        for admitted in [format!("Bearer {token}"), format!("bearer {token}")] {
            assert!(
                bearer_is_worker_token(Some(admitted.as_str()), &token),
                "{admitted}"
            );
        }
        for refused in [
            None,
            Some(String::new()),
            Some(token.clone()),
            Some("Bearer ".to_string()),
            Some(format!("Basic {token}")),
            Some(format!("Bearer {}", mint_worker_token())),
            Some(format!("Bearer {}", &token[..token.len() - 1])),
        ] {
            assert!(
                !bearer_is_worker_token(refused.as_deref(), &token),
                "{refused:?}"
            );
        }
    }

    /// bug-3e387f: serve offers the backends that can deploy a worker. The
    /// Railway CLI backend ran `railway service create` and `railway up
    /// --image`, which the Railway CLI does not have, and the Railway API
    /// backend makes the same deploys, so it is gone; asking for it says
    /// which backends there are.
    #[test]
    fn the_railway_cli_backend_is_not_offered() {
        let refused = create_backend("railway-cli", None, None, None)
            .err()
            .expect("the railway-cli backend is refused");
        assert_eq!(
            refused.to_string(),
            "unknown deploy backend: railway-cli (the backends are railway-api and manual)"
        );
        assert!(create_backend("manual", None, None, None).is_ok());
        assert!(create_backend("railway-api", Some("token"), Some("p"), Some("e")).is_ok());
    }

    /// bug-d42109: a deployment's record in `.roko/deployments.json` keeps
    /// the service it runs in, and a record without one still loads.
    #[test]
    fn a_deployment_record_keeps_its_service() {
        let record = serde_json::json!({
            "id": "dep-1",
            "name": "roko-worker-reviewer",
            "status": { "state": "creating" },
            "url": null,
            "created_at": "2026-12-30T09:00:00Z",
        });
        let without: Deployment = serde_json::from_value(record.clone()).expect("an older record");
        assert_eq!(without.service_id, None);
        assert!(
            serde_json::to_value(&without)
                .expect("serialize")
                .get("service_id")
                .is_none(),
            "no field for a record without a service"
        );

        let mut with = record;
        with["service_id"] = serde_json::json!("svc-1");
        let with: Deployment = serde_json::from_value(with).expect("a record with its service");
        let written = serde_json::to_value(&with).expect("serialize");
        assert_eq!(written["service_id"], "svc-1");
        let read: Deployment = serde_json::from_value(written).expect("read back");
        assert_eq!(read.service_id.as_deref(), Some("svc-1"));
    }

    #[test]
    fn cloud_execution_config_defaults_match_spec() {
        let cfg = CloudExecutionConfig::default();
        assert_eq!(cfg.workspace_dir, PathBuf::from("/tmp/roko-workspace"));
        assert!(cfg.github_token.is_empty());
        assert_eq!(cfg.max_parallel, 2);
        assert_eq!(cfg.cost_budget_cents, 5_000);
        assert_eq!(cfg.timeout_secs, 3_600);
    }
}
