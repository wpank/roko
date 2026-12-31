//! Integration coverage for `roko agent serve`.

mod common;

use common::Isolated;

use std::sync::Arc;
use std::time::Duration;

use agent_relay::{app, protocol::ConnectedAgent, state::RelayState};
use assert_cmd::Command;
use predicates::str::contains;
use reqwest::Client;
use serde_json::Value;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use common::{AgentServeConfig, spawn_roko_agent_serve_on_random_port, wait_for_http_ok};

fn write_agent_config(workdir: &std::path::Path) {
    std::fs::write(
        workdir.join("roko.toml"),
        r#"
[agent]
default_model = "test-agent"
command = "cat"
timeout_ms = 10000
bare_mode = true
"#,
    )
    .expect("write roko.toml");
}

struct TestRelay {
    base_url: String,
    client: Client,
    task: JoinHandle<()>,
}

impl TestRelay {
    async fn spawn() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind relay");
        let addr = listener.local_addr().expect("relay addr");
        let base_url = format!("http://{addr}");
        let state = Arc::new(RelayState::new());
        let task = tokio::spawn(async move {
            axum::serve(listener, app(state))
                .await
                .expect("serve relay");
        });

        let relay = Self {
            base_url,
            client: Client::new(),
            task,
        };
        relay.wait_until_ready().await;
        relay
    }

    async fn wait_until_ready(&self) {
        for _ in 0..120 {
            let response = self
                .client
                .get(format!("{}/relay/health", self.base_url))
                .send()
                .await;
            if matches!(response, Ok(response) if response.status().is_success()) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("relay did not become ready");
    }

    async fn wait_for_agent(&self, agent_id: &str) -> ConnectedAgent {
        for _ in 0..120 {
            let response = self
                .client
                .get(format!("{}/relay/agents", self.base_url))
                .send()
                .await
                .expect("GET /relay/agents");
            let agents: Vec<ConnectedAgent> = response.json().await.expect("relay agents");
            if let Some(agent) = agents.into_iter().find(|agent| agent.agent_id == agent_id) {
                return agent;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("agent {agent_id} did not appear in relay");
    }
}

impl Drop for TestRelay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// What a stand-in control plane found when a sidecar asked it to register
/// it, before it answered: the URL the workspace's `agents.json` recorded for
/// the sidecar by then, and what the sidecar's `/health` answered.
#[derive(Debug)]
struct Registration {
    recorded_url: Option<String>,
    health: Result<u16, String>,
}

/// A control plane that, given a sidecar's registration, looks at the
/// workspace and the sidecar before it answers, and reports what it found
/// on `registrations`. The look runs in a task of its own, so it reports
/// even when the sidecar stops waiting for the answer. Anything else it is
/// sent gets a 404.
struct ControlPlane {
    base_url: String,
    registrations: tokio::sync::mpsc::UnboundedReceiver<Registration>,
    task: JoinHandle<()>,
}

impl ControlPlane {
    async fn spawn(workdir: &std::path::Path) -> Self {
        use axum::extract::State;
        use axum::http::StatusCode;

        type Seen = (
            std::path::PathBuf,
            tokio::sync::mpsc::UnboundedSender<Registration>,
        );

        async fn register(
            State((workdir, seen)): State<Seen>,
            axum::Json(body): axum::Json<Value>,
        ) -> StatusCode {
            let look = tokio::spawn(async move {
                let agent_id = body["agent_id"].as_str().unwrap_or_default();
                let recorded_url = roko_cli::agents_registry::read(&workdir)
                    .ok()
                    .and_then(|entries| entries.into_iter().find(|entry| entry.name == agent_id))
                    .map(|entry| entry.url());
                let rest = body["rest_endpoint"].as_str().unwrap_or_default();
                let health = Client::new()
                    .get(format!("{rest}/health"))
                    .timeout(Duration::from_secs(30))
                    .send()
                    .await
                    .map(|response| response.status().as_u16())
                    .map_err(|err| err.to_string());
                let _ = seen.send(Registration {
                    recorded_url,
                    health,
                });
            });
            let _ = look.await;
            StatusCode::OK
        }

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the control plane");
        let base_url = format!("http://{}", listener.local_addr().expect("its address"));
        let (seen, registrations) = tokio::sync::mpsc::unbounded_channel();
        let app = axum::Router::new()
            .route("/api/agents/register", axum::routing::post(register))
            .with_state((workdir.to_path_buf(), seen));
        let task = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("serve the control plane");
        });
        Self {
            base_url,
            registrations,
            task,
        }
    }
}

impl Drop for ControlPlane {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[test]
fn agent_serve_help_exposes_batch_flags() {
    Command::cargo_bin("roko")
        .expect("roko binary")
        .isolated()
        .arg("agent")
        .arg("serve")
        .arg("--help")
        .assert()
        .success()
        .stdout(contains("--agent-id"))
        .stdout(contains("--bind"))
        .stdout(contains("--relay-url"))
        .stdout(contains("--chain-rpc-url"))
        .stdout(contains("--identity-registry"))
        .stdout(contains("--passport-id"))
        .stdout(contains("--wallet-key"));
}

#[tokio::test]
async fn roko_agent_serve_answers_health() {
    let workdir = TempDir::new().expect("tempdir");
    write_agent_config(workdir.path());
    let serve =
        spawn_roko_agent_serve_on_random_port(workdir.path(), AgentServeConfig::new("demo-1"));

    let response = wait_for_http_ok(
        &format!("{}/health", serve.base_url),
        Duration::from_secs(10),
    )
    .await;
    let health: Value = response.json().await.expect("health json");

    assert_eq!(
        health.get("status").and_then(Value::as_str),
        Some("ok"),
        "`roko agent serve` did not return status=ok from /health\n{health}"
    );
    assert_eq!(
        health.get("agent_id").and_then(Value::as_str),
        Some("demo-1"),
        "`roko agent serve` did not wire --agent-id through to /health\n{health}"
    );

    let message: Value = Client::new()
        .post(format!("{}/message", serve.base_url))
        .json(&serde_json::json!({ "prompt": "hello from health test" }))
        .send()
        .await
        .expect("POST /message")
        .json()
        .await
        .expect("message json");
    assert_eq!(
        message.get("response").and_then(Value::as_str),
        Some("hello from health test")
    );
}

/// gap-a4ec20: `roko agent serve` records where it listens in `agents.json`
/// and serves its routes without waiting on its registration with the
/// control plane, which goes on beside them. A control plane that looks
/// when the registration comes, before it answers, finds the sidecar's URL
/// in `agents.json` and its `/health` answering. The runtime has threads to
/// spare: the helper that starts the sidecar blocks one while the control
/// plane answers on another.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn roko_agent_serve_serves_before_its_registration_is_answered() {
    let workdir = TempDir::new().expect("tempdir");
    write_agent_config(workdir.path());
    let mut control_plane = ControlPlane::spawn(workdir.path()).await;
    let mut config = AgentServeConfig::new("registers-late");
    config.serve_url = Some(control_plane.base_url.as_str());
    let serve = spawn_roko_agent_serve_on_random_port(workdir.path(), config);

    let seen = tokio::time::timeout(Duration::from_secs(30), control_plane.registrations.recv())
        .await
        .expect("the sidecar asks the control plane to register it")
        .expect("the control plane is open");
    assert_eq!(
        seen.recorded_url.as_deref(),
        Some(serve.base_url.as_str()),
        "agents.json names the sidecar by the time it registers: {seen:?}"
    );
    assert_eq!(
        seen.health,
        Ok(200),
        "the sidecar answers /health before its registration is answered: {seen:?}"
    );
}

#[tokio::test]
async fn roko_agent_serve_honors_roko_config_env_override() {
    let workdir = TempDir::new().expect("tempdir");
    let override_path = workdir.path().join("demo-agent.toml");
    std::fs::write(
        &override_path,
        r#"
[agent]
default_model = "demo-echo"
command = "cat"
timeout_ms = 10000
bare_mode = true
"#,
    )
    .expect("write override config");

    let mut config = AgentServeConfig::new("env-override");
    config.roko_config = Some(&override_path);
    let serve = spawn_roko_agent_serve_on_random_port(workdir.path(), config);

    wait_for_http_ok(
        &format!("{}/health", serve.base_url),
        Duration::from_secs(10),
    )
    .await;

    let message: Value = Client::new()
        .post(format!("{}/message", serve.base_url))
        .json(&serde_json::json!({ "prompt": "hello from env override" }))
        .send()
        .await
        .expect("POST /message")
        .json()
        .await
        .expect("message json");
    assert_eq!(
        message.get("response").and_then(Value::as_str),
        Some("hello from env override")
    );
}

/// TQ-10: `/message` hands its prompt to the agent the sidecar's model
/// builds. On an API model that agent's tool calls run in roko's own tool
/// loop, and the sidecar gives it no shell at all, so no command that the
/// shell policy's table (`roko-agent/src/safety/shell_policy_cases.txt`)
/// denies runs there: the fake model asks for every one of them, as many to
/// a turn as the loop takes, and each `bash` call is an unknown tool. A
/// sidecar that gave its agent a shell would have to refuse each of them
/// by the policy instead. (A CLI model's agent runs as that CLI does on
/// every path; `safety/shell_policy_tests.rs` says how each is held.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_message_agent_runs_no_command_the_shell_policy_denies() {
    use common::fake_openai::{FakeToolCall, bash_call, spawn_chat_server, tool_results};
    use roko_agent::dispatcher::MAX_TOOL_CALLS_PER_BATCH;

    let denied: Vec<String> = include_str!("../../roko-agent/src/safety/shell_policy_cases.txt")
        .lines()
        .filter_map(|line| line.strip_prefix("deny "))
        .map(|command| command.replace("\\n", "\n").replace("\\t", "\t"))
        .collect();
    assert!(denied.len() > 20, "the table's deny rows: {denied:?}");
    let calls: Vec<FakeToolCall> = denied
        .iter()
        .enumerate()
        .map(|(n, command)| {
            let id: &'static str = Box::leak(format!("call-{n}").into_boxed_str());
            bash_call(id, command)
        })
        .collect();
    let turns: Vec<Vec<FakeToolCall>> = calls
        .chunks(MAX_TOOL_CALLS_PER_BATCH)
        .map(<[FakeToolCall]>::to_vec)
        .collect();
    let max_tool_iterations = turns.len() + 1;
    let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
    let base_url = spawn_chat_server(turns, Arc::clone(&requests));

    let workdir = TempDir::new().expect("tempdir");
    std::fs::create_dir(workdir.path().join("src")).expect("mkdir src");
    std::fs::write(
        workdir.path().join("roko.toml"),
        format!(
            "[agent]\ndefault_model = \"fake-openai\"\ntimeout_ms = 60000\n\n\
             [providers.fake-openai]\nkind = \"openai_compat\"\nbase_url = \"{base_url}/v1\"\n\n\
             [models.fake-openai]\nprovider = \"fake-openai\"\nslug = \"fake-model\"\n\
             context_window = 128000\nsupports_tools = true\n\
             max_tool_iterations = {max_tool_iterations}\n"
        ),
    )
    .expect("write roko.toml");
    let serve = spawn_roko_agent_serve_on_random_port(
        workdir.path(),
        AgentServeConfig::new("shell-policy"),
    );

    let answer: Value = Client::new()
        .post(format!("{}/message", serve.base_url))
        .json(&serde_json::json!({ "prompt": "run each command" }))
        .send()
        .await
        .expect("POST /message")
        .json()
        .await
        .expect("message json");

    // The last request carries the whole conversation's tool results.
    let requests = requests.lock().expect("request log");
    let results = tool_results(
        requests
            .last()
            .map(std::slice::from_ref)
            .unwrap_or_default(),
    );
    assert_eq!(
        results.len(),
        denied.len(),
        "a result for every call: {answer}\n{results:#?}"
    );
    let ran: Vec<String> = denied
        .iter()
        .zip(&results)
        .filter(|(_, result)| *result != "error: tool failure: unknown tool: bash")
        .map(|(command, result)| format!("{command:?}: {result}"))
        .collect();
    assert!(ran.is_empty(), "not refused:\n{}", ran.join("\n"));
    assert!(workdir.path().join("src").is_dir(), "a refused command ran");
}

#[tokio::test]
#[ignore = "relay bridge is not yet implemented (backlog #224); --relay-url is rejected at startup"]
async fn roko_agent_serve_registers_with_relay_and_handles_messages() {
    let workdir = TempDir::new().expect("tempdir");
    write_agent_config(workdir.path());
    let relay = TestRelay::spawn().await;

    let mut config = AgentServeConfig::new("relay-demo");
    config.relay_url = Some(relay.base_url.as_str());
    let serve = spawn_roko_agent_serve_on_random_port(workdir.path(), config);

    let connected = relay.wait_for_agent("relay-demo").await;
    let expected_card_uri = format!("{}/relay/cards/relay-demo", relay.base_url);
    assert!(connected.relay_backed);
    assert_eq!(connected.rest_endpoint, None);
    assert_eq!(
        connected.card_uri.as_deref(),
        Some(expected_card_uri.as_str())
    );

    let direct_message: Value = Client::new()
        .post(format!("{}/message", serve.base_url))
        .json(&serde_json::json!({ "prompt": "hello direct" }))
        .send()
        .await
        .expect("POST /message")
        .json()
        .await
        .expect("direct message json");
    assert_eq!(
        direct_message.get("response").and_then(Value::as_str),
        Some("hello direct")
    );

    let relay_message: Value = relay
        .client
        .post(format!("{}/relay/messages", relay.base_url))
        .json(&serde_json::json!({
            "agent_id": "relay-demo",
            "message": { "prompt": "hello over relay" },
            "timeout_ms": 5_000
        }))
        .send()
        .await
        .expect("POST /relay/messages")
        .json()
        .await
        .expect("relay message json");
    assert_eq!(
        relay_message["agent_id"],
        Value::String("relay-demo".to_string())
    );
    assert_eq!(
        relay_message["response"]["response"],
        Value::String("hello over relay".to_string())
    );
}
