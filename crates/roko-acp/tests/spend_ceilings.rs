#![cfg(unix)]

//! gap-027d52, bug-219ca7, bug-6e4288: an ACP prompt is held to the workspace's daily
//! ceiling (`[budget] max_daily_usd`) and to its session's cap (`[budget]
//! max_session_usd`) before its model is called; `max_plan_usd` caps plans
//! only.
//!
//! The provider is a fake Claude CLI that logs each call.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use roko_acp::bridge_events::handle_session_prompt;
use roko_acp::session::AcpSession;
use roko_acp::transport::StdioTransport;
use roko_acp::types::{ContentBlock, SessionNewParams, SessionPromptParams};
use roko_core::ProviderKind;
use roko_core::config::schema::{ModelProfile, ProviderConfig, RokoConfig};
use tokio::io::{AsyncBufReadExt, BufReader, DuplexStream, duplex};
use tokio::time::timeout;

/// A fake Claude CLI `dir/claude` that appends a line to `dir/claude.calls`
/// and answers "hello" at $0.06: 10,000 input and 2,000 output tokens of
/// `claude-sonnet-4-6`.
fn fake_claude(dir: &Path) -> PathBuf {
    let script = dir.join("claude");
    let calls = dir.join("claude.calls");
    let assistant = serde_json::json!({
        "type": "assistant",
        "message": {"content": [{"type": "text", "text": "hello"}]},
    });
    let result = serde_json::json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "result": "hello",
        "model": "claude-sonnet-4-6",
        "total_cost_usd": 0.06,
        "usage": {"input_tokens": 10_000, "output_tokens": 2_000},
    });
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\ncat >/dev/null\necho call >> '{}'\ncat <<'JSON'\n{assistant}\n{result}\n\
             JSON\n",
            calls.display()
        ),
    )
    .expect("write fake provider");
    let mut permissions = std::fs::metadata(&script)
        .expect("fake provider metadata")
        .permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&script, permissions).expect("make fake provider executable");
    script
}

fn calls(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("claude.calls"))
        .unwrap_or_default()
        .lines()
        .count()
}

/// A workspace with `budget`'s `[budget]` lines, whose model, `work`, runs
/// on the fake Claude CLI. Its costs log holds one call today that cost
/// `spent_today_usd`.
fn workspace(budget: &str, spent_today_usd: f64) -> (tempfile::TempDir, RokoConfig) {
    let workspace = tempfile::tempdir().expect("workspace");
    let dir = workspace.path();
    let learn = dir.join(".roko").join("learn");
    std::fs::create_dir_all(&learn).expect("create .roko/learn");
    if spent_today_usd > 0.0 {
        // Today's and tomorrow's: the prompt reads the clock's day, which may
        // be tomorrow by then (CONTRIBUTING, "The clock").
        let now = chrono::Utc::now();
        let rows = [now, now + chrono::Duration::days(1)]
            .iter()
            .map(|at| {
                serde_json::json!({
                    "timestamp": at.to_rfc3339(),
                    "model": "claude-sonnet-4-6", "provider": "claude_cli",
                    "role": "implementer", "plan_id": "earlier-plan", "task_id": "T1",
                    "complexity_band": "focused", "input_tokens": 1000, "output_tokens": 200,
                    "cached_tokens": 0, "cost_usd": spent_today_usd, "duration_ms": 1000,
                    "success": true, "session_id": "", "priced": true,
                })
                .to_string()
                    + "\n"
            })
            .collect::<String>();
        std::fs::write(learn.join("costs.jsonl"), rows).expect("costs log");
    }
    let script = fake_claude(dir);
    let mut config =
        RokoConfig::from_toml(&format!("[budget]\n{budget}\n")).expect("parse [budget]");
    config.providers.clear();
    config.models.clear();
    config.providers.insert(
        "work-cli".to_string(),
        ProviderConfig {
            kind: ProviderKind::ClaudeCli,
            command: Some(script.display().to_string()),
            ..ProviderConfig::default()
        },
    );
    config.models.insert(
        "work".to_string(),
        ModelProfile {
            provider: "work-cli".to_string(),
            slug: "claude-sonnet-4-6".to_string(),
            context_window: 200_000,
            ..ModelProfile::default()
        },
    );
    config.agent.default_model = "work".to_string();
    config.routing.disabled_providers = vec!["anthropic".to_string()];
    (workspace, config)
}

fn session(config: &RokoConfig) -> AcpSession {
    let mut session = AcpSession::new_with_config(
        SessionNewParams {
            session_name: Some("capped".to_string()),
            client_capabilities: None,
            model: None,
            provider: None,
            effort: None,
            mcp_servers: Vec::new(),
        },
        config,
    );
    session.config_state.agent_mode = roko_acp::AcpMode::Code;
    session.config_state.model = "work".to_string();
    session.config_state.workflow = "none".to_string();
    session.config_state.model_selection_explicit = true;
    session
}

/// Everything the editor was sent for one prompt in `session`, and the
/// prompt's error, if it failed.
async fn prompt(dir: &Path, config: &RokoConfig, session: &mut AcpSession) -> String {
    let (client_to_server, server_reader) = duplex(64 * 1024);
    let (server_writer, client_from_server) = duplex(64 * 1024);
    let _client_input = client_to_server;
    let mut transport = StdioTransport::from_io(server_reader, server_writer);
    let session_id = session.session_id.clone();
    let outcome = handle_session_prompt(
        &mut transport,
        session,
        SessionPromptParams {
            session_id,
            prompt: vec![ContentBlock::Text {
                text: "Say hello.".to_string(),
            }],
            include_context: false,
        },
        dir,
        config,
    )
    .await;
    drop(transport);
    let mut sent = read_all(client_from_server).await;
    if let Err(error) = outcome {
        sent.push_str(&format!("\nprompt error: {error}"));
    }
    sent
}

async fn read_all(output: DuplexStream) -> String {
    let mut reader = BufReader::new(output);
    let mut sent = String::new();
    loop {
        let mut line = String::new();
        match timeout(Duration::from_millis(500), reader.read_line(&mut line)).await {
            Ok(Ok(0) | Err(_)) | Err(_) => break,
            Ok(Ok(_)) => sent.push_str(&line),
        }
    }
    sent
}

/// bug-219ca7: once today's spend reaches `budget.max_daily_usd`, a prompt is
/// refused before its model is called.
#[tokio::test]
async fn a_spent_day_refuses_an_acp_prompt() {
    let (workspace, config) = workspace("max_daily_usd = 1.0", 1.0);
    let dir = workspace.path();
    let mut session = session(&config);

    let sent = prompt(dir, &config, &mut session).await;

    assert!(sent.contains("budget.max_daily_usd"), "{sent}");
    assert_eq!(calls(dir), 0, "the model was never called: {sent}");
}

/// gap-027d52, bug-6e4288: `budget.max_session_usd` caps the session: the prompt that
/// spends it runs, the next is refused before its model is called, and the
/// day's costs log holds what the first one spent.
#[tokio::test]
async fn an_acp_session_stops_at_its_session_cap() {
    let (workspace, config) = workspace("max_session_usd = 0.05", 0.0);
    let dir = workspace.path();
    let mut session = session(&config);

    let first = prompt(dir, &config, &mut session).await;
    assert!(first.contains("hello"), "{first}");
    let second = prompt(dir, &config, &mut session).await;

    assert!(second.contains("budget.max_session_usd"), "{second}");
    assert_eq!(calls(dir), 1, "only the first prompt called the model");
    let costs = std::fs::read_to_string(dir.join(".roko/learn/costs.jsonl"))
        .expect("the first prompt's cost row");
    assert!(
        costs.lines().any(|line| line.contains("\"role\":\"acp\"")),
        "{costs}"
    );
}

/// gap-027d52: `budget.max_plan_usd` no longer caps an ACP session, and a
/// session whose config relied on it says so once, at its start.
#[tokio::test]
async fn max_plan_usd_caps_plans_only_and_an_acp_session_says_so() {
    let (workspace, config) = workspace("max_plan_usd = 0.05", 0.0);
    let dir = workspace.path();
    let mut session = session(&config);
    let notes = session.warnings.join("\n");
    assert!(
        notes.contains("budget.max_plan_usd") && notes.contains("budget.max_session_usd"),
        "{notes}"
    );

    prompt(dir, &config, &mut session).await;
    let second = prompt(dir, &config, &mut session).await;

    assert!(second.contains("hello"), "{second}");
    assert_eq!(calls(dir), 2, "the plan cap does not cap the session");
}
