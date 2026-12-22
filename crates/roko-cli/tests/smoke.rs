//! Smoke tests for the CLAUDE.md status-table claims covered by UX44.

mod common;

use std::fs;
use std::time::Duration;

use common::*;
use roko_agent::claude_cli_agent::build_settings_json;
use roko_agent::provider::claude_cli::ClaudeCliAdapter;
use roko_agent::provider::{AgentOptions, ProviderAdapter};
use roko_agent_server::AgentServer;
use roko_compose::{RoleSystemPromptSpec, TaskContext};
use roko_core::agent::ProviderKind;
use roko_core::config::DEFAULT_TTFT_TIMEOUT_MS;
use roko_core::config::schema::{ModelProfile, ProviderConfig};
use roko_core::{AgentRole, Body, Context, Kind, Signal};
use tempfile::TempDir;

fn prompt(text: &str) -> Signal {
    Signal::builder(Kind::Prompt).body(Body::text(text)).build()
}

fn claude_model() -> ModelProfile {
    ModelProfile {
        provider: "claude_cli".to_string(),
        slug: "claude-sonnet-4-6".to_string(),
        context_window: 200_000,
        max_output: Some(8_192),
        supports_tools: true,
        supports_thinking: false,
        supports_vision: false,
        supports_web_search: false,
        supports_mcp_tools: false,
        supports_partial: false,
        supports_grounding: false,
        supports_code_execution: false,
        supports_caching: false,
        provider_routing: None,
        tool_format: "anthropic_blocks".to_string(),
        cost_input_per_m: None,
        cost_output_per_m: None,
        cost_input_per_m_high: None,
        cost_output_per_m_high: None,
        cost_cache_read_per_m: None,
        cost_cache_write_per_m: None,
        thinking_level: None,
        max_tools: None,
        tokenizer_ratio: None,
        ..Default::default()
    }
}

#[test]
fn item_01_workspace_build_passes() {
    let rustc = std::process::Command::new("rustc")
        .arg("--version")
        .output()
        .expect("run rustc --version");
    assert!(
        rustc.status.success(),
        "CLAUDE.md item 01 invalidated: rustc --version failed with {}",
        rustc.status
    );
    let version = String::from_utf8_lossy(&rustc.stdout);
    assert!(
        rustc_version_ge(&version, "1.91.0"),
        "CLAUDE.md item 01 invalidated: rustc must be >= 1.91.0, got {version}"
    );

    let output = run_cargo(&["check", "--workspace", "--quiet"], &workspace_root());
    assert!(
        output.status.success(),
        "CLAUDE.md item 01 invalidated: cargo check --workspace failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn item_02_system_prompt_builder_renders_role_layers() {
    let task = TaskContext::new("Smoke-test the role prompt wiring")
        .with_plan_id("UX44")
        .with_goal("keep the system prompt path wired")
        .with_workspace("crates/roko-cli")
        .with_domain_notes("Exercise the live RoleSystemPromptSpec builder path.");
    let prompt = RoleSystemPromptSpec::new(AgentRole::Implementer, task, "Read,Edit,Bash")
        .with_cache_markers()
        .build();

    assert!(
        prompt.starts_with("You are the Implementer."),
        "CLAUDE.md item 02 invalidated: role identity text did not lead the rendered prompt\n{prompt}"
    );
    assert!(
        prompt.contains("## Tool Instructions"),
        "CLAUDE.md item 02 invalidated: built prompt is missing the tool instructions section\n{prompt}"
    );
    assert!(
        prompt.contains("Runtime tool allowlist: Read,Edit,Bash"),
        "CLAUDE.md item 02 invalidated: tool allowlist text did not reach the rendered prompt\n{prompt}"
    );
}

#[test]
fn item_03_episode_logger_appends_memory_log() {
    let tmp = TempDir::new().expect("tempdir");
    init_workspace(tmp.path());
    let mock_claude = tmp.path().join("mock-claude.sh");
    write_executable(
        &mock_claude,
        r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"mock-ok"}}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}'
"#,
    );
    let mock_command = mock_claude.to_string_lossy();
    fs::write(
        tmp.path().join("roko.toml"),
        format!(
            r#"
[agent]
default_model = "mock-model"
command = {mock_command:?}
args = []
timeout_ms = 30000

[providers.mock]
kind = "claude_cli"
command = {mock_command:?}
timeout_ms = 30000

[models.mock-model]
provider = "mock"
slug = "mock-model"
context_window = 8192
supports_tools = false

[prompt]
token_budget = 1000
role = "You are a Roko agent."

[[gate]]
kind = "shell"
program = "true"
args = []
timeout_ms = 5000

# This smoke test checks the episode log, not the spec gate, which refuses
# a run whose only check is `true` (HF2: a check that can never fail).
[spec_quality]
mode = "off"
"#
        ),
    )
    .expect("write roko.toml");

    // WorkflowEngine writes workflow-complete episodes to the canonical root log.
    let episodes_path = tmp.path().join(".roko").join("episodes.jsonl");
    let before = fs::read_to_string(&episodes_path).unwrap_or_default();
    run_roko_isolated(
        tmp.path(),
        &[
            "run",
            "write a hello function",
            "--workdir",
            tmp.path().to_str().expect("workdir"),
        ],
    )
    .success();
    let after = fs::read_to_string(&episodes_path).expect("read episodes.jsonl");

    assert!(
        after.lines().count() > before.lines().count(),
        "CLAUDE.md item 03 invalidated: .roko/episodes.jsonl did not grow during a live run"
    );
    let last_episode: serde_json::Value = serde_json::from_str(
        after
            .lines()
            .last()
            .expect("episode log contains appended entry"),
    )
    .expect("parse appended episode");
    assert_eq!(
        last_episode
            .get("trigger_kind")
            .and_then(serde_json::Value::as_str),
        Some("workflow_complete"),
        "CLAUDE.md item 03 invalidated: appended episode is not a workflow completion\n{last_episode}"
    );
    assert_eq!(
        last_episode
            .get("success")
            .and_then(serde_json::Value::as_bool),
        Some(true),
        "CLAUDE.md item 03 invalidated: appended workflow episode did not record success\n{last_episode}"
    );
    let run_id = last_episode
        .get("extra")
        .and_then(|extra| extra.get("run_id"))
        .and_then(serde_json::Value::as_str);
    assert!(
        run_id.is_some(),
        "CLAUDE.md item 03 invalidated: appended workflow episode is missing its run id marker\n{last_episode}"
    );
    assert_eq!(
        run_id,
        last_episode
            .get("task_id")
            .and_then(serde_json::Value::as_str),
        "CLAUDE.md item 03 invalidated: appended workflow episode run id does not match task id\n{last_episode}"
    );
    assert!(
        last_episode
            .get("gate_verdicts")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|verdicts| !verdicts.is_empty()),
        "CLAUDE.md item 03 invalidated: appended learning episode is missing gate verdicts\n{last_episode}"
    );
}

#[test]
fn item_04_plan_runner_reports_non_zero_agent_calls() {
    let tmp = TempDir::new().expect("tempdir");
    setup_sample_plan_workspace(tmp.path());

    let report = run_sample_plan(tmp.path());
    let total_agent_calls = report
        .get("total_agent_calls")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);

    // The plan run traverses the full Enriching -> Implementing -> Gating ->
    // Verifying -> Reviewing -> DocRevision -> Merging pipeline. With mock
    // responses it may not reach the terminal `Complete` phase, so we check
    // that the runner actually dispatched agents rather than requiring
    // `succeeded: true`.
    assert!(
        total_agent_calls > 0,
        "CLAUDE.md item 04 invalidated: PlanRunner reported zero agent calls\n{report}"
    );

    // The Graph engine report tracks each plan through its `plan_budgets`
    // entry; the sample plan must be among them.
    let tracked_plans = report
        .get("plan_budgets")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|budget| budget.get("plan_id").and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>();
    assert!(
        tracked_plans.contains(&SAMPLE_PLAN_ID),
        "CLAUDE.md item 04 invalidated: sample plan not tracked in report\n{report}"
    );
}

#[tokio::test]
async fn item_05_mcp_config_passthrough_reaches_agent_cli() {
    let tmp = TempDir::new().expect("tempdir");
    let script = tmp.path().join("claude-capture.sh");
    let args_file = tmp.path().join("args.txt");
    let prompt_file = tmp.path().join("prompt.txt");
    let passed_mcp_file = tmp.path().join("passed-mcp.json");
    let mcp_config = tmp.path().join("mcp.json");
    fs::write(
        &mcp_config,
        r#"{"servers": [{"name": "github", "command": "roko-mcp-github"}]}"#,
    )
    .expect("write mcp config");

    // The fake CLI keeps a copy of the MCP config file it was given, which
    // the run removes when it ends.
    write_executable(
        &script,
        &format!(
            r#"#!/bin/sh
set -eu
printf '%s\n' "$@" > "{args_file}"
prev=""
for arg in "$@"; do
  if [ "$prev" = "--mcp-config" ]; then cat "$arg" > "{passed_mcp_file}"; fi
  prev="$arg"
done
cat > "{prompt_file}"
printf '%s\n' '{{"type":"content_block_delta","delta":{{"text":"mcp-ok"}}}}'
printf '%s\n' '{{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}}'
"#,
            args_file = args_file.display(),
            prompt_file = prompt_file.display(),
            passed_mcp_file = passed_mcp_file.display(),
        ),
    );

    let provider = ProviderConfig {
        kind: ProviderKind::ClaudeCli,
        base_url: None,
        api_key_env: None,
        command: Some(script.display().to_string()),
        args: Some(vec!["--provider-flag".to_string()]),
        timeout_ms: Some(5_000),
        ttft_timeout_ms: Some(DEFAULT_TTFT_TIMEOUT_MS),
        connect_timeout_ms: Some(5_000),
        extra_headers: None,
        max_concurrent: None,
        limits: None,
        require_confirmation: false,
        stream_usage: None,
        billing: None,
    };
    let options = AgentOptions {
        safety_layer: None,
        temperament: None,
        command: None,
        timeout_ms: Some(5_000),
        system_prompt: Some("system guidance".to_string()),
        input_messages: Vec::new(),
        cached_content: None,
        tools: Some("Read,Edit".to_string()),
        agent_contract: None,
        mcp_config: Some(mcp_config.clone()),
        immune_root: Some(tmp.path().to_path_buf()),
        working_dir: Some(tmp.path().to_path_buf()),
        provider_semaphores: None,
        env: Vec::new(),
        env_passthrough: Vec::new(),
        tool_timeout: None,
        tool_timeout_max: None,
        essential_tools: Vec::new(),
        extra_args: vec!["--extra-flag".to_string()],
        effort: Some("high".to_string()),
        bare_mode: false,
        dangerously_skip_permissions: false,
        name: "ux44-mcp-smoke".to_string(),
        pre_discovered_mcp_tools: None,
        pre_discovered_mcp_runtime: None,
        pre_discovered_local_tools: None,
        local_tool_mcp_servers: None,
        rate_limiter: None,
        gemini_safety_settings: Vec::new(),
        live_output: None,
        cancel_token: None,
        tool_audit: None,
        trace_sink: None,
        metrics_sink: None,
        tool_correlation: None,
        provenance_sink: None,
        max_turns: None,
        thinking: None,
        data_llm: None,
        turn_budget: None,
        hand_off_check: None,
        max_budget_usd: None,
        pricing: roko_core::pricing_snapshot::PricingConfig::default(),
    };

    let agent = ClaudeCliAdapter
        .create_agent(&provider, &claude_model(), &options)
        .expect("create Claude CLI agent");
    let result = agent.run(&prompt("hello"), &Context::now()).await;
    assert!(
        result.success,
        "CLAUDE.md item 05 invalidated: Claude CLI mock run failed: {}",
        result.output.body.as_text().unwrap_or("unknown")
    );

    let args_text = fs::read_to_string(&args_file).expect("read args");
    assert!(
        args_text.contains("--mcp-config"),
        "CLAUDE.md item 05 invalidated: MCP config flag was not forwarded to the agent CLI\n{args_text}"
    );
    // roko's config reaches Claude Code in its own `mcpServers` shape
    // (bug-33c4f8).
    let passed: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(&passed_mcp_file).expect("the MCP config file the CLI was given"),
    )
    .expect("the MCP config file is JSON");
    assert_eq!(
        passed["mcpServers"]["github"]["command"], "roko-mcp-github",
        "CLAUDE.md item 05 invalidated: the agent CLI did not get the configured MCP servers\n{passed}"
    );
    assert!(
        args_text.contains("--strict-mcp-config"),
        "CLAUDE.md item 05 invalidated: strict MCP config flag was not forwarded to the agent CLI\n{args_text}"
    );
    assert!(
        args_text.contains(&build_settings_json()),
        "CLAUDE.md item 05 invalidated: Claude settings payload was not forwarded alongside MCP config\n{args_text}"
    );
}

#[test]
fn item_06_plan_run_persists_learning_feedback() {
    let tmp = TempDir::new().expect("tempdir");
    setup_sample_plan_workspace(tmp.path());

    let _report = run_sample_plan(tmp.path());

    let efficiency_path = tmp
        .path()
        .join(".roko")
        .join("learn")
        .join("efficiency.jsonl");
    // Runner v2 writes efficiency.jsonl and episodes.jsonl after gate
    // completions. Either file being non-empty means feedback is persisted.
    let efficiency_ok = efficiency_path.exists()
        && fs::read_to_string(&efficiency_path)
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
    let episodes_path = tmp.path().join(".roko").join("episodes.jsonl");
    let episodes_ok = episodes_path.exists()
        && fs::read_to_string(&episodes_path)
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
    assert!(
        efficiency_ok || episodes_ok,
        "CLAUDE.md item 06 invalidated: neither efficiency.jsonl nor episodes.jsonl were populated"
    );
}

#[test]
fn item_07_dashboard_text_renders_once() {
    let tmp = TempDir::new().expect("tempdir");
    init_workspace(tmp.path());

    let assert = run_roko(
        tmp.path(),
        &[
            "dashboard",
            "--text",
            "--workdir",
            tmp.path().to_str().expect("workdir"),
        ],
    )
    .success();
    let stdout = String::from_utf8_lossy(&assert.get_output().stdout);

    assert!(
        stdout.contains("dashboard scaffold:"),
        "CLAUDE.md item 07 invalidated: `roko dashboard --text` did not render dashboard text\n{stdout}"
    );
}

#[tokio::test]
async fn item_08_agent_sidecar_starts_and_reports_health() {
    let (bound_tx, mut bound_rx) = tokio::sync::watch::channel(None);
    let server = AgentServer::builder()
        .agent_id("ux44-smoke-agent")
        .bind("127.0.0.1:0")
        .on_start(move |addr, _card| {
            let bound_tx = bound_tx.clone();
            async move {
                bound_tx
                    .send(Some(addr))
                    .map_err(|_| anyhow::anyhow!("publish bound agent-server address"))
            }
        })
        .build()
        .expect("build agent server");

    let task = tokio::spawn(async move { server.serve().await });
    let bound_addr = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(addr) = *bound_rx.borrow() {
                break addr;
            }
            bound_rx
                .changed()
                .await
                .expect("agent-server startup channel remains open");
        }
    })
    .await
    .expect("agent server binds within five seconds");
    let response = wait_for_http_ok(
        &format!("http://{bound_addr}/health"),
        Duration::from_secs(5),
    )
    .await;

    assert!(
        response.status().is_success(),
        "CLAUDE.md item 08 invalidated: /health did not return HTTP 200"
    );

    task.abort();
    let _ = task.await;
}

#[tokio::test]
async fn item_09_roko_serve_serves_api_status() {
    let tmp = TempDir::new().expect("tempdir");
    init_workspace(tmp.path());

    let serve = spawn_roko_serve_on_random_port(tmp.path());
    // A fresh `roko init` workspace keeps serve auth on: the server writes a
    // launch token (0600) that the portal link and the CLI use.
    let token = common::wait_for_serve_token(tmp.path(), Duration::from_secs(10)).await;
    let status_url = format!("{}/api/status", serve.base_url);
    let unauthenticated = reqwest::get(&status_url).await.expect("status request");
    assert_eq!(
        unauthenticated.status(),
        reqwest::StatusCode::UNAUTHORIZED,
        "an unauthenticated /api/status must be refused"
    );
    let response =
        common::wait_for_http_ok_with_bearer(&status_url, &token, Duration::from_secs(10)).await;
    let status: serde_json::Value = response.json().await.expect("status json");

    assert!(
        status.get("workdir").is_some(),
        "CLAUDE.md item 09 invalidated: /api/status payload is missing the workdir field\n{status}"
    );
}
