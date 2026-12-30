//! `roko feed` -- inspect registered runtime feeds.
//!
//! The CLI queries a running `roko serve` instance for discovery, lifecycle,
//! and health. A serve that does not answer, or answers with an error, is a
//! failure the command reports ([`serve_not_running`], [`serve_refused`]),
//! except for `feed list`, a view that shows no feeds then and says why.

use anyhow::Result;
use clap::Subcommand;
use roko_cli::cli_output::CommandFailure;
use roko_core::feed::FeedRuntimeStatus;

use crate::*;

/// Feed management subcommands.
#[derive(Debug, Subcommand)]
pub enum FeedCmd {
    /// List all runtime feeds with their topics and status.
    List,
    /// Show detailed status for a specific feed.
    Status {
        /// Feed identifier to inspect (e.g. `file-watch-roko-dir`).
        id: String,
    },
    /// Start a discoverable runtime feed.
    Start { id: String },
    /// Stop a running feed.
    Stop { id: String },
    /// Show aggregate health for all discoverable feeds.
    Health,
    /// List feed types available to start.
    Discover,
    /// Search available feeds by id, name, description, or kind.
    Search { query: String },
}

pub(crate) async fn cmd_feed(cli: &Cli, cmd: FeedCmd) -> Result<i32> {
    match cmd {
        FeedCmd::List => cmd_list(cli).await,
        FeedCmd::Status { id } => cmd_status(cli, &id).await,
        FeedCmd::Start { id } => cmd_lifecycle(cli, "start", &id).await,
        FeedCmd::Stop { id } => cmd_lifecycle(cli, "stop", &id).await,
        FeedCmd::Health => cmd_health(cli).await,
        FeedCmd::Discover => cmd_discover(cli, None).await,
        FeedCmd::Search { query } => cmd_discover(cli, Some(&query)).await,
    }
}

async fn cmd_lifecycle(cli: &Cli, action: &str, id: &str) -> Result<i32> {
    let base = serve_base_url();
    let url = format!("{base}/api/feeds/{action}/{id}");
    match reqwest::Client::new().post(url).send().await {
        Ok(response) if response.status().is_success() => {
            let status: FeedRuntimeStatus = response.json().await?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                println!(
                    "{} feed '{}' ({})",
                    if action == "start" {
                        "started"
                    } else {
                        "stopped"
                    },
                    status.id,
                    status.topic
                );
            }
            Ok(EXIT_SUCCESS)
        }
        Ok(response) => Err(serve_refused(response).await),
        Err(_) => Err(serve_not_running(&base)),
    }
}

async fn cmd_health(cli: &Cli) -> Result<i32> {
    let base = serve_base_url();
    let url = format!("{base}/api/feeds/health");
    match reqwest::get(url).await {
        Ok(response) if response.status().is_success() => {
            let statuses: Vec<FeedRuntimeStatus> = response.json().await?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&statuses)?);
            } else {
                println!(
                    "{:<28} {:<13} {:>10} {:>10}",
                    "FEED", "STATUS", "PULSES", "RATE"
                );
                println!("{}", "-".repeat(66));
                for status in statuses {
                    println!(
                        "{:<28} {:<13} {:>10} {:>8.2} Hz",
                        status.id,
                        if status.connected {
                            "connected"
                        } else if status.error.is_some() {
                            "degraded"
                        } else {
                            "stopped"
                        },
                        status.pulses_produced,
                        status.rate_hz
                    );
                }
            }
            Ok(EXIT_SUCCESS)
        }
        Ok(response) => Err(serve_refused(response).await),
        Err(_) => Err(serve_not_running(&base)),
    }
}

async fn cmd_discover(cli: &Cli, query: Option<&str>) -> Result<i32> {
    let base = serve_base_url();
    let client = reqwest::Client::new();
    let request = if let Some(query) = query {
        client
            .get(format!("{base}/api/feeds/search"))
            .query(&[("q", query)])
    } else {
        client.get(format!("{base}/api/feeds/discover"))
    };
    match request.send().await {
        Ok(response) if response.status().is_success() => {
            let feeds: Vec<roko_core::FeedInfo> = response.json().await?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&feeds)?);
            } else {
                println!("{:<28} {:<12} {}", "ID", "KIND", "DESCRIPTION");
                println!("{}", "-".repeat(80));
                for feed in feeds {
                    println!(
                        "{:<28} {:<12} {}",
                        feed.id,
                        format!("{:?}", feed.kind),
                        feed.description
                    );
                }
            }
            Ok(EXIT_SUCCESS)
        }
        Ok(response) => Err(serve_refused(response).await),
        Err(_) => Err(serve_not_running(&base)),
    }
}

/// The failure of a command whose roko serve, at `base`, does not answer.
fn serve_not_running(base: &str) -> anyhow::Error {
    CommandFailure::system(format!("roko serve is not running at {base}"))
        .with_hint("start it with `roko serve`")
        .with_code("serve_not_running")
        .into()
}

/// The failure of a command roko serve answered with an error: the serve's
/// own message when it sent one (`{"message": …}`), and its status in the
/// details. A 4xx is a refusal of the request (exit 1), anything else a
/// server error (exit 2).
async fn serve_refused(response: reqwest::Response) -> anyhow::Error {
    let status = response.status();
    let message = response
        .json::<serde_json::Value>()
        .await
        .ok()
        .and_then(|body| {
            body.get("message")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| format!("roko serve answered {status}"));
    let failure = if status.is_client_error() {
        CommandFailure::new(message)
    } else {
        CommandFailure::system(message)
    };
    failure
        .with_details(serde_json::json!({ "status": status.as_u16() }))
        .into()
}

/// Resolve the roko serve base URL from the environment or default.
fn serve_base_url() -> String {
    std::env::var("ROKO_SERVE_URL")
        .unwrap_or_else(|_| "http://localhost:6677".to_string())
        .trim_end_matches('/')
        .to_string()
}

/// Lightweight summary for list output (mirrors the runtime status JSON).
#[derive(Debug, serde::Deserialize)]
struct FeedSummary {
    id: String,
    topic: String,
    kind: String,
    connected: bool,
    #[serde(default)]
    pulses_produced: u64,
}

async fn cmd_list(cli: &Cli) -> Result<i32> {
    let base = serve_base_url();
    let url = format!("{base}/api/feeds/runtime");

    match reqwest::get(&url).await {
        Ok(resp) if resp.status().is_success() => {
            let feeds: Vec<FeedSummary> = resp.json().await.unwrap_or_default();

            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "feeds": feeds.iter().map(|f| serde_json::json!({
                            "id": f.id,
                            "topic": f.topic,
                            "kind": f.kind,
                            "connected": f.connected,
                            "pulses_produced": f.pulses_produced,
                        })).collect::<Vec<_>>(),
                        "total": feeds.len(),
                        "serve_running": true,
                    }))?
                );
            } else {
                println!(
                    "{:<24} {:<32} {:<10} {}",
                    "ID", "TOPIC", "KIND", "CONNECTED"
                );
                println!("{}", "-".repeat(80));

                for f in &feeds {
                    println!(
                        "{:<24} {:<32} {:<10} {}",
                        f.id,
                        f.topic,
                        f.kind,
                        if f.connected { "yes" } else { "no" }
                    );
                }
                if feeds.is_empty() {
                    println!("(no feeds registered)");
                }
            }
        }
        Ok(resp) => return Err(serve_refused(resp).await),
        // A view with nothing to show: the runtime feeds live in the serve.
        Err(_) => {
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({"feeds": [], "total": 0, "serve_running": false})
                );
            } else {
                println!("(roko serve is not running; no live feed data available)");
                println!("Start the server with: roko serve");
            }
        }
    }

    Ok(EXIT_SUCCESS)
}

async fn cmd_status(cli: &Cli, id: &str) -> Result<i32> {
    let base = serve_base_url();
    let url = format!("{base}/api/feeds/runtime/{id}");

    match reqwest::get(&url).await {
        Ok(resp) if resp.status().is_success() => {
            let status: FeedRuntimeStatus = resp.json().await?;

            if cli.json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                println!("Feed: {}", status.id);
                println!("  topic:            {}", status.topic);
                println!("  kind:             {}", status.kind);
                println!("  connected:        {}", status.connected);
                println!("  rate_hz:          {:.2}", status.rate_hz);
                println!("  pulses_produced:  {}", status.pulses_produced);
                if let Some(ms) = status.last_update_ms {
                    println!("  last_update_ms:   {ms}");
                }
                if let Some(err) = &status.error {
                    println!("  error:            {err}");
                }
            }
            Ok(EXIT_SUCCESS)
        }
        Ok(resp) if resp.status().as_u16() == 404 => {
            Err(CommandFailure::new(format!("feed '{id}' not found"))
                .with_hint("run `roko feed list` to see the running feeds")
                .with_code("not_found")
                .into())
        }
        Ok(resp) => Err(serve_refused(resp).await),
        Err(_) => Err(serve_not_running(&base)),
    }
}
