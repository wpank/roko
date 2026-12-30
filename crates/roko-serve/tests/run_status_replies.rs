//! What serve answers about a run, in every state a run of each kind passes through: the
//! characterization of the replies hosts read, as whole JSON documents.
//!
//! Each kind of run serve holds (a gated prompt run, an agent's answer, a plan run, a plan
//! write) is driven through the router alone, REST and `POST /mcp`, from start to each way it
//! can end. At every step the test compares the whole reply with the one written here:
//!
//! - `GET /api/run/{id}/status`, `GET /api/plans/{id}/status` and `GET /api/operations/{id}`
//!   (`completed` is the word the portal reads for a finished operation);
//! - the MCP tools the Hermes plugin calls (`run_prompt`, `plan_run`, `plan_generate`,
//!   `run_status`, `run_cancel`, `confirm_pending`, `confirm_answer`, `effects_pending`,
//!   `effect_decide`): their `structuredContent`, or the whole result of a tool error;
//! - `.roko/state/operations.jsonl`, which older and newer roko binaries read both ways: rows an
//!   older binary wrote answer as they did, and the rows this one writes parse as an older
//!   binary's rows.
//!
//! A run's summary (`run_status` of a run, `GET /api/runs/{id}/summary`) is compared on the
//! fields serve's run table gives it (`state`, `verdict`, `position`, `active`, `interrupted`,
//! `refused`, `tasks`) and on its set of keys; the rest it reads from the run's event index.
//! Ids, times, durations and the workspace's path are replaced by placeholders first.

// Each test walks one kind of run through every state, and labels its replies with the
// routes' own spelling (`/api/run/{id}/status`).
#![allow(clippy::too_many_lines, clippy::literal_string_with_formatting_args)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use roko_core::config::ServeAuthConfig;
use roko_core::config::schema::RokoConfig;
use roko_runtime::cancel::CancelToken;
use roko_serve::deploy::create_backend;
use roko_serve::plan_types::{PlanSummaryDto, PlanTasksDto};
use roko_serve::routes::build_router;
use roko_serve::runtime::{
    CliRuntime, DashboardInfo, EffectDecisionError, EffectDecisionInput, PlanExecutionResult,
    PlanGenerationOptions, PlanGenerationResult, PlanRunOptions, ProgressReporter,
    PromptPlanOptions, PromptPlanResult, RunResult, RuntimeGateResult, SessionStatusInfo,
};
use roko_serve::state::{AppState, RunState};
use serde_json::{Value, json};
use tower::ServiceExt;

// ---------------------------------------------------------------------------
// The runtime
// ---------------------------------------------------------------------------

/// Runs every kind of run as its input says, so that each can be read in each state.
///
/// - A prompt run (`run_prompt_plan`): `hold` runs until it is cancelled, `error` fails before
///   it runs, `reject` ends `failed` with its output; any other prompt succeeds with `Done.`.
/// - An agent's answer (`run_once`): `unreachable` fails, `rejected` ends with `success:
///   false`, `checked` passes a gate; any other answers `Hello.` with nothing checking it.
/// - A plan run (`run_plan_with_options`, by its directory's name): `held` runs until it is
///   cancelled, `passing` waits for a permit from `release` and succeeds, `failing` ends with
///   task-level failures, `broken` fails before it starts, `panics` panics.
/// - A plan write (`generate_plan_reporting`): a prompt with `hold` reports its first call and
///   waits until it is cancelled, `fail` fails; any other writes its plan.
struct Scripted {
    release: tokio::sync::Semaphore,
    /// The one staged effect, until it is decided.
    effect_decided: std::sync::Mutex<bool>,
}

impl Scripted {
    fn new() -> Self {
        Self {
            release: tokio::sync::Semaphore::new(0),
            effect_decided: std::sync::Mutex::new(false),
        }
    }
}

async fn until_cancelled(cancel: Option<&CancelToken>) {
    match cancel {
        Some(cancel) => cancel.cancelled().await,
        None => std::future::pending().await,
    }
}

#[async_trait::async_trait]
impl CliRuntime for Scripted {
    async fn run_once(&self, _workdir: &Path, prompt: &str) -> anyhow::Result<RunResult> {
        if prompt.contains("unreachable") {
            anyhow::bail!("the model is unreachable");
        }
        let (success, output, gate_results) = if prompt.contains("rejected") {
            (false, "Not done.", Vec::new())
        } else if prompt.contains("checked") {
            let gate = RuntimeGateResult {
                gate: "compile".to_string(),
                passed: true,
                detail: String::new(),
            };
            (true, "Checked.", vec![gate])
        } else {
            (true, "Hello.", Vec::new())
        };
        Ok(RunResult {
            success,
            output_text: Some(output.to_string()),
            usage: None,
            gate_results,
        })
    }

    async fn run_prompt_plan(
        &self,
        _workdir: &Path,
        prompt: &str,
        options: PromptPlanOptions,
    ) -> anyhow::Result<PromptPlanResult> {
        let run_id = options.run_id.clone().unwrap_or_default();
        let (verdict, output) = if prompt.contains("hold") {
            until_cancelled(options.cancel.as_ref()).await;
            (RunState::Cancelled, None)
        } else if prompt.contains("error") {
            anyhow::bail!("the runner lock is taken");
        } else if prompt.contains("reject") {
            (RunState::Failed, Some("Not done."))
        } else {
            (RunState::Succeeded, Some("Done."))
        };
        Ok(PromptPlanResult {
            run_id,
            verdict,
            success: verdict == RunState::Succeeded,
            output_text: output.map(str::to_string),
            cost_usd: None,
        })
    }

    async fn run_plan_with_options(
        &self,
        _workdir: &Path,
        plan_target: &Path,
        options: PlanRunOptions,
    ) -> anyhow::Result<PlanExecutionResult> {
        let plan = plan_target
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let success = match plan {
            "held" => {
                until_cancelled(options.cancel.as_ref()).await;
                false
            }
            "passing" => {
                self.release.acquire().await.expect("the gate").forget();
                true
            }
            "failing" => false,
            "broken" => anyhow::bail!("the plan does not load"),
            "panics" => panic!("the plan run panics"),
            other => panic!("no script for plan {other}"),
        };
        Ok(PlanExecutionResult {
            success,
            output_text: None,
            gate_results: Vec::new(),
        })
    }

    async fn generate_plan_reporting(
        &self,
        workdir: &Path,
        slug: &str,
        prompt: &str,
        _for_chat_host: bool,
        _options: PlanGenerationOptions,
        progress: ProgressReporter,
    ) -> anyhow::Result<PlanGenerationResult> {
        progress(json!({ "stage": "planning", "calls": 1, "cost_usd": 0.0375 }));
        if prompt.contains("hold") {
            std::future::pending::<()>().await;
        }
        if prompt.contains("fail") {
            anyhow::bail!("the planner refused");
        }
        let plans_root = workdir.join("plans");
        Ok(PlanGenerationResult {
            plan_targets: vec![plans_root.join(slug)],
            plans_root,
            artifacts: Vec::new(),
            cost_usd: 0.0375,
            source_checks: None,
            repairs: Vec::new(),
        })
    }

    async fn load_plan_summary(
        &self,
        _workdir: &Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<PlanSummaryDto>> {
        Ok(Some(PlanSummaryDto {
            id: plan_id.to_string(),
            title: "Scripted plan".to_string(),
            task_count: 1,
            tasks_done: 0,
            tasks_failed: 0,
            completed: false,
            status: "ready".to_string(),
            superseded_by: None,
            fixture: false,
            old_format: false,
            last_error: None,
            group: None,
            estimated_minutes: None,
        }))
    }

    async fn load_plan_tasks(
        &self,
        _workdir: &Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<PlanTasksDto>> {
        Ok(Some(PlanTasksDto {
            plan_id: plan_id.to_string(),
            task_count: 0,
            tasks: Vec::new(),
            title: None,
            max_parallel: 1,
            plan_checks: Vec::new(),
            workspace_rungs: true,
            workspace_rung_names: Vec::new(),
        }))
    }

    async fn list_effects(&self, _workdir: &Path, _run_id: Option<&str>) -> anyhow::Result<Value> {
        let waiting = if *self.effect_decided.lock().expect("lock") {
            json!([])
        } else {
            json!([{
                "effect_id": "effect-1",
                "tool": "mail.send",
                "server": "mail",
                "arguments": { "to": "string (15 chars)" },
            }])
        };
        Ok(json!({ "waiting": waiting, "decided": [] }))
    }

    async fn decide_effect(
        &self,
        _workdir: &Path,
        effect_id: &str,
        decision: EffectDecisionInput,
    ) -> Result<Value, EffectDecisionError> {
        let mut decided = self.effect_decided.lock().expect("lock");
        if *decided {
            return Err(EffectDecisionError::AlreadyDecided(
                effect_id.to_string(),
                "applied".to_string(),
            ));
        }
        *decided = true;
        Ok(json!({
            "effect_id": effect_id,
            "outcome": if decision.approve { "applied" } else { "rejected" },
            "decided_by": decision.decided_by,
            "receipts": [{ "rung": "delivered", "passed": true }],
        }))
    }

    fn session_status(&self, workdir: PathBuf) -> SessionStatusInfo {
        SessionStatusInfo {
            session_id: None,
            workdir,
            daemon_running: false,
            signal_count: None,
            episode_count: None,
            last_episode_passed: None,
        }
    }

    fn dashboard_scaffold(&self, _workdir: &Path) -> DashboardInfo {
        DashboardInfo {
            rendered: String::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// The server
// ---------------------------------------------------------------------------

/// A workspace config with auth off, whose chat runs may start without the data-model
/// boundary, on a model roko's own tool loop runs and whose price is known, so the MCP run
/// tools start runs.
fn open_config() -> RokoConfig {
    use roko_core::agent::ProviderKind;
    use roko_core::config::schema::{ModelProfile, ProviderConfig};

    let mut config = RokoConfig::default();
    config.serve.auth = ServeAuthConfig {
        enabled: false,
        ..ServeAuthConfig::default()
    };
    config.serve.mcp.allow_without_data_llm = true;
    // The test polls the status routes until a run ends.
    config.server.rate_limit_per_sec = 1_000_000;
    config.server.rate_limit_per_key_per_sec = 1_000_000;
    config.providers.clear();
    config.models.clear();
    config.routing.fallback_models.clear();
    config.agent.fallback_model = None;
    config.agent.default_model = "api-model".to_string();
    config.providers.insert(
        "api".to_string(),
        ProviderConfig {
            kind: ProviderKind::OpenAiCompat,
            base_url: Some("http://127.0.0.1:9/v1".to_string()),
            api_key_env: Some("ROKO_TEST_REPLIES_API_KEY".to_string()),
            ..ProviderConfig::default()
        },
    );
    config.agent.env = Some(vec![(
        "ROKO_TEST_REPLIES_API_KEY".to_string(),
        "test-key".to_string(),
    )]);
    config.models.insert(
        "api-model".to_string(),
        ModelProfile {
            provider: "api".to_string(),
            slug: "api-model-1".to_string(),
            supports_tools: true,
            cost_input_per_m: Some(1.0),
            cost_output_per_m: Some(2.0),
            ..ModelProfile::default()
        },
    );
    config
}

/// A server over [`Scripted`] in `workdir`, with a plan directory for each scripted plan.
struct Server {
    state: Arc<AppState>,
    router: axum::Router,
    runtime: Arc<Scripted>,
    next_id: std::sync::atomic::AtomicU64,
}

impl Server {
    fn start(workdir: &Path) -> Self {
        Self::start_over(workdir, Arc::new(Scripted::new()))
    }

    fn start_over(workdir: &Path, runtime: Arc<Scripted>) -> Self {
        for plan in ["held", "passing", "failing", "broken", "panics", "beta"] {
            let dir = workdir.join("plans").join(plan);
            std::fs::create_dir_all(&dir).expect("a plan directory");
            std::fs::write(
                dir.join("tasks.toml"),
                "[meta]\ntitle = \"Scripted plan\"\n\n[[tasks]]\nid = \"T1\"\ndescription = \"x\"\n",
            )
            .expect("tasks.toml");
        }
        let config = open_config();
        let deploy_backend =
            Arc::from(create_backend("manual", None, None, None).expect("manual backend"));
        let shared: Arc<dyn CliRuntime> = runtime.clone();
        let state = Arc::new(
            AppState::new(
                workdir.to_path_buf(),
                shared,
                config.clone(),
                deploy_backend,
            )
            .expect("AppState::new"),
        );
        let router = build_router(Arc::clone(&state), &[], config.serve.auth);
        Self {
            state,
            router,
            runtime,
            next_id: std::sync::atomic::AtomicU64::new(1),
        }
    }

    /// `method uri` with `body`: the status and the JSON body.
    async fn send(&self, method: Method, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut request = Request::builder().method(method).uri(uri);
        let body = match body {
            Some(body) => {
                request = request.header("content-type", "application/json");
                Body::from(body.to_string())
            }
            None => Body::empty(),
        };
        let response = self
            .router
            .clone()
            .oneshot(request.body(body).expect("a request"))
            .await
            .expect("a response");
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("the body")
            .to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        self.send(Method::GET, uri, None).await
    }

    /// The result of MCP tool `name` called with `arguments`: its `structuredContent` when it
    /// succeeded, after checking its text says the same, or its whole result when it failed.
    async fn tool(&self, name: &str, arguments: Value) -> Value {
        let id = self
            .next_id
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let call = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments },
        });
        let (status, body) = self.send(Method::POST, "/mcp", Some(call)).await;
        assert_eq!(status, StatusCode::OK, "{name}: {body}");
        assert_eq!(body["id"], id, "{name}: {body}");
        let result = body["result"].clone();
        if result["isError"] == false {
            let text = result["content"][0]["text"].as_str().expect("the text");
            let parsed: Value = serde_json::from_str(text).expect("the text is JSON");
            assert_eq!(parsed, result["structuredContent"], "{name}: {body}");
            result["structuredContent"].clone()
        } else {
            result
        }
    }

    /// `run_status` of `run_id`, without waiting.
    async fn run_status(&self, run_id: &str) -> Value {
        self.tool("run_status", json!({ "run_id": run_id })).await
    }

    /// Wait until `reply` answers something `done` accepts, and return it.
    async fn until<F, Fut>(&self, what: &str, reply: F, done: impl Fn(&Value) -> bool) -> Value
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Value>,
    {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let value = reply().await;
            if done(&value) {
                return value;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{what}: still {value}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// `GET /api/run/{run_id}/status` once `finished` is true.
    async fn ended_run(&self, run_id: &str) -> Value {
        let uri = format!("/api/run/{run_id}/status");
        self.until(
            "the run ends",
            || async { self.get(&uri).await.1 },
            |status| status["finished"] == true,
        )
        .await
    }

    /// `GET /api/plans/{id}/status` once its `status` is not `running`.
    async fn ended_plan(&self, id: &str) -> Value {
        let uri = format!("/api/plans/{id}/status");
        self.until(
            "the plan run ends",
            || async { self.get(&uri).await.1 },
            |status| status["status"] != "running" && status["status"] != Value::Null,
        )
        .await
    }

    /// `GET /api/operations/{id}` once its `status` is not `running`.
    async fn ended_operation(&self, id: &str) -> Value {
        let uri = format!("/api/operations/{id}");
        self.until(
            "the operation ends",
            || async { self.get(&uri).await.1 },
            |status| status["status"] != "running",
        )
        .await
    }

    /// Drop every handle whose run has ended, as the handle GC does.
    async fn collect(&self) {
        self.state.gc_completed_handles().await;
    }
}

// ---------------------------------------------------------------------------
// Comparing replies
// ---------------------------------------------------------------------------

/// Fields whose values change from run to run: a time or a duration.
const VOLATILE: &[&str] = &[
    "finished_at",
    "queued_at",
    "started_at",
    "ended_at",
    "at",
    "elapsed_secs",
];

/// `value` with each `(actual, placeholder)` of `names` replaced inside every string, and each
/// [`VOLATILE`] field that is set replaced by `"<volatile>"`.
fn normalized(value: &Value, names: &[(&str, &str)]) -> Value {
    match value {
        Value::String(text) => {
            let mut text = text.clone();
            for (actual, placeholder) in names {
                if !actual.is_empty() {
                    text = text.replace(actual, placeholder);
                }
            }
            Value::String(text)
        }
        Value::Array(items) => Value::Array(items.iter().map(|v| normalized(v, names)).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, field)| {
                    let field = if VOLATILE.contains(&key.as_str()) && !field.is_null() {
                        json!("<volatile>")
                    } else {
                        normalized(field, names)
                    };
                    (key.clone(), field)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Assert that `actual`, normalized with `names`, is `expected`.
#[track_caller]
fn assert_reply(what: &str, actual: &Value, names: &[(&str, &str)], expected: Value) {
    let actual = normalized(actual, names);
    assert!(
        actual == expected,
        "{what}\n  actual: {}\nexpected: {}",
        serde_json::to_string_pretty(&actual).unwrap_or_default(),
        serde_json::to_string_pretty(&expected).unwrap_or_default(),
    );
}

/// The keys a run's summary carries: the same in every state. A resume's `carried_usd` and
/// `carried_ms` are what the run's earlier parts spent and how long they ran (bug-b7f6a8,
/// gap-2cd0ec).
const SUMMARY_KEYS: &[&str] = &[
    "active",
    "carried_ms",
    "carried_usd",
    "checkout_written",
    "cost_priced_as",
    "cost_usd",
    "finished_at",
    "gaming_flagged",
    "interrupted",
    "links",
    "milestones",
    "misordered",
    "position",
    "provider_exhausted",
    "reasoning_cuts",
    "refused",
    "run_id",
    "rung_slow",
    "rungs",
    "rungs_skipped",
    "side_call_usd",
    "started_at",
    "state",
    "tasks",
    "title",
    "untrusted_input_boundary",
    "verdict",
];

/// Assert that the summary `run_status` answered has the summary's keys (and `result`, which
/// an ended run's summary may add) and the fields the run table gives it, normalized.
#[track_caller]
fn assert_summary(what: &str, summary: &Value, names: &[(&str, &str)], expected: Value) {
    let fields = summary.as_object().expect("a summary object");
    let keys: Vec<&str> = fields
        .keys()
        .map(String::as_str)
        .filter(|key| *key != "result")
        .collect();
    let mut sorted = keys.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, SUMMARY_KEYS, "{what}: {summary}");
    let table: serde_json::Map<String, Value> = [
        "run_id",
        "state",
        "verdict",
        "position",
        "active",
        "interrupted",
        "refused",
        "tasks",
    ]
    .into_iter()
    .map(|key| (key.to_string(), summary[key].clone()))
    .collect();
    assert_reply(what, &Value::Object(table), names, expected);
}

/// The summary fields of a run of no task, in `state`.
fn summary(state: &str, verdict: Value, position: Value, active: bool) -> Value {
    json!({
        "run_id": "<run>",
        "state": state,
        "verdict": verdict,
        "position": position,
        "active": active,
        "interrupted": null,
        "refused": null,
        "tasks": { "total": 0, "passed": 0, "failed": 0, "unverified": 0, "cancelled": 0, "other": 0 },
    })
}

fn run_id_of(reply: &Value) -> String {
    reply["run_id"]
        .as_str()
        .unwrap_or_else(|| panic!("a run id: {reply}"))
        .to_string()
}

// ---------------------------------------------------------------------------
// Prompt runs
// ---------------------------------------------------------------------------

/// A gated prompt run (`run_prompt`, `POST /api/run`): queued behind a plan run, cancelled
/// while it waits, running, cancelled while it runs, succeeded, failed with an error and failed
/// by its verdict. `GET /api/run/{id}/status`, `run_status` and `run_cancel` answer for each.
#[tokio::test]
async fn prompt_run_replies() {
    let dir = tempfile::tempdir().expect("tempdir");
    let server = Server::start(dir.path());

    // A plan run holds the workspace: a prompt run waits behind it.
    let plan = server
        .tool("plan_run", json!({ "plan_id": "held", "max_usd": 1.0 }))
        .await;
    let plan_run = run_id_of(&plan);
    let queued = server
        .tool(
            "run_prompt",
            json!({ "prompt": "add a report", "max_usd": 1.0 }),
        )
        .await;
    let run = run_id_of(&queued);
    let names = [(run.as_str(), "<run>")];
    assert_reply(
        "run_prompt, queued",
        &queued,
        &names,
        json!({
            "run_id": "<run>",
            "state": "queued",
            "position": 1,
            "links": {
                "summary": "/api/runs/<run>/summary",
                "status": "/api/run/<run>/status",
            },
        }),
    );
    let (status, body) = server.get(&format!("/api/run/{run}/status")).await;
    assert_eq!(status, StatusCode::OK);
    assert_reply(
        "GET /api/run/{id}/status, queued",
        &body,
        &names,
        json!({
            "id": "<run>",
            "prompt": "add a report",
            "status": "queued",
            "position": 1,
            "verdict": null,
            "success": null,
            "output_text": null,
            "error": null,
            "finished": false,
        }),
    );
    assert_summary(
        "run_status, queued",
        &server.run_status(&run).await,
        &names,
        summary("queued", json!(null), json!(1), true),
    );

    // Cancelled while it waits.
    let cancelled = server.tool("run_cancel", json!({ "run_id": run })).await;
    assert_reply(
        "run_cancel, queued prompt run",
        &cancelled,
        &names,
        json!({ "cancelled": true, "run_id": "<run>", "state": "cancelled" }),
    );
    assert_reply(
        "GET /api/run/{id}/status, cancelled while queued",
        &server.ended_run(&run).await,
        &names,
        json!({
            "id": "<run>",
            "prompt": "add a report",
            "status": "cancelled",
            "verdict": "cancelled",
            "success": null,
            "output_text": null,
            "error": null,
            "finished": true,
        }),
    );
    assert_summary(
        "run_status, cancelled while queued",
        &server.run_status(&run).await,
        &names,
        summary("cancelled", json!("cancelled"), json!(null), false),
    );

    // The plan run stops: the workspace is free.
    server
        .tool("run_cancel", json!({ "run_id": plan_run }))
        .await;
    server.ended_plan(&plan_run).await;

    // Running, then cancelled while it runs.
    let running = server
        .tool(
            "run_prompt",
            json!({ "prompt": "hold the line", "max_usd": 1.0 }),
        )
        .await;
    let run = run_id_of(&running);
    let names = [(run.as_str(), "<run>")];
    assert_reply(
        "run_prompt, running",
        &running,
        &names,
        json!({
            "run_id": "<run>",
            "state": "running",
            "position": null,
            "links": {
                "summary": "/api/runs/<run>/summary",
                "status": "/api/run/<run>/status",
            },
        }),
    );
    let (_, body) = server.get(&format!("/api/run/{run}/status")).await;
    assert_reply(
        "GET /api/run/{id}/status, running",
        &body,
        &names,
        json!({
            "id": "<run>",
            "prompt": "hold the line",
            "status": "running",
            "verdict": null,
            "success": null,
            "output_text": null,
            "error": null,
            "finished": false,
        }),
    );
    assert_summary(
        "run_status, running",
        &server.run_status(&run).await,
        &names,
        summary("running", json!(null), json!(null), true),
    );
    let cancelled = server.tool("run_cancel", json!({ "run_id": run })).await;
    assert_reply(
        "run_cancel, running prompt run",
        &cancelled,
        &names,
        json!({ "cancelled": true, "run_id": "<run>", "state": "cancelled" }),
    );
    assert_reply(
        "GET /api/run/{id}/status, cancelled while it ran",
        &server.ended_run(&run).await,
        &names,
        json!({
            "id": "<run>",
            "prompt": "hold the line",
            "status": "cancelled",
            "verdict": "cancelled",
            "success": false,
            "output_text": null,
            "error": null,
            "finished": true,
        }),
    );
    let summary_reply = server.run_status(&run).await;
    assert_summary(
        "run_status, cancelled while it ran",
        &summary_reply,
        &names,
        summary("cancelled", json!("cancelled"), json!(null), false),
    );
    let (status, rest_summary) = server.get(&format!("/api/runs/{run}/summary")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        normalized(&rest_summary, &names),
        normalized(&summary_reply, &names),
        "GET /api/runs/{{id}}/summary answers what run_status does"
    );
    let again = server.tool("run_cancel", json!({ "run_id": run })).await;
    assert_reply(
        "run_cancel, a prompt run that ended",
        &again,
        &names,
        json!({
            "content": [{ "type": "text", "text": "the run has already ended" }],
            "isError": true,
            "structuredContent": {
                "error": { "code": "conflict", "message": "the run has already ended" },
            },
        }),
    );

    // Succeeded, failed with an error, failed by its verdict.
    for (prompt, expected) in [
        (
            "write the report",
            json!({
                "id": "<run>",
                "prompt": "write the report",
                "status": "succeeded",
                "verdict": "succeeded",
                "success": true,
                "output_text": "Done.",
                "error": null,
                "finished": true,
            }),
        ),
        (
            "error out",
            json!({
                "id": "<run>",
                "prompt": "error out",
                "status": "failed",
                "verdict": "failed",
                "success": false,
                "output_text": null,
                "error": "run failed: the runner lock is taken",
                "finished": true,
            }),
        ),
        (
            "reject it",
            json!({
                "id": "<run>",
                "prompt": "reject it",
                "status": "failed",
                "verdict": "failed",
                "success": false,
                "output_text": "Not done.",
                "error": null,
                "finished": true,
            }),
        ),
    ] {
        let started = server
            .tool("run_prompt", json!({ "prompt": prompt, "max_usd": 1.0 }))
            .await;
        let run = run_id_of(&started);
        let names = [(run.as_str(), "<run>")];
        let ended = server.ended_run(&run).await;
        assert_reply(
            &format!("GET /api/run/{{id}}/status, {prompt}"),
            &ended,
            &names,
            expected.clone(),
        );
        assert_summary(
            &format!("run_status, {prompt}"),
            &server.run_status(&run).await,
            &names,
            summary(
                expected["status"].as_str().expect("a state"),
                expected["status"].clone(),
                json!(null),
                false,
            ),
        );
    }
}

/// An agent's answer (`POST /api/agents/{id}/message` with no agent registered): one model call
/// that no gate checks, unless the runtime's gates did. The message's reply and `GET
/// /api/run/{id}/status` say how it ended.
#[tokio::test]
async fn agent_answer_replies() {
    let dir = tempfile::tempdir().expect("tempdir");
    let server = Server::start(dir.path());
    let cases = [
        (
            "say hello",
            StatusCode::OK,
            json!({ "run_id": "<run>", "agent_id": "helper", "status": "completed", "response": "Hello." }),
            json!({ "status": "unverified", "verdict": "unverified", "success": false, "output_text": "Hello.", "error": null }),
        ),
        (
            "get it checked",
            StatusCode::OK,
            json!({ "run_id": "<run>", "agent_id": "helper", "status": "completed", "response": "Checked." }),
            json!({ "status": "succeeded", "verdict": "succeeded", "success": true, "output_text": "Checked.", "error": null }),
        ),
        (
            "this is rejected",
            StatusCode::OK,
            json!({ "run_id": "<run>", "agent_id": "helper", "status": "completed", "response": "Not done." }),
            json!({ "status": "failed", "verdict": "failed", "success": false, "output_text": "Not done.", "error": null }),
        ),
        (
            "the model is unreachable",
            StatusCode::BAD_GATEWAY,
            json!({ "run_id": "<run>", "agent_id": "helper", "status": "failed", "error": "run failed: the model is unreachable" }),
            json!({ "status": "failed", "verdict": "failed", "success": false, "output_text": null, "error": "run failed: the model is unreachable" }),
        ),
    ];
    for (message, status, reply, ended) in cases {
        let (got, body) = server
            .send(
                Method::POST,
                "/api/agents/helper/message",
                Some(json!({ "message": message })),
            )
            .await;
        assert_eq!(got, status, "{message}: {body}");
        let run = run_id_of(&body);
        let names = [(run.as_str(), "<run>")];
        assert_reply(&format!("agent message, {message}"), &body, &names, reply);
        let status = server.ended_run(&run).await;
        let mut expected = ended;
        expected["id"] = json!("<run>");
        expected["prompt"] = status["prompt"].clone();
        expected["finished"] = json!(true);
        assert!(
            status["prompt"]
                .as_str()
                .is_some_and(|prompt| prompt.contains(message)),
            "{status}"
        );
        assert_reply(
            &format!("GET /api/run/{{id}}/status, agent answer {message}"),
            &status,
            &names,
            expected,
        );
    }
}

// ---------------------------------------------------------------------------
// Plan runs
// ---------------------------------------------------------------------------

/// A plan run (`plan_run`, `POST /api/plans/{id}/execute`): queued, cancelled while queued,
/// running, cancelled while it runs, succeeded, failed with task-level failures, refused before
/// it started, and ended by a task that panicked. `GET /api/plans/{id}/status`, `run_status`
/// and `run_cancel` answer for each.
#[tokio::test]
async fn plan_run_replies() {
    let dir = tempfile::tempdir().expect("tempdir");
    let server = Server::start(dir.path());
    let workdir = dir.path().display().to_string();

    // Running.
    let started = server
        .tool("plan_run", json!({ "plan_id": "held", "max_usd": 1.0 }))
        .await;
    let held = run_id_of(&started);
    let names = [(held.as_str(), "<run>"), (workdir.as_str(), "<workdir>")];
    assert_reply(
        "plan_run, running",
        &started,
        &names,
        json!({
            "run_id": "<run>",
            "state": "running",
            "position": null,
            "links": {
                "summary": "/api/runs/<run>/summary",
                "status": "/api/plans/<run>/status",
            },
        }),
    );
    let running = json!({
        "id": "<run>",
        "run_id": "<run>",
        "plan_dir": "<workdir>/plans/held",
        "status": "running",
        "error": null,
        "finished": false,
        "finished_at": null,
    });
    for id in ["held", held.as_str()] {
        let (status, body) = server.get(&format!("/api/plans/{id}/status")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_reply(
            "GET /api/plans/{id}/status, running",
            &body,
            &names,
            running.clone(),
        );
    }
    assert_summary(
        "run_status, running plan run",
        &server.run_status(&held).await,
        &names,
        summary("running", json!(null), json!(null), true),
    );

    // Queued behind it, then cancelled while queued.
    let queued = server
        .tool("plan_run", json!({ "plan_id": "beta", "max_usd": 1.0 }))
        .await;
    let beta = run_id_of(&queued);
    let names = [(beta.as_str(), "<run>"), (workdir.as_str(), "<workdir>")];
    assert_reply(
        "plan_run, queued",
        &queued,
        &names,
        json!({
            "run_id": "<run>",
            "state": "queued",
            "position": 1,
            "links": {
                "summary": "/api/runs/<run>/summary",
                "status": "/api/plans/<run>/status",
            },
        }),
    );
    let (_, body) = server.get("/api/plans/beta/status").await;
    assert_reply(
        "GET /api/plans/{id}/status, queued",
        &body,
        &names,
        json!({
            "id": "<run>",
            "run_id": "<run>",
            "plan_dir": "<workdir>/plans/beta",
            "status": "queued",
            "position": 1,
            "queued_at": "<volatile>",
            "error": null,
            "finished": false,
            "finished_at": null,
        }),
    );
    assert_summary(
        "run_status, queued plan run",
        &server.run_status(&beta).await,
        &names,
        summary("queued", json!(null), json!(1), true),
    );
    let cancelled = server.tool("run_cancel", json!({ "run_id": beta })).await;
    assert_reply(
        "run_cancel, queued plan run",
        &cancelled,
        &names,
        json!({ "cancelled": true, "run_id": "<run>", "state": "cancelled" }),
    );
    let cancelled_queued = json!({
        "id": "<run>",
        "run_id": "<run>",
        "plan_dir": "<workdir>/plans/beta",
        "status": "cancelled",
        "error": null,
        "finished": true,
        "finished_at": "<volatile>",
    });
    for id in ["beta", beta.as_str()] {
        let (_, body) = server.get(&format!("/api/plans/{id}/status")).await;
        assert_reply(
            "GET /api/plans/{id}/status, cancelled while queued",
            &body,
            &names,
            cancelled_queued.clone(),
        );
    }
    assert_summary(
        "run_status, plan run cancelled while queued",
        &server.run_status(&beta).await,
        &names,
        summary("cancelled", json!("cancelled"), json!(null), false),
    );

    // The running one, cancelled.
    let names = [(held.as_str(), "<run>"), (workdir.as_str(), "<workdir>")];
    let cancelled = server.tool("run_cancel", json!({ "run_id": "held" })).await;
    assert_reply(
        "run_cancel, running plan run",
        &cancelled,
        &names,
        json!({ "cancelled": true, "run_id": "<run>", "state": "cancelled" }),
    );
    assert_reply(
        "GET /api/plans/{id}/status, cancelled while it ran",
        &server.ended_plan("held").await,
        &names,
        json!({
            "id": "<run>",
            "run_id": "<run>",
            "plan_dir": "<workdir>/plans/held",
            "status": "cancelled",
            "error": null,
            "finished": true,
            "finished_at": "<volatile>",
        }),
    );
    assert_summary(
        "run_status, plan run cancelled while it ran",
        &server.run_status(&held).await,
        &names,
        summary("cancelled", json!("cancelled"), json!(null), false),
    );
    let again = server.tool("run_cancel", json!({ "run_id": "held" })).await;
    assert_reply(
        "run_cancel, a plan run that ended",
        &again,
        &names,
        json!({
            "content": [{ "type": "text", "text": "no active execution for this plan" }],
            "isError": true,
            "structuredContent": {
                "error": { "code": "not_found", "message": "no active execution for this plan" },
            },
        }),
    );

    // Succeeded, failed, refused before it started, and ended by a panic.
    let (_, body) = server
        .send(Method::POST, "/api/plans/passing/execute", None)
        .await;
    let passing = run_id_of(&body);
    server.runtime.release.add_permits(1);
    let names = [(passing.as_str(), "<run>"), (workdir.as_str(), "<workdir>")];
    assert_reply(
        "GET /api/plans/{id}/status, succeeded",
        &server.ended_plan("passing").await,
        &names,
        json!({
            "id": "<run>",
            "run_id": "<run>",
            "plan_dir": "<workdir>/plans/passing",
            "status": "succeeded",
            "error": null,
            "finished": true,
            "finished_at": "<volatile>",
        }),
    );
    assert_summary(
        "run_status, succeeded plan run",
        &server.run_status(&passing).await,
        &names,
        summary("succeeded", json!("succeeded"), json!(null), false),
    );

    for (plan, error) in [
        ("failing", "plan failing completed with task-level failures"),
        (
            "broken",
            "plan execution failed for broken: the plan does not load",
        ),
    ] {
        let (_, body) = server
            .send(Method::POST, &format!("/api/plans/{plan}/execute"), None)
            .await;
        let run = run_id_of(&body);
        let names = [(run.as_str(), "<run>"), (workdir.as_str(), "<workdir>")];
        assert_reply(
            &format!("GET /api/plans/{{id}}/status, {plan}"),
            &server.ended_plan(plan).await,
            &names,
            json!({
                "id": "<run>",
                "run_id": "<run>",
                "plan_dir": format!("<workdir>/plans/{plan}"),
                "status": "failed",
                "error": error,
                "finished": true,
                "finished_at": "<volatile>",
            }),
        );
    }

    let (_, body) = server
        .send(Method::POST, "/api/plans/panics/execute", None)
        .await;
    let panicked = run_id_of(&body);
    let names = [
        (panicked.as_str(), "<run>"),
        (workdir.as_str(), "<workdir>"),
    ];
    assert_reply(
        "GET /api/plans/{id}/status, its task panicked",
        &server.ended_plan("panics").await,
        &names,
        json!({
            "id": "<run>",
            "run_id": "<run>",
            "plan_dir": "<workdir>/plans/panics",
            "status": "failed",
            "error": null,
            "finished": true,
            "finished_at": null,
        }),
    );

    // An ended run's status outlives the handle GC (G43).
    server.collect().await;
    let names = [(passing.as_str(), "<run>"), (workdir.as_str(), "<workdir>")];
    let (_, body) = server.get("/api/plans/passing/status").await;
    assert_eq!(body["status"], "succeeded", "{}", normalized(&body, &names));
}

// ---------------------------------------------------------------------------
// Plan writes and the kept record of finished operations
// ---------------------------------------------------------------------------

/// A plan write (`plan_generate`, `POST /api/plans/generate`): running, cancelled, written and
/// failed. `GET /api/operations/{id}`, `run_status` and `run_cancel` answer for each while its
/// handle is held, once the handle GC dropped it, and after a restart.
#[tokio::test]
async fn plan_write_replies() {
    let dir = tempfile::tempdir().expect("tempdir");
    let server = Server::start(dir.path());

    // Running, then cancelled.
    let started = server
        .tool(
            "plan_generate",
            json!({ "prompt": "hold the plan", "title": "Write One" }),
        )
        .await;
    let held = run_id_of(&started);
    let held_plan = started["plan_id"].as_str().expect("a plan id").to_string();
    let names = [(held.as_str(), "<op>"), (held_plan.as_str(), "<plan>")];
    assert_reply(
        "plan_generate",
        &started,
        &names,
        json!({
            "run_id": "<op>",
            "plan_id": "<plan>",
            "state": "running",
            "links": { "operation": "/api/operations/<op>", "plan": "/api/plans/<plan>" },
            "max_usd": 2.0,
            "max_usd_source": "config",
        }),
    );
    let running = server
        .until(
            "the write reports its first call",
            || async { server.get(&format!("/api/operations/{held}")).await.1 },
            |status| status["progress"]["calls"] == 1,
        )
        .await;
    let progress = json!({ "stage": "planning", "calls": 1, "cost_usd": 0.0375 });
    assert_reply(
        "GET /api/operations/{id}, running",
        &running,
        &names,
        json!({
            "id": "<op>",
            "kind": "plan_generate:<plan>",
            "status": "running",
            "elapsed_secs": "<volatile>",
            "progress": progress,
        }),
    );
    assert_reply(
        "run_status, running plan write",
        &server.run_status(&held).await,
        &names,
        json!({
            "run_id": "<op>",
            "kind": "plan_generate:<plan>",
            "state": "running",
            "active": true,
            "result": null,
            "error": null,
            "elapsed_secs": "<volatile>",
            "progress": progress,
        }),
    );
    let cancelled_answer = json!({
        "cancelled": true,
        "run_id": "<op>",
        "plan_id": "<plan>",
        "state": "cancelled",
        "cost_usd": 0.0375,
    });
    assert_reply(
        "run_cancel, running plan write",
        &server.tool("run_cancel", json!({ "run_id": held })).await,
        &names,
        cancelled_answer.clone(),
    );

    // Written, and failed.
    let written = server
        .tool(
            "plan_generate",
            json!({ "prompt": "write the plan", "title": "Write Two" }),
        )
        .await;
    let write = run_id_of(&written);
    let write_plan = written["plan_id"].as_str().expect("a plan id").to_string();
    let failed = server
        .tool(
            "plan_generate",
            json!({ "prompt": "fail the plan", "title": "Write Three" }),
        )
        .await;
    let fail = run_id_of(&failed);
    let fail_plan = failed["plan_id"].as_str().expect("a plan id").to_string();
    for id in [&write, &fail] {
        server.ended_operation(id).await;
    }

    // What each answers: while its handle is held, once collected, and after a restart.
    let all_names = [
        (held.as_str(), "<held>"),
        (held_plan.as_str(), "<held-plan>"),
        (write.as_str(), "<write>"),
        (write_plan.as_str(), "<write-plan>"),
        (fail.as_str(), "<fail>"),
        (fail_plan.as_str(), "<fail-plan>"),
    ];
    let writes = [
        ("held", held.as_str()),
        ("write", write.as_str()),
        ("fail", fail.as_str()),
    ];
    let result = json!({ "slug": "<write-plan>", "task_count": 1, "cost_usd": 0.0375 });
    let expected = json!({
            "held: GET /api/operations/{id}": {
                "id": "<held>",
                "kind": "plan_generate:<held-plan>",
                "status": "cancelled",
                "progress": progress,
            },
            "held: run_status": {
                "run_id": "<held>",
                "kind": "plan_generate:<held-plan>",
                "state": "cancelled",
                "active": false,
                "result": null,
                "error": null,
                "progress": progress,
            },
            "held: run_cancel": {
                "cancelled": true,
                "run_id": "<held>",
                "plan_id": "<held-plan>",
                "state": "cancelled",
                "cost_usd": 0.0375,
                "already_ended": true,
            },
            "write: GET /api/operations/{id}": {
                "id": "<write>",
                "kind": "plan_generate:<write-plan>",
                "status": "completed",
                "result": result,
                "progress": progress,
            },
            "write: run_status": {
                "run_id": "<write>",
                "kind": "plan_generate:<write-plan>",
                "state": "succeeded",
                "active": false,
                "result": result,
                "error": null,
                "progress": progress,
            },
            "write: run_cancel": {
                "content": [{ "type": "text", "text": "the write of plan '<write-plan>' had already written it" }],
                "isError": true,
                "structuredContent": {
                    "error": {
                        "code": "conflict",
                        "message": "the write of plan '<write-plan>' had already written it",
                    },
                },
            },
            "fail: GET /api/operations/{id}": {
                "id": "<fail>",
                "kind": "plan_generate:<fail-plan>",
                "status": "failed",
                "error": "plan generation failed for <fail-plan>: the planner refused",
                "progress": progress,
            },
            "fail: run_status": {
                "run_id": "<fail>",
                "kind": "plan_generate:<fail-plan>",
                "state": "failed",
                "active": false,
                "result": null,
                "error": "plan generation failed for <fail-plan>: the planner refused",
                "progress": progress,
            },
            "fail: run_cancel": {
                "content": [{ "type": "text", "text": "the write of plan '<fail-plan>' had already failed" }],
                "isError": true,
                "structuredContent": {
                    "error": {
                        "code": "conflict",
                        "message": "the write of plan '<fail-plan>' had already failed",
                    },
                },
            },
    });
    assert_reply(
        "plan writes, held",
        &write_replies(&server, &writes).await,
        &all_names,
        expected.clone(),
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            server.collect().await;
            let held = server.state.runs.read().await.operations().count();
            if held == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the handle GC drops every write");
    assert_reply(
        "plan writes, collected",
        &write_replies(&server, &writes).await,
        &all_names,
        expected.clone(),
    );
    let runtime = Arc::clone(&server.runtime);
    drop(server);
    let restarted = Server::start_over(dir.path(), runtime);
    assert_reply(
        "plan writes, after a restart",
        &write_replies(&restarted, &writes).await,
        &all_names,
        expected,
    );

    // Every row the kept record holds is one an older roko reads.
    for row in kept_rows(dir.path()) {
        let older: OlderFinishedOperation = serde_json::from_value(row.clone())
            .unwrap_or_else(|error| panic!("an older roko cannot read {row}: {error}"));
        let expected = if older.id == held {
            OlderOperationStatus::Cancelled
        } else if older.id == write {
            OlderOperationStatus::Completed {
                result: Some(
                    json!({ "slug": write_plan, "task_count": 1, "cost_usd": 0.0375 }).to_string(),
                ),
            }
        } else {
            OlderOperationStatus::Failed {
                error: format!("plan generation failed for {fail_plan}: the planner refused"),
            }
        };
        assert_eq!(older.status, expected, "{row}");
        assert_eq!(older.progress, Some(progress.clone()), "{row}");
    }
}

/// What `GET /api/operations/{id}`, `run_status` and `run_cancel` answer for each named plan
/// write of `writes`, by its name and the route.
async fn write_replies(server: &Server, writes: &[(&str, &str)]) -> Value {
    let mut replies = serde_json::Map::new();
    for (name, id) in writes {
        let (status, body) = server.get(&format!("/api/operations/{id}")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        replies.insert(format!("{name}: GET /api/operations/{{id}}"), body);
        replies.insert(format!("{name}: run_status"), server.run_status(id).await);
        replies.insert(
            format!("{name}: run_cancel"),
            server.tool("run_cancel", json!({ "run_id": id })).await,
        );
    }
    Value::Object(replies)
}

/// The rows `.roko/state/operations.jsonl` holds in `workdir`.
fn kept_rows(workdir: &Path) -> Vec<Value> {
    let path = roko_core::layout::RokoLayout::for_project(workdir)
        .state_dir()
        .join("operations.jsonl");
    std::fs::read_to_string(&path)
        .expect("the kept record")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a JSON row"))
        .collect()
}

/// A finished operation as roko 2026-12-16 and older read and write a row of
/// `.roko/state/operations.jsonl`.
#[derive(Debug, serde::Deserialize, serde::Serialize)]
struct OlderFinishedOperation {
    id: String,
    kind: String,
    status: OlderOperationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    progress: Option<Value>,
    finished_at: chrono::DateTime<chrono::Utc>,
}

/// An operation's status as those binaries read and write it.
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case", tag = "state")]
enum OlderOperationStatus {
    Running,
    Completed { result: Option<String> },
    Failed { error: String },
    Cancelled,
}

/// Rows an older roko wrote answer as they did: a finished operation, a plan write that was
/// written, one that failed and one that was cancelled.
#[tokio::test]
async fn older_kept_rows_answer() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = roko_core::layout::RokoLayout::for_project(dir.path())
        .state_dir()
        .join("operations.jsonl");
    std::fs::create_dir_all(path.parent().expect("the state dir")).expect("the state dir");
    let rows = [
        OlderFinishedOperation {
            id: "op-answer".to_string(),
            kind: "test:answer".to_string(),
            status: OlderOperationStatus::Completed {
                result: Some(r#"{"answer":42}"#.to_string()),
            },
            progress: None,
            finished_at: chrono::Utc::now(),
        },
        OlderFinishedOperation {
            id: "op-written".to_string(),
            kind: "plan_generate:written".to_string(),
            status: OlderOperationStatus::Completed {
                result: Some(r#"{"slug":"written","task_count":2,"cost_usd":0.5}"#.to_string()),
            },
            progress: Some(json!({ "stage": "recording", "cost_usd": 0.5 })),
            finished_at: chrono::Utc::now(),
        },
        OlderFinishedOperation {
            id: "op-failed".to_string(),
            kind: "plan_generate:failed".to_string(),
            status: OlderOperationStatus::Failed {
                error: "the planner refused".to_string(),
            },
            progress: None,
            finished_at: chrono::Utc::now(),
        },
        OlderFinishedOperation {
            id: "op-cancelled".to_string(),
            kind: "plan_generate:cancelled".to_string(),
            status: OlderOperationStatus::Cancelled,
            progress: Some(json!({ "stage": "planning", "cost_usd": 0.25 })),
            finished_at: chrono::Utc::now(),
        },
        OlderFinishedOperation {
            id: "op-unparsed".to_string(),
            kind: "test:text".to_string(),
            status: OlderOperationStatus::Completed {
                result: Some("plain text".to_string()),
            },
            progress: None,
            finished_at: chrono::Utc::now(),
        },
    ];
    let text: String = rows
        .iter()
        .map(|row| serde_json::to_string(row).expect("a row") + "\n")
        .collect();
    std::fs::write(&path, text).expect("the kept record");
    let server = Server::start(dir.path());

    let mut replies = serde_json::Map::new();
    for id in [
        "op-answer",
        "op-written",
        "op-failed",
        "op-cancelled",
        "op-unparsed",
    ] {
        let (status, body) = server.get(&format!("/api/operations/{id}")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        replies.insert(format!("{id}: GET /api/operations/{{id}}"), body);
        replies.insert(format!("{id}: run_status"), server.run_status(id).await);
    }
    for id in ["op-written", "op-failed", "op-cancelled"] {
        replies.insert(
            format!("{id}: run_cancel"),
            server.tool("run_cancel", json!({ "run_id": id })).await,
        );
    }
    let conflict = |message: &str| {
        json!({
            "content": [{ "type": "text", "text": message }],
            "isError": true,
            "structuredContent": { "error": { "code": "conflict", "message": message } },
        })
    };
    assert_reply(
        "rows an older roko wrote",
        &Value::Object(replies),
        &[],
        json!({
            "op-answer: GET /api/operations/{id}": {
                "id": "op-answer", "kind": "test:answer", "status": "completed",
                "result": { "answer": 42 },
            },
            "op-answer: run_status": {
                "run_id": "op-answer", "kind": "test:answer", "state": "succeeded",
                "active": false, "result": { "answer": 42 }, "error": null,
            },
            "op-written: GET /api/operations/{id}": {
                "id": "op-written", "kind": "plan_generate:written", "status": "completed",
                "result": { "slug": "written", "task_count": 2, "cost_usd": 0.5 },
                "progress": { "stage": "recording", "cost_usd": 0.5 },
            },
            "op-written: run_status": {
                "run_id": "op-written", "kind": "plan_generate:written", "state": "succeeded",
                "active": false,
                "result": { "slug": "written", "task_count": 2, "cost_usd": 0.5 },
                "error": null,
                "progress": { "stage": "recording", "cost_usd": 0.5 },
            },
            "op-written: run_cancel": conflict("the write of plan 'written' had already written it"),
            "op-failed: GET /api/operations/{id}": {
                "id": "op-failed", "kind": "plan_generate:failed", "status": "failed",
                "error": "the planner refused",
            },
            "op-failed: run_status": {
                "run_id": "op-failed", "kind": "plan_generate:failed", "state": "failed",
                "active": false, "result": null, "error": "the planner refused",
            },
            "op-failed: run_cancel": conflict("the write of plan 'failed' had already failed"),
            "op-cancelled: GET /api/operations/{id}": {
                "id": "op-cancelled", "kind": "plan_generate:cancelled", "status": "cancelled",
                "progress": { "stage": "planning", "cost_usd": 0.25 },
            },
            "op-cancelled: run_status": {
                "run_id": "op-cancelled", "kind": "plan_generate:cancelled", "state": "cancelled",
                "active": false, "result": null, "error": null,
                "progress": { "stage": "planning", "cost_usd": 0.25 },
            },
            "op-cancelled: run_cancel": {
                "cancelled": true, "run_id": "op-cancelled", "plan_id": "cancelled",
                "state": "cancelled", "cost_usd": 0.25, "already_ended": true,
            },
            "op-unparsed: GET /api/operations/{id}": {
                "id": "op-unparsed", "kind": "test:text", "status": "completed",
            },
            "op-unparsed: run_status": {
                "run_id": "op-unparsed", "kind": "test:text", "state": "succeeded",
                "active": false, "result": null, "error": null,
            },
        }),
    );
}

// ---------------------------------------------------------------------------
// Confirmations and staged effects
// ---------------------------------------------------------------------------

/// `confirm_pending` and `confirm_answer` (9137), `effects_pending` and `effect_decide` (9138):
/// a confirmation a run's task waits for, answered once, and a staged effect, decided once.
#[tokio::test]
async fn confirm_and_effect_replies() {
    let dir = tempfile::tempdir().expect("tempdir");
    let server = Server::start(dir.path());
    let holds = roko_core::layout::RokoLayout::for_project(dir.path())
        .state_dir()
        .join("review-holds")
        .join("p1");
    std::fs::create_dir_all(&holds).expect("the holds directory");
    std::fs::write(
        holds.join("T1.json"),
        json!({
            "schema_version": 1,
            "kind": "confirm",
            "plan_id": "p1",
            "task_id": "T1",
            "title": "Write the report",
            "run_id": "run-1",
            "attempt_key": "run-1:p1:T1:1",
            "question": "Is this what you asked for?",
            "summary": "REPORT.md",
            "timeout_secs": 1800,
            "held_at": "2026-10-13T14:28:53.126917+00:00",
        })
        .to_string(),
    )
    .expect("write the hold");

    let mut replies = serde_json::Map::new();
    replies.insert(
        "confirm_pending".into(),
        server
            .tool("confirm_pending", json!({ "run_id": "run-1" }))
            .await,
    );
    replies.insert(
        "confirm_pending, another run".into(),
        server
            .tool("confirm_pending", json!({ "run_id": "run-2" }))
            .await,
    );
    let answer = json!({
        "run_id": "run-1",
        "task_id": "T1",
        "attempt_key": "run-1:p1:T1:1",
        "approve": true,
        "note": "looks right",
    });
    replies.insert(
        "confirm_answer".into(),
        server.tool("confirm_answer", answer).await,
    );
    let unknown = json!({
        "run_id": "run-1",
        "task_id": "T9",
        "attempt_key": "run-1:p1:T9:1",
        "approve": false,
    });
    replies.insert(
        "confirm_answer, no such hold".into(),
        server.tool("confirm_answer", unknown).await,
    );
    replies.insert(
        "effects_pending".into(),
        server.tool("effects_pending", json!({})).await,
    );
    let decide = json!({ "effect_id": "effect-1", "approve": true, "note": "go ahead" });
    replies.insert(
        "effect_decide".into(),
        server.tool("effect_decide", decide.clone()).await,
    );
    replies.insert(
        "effect_decide, again".into(),
        server.tool("effect_decide", decide).await,
    );
    replies.insert(
        "effects_pending, decided".into(),
        server.tool("effects_pending", json!({})).await,
    );
    assert_reply(
        "confirmations and effects",
        &Value::Object(replies),
        &[],
        json!({
            "confirm_pending": {
                "pending": [{
                    "plan_id": "p1",
                    "task_id": "T1",
                    "title": "Write the report",
                    "attempt_key": "run-1:p1:T1:1",
                    "question": "Is this what you asked for?",
                    "summary": "REPORT.md",
                    "held_at": "2026-10-13T14:28:53.126917+00:00",
                    "timeout_secs": 1800,
                    "deadline_at": "2026-10-13T14:58:53.126917+00:00",
                }],
            },
            "confirm_pending, another run": { "pending": [] },
            "confirm_answer": {
                "run_id": "run-1",
                "task_id": "T1",
                "attempt_key": "run-1:p1:T1:1",
                "decision": "approved",
            },
            "confirm_answer, no such hold": {
                "content": [{
                    "type": "text",
                    "text": "task T9 of run run-1 waits for no confirmation of attempt run-1:p1:T9:1",
                }],
                "isError": true,
                "structuredContent": {
                    "error": {
                        "code": "not_found",
                        "message": "task T9 of run run-1 waits for no confirmation of attempt run-1:p1:T9:1",
                    },
                },
            },
            "effects_pending": {
                "waiting": [{
                    "effect_id": "effect-1",
                    "tool": "mail.send",
                    "server": "mail",
                    "arguments": { "to": "string (15 chars)" },
                }],
                "decided": [],
            },
            "effect_decide": {
                "effect_id": "effect-1",
                "outcome": "applied",
                "decided_by": "local-mcp",
                "receipts": [{ "rung": "delivered", "passed": true }],
            },
            "effect_decide, again": {
                "content": [{
                    "type": "text",
                    "text": "effect effect-1 was decided already: applied",
                }],
                "isError": true,
                "structuredContent": {
                    "error": {
                        "code": "conflict",
                        "message": "effect effect-1 was decided already: applied",
                    },
                },
            },
            "effects_pending, decided": { "waiting": [], "decided": [] },
        }),
    );
}
