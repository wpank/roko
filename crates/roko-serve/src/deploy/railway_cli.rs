//! Railway CLI deploy backend.
//!
//! Implements [`DeployBackend`] by shelling out to the `railway` CLI tool.
//! Useful when the user has the Railway CLI installed and authenticated.
//!
//! A worker's variables are its secrets: its task and callback tokens, and
//! the provider key serve forwards. So no value is ever an argument of
//! `railway`, which every user of the machine can read (`ps`) and which this
//! backend's debug log and errors repeat: each variable is set with
//! `railway variable set <KEY> --stdin`, its value written to the CLI's
//! stdin, which the CLI reads to the end (one key per call; a trailing
//! newline is dropped, an empty value refused).

use std::process::Stdio;

use anyhow::{Context, Result};
use async_trait::async_trait;
use chrono::Utc;
use serde_json::Value;
use tokio::io::AsyncWriteExt as _;
use tokio::process::Command;
use tracing::{debug, info};

use super::{DeployBackend, DeploySpec, Deployment, DeploymentStatus};

/// Deploy backend that shells out to the `railway` CLI.
pub struct RailwayCliBackend {
    /// The program run as the Railway CLI: `railway`, from `PATH`.
    program: String,
    project_id: Option<String>,
    environment_id: Option<String>,
}

impl RailwayCliBackend {
    /// Create a new Railway CLI backend with optional project/environment IDs.
    pub fn new(project_id: Option<String>, environment_id: Option<String>) -> Self {
        Self {
            program: "railway".to_string(),
            project_id,
            environment_id,
        }
    }

    /// Run `railway <args>`, with `input` on its stdin when given, and return
    /// its stdout. `args` never hold a secret: the debug log and the error
    /// repeat them.
    async fn railway_cmd(&self, args: &[&str], input: Option<&str>) -> Result<String> {
        let mut cmd = Command::new(&self.program);
        cmd.args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(ref pid) = self.project_id {
            cmd.env("RAILWAY_PROJECT_ID", pid);
        }
        if let Some(ref eid) = self.environment_id {
            cmd.env("RAILWAY_ENVIRONMENT_ID", eid);
        }

        debug!(args = ?args, "running railway CLI");

        let mut child = cmd.spawn().context("failed to run railway CLI")?;
        let stdin = child.stdin.take();
        // Written while the output is read. A CLI that exits without reading
        // closes the pipe; its exit status says why.
        let write = async move {
            if let (Some(input), Some(mut stdin)) = (input, stdin) {
                let _ = stdin.write_all(input.as_bytes()).await;
            }
        };
        let ((), output) = tokio::join!(write, child.wait_with_output());
        let output = output.context("failed to run railway CLI")?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            anyhow::bail!("railway {} failed: {stderr}", args.join(" "));
        }

        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
}

#[async_trait]
impl DeployBackend for RailwayCliBackend {
    async fn deploy(&self, spec: &DeploySpec) -> Result<Deployment> {
        // Create service
        let create_out = self
            .railway_cmd(&["service", "create", "--name", &spec.name, "--json"], None)
            .await
            .context("railway service create failed")?;

        let create_json: Value = serde_json::from_str(&create_out)
            .unwrap_or_else(|_| serde_json::json!({ "id": create_out.trim() }));

        let service_id = create_json["id"]
            .as_str()
            .unwrap_or_else(|| create_out.trim())
            .to_string();

        info!(%service_id, name = %spec.name, "created Railway service via CLI");

        // Each value on the CLI's stdin, never among its arguments.
        for (key, value) in &spec.env_vars {
            self.railway_cmd(
                &["variable", "set", key, "--stdin", "--service", &service_id],
                Some(value),
            )
            .await
            .with_context(|| format!("failed to set variable {key}"))?;
        }

        // Deploy with image
        self.railway_cmd(
            &[
                "up",
                "--image",
                &spec.image,
                "--service",
                &service_id,
                "--detach",
            ],
            None,
        )
        .await
        .context("railway up failed")?;

        Ok(Deployment {
            id: service_id,
            name: spec.name.clone(),
            status: DeploymentStatus::Creating,
            url: None,
            created_at: Utc::now(),
            callback_id: None,
            callback_token: None,
            callback_token_hash: None,
            task_token: None,
        })
    }

    async fn status(&self, deployment_id: &str) -> Result<DeploymentStatus> {
        let out = self
            .railway_cmd(&["status", "--service", deployment_id, "--json"], None)
            .await?;

        let json: Value = serde_json::from_str(&out)?;
        let status_str = json["status"].as_str().unwrap_or("UNKNOWN");

        match status_str {
            "SUCCESS" | "READY" | "RUNNING" => {
                let url = json["url"]
                    .as_str()
                    .map(|u| {
                        if u.starts_with("http") {
                            u.to_string()
                        } else {
                            format!("https://{u}")
                        }
                    })
                    .unwrap_or_default();
                Ok(DeploymentStatus::Ready { url })
            }
            "BUILDING" => Ok(DeploymentStatus::Building),
            "CRASHED" | "FAILED" => Ok(DeploymentStatus::Failed {
                reason: format!("Railway service {status_str}"),
            }),
            "REMOVED" => Ok(DeploymentStatus::TornDown),
            // DEPLOYING, INITIALIZING, and any unknown status
            _ => Ok(DeploymentStatus::Deploying),
        }
    }

    async fn teardown(&self, deployment_id: &str) -> Result<()> {
        self.railway_cmd(
            &["service", "delete", "--service", deployment_id, "--yes"],
            None,
        )
        .await
        .context("railway service delete failed")?;
        info!(%deployment_id, "torn down Railway service via CLI");
        Ok(())
    }

    async fn logs(&self, deployment_id: &str, tail: usize) -> Result<Vec<String>> {
        let out = self
            .railway_cmd(
                &[
                    "logs",
                    "--service",
                    deployment_id,
                    "--lines",
                    &tail.to_string(),
                ],
                None,
            )
            .await?;
        Ok(out.lines().map(String::from).collect())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::deploy::WORKER_TOKEN_ENV;

    /// A stand-in `railway`: it writes each command line it is run with to
    /// `argv.log` beside itself, and for `variable set <KEY>` also
    /// `<KEY>=<what it read on stdin>` to `stdin.log`; `service create`
    /// answers with a service id.
    #[cfg(unix)]
    const STAND_IN_RAILWAY: &str = r#"#!/bin/sh
here=$(dirname "$0")
printf '%s\n' "$*" >> "$here/argv.log"
case "$1 $2" in
  "service create") printf '%s\n' '{"id":"svc-1"}' ;;
  "variable set") { printf '%s=' "$3"; cat; printf '\n'; } >> "$here/stdin.log" ;;
esac
"#;

    /// The deploy's variables, the worker's task token and serve's provider
    /// key among them, reach `railway variable set` on its stdin (`--stdin`),
    /// never in its arguments, which every user of the machine can read
    /// (`ps`) and which the backend's error and debug log repeat.
    #[cfg(unix)]
    #[tokio::test]
    async fn deploy_variables_reach_railway_on_stdin_not_in_its_arguments() {
        use std::os::unix::fs::PermissionsExt as _;

        const TASK_TOKEN: &str = "rkwt_railwaycliargvcanary0123456789";
        const PROVIDER_KEY: &str = "sk-ant-railwaycliargvcanary0123456789";
        let dir = tempfile::tempdir().expect("tempdir");
        let railway = dir.path().join("railway");
        std::fs::write(&railway, STAND_IN_RAILWAY).expect("stand-in railway");
        std::fs::set_permissions(&railway, std::fs::Permissions::from_mode(0o755))
            .expect("stand-in mode");
        let backend = RailwayCliBackend {
            program: railway.display().to_string(),
            project_id: None,
            environment_id: None,
        };
        let spec = DeploySpec {
            name: "roko-worker-code-implementer".to_string(),
            image: "ghcr.io/acme/roko-worker:1".to_string(),
            env_vars: HashMap::from([
                (WORKER_TOKEN_ENV.to_string(), TASK_TOKEN.to_string()),
                ("ANTHROPIC_API_KEY".to_string(), PROVIDER_KEY.to_string()),
                ("ROKO_DEPLOYMENT_ID".to_string(), "dep-1".to_string()),
            ]),
            region: None,
        };

        let deployment = backend.deploy(&spec).await.expect("deploy");
        assert_eq!(deployment.id, "svc-1");

        let argv = std::fs::read_to_string(dir.path().join("argv.log")).expect("argv log");
        for secret in [TASK_TOKEN, PROVIDER_KEY] {
            assert!(
                !argv.contains(secret),
                "railway's arguments hold a secret:\n{argv}"
            );
        }
        let mut sets: Vec<&str> = argv
            .lines()
            .filter(|line| line.starts_with("variable set "))
            .collect();
        sets.sort_unstable();
        assert_eq!(
            sets,
            [
                "variable set ANTHROPIC_API_KEY --stdin --service svc-1",
                "variable set ROKO_DEPLOYMENT_ID --stdin --service svc-1",
                "variable set ROKO_WORKER_TOKEN --stdin --service svc-1",
            ]
        );
        let read = std::fs::read_to_string(dir.path().join("stdin.log")).expect("stdin log");
        let mut read: Vec<&str> = read.lines().collect();
        read.sort_unstable();
        assert_eq!(
            read,
            [
                format!("ANTHROPIC_API_KEY={PROVIDER_KEY}"),
                "ROKO_DEPLOYMENT_ID=dep-1".to_string(),
                format!("{WORKER_TOKEN_ENV}={TASK_TOKEN}"),
            ]
        );
    }
}
