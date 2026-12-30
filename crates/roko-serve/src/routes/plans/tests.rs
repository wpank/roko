//! Tests of the plan routes and their handlers.

use super::*;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

use axum::body::{Body, to_bytes};
use axum::http::Request;
use roko_core::config::ServeAuthConfig;
use roko_runtime::cancel::CancelToken;
use tempfile::tempdir;
use tokio::sync::Notify;
use tower::ServiceExt;

use crate::deploy::create_backend;
use crate::routes::build_router;
use crate::run_table::Run;
use crate::runtime::{
    CliRuntime, DashboardInfo, NoOpRuntime, PlanExecutionResult, RunResult, SessionStatusInfo,
};

/// Calls recorded by `RecordingRuntime`.
///
/// `run_once` entries: `("once", workdir_string, prompt)`.
/// `run_plan` entries: `("plan", workdir_string, plan_target_string)`.
#[derive(Clone, Debug)]
struct RecordedCall {
    kind: &'static str,
    workdir: PathBuf,
    arg: String,
}

#[derive(Clone)]
struct RecordingRuntime {
    calls: Arc<Mutex<Vec<RecordedCall>>>,
    notify: Arc<Notify>,
    success: bool,
    call_count: Arc<AtomicUsize>,
    /// Optional group returned from `load_plan_summary` so tests can
    /// assert that the plan directory is derived from the group.
    group: Option<String>,
    /// Most-recently-received `PlanRunOptions` from `run_plan_with_options`.
    last_options: Arc<Mutex<Option<PlanRunOptions>>>,
    /// When `Some(id)`, `load_plan_summary` and `load_plan_tasks` return
    /// data only for that plan id; any other id returns `Ok(None)` (404).
    /// When `None`, all ids are accepted (backward-compat default).
    known_plan_id: Option<String>,
    /// Tasks returned by `load_plan_tasks`.  When empty, a single default
    /// task (id="T1", tier="focused", completed=false) is synthesised.
    plan_tasks: Vec<crate::plan_types::PlanTaskDto>,
    /// Optional `estimated_minutes` returned from `load_plan_summary`.
    summary_estimated_minutes: Option<u32>,
}

#[async_trait::async_trait]
impl CliRuntime for RecordingRuntime {
    async fn run_once(&self, workdir: &std::path::Path, prompt: &str) -> anyhow::Result<RunResult> {
        self.calls.lock().expect("lock calls").push(RecordedCall {
            kind: "once",
            workdir: workdir.to_path_buf(),
            arg: prompt.to_string(),
        });
        self.call_count.fetch_add(1, Ordering::SeqCst);
        self.notify.notify_waiters();
        Ok(RunResult {
            success: self.success,
            output_text: None,
            usage: None,
            gate_results: Vec::new(),
        })
    }

    async fn run_plan(
        &self,
        workdir: &std::path::Path,
        plan_target: &std::path::Path,
    ) -> anyhow::Result<PlanExecutionResult> {
        self.calls.lock().expect("lock calls").push(RecordedCall {
            kind: "plan",
            workdir: workdir.to_path_buf(),
            arg: plan_target.to_string_lossy().into_owned(),
        });
        self.call_count.fetch_add(1, Ordering::SeqCst);
        self.notify.notify_waiters();
        Ok(PlanExecutionResult {
            success: self.success,
            output_text: None,
            gate_results: Vec::new(),
        })
    }

    /// Return a synthetic summary for a plan ID.
    ///
    /// When `self.known_plan_id` is `Some(id)`, only that id returns a
    /// summary; all other ids return `Ok(None)` (404).  When
    /// `known_plan_id` is `None`, every id is accepted (backward-compat
    /// default for tests that do not exercise 404 routing).
    async fn load_plan_summary(
        &self,
        _workdir: &std::path::Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<crate::plan_types::PlanSummaryDto>> {
        if let Some(ref known) = self.known_plan_id {
            if plan_id != known {
                return Ok(None);
            }
        }
        let task_count = if self.plan_tasks.is_empty() {
            1
        } else {
            self.plan_tasks.len()
        };
        Ok(Some(crate::plan_types::PlanSummaryDto {
            id: plan_id.to_string(),
            title: "Test Plan".to_string(),
            task_count,
            tasks_done: 0,
            tasks_failed: 0,
            completed: false,
            status: "ready".to_string(),
            superseded_by: None,
            fixture: false,
            old_format: false,
            last_error: None,
            group: self.group.clone(),
            estimated_minutes: self.summary_estimated_minutes,
        }))
    }

    /// Return synthetic tasks for a plan ID.
    ///
    /// When `self.known_plan_id` is `Some(id)`, only that id returns
    /// tasks; all other ids return `Ok(None)`.  When `known_plan_id` is
    /// `None`, every id is accepted.  The tasks returned are
    /// `self.plan_tasks` when non-empty; otherwise a single default
    /// task is synthesised.
    async fn load_plan_tasks(
        &self,
        _workdir: &std::path::Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<crate::plan_types::PlanTasksDto>> {
        if let Some(ref known) = self.known_plan_id {
            if plan_id != known {
                return Ok(None);
            }
        }
        let tasks: Vec<crate::plan_types::PlanTaskDto> = if self.plan_tasks.is_empty() {
            vec![crate::plan_types::PlanTaskDto {
                id: "T1".to_string(),
                title: "Default task".to_string(),
                description: None,
                role: None,
                tier: "focused".to_string(),
                status: "pending".to_string(),
                depends_on: vec![],
                files: vec![],
                completed: false,
                verify_phases: vec![],
                model_hint: None,
                estimated_minutes: None,
                verify: vec![],
            }]
        } else {
            self.plan_tasks.clone()
        };
        let task_count = tasks.len();
        Ok(Some(crate::plan_types::PlanTasksDto {
            plan_id: plan_id.to_string(),
            task_count,
            tasks,
            title: None,
            max_parallel: 1,
            plan_checks: Vec::new(),
            workspace_rungs: true,
            workspace_rung_names: Vec::new(),
        }))
    }

    /// A run that takes every control command: `("control", workdir,
    /// command)`.
    async fn send_run_control(
        &self,
        workdir: &std::path::Path,
        command: crate::runtime::RunControl,
    ) -> anyhow::Result<Option<crate::runtime::RunControlReply>> {
        self.calls.lock().expect("lock calls").push(RecordedCall {
            kind: "control",
            workdir: workdir.to_path_buf(),
            arg: command.label().to_string(),
        });
        Ok(Some(crate::runtime::RunControlReply {
            accepted: true,
            message: format!("{} taken", command.label()),
        }))
    }

    /// Override the default so that tests can inspect the options received
    /// by the executor (e.g. `force_resume`, `fresh`).
    async fn run_plan_with_options(
        &self,
        workdir: &std::path::Path,
        plan_target: &std::path::Path,
        options: PlanRunOptions,
    ) -> anyhow::Result<PlanExecutionResult> {
        *self.last_options.lock().expect("lock last_options") = Some(options);
        self.calls.lock().expect("lock calls").push(RecordedCall {
            kind: "plan",
            workdir: workdir.to_path_buf(),
            arg: plan_target.to_string_lossy().into_owned(),
        });
        self.call_count.fetch_add(1, Ordering::SeqCst);
        self.notify.notify_waiters();
        Ok(PlanExecutionResult {
            success: self.success,
            output_text: None,
            gate_results: Vec::new(),
        })
    }

    /// Return the ids from `only_plans` when given, or a single-element
    /// list so that `execute_plans` tests get a non-empty order without
    /// creating plan files on disk.
    async fn plan_run_order(
        &self,
        _workdir: &std::path::Path,
        _plan_target: &std::path::Path,
        only_plans: Option<Vec<String>>,
    ) -> anyhow::Result<Vec<String>> {
        Ok(only_plans.unwrap_or_else(|| vec!["mock-plan".to_string()]))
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

    fn dashboard_scaffold(&self, _workdir: &std::path::Path) -> DashboardInfo {
        DashboardInfo {
            rendered: String::new(),
        }
    }

    /// Return a synthetic plan source DTO.
    ///
    /// Returns `Ok(None)` when `known_plan_id` is set and does not match.
    async fn plan_source(
        &self,
        _workdir: &std::path::Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<crate::plan_types::PlanSourceDto>> {
        if let Some(ref known) = self.known_plan_id {
            if plan_id != known {
                return Ok(None);
            }
        }
        Ok(Some(crate::plan_types::PlanSourceDto {
            id: plan_id.to_string(),
            path: format!("plans/{plan_id}/tasks.toml"),
            toml: "[meta]\ntitle = \"Test Plan\"\n".to_string(),
        }))
    }

    /// Validate and save a plan source text.
    ///
    /// Returns `Ok(None)` when `known_plan_id` is set and does not match.
    /// Always returns `valid: true` otherwise (test stub).
    async fn save_plan_source(
        &self,
        _workdir: &std::path::Path,
        plan_id: &str,
        _toml: String,
    ) -> anyhow::Result<Option<crate::plan_types::PlanValidationDto>> {
        if let Some(ref known) = self.known_plan_id {
            if plan_id != known {
                return Ok(None);
            }
        }
        Ok(Some(
            crate::plan_types::PlanValidationDto::from_diagnostics(vec![]),
        ))
    }

    /// Validate a plan source text without saving.
    ///
    /// Returns `Ok(None)` when `known_plan_id` is set and does not match.
    /// Always returns `valid: true` otherwise (test stub).
    async fn validate_plan_source(
        &self,
        _workdir: &std::path::Path,
        plan_id: &str,
        _toml: Option<String>,
    ) -> anyhow::Result<Option<crate::plan_types::PlanValidationDto>> {
        if let Some(ref known) = self.known_plan_id {
            if plan_id != known {
                return Ok(None);
            }
        }
        Ok(Some(
            crate::plan_types::PlanValidationDto::from_diagnostics(vec![]),
        ))
    }

    /// Create a new plan.
    ///
    /// Returns `AlreadyExists` when `known_plan_id` matches the slug
    /// (simulating a plan that is already on disk).  Otherwise returns
    /// `Created` so callers can test the happy path.
    async fn create_plan(
        &self,
        _workdir: &std::path::Path,
        slug: &str,
        _title: &str,
    ) -> anyhow::Result<crate::plan_types::CreatePlanOutcome> {
        if self.known_plan_id.as_deref() == Some(slug) {
            return Ok(crate::plan_types::CreatePlanOutcome::AlreadyExists {
                slug: slug.to_string(),
            });
        }
        Ok(crate::plan_types::CreatePlanOutcome::Created {
            slug: slug.to_string(),
            path: format!("plans/{slug}"),
        })
    }

    /// Generate a plan from a prompt; records the call and returns a
    /// synthetic result with one plan target.
    async fn generate_plan_from_prompt(
        &self,
        workdir: &std::path::Path,
        slug: &str,
        prompt: &str,
    ) -> anyhow::Result<crate::runtime::PlanGenerationResult> {
        self.calls.lock().expect("lock calls").push(RecordedCall {
            kind: "plan_generate",
            workdir: workdir.to_path_buf(),
            arg: prompt.to_string(),
        });
        self.call_count.fetch_add(1, Ordering::SeqCst);
        self.notify.notify_waiters();
        let plan_dir = workdir.join("plans").join(slug);
        Ok(crate::runtime::PlanGenerationResult {
            plans_root: workdir.join("plans"),
            plan_targets: vec![plan_dir],
            artifacts: vec![],
            cost_usd: 0.0125,
            source_checks: None,
            repairs: Vec::new(),
        })
    }

    /// Plan for a chat host: records the call as `plan_generate_chat_host`,
    /// then plans as any request.
    async fn generate_plan_for_chat_host(
        &self,
        workdir: &std::path::Path,
        slug: &str,
        prompt: &str,
    ) -> anyhow::Result<crate::runtime::PlanGenerationResult> {
        self.calls.lock().expect("lock calls").push(RecordedCall {
            kind: "plan_generate_chat_host",
            workdir: workdir.to_path_buf(),
            arg: prompt.to_string(),
        });
        self.generate_plan_from_prompt(workdir, slug, prompt).await
    }
}

fn test_state() -> (tempfile::TempDir, Arc<AppState>) {
    let dir = tempdir().expect("tempdir");
    let workdir = dir.path().to_path_buf();
    let deploy_backend =
        Arc::from(create_backend("manual", None, None, None).expect("manual backend"));
    let state = Arc::new(
        AppState::new(
            workdir,
            Arc::new(NoOpRuntime),
            roko_core::config::schema::RokoConfig::default(),
            deploy_backend,
        )
        .expect("AppState::new"),
    );
    (dir, state)
}

pub(super) fn test_state_with_runtime(
    runtime: Arc<dyn CliRuntime>,
) -> (tempfile::TempDir, Arc<AppState>) {
    let dir = tempdir().expect("tempdir");
    let workdir = dir.path().to_path_buf();
    let deploy_backend =
        Arc::from(create_backend("manual", None, None, None).expect("manual backend"));
    let state = Arc::new(
        AppState::new(
            workdir,
            runtime,
            roko_core::config::schema::RokoConfig::default(),
            deploy_backend,
        )
        .expect("AppState::new"),
    );
    (dir, state)
}

#[tokio::test]
async fn get_plan_returns_404_for_missing_plan() {
    let (_dir, state) = test_state();

    let err = get_plan(State(state), Path("missing-plan".into()))
        .await
        .expect_err("missing plan should error");

    assert_eq!(err.status, axum::http::StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn execute_plan_returns_404_for_missing_plan() {
    let (_dir, state) = test_state();

    let err = match execute_plan(
        State(state),
        Path("missing-plan".into()),
        axum::body::Bytes::new(),
    )
    .await
    {
        Ok(_) => panic!("missing plan should error"),
        Err(err) => err,
    };

    assert_eq!(err.status, axum::http::StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn plan_status_returns_404_when_plan_is_not_active() {
    let (_dir, state) = test_state();

    let err = plan_status(State(state), Path("missing-plan".into()))
        .await
        .expect_err("missing active plan should error");

    assert_eq!(err.status, axum::http::StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn create_plan_rejects_blank_title() {
    let request = CreatePlanRequest {
        title: "   ".into(),
        slug: None,
    };
    assert!(
        request.validate().is_err(),
        "blank title must fail validation"
    );
}

#[tokio::test]
async fn create_plan_route_returns_top_level_validation_error() {
    let (_dir, state) = test_state();
    let app = build_router(
        Arc::clone(&state),
        &[],
        ServeAuthConfig {
            enabled: false,
            ..ServeAuthConfig::default()
        },
    );

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/plans")
                .body(Body::from(r#"{"title":"   ","description":"desc"}"#))
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let payload: Value = serde_json::from_slice(&body).expect("parse response body");
    assert_eq!(payload["code"], "validation_error");
    assert_eq!(payload["message"], "request body validation failed");
    assert!(payload.get("error").is_none());
}

// ── slug_from_title unit tests ────────────────────────────────────────

/// bug-7feee7: a first line longer than 80 bytes whose byte 80 falls
/// inside a multi-byte character is cut at a character boundary, so the
/// slug is derived instead of the request panicking.
#[tokio::test]
async fn derive_unique_slug_cuts_a_multi_byte_first_line_at_a_char_boundary() {
    let dir = tempdir().expect("tempdir");
    let prompt = format!("a{}\nsecond line", "é".repeat(100));
    assert!(!prompt.is_char_boundary(80));

    assert_eq!(derive_unique_slug(dir.path(), &prompt).await, "a");
}

#[test]
fn slug_from_title_basic() {
    assert_eq!(slug_from_title("Hello World"), "hello-world");
}

#[test]
fn slug_from_title_collapses_runs() {
    assert_eq!(slug_from_title("foo  --  bar"), "foo-bar");
}

#[test]
fn slug_from_title_truncates_at_48() {
    let long = "a".repeat(60);
    let s = slug_from_title(&long);
    assert!(s.len() <= 48);
}

#[test]
fn slug_from_title_strips_leading_trailing_separators() {
    assert_eq!(slug_from_title("  hello  "), "hello");
}

// ── create_plan handler tests ─────────────────────────────────────────

#[tokio::test]
async fn create_plan_201_via_router() {
    let runtime = recording_runtime_for_plan("other-plan");
    let (_dir, state) = test_state_with_runtime(runtime);
    let app = build_router(
        Arc::clone(&state),
        &[],
        ServeAuthConfig {
            enabled: false,
            ..ServeAuthConfig::default()
        },
    );

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/plans")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"title":"My New Plan"}"#))
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), axum::http::StatusCode::CREATED);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let payload: Value = serde_json::from_slice(&body).expect("parse response body");
    // id must be the slug derived from the title
    assert_eq!(payload["id"], "my-new-plan");
    assert_eq!(payload["path"], "plans/my-new-plan");
}

#[tokio::test]
async fn create_plan_409_when_slug_already_exists() {
    // known_plan_id == slug → runtime returns AlreadyExists → 409.
    let runtime = recording_runtime_for_plan("existing-plan");
    let (_dir, state) = test_state_with_runtime(runtime);
    let app = build_router(
        Arc::clone(&state),
        &[],
        ServeAuthConfig {
            enabled: false,
            ..ServeAuthConfig::default()
        },
    );

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/plans")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"title":"Existing Plan","slug":"existing-plan"}"#,
                ))
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), axum::http::StatusCode::CONFLICT);
}

#[tokio::test]
async fn create_plan_uses_explicit_slug_over_derived() {
    let runtime = recording_runtime_for_plan("other");
    let (_dir, state) = test_state_with_runtime(runtime);
    let app = build_router(
        Arc::clone(&state),
        &[],
        ServeAuthConfig {
            enabled: false,
            ..ServeAuthConfig::default()
        },
    );

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/plans")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"title":"Something Else","slug":"my-slug"}"#))
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), axum::http::StatusCode::CREATED);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let payload: Value = serde_json::from_slice(&body).expect("parse response body");
    assert_eq!(payload["id"], "my-slug");
    assert_eq!(payload["path"], "plans/my-slug");
}

#[tokio::test]
async fn create_plan_rejects_path_traversal_slug() {
    let runtime = recording_runtime_for_plan("x");
    let (_dir, state) = test_state_with_runtime(runtime);
    let app = build_router(
        Arc::clone(&state),
        &[],
        ServeAuthConfig {
            enabled: false,
            ..ServeAuthConfig::default()
        },
    );

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/plans")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"title":"x","slug":"../etc/passwd"}"#))
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn generate_plan_rejects_empty_slug() {
    // Blank slug → 422 from validate_payload.
    let req = GenerateRequest {
        slug: Some("  ".into()),
        prompt: None,
        spec_path: None,
        max_usd: None,
    };
    assert!(req.validate_payload().is_err());
}

#[tokio::test]
async fn generate_plan_rejects_neither_field() {
    let req = GenerateRequest {
        slug: None,
        prompt: None,
        spec_path: None,
        max_usd: None,
    };
    let err = req.validate_payload().unwrap_err();
    // Must be a 422.
    assert_eq!(err.status.as_u16(), 422);
}

#[tokio::test]
async fn generate_plan_rejects_both_fields() {
    let req = GenerateRequest {
        slug: Some("demo".into()),
        prompt: Some("build something".into()),
        spec_path: None,
        max_usd: None,
    };
    let err = req.validate_payload().unwrap_err();
    assert_eq!(err.status.as_u16(), 422);
}

#[tokio::test]
async fn generate_plan_rejects_blank_prompt() {
    let req = GenerateRequest {
        slug: None,
        prompt: Some("   ".into()),
        spec_path: None,
        max_usd: None,
    };
    let err = req.validate_payload().unwrap_err();
    assert_eq!(err.status.as_u16(), 422);
}

#[tokio::test]
async fn generate_plan_accepts_prompt_only() {
    let req = GenerateRequest {
        slug: None,
        prompt: Some("build a widget".into()),
        spec_path: None,
        max_usd: None,
    };
    assert!(req.validate_payload().is_ok());
}

#[tokio::test]
async fn execute_plan_runs_runtime_with_plan_context() {
    let runtime = Arc::new(RecordingRuntime {
        calls: Arc::new(Mutex::new(Vec::new())),
        notify: Arc::new(Notify::new()),
        success: true,
        call_count: Arc::new(AtomicUsize::new(0)),
        group: None,
        last_options: Arc::new(Mutex::new(None)),
        known_plan_id: None,
        plan_tasks: vec![],
        summary_estimated_minutes: None,
    });
    let notify = Arc::clone(&runtime.as_ref().notify);
    let calls = Arc::clone(&runtime.as_ref().calls);
    let (_dir, state) = test_state_with_runtime(runtime);

    // RecordingRuntime.load_plan_summary returns a synthetic DTO for any
    // plan ID, so the directory does not need to exist on disk for the
    // existence check. We create it anyway to keep the test realistic and
    // to verify the target path passed to run_plan is the directory.
    let plan_dir = state.workdir.join(".roko").join("plans").join("demo");
    tokio::fs::create_dir_all(&plan_dir)
        .await
        .expect("create plan dir");
    tokio::fs::write(
        plan_dir.join("tasks.toml"),
        "[meta]\ntitle = \"Demo Plan\"\n\n[[tasks]]\nid = \"T1\"\ndescription = \"Update the widget\"\n",
    )
    .await
    .expect("write tasks.toml");

    let response = execute_plan(
        State(Arc::clone(&state)),
        Path("demo".into()),
        axum::body::Bytes::new(),
    )
    .await
    .expect("execute plan");

    assert_eq!(
        response.into_response().status(),
        axum::http::StatusCode::ACCEPTED
    );

    tokio::time::timeout(std::time::Duration::from_secs(1), notify.notified())
        .await
        .expect("runtime should be called");

    let calls = calls.lock().expect("lock calls");
    assert_eq!(calls.len(), 1);
    // execute_plan must delegate to run_plan (not run_once) and pass the
    // plan's own directory — not a reconstructed flat .json / .toml path.
    assert_eq!(calls[0].kind, "plan", "execute_plan must call run_plan");
    assert_eq!(calls[0].workdir, state.workdir);
    assert_eq!(
        calls[0].arg,
        plan_dir.to_string_lossy(),
        "plan_target must be the plan directory, not a flat file path"
    );
}

/// A runtime whose plan `demo` resumes by replaying `skippable`.
struct ResumableRuntime {
    skippable: Vec<String>,
}

#[async_trait::async_trait]
impl CliRuntime for ResumableRuntime {
    async fn run_once(
        &self,
        _workdir: &std::path::Path,
        _prompt: &str,
    ) -> anyhow::Result<RunResult> {
        Ok(RunResult {
            success: true,
            output_text: None,
            usage: None,
            gate_results: Vec::new(),
        })
    }

    async fn load_plan_summary(
        &self,
        _workdir: &std::path::Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<crate::plan_types::PlanSummaryDto>> {
        Ok(Some(crate::plan_types::PlanSummaryDto {
            id: plan_id.to_string(),
            title: "Resumable plan".to_string(),
            task_count: 2,
            tasks_done: 1,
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

    async fn resume_skippable_tasks(
        &self,
        _workdir: &std::path::Path,
        _plan_dir: &std::path::Path,
    ) -> anyhow::Result<Option<Vec<String>>> {
        Ok(Some(self.skippable.clone()))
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

    fn dashboard_scaffold(&self, _workdir: &std::path::Path) -> DashboardInfo {
        DashboardInfo {
            rendered: String::new(),
        }
    }
}

/// A runtime whose plan `demo` has `checkpoint` as its last run.
struct CheckpointedRuntime {
    checkpoint: Option<crate::runtime::CheckpointRun>,
}

#[async_trait::async_trait]
impl CliRuntime for CheckpointedRuntime {
    async fn run_once(
        &self,
        _workdir: &std::path::Path,
        _prompt: &str,
    ) -> anyhow::Result<RunResult> {
        Ok(RunResult {
            success: true,
            output_text: None,
            usage: None,
            gate_results: Vec::new(),
        })
    }

    async fn load_plan_summary(
        &self,
        workdir: &std::path::Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<crate::plan_types::PlanSummaryDto>> {
        ResumableRuntime {
            skippable: Vec::new(),
        }
        .load_plan_summary(workdir, plan_id)
        .await
    }

    async fn checkpoint_run(
        &self,
        _workdir: &std::path::Path,
        _plan_dir: &std::path::Path,
    ) -> anyhow::Result<Option<crate::runtime::CheckpointRun>> {
        Ok(self.checkpoint.clone())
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

    fn dashboard_scaffold(&self, _workdir: &std::path::Path) -> DashboardInfo {
        DashboardInfo {
            rendered: String::new(),
        }
    }
}

/// gap-6d2dd2: `GET /api/plans/{id}` names the plan's last run whatever
/// became of it, so the portal can find where a passed run's work went after
/// a reload; `resumable_run` still names it only while a resume would
/// continue it, and a plan with no checkpoint says null for both.
#[tokio::test]
async fn plan_detail_names_its_last_run() {
    let run = |status: &str, passed: &[&str], left: &[&str]| crate::runtime::CheckpointRun {
        run_id: "6988f0b8-4199-4abf-9cfc-67713bc60e34".to_string(),
        status: status.to_string(),
        passed_tasks: passed.iter().map(ToString::to_string).collect(),
        tasks_left: left.iter().map(ToString::to_string).collect(),
        resumable: !left.is_empty() && !passed.is_empty(),
        delivery_pending: false,
        continues: true,
        reason: None,
        spent_usd: None,
    };
    let detail = |checkpoint: Option<crate::runtime::CheckpointRun>| async move {
        let (_dir, state) = test_state_with_runtime(Arc::new(CheckpointedRuntime { checkpoint }));
        let Json(body) = get_plan(State(state), Path("demo".into()))
            .await
            .expect("the plan's detail");
        serde_json::to_value(body).expect("the detail serializes")
    };

    let passed = run("succeeded", &["T1", "T2"], &[]);
    let body = detail(Some(passed.clone())).await;
    assert_eq!(body["last_run"], json!(passed), "{body}");
    assert_eq!(body["last_run"]["status"], "succeeded", "{body}");
    assert!(body["resumable_run"].is_null(), "{body}");

    let failed = run("failed", &["T1"], &["T2"]);
    let body = detail(Some(failed.clone())).await;
    assert_eq!(body["last_run"], json!(failed), "{body}");
    assert_eq!(body["resumable_run"], json!(failed), "{body}");

    let body = detail(None).await;
    assert!(body["last_run"].is_null(), "{body}");
    assert!(body.get("last_run").is_some(), "always said: {body}");
    assert!(body["resumable_run"].is_null(), "{body}");
}

/// gap-b07969: `POST /api/plans/{id}/execute` with `{ "resume": true }`
/// says in its 202 which tasks the resume replays instead of running, and
/// a fresh run replays none.
#[tokio::test]
async fn execute_resume_reports_skippable_tasks() {
    let accepted = |body: &'static [u8]| async move {
        let runtime = Arc::new(ResumableRuntime {
            skippable: vec!["T1".to_string()],
        });
        let (_dir, state) = test_state_with_runtime(runtime);
        let response = execute_plan(
            State(state),
            Path("demo".into()),
            axum::body::Bytes::from_static(body),
        )
        .await
        .expect("execute plan")
        .into_response();
        assert_eq!(response.status(), axum::http::StatusCode::ACCEPTED);
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        serde_json::from_slice::<Value>(&body).expect("parse response body")
    };

    let resumed = accepted(br#"{"resume": true}"#).await;
    assert_eq!(resumed["resume"], true);
    assert_eq!(resumed["skippable_task_ids"], json!(["T1"]));
    let fresh = accepted(b"").await;
    assert_eq!(fresh["resume"], false);
    assert_eq!(fresh["skippable_task_ids"], json!([]));
}

/// A `slug` (the removed PRD path) is refused before any work starts, with
/// a message that says to send the request as `prompt`.
#[test]
fn generate_request_refuses_a_prd_slug() {
    let slug_only = GenerateRequest {
        slug: Some("demo".into()),
        prompt: None,
        spec_path: None,
        max_usd: None,
    };
    let error = slug_only.validate_payload().expect_err("a slug is refused");
    assert!(format!("{error:?}").contains("'prompt'"), "{error:?}");
    let both = GenerateRequest {
        slug: Some("demo".into()),
        prompt: Some("Build the widget".into()),
        spec_path: None,
        max_usd: None,
    };
    assert!(both.validate_payload().is_err());
    let blank = GenerateRequest {
        slug: None,
        prompt: Some("  ".into()),
        spec_path: None,
        max_usd: None,
    };
    assert!(blank.validate_payload().is_err());
    let neither = GenerateRequest {
        slug: None,
        prompt: None,
        spec_path: None,
        max_usd: None,
    };
    assert!(neither.validate_payload().is_err());
}

#[tokio::test]
async fn generate_plan_from_prompt_calls_the_runtime_with_the_prompt() {
    let runtime = Arc::new(RecordingRuntime {
        calls: Arc::new(Mutex::new(Vec::new())),
        notify: Arc::new(Notify::new()),
        success: true,
        call_count: Arc::new(AtomicUsize::new(0)),
        group: None,
        last_options: Arc::new(Mutex::new(None)),
        known_plan_id: None,
        plan_tasks: vec![],
        summary_estimated_minutes: None,
    });
    let notify = Arc::clone(&runtime.as_ref().notify);
    let calls = Arc::clone(&runtime.as_ref().calls);
    let (_dir, state) = test_state_with_runtime(runtime);

    let response = generate_plan(
        State(Arc::clone(&state)),
        ValidJson(GenerateRequest {
            slug: None,
            prompt: Some("Build a widget library".into()),
            spec_path: None,
            max_usd: None,
        }),
    )
    .await
    .expect("generate plan from prompt");

    let http_response = response.into_response();
    assert_eq!(http_response.status(), axum::http::StatusCode::ACCEPTED);

    let body_bytes = to_bytes(http_response.into_body(), usize::MAX)
        .await
        .expect("read body");
    let body: Value = serde_json::from_slice(&body_bytes).expect("parse body");
    let plan_id = body
        .get("plan_id")
        .and_then(Value::as_str)
        .expect("plan_id in response");
    assert!(!plan_id.is_empty(), "plan_id must not be empty");
    let op_id = body["id"].as_str().expect("the operation's id");

    tokio::time::timeout(std::time::Duration::from_secs(1), notify.notified())
        .await
        .expect("runtime should be called");
    wait_for_operation_task(&state, op_id).await;

    let calls = calls.lock().expect("lock calls");
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].kind, "plan_generate",
        "must call generate_plan_from_prompt"
    );
    assert_eq!(calls[0].workdir, state.workdir);
    assert_eq!(calls[0].arg, "Build a widget library");
    // Nothing is written as a PRD draft any more.
    assert!(!state.workdir.join(".roko").join("prd").exists());
}

/// gap-fe4225: with a `spec_path`, `POST /plans/generate` plans from the
/// workspace file's exact bytes, with the prompt's instructions after them.
/// A chat that copied phase 2's spec by hand turned every row of its checks
/// table into `|| …`. A path outside the workspace, or no file, is refused.
#[tokio::test]
async fn plan_generate_with_a_spec_path_plans_from_the_file() {
    let runtime = Arc::new(RecordingRuntime {
        calls: Arc::new(Mutex::new(Vec::new())),
        notify: Arc::new(Notify::new()),
        success: true,
        call_count: Arc::new(AtomicUsize::new(0)),
        group: None,
        last_options: Arc::new(Mutex::new(None)),
        known_plan_id: None,
        plan_tasks: vec![],
        summary_estimated_minutes: None,
    });
    let notify = Arc::clone(&runtime.as_ref().notify);
    let calls = Arc::clone(&runtime.as_ref().calls);
    let (_dir, state) = test_state_with_runtime(runtime);
    let spec = "# Phase 2: rumble\n\n## Acceptance checks\n\n| Id | Command | Check |\n|---|---|---|\n\
                | P2.01 | `tools/spec.sh 2 lfo 'P2.01*'` | the rates are right |\n";
    std::fs::create_dir_all(state.workdir.join("docs/specs")).expect("docs");
    std::fs::write(state.workdir.join("docs/specs/phase-2.md"), spec).expect("the spec");

    let request = GenerateRequest {
        slug: None,
        prompt: Some("Don't run it yet.".into()),
        spec_path: Some("docs/specs/phase-2.md".into()),
        max_usd: None,
    };
    assert!(request.validate_payload().is_ok());
    let response = generate_plan(State(Arc::clone(&state)), ValidJson(request))
        .await
        .expect("generate a plan from the spec");
    assert_eq!(
        response.into_response().status(),
        axum::http::StatusCode::ACCEPTED
    );
    tokio::time::timeout(std::time::Duration::from_secs(1), notify.notified())
        .await
        .expect("runtime should be called");
    let asked = calls.lock().expect("lock calls")[0].arg.clone();
    assert!(asked.starts_with(spec), "{asked}");
    assert!(asked.ends_with("---\n\nDon't run it yet.\n"), "{asked}");

    let outside = tempfile::tempdir().expect("tempdir");
    std::fs::write(outside.path().join("other.md"), spec).expect("a file outside");
    let outside_path = outside.path().join("other.md").display().to_string();
    for path in [
        "../other.md",
        outside_path.as_str(),
        "docs/specs/missing.md",
        "docs/specs",
    ] {
        let refused = generate_plan(
            State(Arc::clone(&state)),
            ValidJson(GenerateRequest {
                slug: None,
                prompt: None,
                spec_path: Some(path.to_string()),
                max_usd: None,
            }),
        )
        .await;
        assert!(refused.is_err(), "{path}");
    }
}

/// A runtime whose plan generation records the cap it runs under, then
/// writes the plan (gap-33d458).
struct CapRuntime {
    caps: Arc<Mutex<Vec<Option<f64>>>>,
    /// The file each generation's request was read from (bug-60ad88).
    spec_paths: Arc<Mutex<Vec<Option<PathBuf>>>>,
    notify: Arc<Notify>,
}

#[async_trait::async_trait]
impl CliRuntime for CapRuntime {
    async fn run_once(
        &self,
        _workdir: &std::path::Path,
        _prompt: &str,
    ) -> anyhow::Result<RunResult> {
        anyhow::bail!("CapRuntime only generates")
    }

    async fn generate_plan_reporting(
        &self,
        workdir: &std::path::Path,
        slug: &str,
        _prompt: &str,
        _for_chat_host: bool,
        options: crate::runtime::PlanGenerationOptions,
        _progress: crate::runtime::ProgressReporter,
    ) -> anyhow::Result<crate::runtime::PlanGenerationResult> {
        self.caps.lock().expect("lock caps").push(options.max_usd);
        self.spec_paths
            .lock()
            .expect("lock spec paths")
            .push(options.spec_path);
        self.notify.notify_one();
        let plans_root = workdir.join("plans");
        Ok(crate::runtime::PlanGenerationResult {
            plan_targets: vec![plans_root.join(slug)],
            plans_root,
            artifacts: Vec::new(),
            cost_usd: 0.0,
            source_checks: None,
            repairs: Vec::new(),
        })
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

    fn dashboard_scaffold(&self, _workdir: &std::path::Path) -> DashboardInfo {
        DashboardInfo {
            rendered: String::new(),
        }
    }
}

/// gap-33d458: `POST /plans/generate` takes the most writing the plan may
/// spend. The runtime plans under it, and the answer gives it with its
/// source, `request`. Without one, `[authoring] max_generation_usd` ($2 by
/// default) applies, and the answer says it came from the config. A cap of
/// 0, a negative one or one that is not finite is refused.
#[tokio::test]
async fn plan_generate_takes_a_spend_cap() {
    let caps = Arc::new(Mutex::new(Vec::new()));
    let notify = Arc::new(Notify::new());
    let runtime = Arc::new(CapRuntime {
        caps: Arc::clone(&caps),
        spec_paths: Arc::default(),
        notify: Arc::clone(&notify),
    });
    let (_dir, state) = test_state_with_runtime(runtime);
    let request = |max_usd: Option<f64>| GenerateRequest {
        slug: None,
        prompt: Some("Build a widget library".into()),
        spec_path: None,
        max_usd,
    };
    for (max_usd, cap, source) in [
        (Some(0.6), json!(0.6), "request"),
        (None, json!(2.0), "config"),
    ] {
        let request = request(max_usd);
        assert!(request.validate_payload().is_ok());
        let response = generate_plan(State(Arc::clone(&state)), ValidJson(request))
            .await
            .expect("the generation starts")
            .into_response();
        assert_eq!(response.status(), axum::http::StatusCode::ACCEPTED);
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("the answer");
        let answer: Value = serde_json::from_slice(&bytes).expect("answer json");
        assert_eq!(answer["max_usd"], cap, "{answer}");
        assert_eq!(answer["max_usd_source"], source, "{answer}");
        tokio::time::timeout(std::time::Duration::from_secs(1), notify.notified())
            .await
            .expect("the runtime is called");
    }
    assert_eq!(*caps.lock().expect("lock caps"), [Some(0.6), Some(2.0)]);

    for max_usd in [0.0, -1.0, f64::INFINITY, f64::NAN] {
        assert!(
            request(Some(max_usd)).validate_payload().is_err(),
            "{max_usd}"
        );
    }
}

/// bug-60ad88: a `spec_path` reaches the runtime as the file the request's
/// text was read from, so every task of the plan reads it.
#[tokio::test]
async fn plan_generate_passes_its_spec_path_on() {
    let spec_paths = Arc::new(Mutex::new(Vec::new()));
    let notify = Arc::new(Notify::new());
    let runtime = Arc::new(CapRuntime {
        caps: Arc::default(),
        spec_paths: Arc::clone(&spec_paths),
        notify: Arc::clone(&notify),
    });
    let (_dir, state) = test_state_with_runtime(runtime);
    std::fs::create_dir_all(state.workdir.join("docs/specs")).expect("docs");
    std::fs::write(state.workdir.join("docs/specs/phase-3.md"), "# Phase 3\n").expect("a spec");
    let request = GenerateRequest {
        slug: None,
        prompt: None,
        spec_path: Some("docs/specs/phase-3.md".into()),
        max_usd: None,
    };
    generate_plan(State(Arc::clone(&state)), ValidJson(request))
        .await
        .expect("the generation starts");
    tokio::time::timeout(std::time::Duration::from_secs(1), notify.notified())
        .await
        .expect("the runtime is called");
    assert_eq!(
        *spec_paths.lock().expect("lock spec paths"),
        [Some(state.workdir.join("docs/specs/phase-3.md"))]
    );
}

/// A runtime whose plan generation returns without writing a plan.
struct NoPlanRuntime;

#[async_trait::async_trait]
impl CliRuntime for NoPlanRuntime {
    async fn run_once(
        &self,
        _workdir: &std::path::Path,
        _prompt: &str,
    ) -> anyhow::Result<RunResult> {
        anyhow::bail!("NoPlanRuntime only generates")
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

    fn dashboard_scaffold(&self, _workdir: &std::path::Path) -> DashboardInfo {
        DashboardInfo {
            rendered: String::new(),
        }
    }

    async fn generate_plan_from_prompt(
        &self,
        workdir: &std::path::Path,
        _slug: &str,
        _prompt: &str,
    ) -> anyhow::Result<crate::runtime::PlanGenerationResult> {
        Ok(crate::runtime::PlanGenerationResult {
            plans_root: workdir.join("plans"),
            plan_targets: Vec::new(),
            artifacts: Vec::new(),
            cost_usd: 0.0,
            source_checks: None,
            repairs: Vec::new(),
        })
    }
}

/// A generation that writes no plan fails its operation, with the error,
/// just as the stream reports `plan_generate.failed`: a `completed`
/// operation sends the portal to a plan that does not exist.
#[tokio::test]
async fn generate_plan_that_writes_no_plan_fails_its_operation() {
    let (_dir, state) = test_state_with_runtime(Arc::new(NoPlanRuntime));

    let response = generate_plan(
        State(Arc::clone(&state)),
        ValidJson(GenerateRequest {
            slug: None,
            prompt: Some("a rust app that prints hello world".into()),
            spec_path: None,
            max_usd: None,
        }),
    )
    .await
    .expect("generate plan");
    let body_bytes = to_bytes(response.into_response().into_body(), usize::MAX)
        .await
        .expect("read body");
    let body: Value = serde_json::from_slice(&body_bytes).expect("parse body");
    let op_id = body["id"].as_str().expect("operation id").to_string();

    let status = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Some(op) = state.runs.read().await.operation(&op_id)
                && op.status.state.is_terminal()
            {
                return op.status.clone();
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the operation finishes");
    assert_eq!(
        status.state,
        crate::state::RunState::Failed,
        "a generation that wrote no plan must fail, got {status:?}"
    );
    let error = status.error.unwrap_or_default();
    assert!(
        error.contains("finished without writing plan"),
        "unexpected error: {error}"
    );

    let lifecycle: Vec<String> = state
        .state_hub
        .replay_from(0)
        .into_iter()
        .filter_map(|envelope| match envelope.payload {
            roko_core::DashboardEvent::EventLogEntry { event_type, .. }
                if event_type.starts_with("plan_generate.") =>
            {
                Some(event_type)
            }
            _ => None,
        })
        .collect();
    assert_eq!(lifecycle, ["plan_generate.started", "plan_generate.failed"]);
}

#[tokio::test]
async fn plan_costs_reports_projection_and_budget_status() {
    // Build a runtime stub that knows the "cost-demo" plan with two tasks.
    // This replaces the previous flat-file fixture so that the test works
    // with directory-layout plans (no `.roko/plans/cost-demo.json` file).
    let runtime = Arc::new(RecordingRuntime {
        calls: Arc::new(Mutex::new(Vec::new())),
        notify: Arc::new(Notify::new()),
        success: true,
        call_count: Arc::new(AtomicUsize::new(0)),
        group: None,
        last_options: Arc::new(Mutex::new(None)),
        known_plan_id: Some("cost-demo".to_string()),
        plan_tasks: vec![
            crate::plan_types::PlanTaskDto {
                id: "T1".to_string(),
                title: "completed task".to_string(),
                description: Some("completed task".to_string()),
                role: None,
                tier: "mechanical".to_string(),
                status: "completed".to_string(),
                depends_on: vec![],
                files: vec![],
                completed: true,
                verify_phases: vec![],
                model_hint: None,
                estimated_minutes: None,
                verify: vec![],
            },
            crate::plan_types::PlanTaskDto {
                id: "T2".to_string(),
                title: "remaining task".to_string(),
                description: Some("remaining task".to_string()),
                role: None,
                tier: "focused".to_string(),
                status: "pending".to_string(),
                depends_on: vec!["T1".to_string()],
                files: vec![],
                completed: false,
                verify_phases: vec![],
                model_hint: None,
                estimated_minutes: None,
                verify: vec![],
            },
        ],
        summary_estimated_minutes: None,
    });
    let (_dir, state) = test_state_with_runtime(runtime);
    let mut config = (*state.load_roko_config()).clone();
    config.budget.max_plan_usd = 0.27;
    config.budget.max_task_usd = 1.0;
    state.roko_config.store(Arc::new(config));
    state.provider_health_registry.record_success("anthropic");

    let learn_dir = state.workdir.join(".roko").join("learn");
    tokio::fs::create_dir_all(&learn_dir)
        .await
        .expect("create learn dir");
    tokio::fs::write(
        learn_dir.join("efficiency.jsonl"),
        serde_json::to_string(&json!({
            "plan_id": "cost-demo",
            "task_id": "T1",
            "model": "claude-sonnet-4-6",
            "cost_usd": 0.25,
            "input_tokens": 1000,
            "output_tokens": 500
        }))
        .expect("serialize efficiency event"),
    )
    .await
    .expect("write efficiency log");

    let Json(payload) = plan_costs(State(state), Path("cost-demo".into()))
        .await
        .expect("cost report");

    assert_eq!(payload["total_cost_usd"], 0.25);
    assert_eq!(payload["plan_spent"], 0.25);
    assert_eq!(payload["tasks"][0]["spent"], 0.25);
    assert!((payload["tasks"][0]["budget"].as_f64().unwrap() - 0.2).abs() < 1e-6);
    assert_eq!(payload["tasks"][0]["budget_exhausted"], true);
    assert_eq!(payload["provider_health"][0]["id"], "anthropic");
    assert_eq!(payload["projection"]["tasks_completed"], 1);
    assert_eq!(payload["projection"]["tasks_remaining"], 1);
    assert!(
        payload["projection"]["projected_total_usd"]
            .as_f64()
            .expect("projected total")
            > 0.25
    );
    let limit = payload["budget"]["limit_usd"]
        .as_f64()
        .expect("budget limit");
    assert!((limit - 0.27).abs() < 1e-6);
    assert_eq!(payload["budget"]["status"], "projected_exceeded");
    assert_eq!(payload["budget"]["projected_exceeded"], true);
}

/// gap-a6e2c3 records plan generation and revision spend under the task
/// ids `generate` and `revise`. That spend belongs in the plan's totals,
/// but it is not a completed task of the plan.
#[tokio::test]
async fn plan_costs_counts_generation_spend_in_the_total_but_not_as_a_task() {
    let task = |id: &str, tier: &str, completed: bool| crate::plan_types::PlanTaskDto {
        id: id.to_string(),
        title: id.to_string(),
        description: None,
        role: None,
        tier: tier.to_string(),
        status: if completed { "completed" } else { "pending" }.to_string(),
        depends_on: vec![],
        files: vec![],
        completed,
        verify_phases: vec![],
        model_hint: None,
        estimated_minutes: None,
        verify: vec![],
    };
    let runtime = Arc::new(RecordingRuntime {
        plan_tasks: vec![task("T1", "mechanical", true), task("T2", "focused", false)],
        ..(*recording_runtime_for_plan("cost-demo")).clone()
    });
    let (_dir, state) = test_state_with_runtime(runtime);

    let learn_dir = state.workdir.join(".roko").join("learn");
    tokio::fs::create_dir_all(&learn_dir)
        .await
        .expect("create learn dir");
    let rows = [("generate", 0.10), ("T1", 0.25), ("revise", 0.05)]
        .iter()
        .map(|(task_id, cost_usd)| {
            json!({
                "plan_id": "cost-demo",
                "task_id": task_id,
                "model": "claude-sonnet-4-6",
                "cost_usd": cost_usd,
            })
            .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    tokio::fs::write(learn_dir.join("efficiency.jsonl"), rows)
        .await
        .expect("write efficiency log");

    let Json(payload) = plan_costs(State(state), Path("cost-demo".into()))
        .await
        .expect("cost report");

    let total = payload["total_cost_usd"].as_f64().expect("total cost");
    assert!(
        (total - 0.40).abs() < 1e-9,
        "generation and revision spend stay in the total: {payload}"
    );
    assert_eq!(payload["plan_spent"], payload["total_cost_usd"]);
    assert_eq!(
        payload["projection"]["tasks_completed"], 1,
        "only T1 is a completed task: {payload}"
    );
    assert_eq!(payload["projection"]["tasks_remaining"], 1);
    let task_ids = payload["tasks"]
        .as_array()
        .expect("task costs")
        .iter()
        .map(|task| task["task_id"].as_str().expect("task id"))
        .collect::<Vec<_>>();
    assert_eq!(task_ids, ["T1", "T2"]);
    let expected_remaining = payload["projection"]["expected_remaining_usd"]
        .as_f64()
        .expect("expected remaining");
    let projected_total = payload["projection"]["projected_total_usd"]
        .as_f64()
        .expect("projected total");
    assert!(
        (projected_total - (total + expected_remaining)).abs() < 1e-9,
        "the projected total starts from everything spent: {payload}"
    );
}

// ── plans_dir helper ────────────────────────────────────────────────

/// When `<workdir>/plans/` already exists as a directory, `plans_dir`
/// should return it rather than the legacy `.roko/plans` location.
#[test]
fn plans_dir_prefers_top_level_when_it_exists() {
    let dir = tempdir().expect("tempdir");
    let top = dir.path().join("plans");
    std::fs::create_dir_all(&top).expect("create top-level plans dir");

    let result = plans_dir(dir.path());
    assert_eq!(result, top, "should return top-level plans/ directory");
}

/// In a new workspace — no `plans/`, and at most the empty `.roko/plans`
/// that `roko init` creates — the first plan goes to `plans/`, which
/// `plans_dir` returns without creating.
#[test]
fn plans_dir_is_top_level_in_a_new_workspace() {
    let dir = tempdir().expect("tempdir");
    let expected = dir.path().join("plans");

    assert_eq!(plans_dir(dir.path()), expected);

    std::fs::create_dir_all(dir.path().join(".roko").join("plans"))
        .expect("create empty .roko/plans");
    assert_eq!(
        plans_dir(dir.path()),
        expected,
        "an empty .roko/plans must not make the workspace legacy"
    );
    // Confirm the helper did not create the directory as a side effect.
    assert!(
        !expected.exists(),
        "plans_dir must not create the top-level directory"
    );
}

/// A workspace that already keeps its plans in `.roko/plans` (and has no
/// `plans/`) goes on using it, for reads and for new plans.
#[test]
fn plans_dir_keeps_a_legacy_workspace_in_dotted_roko() {
    let dir = tempdir().expect("tempdir");
    let legacy = dir.path().join(".roko").join("plans");
    std::fs::create_dir_all(legacy.join("old-plan")).expect("create legacy plan");
    std::fs::write(legacy.join("old-plan").join("tasks.toml"), "").expect("write tasks");

    assert_eq!(plans_dir(dir.path()), legacy);
}

/// After `execute_plan` returns, the event bus must carry **no**
/// `PlanStarted` event for that plan id.  The run publishes its own
/// `PlanStarted` (with the correct `tasks_total`) via the runtime; the
/// handler must not publish a duplicate with `tasks_total: 0`.
#[tokio::test]
async fn execute_leaves_plan_started_to_the_run() {
    let runtime = Arc::new(RecordingRuntime {
        calls: Arc::new(Mutex::new(Vec::new())),
        notify: Arc::new(Notify::new()),
        success: true,
        call_count: Arc::new(AtomicUsize::new(0)),
        group: None,
        last_options: Arc::new(Mutex::new(None)),
        known_plan_id: None,
        plan_tasks: vec![],
        summary_estimated_minutes: None,
    });
    let notify = Arc::clone(&runtime.as_ref().notify);
    let (_dir, state) = test_state_with_runtime(runtime);

    // Subscribe before executing to catch every event the handler emits.
    let mut rx = state.event_bus.subscribe();

    let plan_id = "no-started-event";
    execute_plan(
        State(Arc::clone(&state)),
        Path(plan_id.into()),
        axum::body::Bytes::new(),
    )
    .await
    .expect("execute plan");

    // Wait until the spawned task has called into the runtime.
    tokio::time::timeout(std::time::Duration::from_secs(1), notify.notified())
        .await
        .expect("runtime should be called");

    // Give the task a moment to publish PlanCompleted.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    // Drain all buffered events and assert no PlanStarted was emitted by
    // the handler.  A duplicate from the handler would appear here with
    // tasks_total: 0 because it has no task-count information.
    let mut plan_started_seen = false;
    while let Ok(envelope) = rx.try_recv() {
        if let ServerEvent::PlanStarted { plan_id: ref pid } = envelope.payload {
            if pid == plan_id {
                plan_started_seen = true;
            }
        }
    }
    assert!(
        !plan_started_seen,
        "execute_plan must not publish PlanStarted; the run publishes its own"
    );
}

/// Runs plans the way the Graph engine reports them: the plan's lifecycle
/// goes straight into the server's hub. With `fail_before_start` the run
/// fails before announcing anything, as one with an invalid config does.
struct HubLifecycleRuntime {
    hub: roko_runtime::SharedStateHub,
    fail_before_start: bool,
}

#[async_trait::async_trait]
impl CliRuntime for HubLifecycleRuntime {
    async fn run_once(
        &self,
        _workdir: &std::path::Path,
        _prompt: &str,
    ) -> anyhow::Result<RunResult> {
        anyhow::bail!("HubLifecycleRuntime only runs plans")
    }

    async fn load_plan_summary(
        &self,
        _workdir: &std::path::Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<crate::plan_types::PlanSummaryDto>> {
        Ok(Some(crate::plan_types::PlanSummaryDto {
            id: plan_id.to_string(),
            title: "Hub plan".to_string(),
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

    async fn run_plan_with_options(
        &self,
        _workdir: &std::path::Path,
        plan_target: &std::path::Path,
        _options: PlanRunOptions,
    ) -> anyhow::Result<PlanExecutionResult> {
        if self.fail_before_start {
            anyhow::bail!("load Graph runtime config: invalid model");
        }
        let plan_id = plan_target
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_string();
        let hub = self.hub.sender();
        hub.publish(roko_core::DashboardEvent::PlanStarted {
            plan_id: plan_id.clone(),
            tasks_total: 1,
        });
        hub.publish(roko_core::DashboardEvent::PlanCompleted {
            plan_id,
            success: true,
            outcome: None,
        });
        hub.publish(roko_core::DashboardEvent::RunCompleted {
            run_id: None,
            outcome: "succeeded".to_string(),
            duration_ms: 5,
            cleanup_degraded: false,
            surviving_agent_ids: Vec::new(),
            surviving_agent_pids: Vec::new(),
            reason: None,
        });
        Ok(PlanExecutionResult {
            success: true,
            output_text: None,
            gate_results: Vec::new(),
        })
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

    fn dashboard_scaffold(&self, _workdir: &std::path::Path) -> DashboardInfo {
        DashboardInfo {
            rendered: String::new(),
        }
    }
}

/// Execute plan `hello` on a [`HubLifecycleRuntime`] and return the
/// `success` of every PlanCompleted published for it: by the run into
/// the hub, or by the route onto the event bus.
async fn plan_completions_of_single_plan_run(fail_before_start: bool) -> Vec<bool> {
    let hub = roko_runtime::SharedStateHub::new_in_process();
    let runtime = Arc::new(HubLifecycleRuntime {
        hub: hub.clone(),
        fail_before_start,
    });
    let dir = tempdir().expect("tempdir");
    let deploy_backend =
        Arc::from(create_backend("manual", None, None, None).expect("manual backend"));
    let state = Arc::new(
        AppState::new_with_state_hub(
            dir.path().to_path_buf(),
            runtime,
            roko_core::config::schema::RokoConfig::default(),
            deploy_backend,
            hub.clone(),
        )
        .expect("AppState::new_with_state_hub"),
    );
    let mut bus = state.event_bus.subscribe();

    execute_plan(
        State(Arc::clone(&state)),
        Path("hello".into()),
        axum::body::Bytes::new(),
    )
    .await
    .expect("execute plan");
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let finished = state
                .runs
                .read()
                .await
                .plan("hello")
                .is_none_or(|run| run.handle.is_finished());
            if finished {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the run task should finish");

    let mut completions = hub
        .replay_from(0)
        .into_iter()
        .filter_map(|envelope| match envelope.payload {
            roko_core::DashboardEvent::PlanCompleted {
                plan_id, success, ..
            } if plan_id == "hello" => Some(success),
            _ => None,
        })
        .collect::<Vec<_>>();
    while let Ok(envelope) = bus.try_recv() {
        if let ServerEvent::PlanCompleted {
            plan_id, success, ..
        } = envelope.payload
            && plan_id == "hello"
        {
            completions.push(success);
        }
    }
    completions
}

/// bug-08d912: the Graph run publishes the plan's PlanCompleted, so the
/// route must not publish a second one after the run returns.
#[tokio::test]
async fn single_plan_run_publishes_plan_completed_once() {
    assert_eq!(plan_completions_of_single_plan_run(false).await, vec![true]);
}

/// A run that fails before its plan starts publishes no PlanCompleted, so
/// the route settles the plan, once and as failed.
#[tokio::test]
async fn run_failing_before_the_plan_starts_completes_it_once() {
    assert_eq!(plan_completions_of_single_plan_run(true).await, vec![false]);
}

/// gap-6f0eca: a plan run's end reaches `/ws` as one `run_completed` that names
/// the run id the route answered with, and the verdict its status route reports;
/// before, only prompt runs got one.
#[tokio::test]
async fn plan_run_completion_reaches_ws_with_its_run_id() {
    use crate::state::RunState;

    for fail_before_start in [false, true] {
        let hub = roko_runtime::SharedStateHub::new_in_process();
        let runtime = Arc::new(HubLifecycleRuntime {
            hub: hub.clone(),
            fail_before_start,
        });
        let dir = tempdir().expect("tempdir");
        let deploy_backend =
            Arc::from(create_backend("manual", None, None, None).expect("manual backend"));
        let state = Arc::new(
            AppState::new_with_state_hub(
                dir.path().to_path_buf(),
                runtime,
                roko_core::config::schema::RokoConfig::default(),
                deploy_backend,
                hub.clone(),
            )
            .expect("AppState::new_with_state_hub"),
        );
        let mut bus = state.event_bus.subscribe();

        let response = execute_plan(
            State(Arc::clone(&state)),
            Path("hello".into()),
            axum::body::Bytes::new(),
        )
        .await
        .expect("execute plan")
        .into_response();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("response body");
        let started: Value = serde_json::from_slice(&body).expect("response json");
        let run_id = started["run_id"].as_str().expect("run_id").to_string();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let finished = state
                    .runs
                    .read()
                    .await
                    .plan("hello")
                    .is_none_or(|run| run.handle.is_finished());
                if finished {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the run task should finish");

        let recorded = state
            .runs
            .read()
            .await
            .plan("hello")
            .map(|run| run.status.state)
            .expect("the run's handle");
        let mut ends = Vec::new();
        while let Ok(envelope) = bus.try_recv() {
            if let ServerEvent::RunCompleted {
                run_id,
                success,
                verdict,
            } = envelope.payload
            {
                ends.push((run_id, success, verdict));
            }
        }
        assert_eq!(
            ends,
            vec![(run_id, recorded == RunState::Succeeded, Some(recorded))],
            "fail_before_start = {fail_before_start}"
        );
        if fail_before_start {
            assert_eq!(recorded, RunState::Failed);
        }
    }
}

/// A plan runtime whose runs end as a test scripts them: a run records the
/// id it runs under, waits for a permit from `gate` when there is one,
/// publishes `task_outcome`, when set, as the outcome of task `T1` of its
/// plan into the server's hub, then returns `success`.
struct ScriptedPlanRuntime {
    hub: roko_runtime::SharedStateHub,
    success: bool,
    task_outcome: Option<&'static str>,
    gate: Option<Arc<tokio::sync::Semaphore>>,
    run_ids: Arc<Mutex<Vec<String>>>,
    /// When set, a run fails with this error before its plan starts, as one
    /// that finds the workspace's runner lock taken does.
    refuse: Option<&'static str>,
}

#[async_trait::async_trait]
impl CliRuntime for ScriptedPlanRuntime {
    async fn run_once(
        &self,
        _workdir: &std::path::Path,
        _prompt: &str,
    ) -> anyhow::Result<RunResult> {
        anyhow::bail!("ScriptedPlanRuntime only runs plans")
    }

    async fn load_plan_summary(
        &self,
        _workdir: &std::path::Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<crate::plan_types::PlanSummaryDto>> {
        Ok(Some(crate::plan_types::PlanSummaryDto {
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

    async fn run_plan_with_options(
        &self,
        _workdir: &std::path::Path,
        plan_target: &std::path::Path,
        options: PlanRunOptions,
    ) -> anyhow::Result<PlanExecutionResult> {
        self.run_ids
            .lock()
            .expect("lock run ids")
            .push(options.run_id.unwrap_or_default());
        if let Some(refusal) = self.refuse {
            anyhow::bail!("{refusal}");
        }
        if let Some(gate) = &self.gate {
            gate.acquire().await.expect("the gate stays open").forget();
        }
        if let Some(outcome) = self.task_outcome {
            let plan_id = plan_target
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_string();
            let hub = self.hub.sender();
            hub.publish(roko_core::DashboardEvent::TaskCompleted {
                plan_id,
                task_id: "T1".to_string(),
                outcome: outcome.to_string(),
            });
        }
        Ok(PlanExecutionResult {
            success: self.success,
            output_text: None,
            gate_results: Vec::new(),
        })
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

    fn dashboard_scaffold(&self, _workdir: &std::path::Path) -> DashboardInfo {
        DashboardInfo {
            rendered: String::new(),
        }
    }
}

/// A [`ScriptedPlanRuntime`] whose runs return `success`, after publishing
/// `task_outcome`, and wait for a permit from `gate` when there is one.
fn scripted_runtime(
    success: bool,
    task_outcome: Option<&'static str>,
    gate: Option<Arc<tokio::sync::Semaphore>>,
) -> Arc<ScriptedPlanRuntime> {
    Arc::new(ScriptedPlanRuntime {
        hub: roko_runtime::SharedStateHub::new_in_process(),
        success,
        task_outcome,
        gate,
        run_ids: Arc::default(),
        refuse: None,
    })
}

/// Server state over `runtime`, sharing its hub.
fn scripted_state(runtime: &Arc<ScriptedPlanRuntime>) -> (tempfile::TempDir, Arc<AppState>) {
    let dir = tempdir().expect("tempdir");
    let deploy_backend =
        Arc::from(create_backend("manual", None, None, None).expect("manual backend"));
    let state = Arc::new(
        AppState::new_with_state_hub(
            dir.path().to_path_buf(),
            runtime.clone(),
            roko_core::config::schema::RokoConfig::default(),
            deploy_backend,
            runtime.hub.clone(),
        )
        .expect("AppState::new_with_state_hub"),
    );
    (dir, state)
}

/// What `GET /api/plans/{id}/status` reports once the run `id` names has
/// ended, waiting at most five seconds for it to end.
async fn ended_plan_status(state: &Arc<AppState>, id: &str) -> Value {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let Json(status) = plan_status(State(Arc::clone(state)), Path(id.to_string()))
                .await
                .expect("the run's status");
            if status["finished"] == true {
                break status;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the run ends")
}

/// Wait, at most five seconds, until operation `op_id`'s task has ended. A plan
/// generation records how it ended (`.roko/state/operations.jsonl`) and
/// publishes its last events after its runtime call returns; a test that ends
/// first drops its temporary workspace under them, and the writes recreate it
/// in `TMPDIR` (bug-6f70e8).
async fn wait_for_operation_task(state: &AppState, op_id: &str) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while state
            .runs
            .read()
            .await
            .operation(op_id)
            .is_some_and(|op| !op.handle.is_finished())
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the operation's task ends");
}

/// Wait, at most five seconds, until `done` holds.
async fn wait_until(mut done: impl FnMut() -> bool) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !done() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the condition holds in time");
}

/// Run plan `hello` on a [`ScriptedPlanRuntime`], wait for the run to end,
/// and return what `GET /api/plans/hello/status` then reports, after checking
/// that it names the run the start returned.
async fn status_after_plan_run(success: bool, task_outcome: Option<&'static str>) -> Value {
    let runtime = scripted_runtime(success, task_outcome, None);
    let (_dir, state) = scripted_state(&runtime);

    let started = start_plan_run(&state, "hello".into(), false)
        .await
        .expect("start the run");
    let status = ended_plan_status(&state, "hello").await;
    assert_eq!(status["run_id"], started.run_id.as_str(), "{status}");
    status
}

/// G43: a plan run's handle keeps how the run ended. After a run that fails,
/// one that succeeds and one whose task ended unverified, `GET
/// /api/plans/{id}/status` still answers instead of 404ing, with `finished:
/// true`, when the run ended, and `failed` (with its error), `succeeded` or
/// `unverified`.
#[tokio::test]
async fn plan_status_reports_terminal_state() {
    use roko_core::dashboard_snapshot::TASK_OUTCOME_UNVERIFIED;

    for (success, task_outcome, expected) in [
        (false, None, "failed"),
        (true, None, "succeeded"),
        (false, Some(TASK_OUTCOME_UNVERIFIED), "unverified"),
    ] {
        let status = status_after_plan_run(success, task_outcome).await;
        assert_eq!(status["status"], expected, "{status}");
        assert_eq!(status["finished"], true, "{status}");
        assert!(status["finished_at"].is_string(), "{status}");
        assert_eq!(
            status["error"].is_string(),
            expected == "failed",
            "{status}"
        );
    }
}

/// bug-9a5970: a plan run that fails before its plan starts, here because a
/// run outside the server holds the workspace's runner lock, records why
/// under its own id. Its index holds the error and a `run_completed` with
/// outcome `refused`, its stage and the reason without the hint after it.
/// Its summary, read again by a server that holds no handle of it (as after
/// a restart), says `failed`, not active, with `refused: {stage, reason}`,
/// and does not call it interrupted.
#[tokio::test]
async fn a_run_refused_before_dispatch_records_why_in_its_events() {
    let runtime = Arc::new(ScriptedPlanRuntime {
        hub: roko_runtime::SharedStateHub::new_in_process(),
        success: false,
        task_outcome: None,
        gate: None,
        run_ids: Arc::default(),
        refuse: Some(
            "A roko plan runner is already active in this workspace (PID 4242).\n  hint: wait \
             for it to finish, or kill it with `kill 4242`",
        ),
    });
    let (dir, state) = scripted_state(&runtime);
    let started = start_plan_run(&state, "hello".into(), false)
        .await
        .expect("start the run");
    let status = ended_plan_status(&state, "hello").await;
    assert_eq!(status["status"], "failed", "{status}");
    let run_id = started.run_id;
    let reason = "A roko plan runner is already active in this workspace (PID 4242).";

    let index =
        roko_fs::run_index::run_index_path(&state.layout.events_jsonl_path(), &run_id).unwrap();
    let rows: Vec<Value> = std::fs::read_to_string(&index)
        .expect("the run has an index")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a row"))
        .collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0]["type"], "error", "{rows:?}");
    assert_eq!(rows[0]["run_id"], run_id.as_str(), "{rows:?}");
    let message = rows[0]["message"].as_str().unwrap_or_default();
    assert!(
        message.starts_with(&format!("plan execution failed for hello: {reason}")),
        "{rows:?}"
    );
    assert_eq!(rows[1]["type"], "run_completed", "{rows:?}");
    assert_eq!(rows[1]["outcome"], crate::run_end::REFUSED, "{rows:?}");
    assert_eq!(rows[1]["stage"], crate::run_end::START_STAGE, "{rows:?}");
    assert_eq!(rows[1]["reason"], reason, "{rows:?}");

    let restarted = Arc::new(
        AppState::new(
            dir.path().to_path_buf(),
            Arc::new(NoOpRuntime),
            roko_core::config::schema::RokoConfig::default(),
            Arc::from(create_backend("manual", None, None, None).expect("manual backend")),
        )
        .expect("AppState::new"),
    );
    for server in [&state, &restarted] {
        let summary = crate::routes::runs::summarize_run(server, &run_id)
            .await
            .expect("the run's summary");
        assert_eq!(summary["state"], "failed", "{summary}");
        assert_eq!(summary["active"], false, "{summary}");
        assert_eq!(summary["refused"]["stage"], "start", "{summary}");
        assert_eq!(summary["refused"]["reason"], reason, "{summary}");
        assert_eq!(summary["interrupted"], Value::Null, "{summary}");
    }
}

/// Decision 9105: while a plan run is live, another is queued instead of
/// refused with 409. It answers with `queued` and its place, its status says
/// `queued`, and it starts under the id it was given once the live run ends.
/// Cancelling a queued run takes it out of the queue: it never runs and ends
/// `cancelled`.
#[tokio::test]
async fn second_plan_run_is_queued_not_refused() {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let runtime = scripted_runtime(true, None, Some(Arc::clone(&gate)));
    let run_ids = Arc::clone(&runtime.run_ids);
    let (_dir, state) = scripted_state(&runtime);
    let ran = || run_ids.lock().expect("lock run ids").clone();

    let first = start_plan_run(&state, "first".into(), false)
        .await
        .expect("start the first run");
    assert_eq!(first.queued, None);
    wait_until(|| ran().len() == 1).await;

    let second = start_plan_run(&state, "second".into(), false)
        .await
        .expect("queue the second run");
    assert_eq!(second.queued, Some(1));
    let third = start_plan_run(&state, "third".into(), false)
        .await
        .expect("queue the third run");
    assert_eq!(third.queued, Some(2));
    let Json(status) = plan_status(State(Arc::clone(&state)), Path(second.run_id.clone()))
        .await
        .expect("the queued run's status");
    assert_eq!(status["status"], "queued", "{status}");
    assert_eq!(status["position"], 1, "{status}");
    assert_eq!(status["finished"], false, "{status}");

    let cancelled = crate::routes::cancel::cancel_run(&state, &third.run_id)
        .await
        .expect("cancel the queued run");
    assert_eq!(cancelled["cancelled"], true, "{cancelled}");
    assert_eq!(cancelled["state"], "cancelled", "{cancelled}");
    assert_eq!(cancelled["run_id"], third.run_id.as_str(), "{cancelled}");
    let status = ended_plan_status(&state, &third.run_id).await;
    assert_eq!(status["status"], "cancelled", "{status}");

    // The first run ends, and the second starts under the id it was given.
    gate.add_permits(1);
    wait_until(|| ran().len() == 2).await;
    assert_eq!(ran(), [first.run_id.clone(), second.run_id.clone()]);
    let Json(status) = plan_status(State(Arc::clone(&state)), Path(second.run_id.clone()))
        .await
        .expect("the second run's status");
    assert_eq!(status["status"], "running", "{status}");

    // The second ends too, and the cancelled third never runs.
    gate.add_permits(1);
    let status = ended_plan_status(&state, &second.run_id).await;
    assert_eq!(status["status"], "succeeded", "{status}");
    assert_eq!(ran(), [first.run_id, second.run_id]);
}

/// Decision 9105: the queue holds [`PLAN_RUN_QUEUE_CAPACITY`] runs behind
/// the live one, and refuses one more with 409.
#[tokio::test]
async fn plan_run_queue_refuses_runs_past_its_capacity() {
    use crate::state::PLAN_RUN_QUEUE_CAPACITY;

    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let runtime = scripted_runtime(true, None, Some(gate));
    let (_dir, state) = scripted_state(&runtime);

    let live = start_plan_run(&state, "live".into(), false)
        .await
        .expect("start the live run");
    assert_eq!(live.queued, None);
    for place in 1..=PLAN_RUN_QUEUE_CAPACITY {
        let queued = start_plan_run(&state, format!("queued-{place}"), false)
            .await
            .expect("queue a run");
        assert_eq!(queued.queued, Some(place));
    }
    let err = match start_plan_run(&state, "one-too-many".into(), false).await {
        Ok(_) => panic!("a full queue must refuse the run"),
        Err(err) => err,
    };
    assert_eq!(err.status, axum::http::StatusCode::CONFLICT);
}

#[tokio::test]
async fn list_plans_returns_internal_error_for_corrupt_plan_file() {
    let (dir, state) = test_state();
    let plans_dir = state.workdir.join(".roko").join("plans");
    tokio::fs::create_dir_all(&plans_dir)
        .await
        .expect("create plans dir");
    tokio::fs::write(plans_dir.join("broken.json"), "{not-json}")
        .await
        .expect("write corrupt plan");

    let err = list_plans(
        State(state),
        axum::extract::Query(ListPlansQuery::default()),
    )
    .await
    .expect_err("corrupt plan should fail");

    assert_eq!(err.status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
    drop(dir);
}

/// `resume_plan` must:
///   - call `run_plan_with_options` (not `run_once`),
///   - pass `plans/<group>/<id>` as the plan directory when the summary
///     carries a `group`,
///   - set `force_resume: true` in the options.
#[tokio::test]
async fn resume_plan_runs_the_plan_directory() {
    let runtime = Arc::new(RecordingRuntime {
        calls: Arc::new(Mutex::new(Vec::new())),
        notify: Arc::new(Notify::new()),
        success: true,
        call_count: Arc::new(AtomicUsize::new(0)),
        // The summary returned by load_plan_summary will carry this group.
        group: Some("portal-programme".to_string()),
        last_options: Arc::new(Mutex::new(None)),
        known_plan_id: None,
        plan_tasks: vec![],
        summary_estimated_minutes: None,
    });
    let notify = Arc::clone(&runtime.as_ref().notify);
    let calls = Arc::clone(&runtime.as_ref().calls);
    let last_options = Arc::clone(&runtime.as_ref().last_options);
    let (_dir, state) = test_state_with_runtime(runtime);

    let response = resume_plan(State(Arc::clone(&state)), Path("my-plan".into()))
        .await
        .expect("resume plan");

    assert_eq!(
        response.into_response().status(),
        axum::http::StatusCode::ACCEPTED,
        "resume_plan must return 202"
    );

    // Wait until the spawned task calls into the runtime.
    tokio::time::timeout(std::time::Duration::from_secs(1), notify.notified())
        .await
        .expect("runtime should be called within 1 second");

    // Verify exactly one plan run was recorded (not a run_once call).
    let calls = calls.lock().expect("lock calls");
    assert_eq!(
        calls.len(),
        1,
        "exactly one call — resume must not fall through to run_once"
    );
    assert_eq!(
        calls[0].kind, "plan",
        "resume_plan must call run_plan_with_options, not run_once"
    );

    // The plan directory must be plans/<group>/<id>, not plans/<id>.
    // The workdir holds no plans on disk, so plans_dir returns plans/.
    let expected_dir = state
        .workdir
        .join("plans")
        .join("portal-programme")
        .join("my-plan");
    assert_eq!(
        calls[0].arg,
        expected_dir.to_string_lossy(),
        "plan_target must be plans/<group>/<id>"
    );

    // force_resume must be set; fresh must be unset.
    let opts = last_options
        .lock()
        .expect("lock last_options")
        .clone()
        .expect("options must have been recorded");
    assert!(opts.force_resume, "resume must set force_resume: true");
    assert!(!opts.fresh, "resume must not set fresh: true");
}

/// 1208 (decision 1206: pause holds): `POST /api/plans/{id}/pause` sends
/// the run's plan-set driver a pause through its control socket and leaves
/// the run going, uncancelled; `POST /api/plans/{id}/resume` sends the held
/// run a resume instead of starting the plan again. A pause, a resume and a
/// pause sent one after the other reach the run in that order, each answered
/// (find-9e63e0: the control file could lose one).
#[tokio::test]
async fn rest_pause_holds_the_run_without_cancelling() {
    use crate::state::PlanHandle;
    use roko_runtime::cancel::CancelToken;

    let runtime = recording_runtime_for_plan("held-plan");
    let calls = Arc::clone(&runtime.calls);
    let (_dir, state) = test_state_with_runtime(runtime);
    let cancel = CancelToken::new();
    let handle = tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
    });
    let plan_handle = PlanHandle {
        id: "run-1".to_string(),
        plan_dir: state.workdir.join("plans").join("held-plan"),
        members: vec!["held-plan".to_string()],
        status: crate::state::RunStatus::running(),
        handle,
        cancel: cancel.clone(),
        max_usd: None,
        started_at: chrono::Utc::now(),
    };
    state
        .runs
        .write()
        .await
        .insert("held-plan".to_string(), Run::Plan(plan_handle));

    // The commands the run took, in the order it took them.
    let controls = || {
        calls
            .lock()
            .expect("lock calls")
            .iter()
            .filter(|call| call.kind == "control")
            .map(|call| call.arg.clone())
            .collect::<Vec<_>>()
    };

    let paused = pause_plan(State(Arc::clone(&state)), Path("held-plan".into()))
        .await
        .expect("pause the run");
    assert_eq!(paused.0["paused"], true);
    assert_eq!(paused.0["run_id"], "run-1");
    assert_eq!(controls(), ["pause"]);
    assert!(!cancel.is_cancelled(), "pause cancelled the run");
    {
        let table = state.runs.read().await;
        let run = table.plan("held-plan").expect("the run is still active");
        assert!(!run.handle.is_finished(), "pause stopped the run");
    }

    let resumed = resume_plan(State(Arc::clone(&state)), Path("held-plan".into()))
        .await
        .expect("resume the run");
    assert_eq!(resumed.status(), axum::http::StatusCode::OK);
    assert!(!cancel.is_cancelled(), "resume cancelled the run");
    let paused_again = pause_plan(State(Arc::clone(&state)), Path("held-plan".into()))
        .await
        .expect("pause the run again");
    assert_eq!(paused_again.0["paused"], true);
    assert_eq!(controls(), ["pause", "resume", "pause"]);
    assert!(
        calls
            .lock()
            .expect("lock calls")
            .iter()
            .all(|call| call.kind == "control"),
        "resuming a held run must not start the plan again"
    );
}

/// `GET /api/plans/{id}/costs` and `GET /api/plans/{id}/gates` return 200
/// for a plan the runtime knows about, even when no plan file exists on
/// disk (directory-layout plan).  An unknown id must answer 404.
#[tokio::test]
async fn per_plan_routes_find_directory_plans() {
    use roko_core::config::ServeAuthConfig;

    let runtime = Arc::new(RecordingRuntime {
        calls: Arc::new(Mutex::new(Vec::new())),
        notify: Arc::new(Notify::new()),
        success: true,
        call_count: Arc::new(AtomicUsize::new(0)),
        group: None,
        last_options: Arc::new(Mutex::new(None)),
        // Only "dir-plan" is known; "unknown-id" must 404.
        known_plan_id: Some("dir-plan".to_string()),
        plan_tasks: vec![],
        summary_estimated_minutes: None,
    });
    let (_dir, state) = test_state_with_runtime(runtime);

    // No plan files exist on disk — only the runtime knows this plan.

    let app = build_router(
        Arc::clone(&state),
        &[],
        ServeAuthConfig {
            enabled: false,
            ..ServeAuthConfig::default()
        },
    );

    // costs — known plan → 200
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/plans/dir-plan/costs")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(
        resp.status(),
        axum::http::StatusCode::OK,
        "costs for known directory plan must return 200"
    );

    // gates — known plan → 200
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/plans/dir-plan/gates")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(
        resp.status(),
        axum::http::StatusCode::OK,
        "gates for known directory plan must return 200"
    );

    // costs — unknown id → 404
    let resp = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/plans/unknown-id/costs")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(
        resp.status(),
        axum::http::StatusCode::NOT_FOUND,
        "costs for unknown plan must return 404"
    );
}

// ── execute_plans ────────────────────────────────────────────────────

/// `POST /api/plans/execute` with a `plans` list must return 202 with
/// `order` containing the requested ids and `max_parallel_plans` equal to
/// the conductor default (since no body override was given).
#[tokio::test]
async fn execute_plans_returns_202_with_order_and_parallelism() {
    let runtime = Arc::new(RecordingRuntime {
        calls: Arc::new(Mutex::new(Vec::new())),
        notify: Arc::new(Notify::new()),
        success: true,
        call_count: Arc::new(AtomicUsize::new(0)),
        group: None,
        last_options: Arc::new(Mutex::new(None)),
        known_plan_id: None,
        plan_tasks: vec![],
        summary_estimated_minutes: None,
    });
    let notify = Arc::clone(&runtime.as_ref().notify);
    let (_dir, state) = test_state_with_runtime(runtime);

    let response = match execute_plans(
        State(Arc::clone(&state)),
        axum::body::Bytes::from(r#"{"plans":["plan-a","plan-b"],"max_parallel_plans":2}"#),
    )
    .await
    {
        Ok(r) => r.into_response(),
        Err(e) => panic!("execute_plans should succeed, got error: {e:?}"),
    };
    assert_eq!(
        response.status(),
        axum::http::StatusCode::ACCEPTED,
        "execute_plans must return 202"
    );
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let payload: Value = serde_json::from_slice(&body).expect("parse body");
    assert!(payload["id"].as_str().is_some(), "response must have an id");
    assert_eq!(
        payload["order"],
        json!(["plan-a", "plan-b"]),
        "order must match the requested plan ids"
    );
    assert_eq!(
        payload["max_parallel_plans"], 2,
        "max_parallel_plans must reflect the body value"
    );

    // Wait for the spawned task to notify the runtime.
    tokio::time::timeout(std::time::Duration::from_secs(1), notify.notified())
        .await
        .expect("runtime should be called");
}

/// Providing both `plans` and `target` must be rejected with 400.
#[tokio::test]
async fn execute_plans_rejects_plans_and_target_together() {
    let (_dir, state) = test_state();

    let err = match execute_plans(
        State(state),
        axum::body::Bytes::from(r#"{"plans":["plan-a"],"target":"subdir"}"#),
    )
    .await
    {
        Ok(_) => panic!("mutually exclusive fields must error"),
        Err(e) => e,
    };

    assert_eq!(
        err.status,
        axum::http::StatusCode::BAD_REQUEST,
        "both plans+target must return 400"
    );
}

/// `max_parallel_plans: 0` must be rejected with 422.
#[tokio::test]
async fn execute_plans_rejects_zero_max_parallel_plans() {
    let (_dir, state) = test_state();

    let err = match execute_plans(
        State(state),
        axum::body::Bytes::from(r#"{"max_parallel_plans":0}"#),
    )
    .await
    {
        Ok(_) => panic!("max_parallel_plans 0 must error"),
        Err(e) => e,
    };

    assert_eq!(
        err.status,
        axum::http::StatusCode::UNPROCESSABLE_ENTITY,
        "max_parallel_plans:0 must return 422"
    );
}

/// An absolute `target` path must be rejected with 400.
#[tokio::test]
async fn execute_plans_rejects_absolute_target() {
    let (_dir, state) = test_state();

    let err = match execute_plans(
        State(state),
        axum::body::Bytes::from(r#"{"target":"/etc/passwd"}"#),
    )
    .await
    {
        Ok(_) => panic!("absolute target must error"),
        Err(e) => e,
    };

    assert_eq!(
        err.status,
        axum::http::StatusCode::BAD_REQUEST,
        "absolute target must return 400"
    );
}

/// An empty body ("Run all") must return 202 and call the runtime with the
/// plans root as the target.
#[tokio::test]
async fn execute_plans_empty_body_runs_all() {
    let runtime = Arc::new(RecordingRuntime {
        calls: Arc::new(Mutex::new(Vec::new())),
        notify: Arc::new(Notify::new()),
        success: true,
        call_count: Arc::new(AtomicUsize::new(0)),
        group: None,
        last_options: Arc::new(Mutex::new(None)),
        known_plan_id: None,
        plan_tasks: vec![],
        summary_estimated_minutes: None,
    });
    let notify = Arc::clone(&runtime.as_ref().notify);
    let (_dir, state) = test_state_with_runtime(runtime);

    let response = match execute_plans(State(Arc::clone(&state)), axum::body::Bytes::new()).await {
        Ok(r) => r.into_response(),
        Err(e) => panic!("execute_plans empty body should succeed, got error: {e:?}"),
    };

    assert_eq!(response.status(), axum::http::StatusCode::ACCEPTED);

    tokio::time::timeout(std::time::Duration::from_secs(1), notify.notified())
        .await
        .expect("runtime should be called for run-all");
}

/// A second call while a run is active must return 409.
#[tokio::test]
async fn execute_plans_queues_behind_active_run() {
    let runtime = Arc::new(RecordingRuntime {
        calls: Arc::new(Mutex::new(Vec::new())),
        notify: Arc::new(Notify::new()),
        success: true,
        call_count: Arc::new(AtomicUsize::new(0)),
        group: None,
        last_options: Arc::new(Mutex::new(None)),
        known_plan_id: None,
        plan_tasks: vec![],
        summary_estimated_minutes: None,
    });
    let (_dir, state) = test_state_with_runtime(runtime);

    // First call — should succeed.
    execute_plans(State(Arc::clone(&state)), axum::body::Bytes::new())
        .await
        .expect("first execute_plans should succeed");

    // Second call while the first run is registered — queued behind it
    // (decision 9105), not refused with 409.
    let response = execute_plans(State(Arc::clone(&state)), axum::body::Bytes::new())
        .await
        .expect("second execute_plans should be queued")
        .into_response();
    assert_eq!(response.status(), axum::http::StatusCode::ACCEPTED);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("response body");
    let payload: Value = serde_json::from_slice(&body).expect("json body");
    assert_eq!(payload["queued"], true, "{payload}");
    assert_eq!(payload["position"], 1, "{payload}");
}

#[tokio::test]
async fn get_plan_source_rejects_path_traversal() {
    let runtime = recording_runtime_for_plan("x");
    let (_dir, state) = test_state_with_runtime(runtime);

    let err = get_plan_source(State(state), Path("../etc/passwd".into()))
        .await
        .expect_err("path traversal should be rejected");

    assert_eq!(err.status, axum::http::StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn get_plan_source_returns_200_with_toml() {
    let runtime = recording_runtime_for_plan("my-plan");
    let (_dir, state) = test_state_with_runtime(runtime);

    let Json(payload) = get_plan_source(State(state), Path("my-plan".into()))
        .await
        .expect("get plan source should succeed");

    assert_eq!(payload["id"], "my-plan");
    assert!(
        payload["toml"].as_str().is_some(),
        "toml field must be present"
    );
    assert!(
        payload["path"].as_str().is_some(),
        "path field must be present"
    );
}

#[tokio::test]
async fn get_plan_source_returns_404_for_missing_plan() {
    let runtime = recording_runtime_for_plan("known-plan");
    let (_dir, state) = test_state_with_runtime(runtime);

    let err = get_plan_source(State(state), Path("unknown-plan".into()))
        .await
        .expect_err("missing plan should return 404");

    assert_eq!(err.status, axum::http::StatusCode::NOT_FOUND);
}

/// `GET /api/plans` and `GET /api/plans/{id}` must carry every field in
/// `PlanSummaryDto` without dropping `group`, `tasks_done`, `old_format`,
/// `superseded_by`, `last_error`, or `estimated_minutes`.
#[tokio::test]
async fn plan_list_and_detail_carry_the_summary_fields() {
    use roko_core::config::ServeAuthConfig;

    // A minimal runtime that returns a single richly-populated summary.
    #[derive(Clone)]
    struct RichSummaryRuntime;

    fn rich_summary() -> crate::plan_types::PlanSummaryDto {
        crate::plan_types::PlanSummaryDto {
            id: "p1".to_string(),
            title: "Rich Plan".to_string(),
            task_count: 3,
            tasks_done: 2,
            tasks_failed: 1,
            completed: false,
            status: "in-progress".to_string(),
            superseded_by: Some("p2".to_string()),
            fixture: false,
            old_format: true,
            last_error: Some("some error".to_string()),
            group: Some("test-group".to_string()),
            estimated_minutes: Some(45),
        }
    }

    #[async_trait::async_trait]
    impl CliRuntime for RichSummaryRuntime {
        async fn run_once(
            &self,
            _workdir: &std::path::Path,
            _prompt: &str,
        ) -> anyhow::Result<crate::runtime::RunResult> {
            Ok(crate::runtime::RunResult {
                success: true,
                output_text: None,
                usage: None,
                gate_results: Vec::new(),
            })
        }

        async fn list_plans(
            &self,
            _workdir: &std::path::Path,
        ) -> anyhow::Result<Vec<crate::plan_types::PlanSummaryDto>> {
            Ok(vec![rich_summary()])
        }

        async fn load_plan_summary(
            &self,
            _workdir: &std::path::Path,
            plan_id: &str,
        ) -> anyhow::Result<Option<crate::plan_types::PlanSummaryDto>> {
            if plan_id == "p1" {
                Ok(Some(rich_summary()))
            } else {
                Ok(None)
            }
        }

        async fn load_plan_tasks(
            &self,
            _workdir: &std::path::Path,
            plan_id: &str,
        ) -> anyhow::Result<Option<crate::plan_types::PlanTasksDto>> {
            if plan_id == "p1" {
                Ok(Some(crate::plan_types::PlanTasksDto {
                    plan_id: "p1".to_string(),
                    task_count: 0,
                    tasks: vec![],
                    title: None,
                    max_parallel: 1,
                    plan_checks: Vec::new(),
                    workspace_rungs: true,
                    workspace_rung_names: Vec::new(),
                }))
            } else {
                Ok(None)
            }
        }

        fn session_status(&self, workdir: PathBuf) -> crate::runtime::SessionStatusInfo {
            crate::runtime::SessionStatusInfo {
                session_id: None,
                workdir,
                daemon_running: false,
                signal_count: None,
                episode_count: None,
                last_episode_passed: None,
            }
        }

        fn dashboard_scaffold(&self, _workdir: &std::path::Path) -> crate::runtime::DashboardInfo {
            crate::runtime::DashboardInfo {
                rendered: String::new(),
            }
        }
    }

    let (_dir, state) = test_state_with_runtime(Arc::new(RichSummaryRuntime));
    let app = build_router(
        Arc::clone(&state),
        &[],
        ServeAuthConfig {
            enabled: false,
            ..ServeAuthConfig::default()
        },
    );

    // ── GET /api/plans ──────────────────────────────────────────────
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/plans")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let body = to_bytes(resp.into_body(), usize::MAX).await.expect("body");
    let list: Value = serde_json::from_slice(&body).expect("parse list response");
    let first = &list[0];
    assert_eq!(first["id"], "p1", "list must carry id");
    assert_eq!(first["group"], "test-group", "list must carry group");
    assert_eq!(first["tasks_done"], 2, "list must carry tasks_done");
    assert_eq!(
        first["completed_task_count"], 2,
        "list must carry completed_task_count alias"
    );
    assert_eq!(first["old_format"], true, "list must carry old_format");
    assert_eq!(
        first["superseded_by"], "p2",
        "list must carry superseded_by"
    );
    assert_eq!(
        first["last_error"], "some error",
        "list must carry last_error"
    );
    assert_eq!(
        first["estimated_minutes"], 45,
        "list must carry estimated_minutes"
    );

    // ── GET /api/plans/p1 ──────────────────────────────────────────
    let resp = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/plans/p1")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let body = to_bytes(resp.into_body(), usize::MAX).await.expect("body");
    let detail: Value = serde_json::from_slice(&body).expect("parse detail response");
    assert_eq!(detail["id"], "p1", "detail must carry id");
    assert_eq!(detail["group"], "test-group", "detail must carry group");
    assert_eq!(detail["tasks_done"], 2, "detail must carry tasks_done");
    assert_eq!(
        detail["completed_task_count"], 2,
        "detail must carry completed_task_count alias"
    );
    assert_eq!(detail["old_format"], true, "detail must carry old_format");
    assert_eq!(
        detail["superseded_by"], "p2",
        "detail must carry superseded_by"
    );
    assert_eq!(
        detail["last_error"], "some error",
        "detail must carry last_error"
    );
    assert_eq!(
        detail["estimated_minutes"], 45,
        "detail must carry estimated_minutes"
    );
}

#[tokio::test]
async fn put_plan_source_rejects_path_traversal() {
    let runtime = recording_runtime_for_plan("x");
    let (_dir, state) = test_state_with_runtime(runtime);

    let body = axum::body::Bytes::from(r#"{"toml":"x"}"#);
    let result = put_plan_source(State(state), Path("../evil".into()), body).await;
    let err = match result {
        Err(e) => e,
        Ok(_) => panic!("path traversal should be rejected but returned Ok"),
    };

    assert_eq!(err.status, axum::http::StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn put_plan_source_returns_200_on_valid_toml() {
    let runtime = recording_runtime_for_plan("my-plan");
    let (_dir, state) = test_state_with_runtime(runtime);

    let body = axum::body::Bytes::from(r#"{"toml":"[meta]\ntitle=\"My Plan\"\n"}"#);
    let resp = put_plan_source(State(Arc::clone(&state)), Path("my-plan".into()), body)
        .await
        .expect("valid toml should succeed");

    assert_eq!(resp.into_response().status(), axum::http::StatusCode::OK);
}

#[tokio::test]
async fn put_plan_source_returns_404_for_missing_plan() {
    let runtime = recording_runtime_for_plan("known-plan");
    let (_dir, state) = test_state_with_runtime(runtime);

    let body = axum::body::Bytes::from(r#"{"toml":"[meta]\ntitle=\"x\"\n"}"#);
    let result = put_plan_source(State(state), Path("unknown-plan".into()), body).await;
    let err = match result {
        Err(e) => e,
        Ok(_) => panic!("missing plan should return 404 but returned Ok"),
    };

    assert_eq!(err.status, axum::http::StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn put_plan_source_returns_409_when_run_is_active() {
    use crate::state::PlanHandle;
    use roko_runtime::cancel::CancelToken;

    let runtime = recording_runtime_for_plan("active-plan");
    let (_dir, state) = test_state_with_runtime(runtime);

    // Inject a fake active run for "active-plan".
    let cancel = CancelToken::new();
    let handle = tokio::spawn(async {
        // Stay alive long enough for the test assertion.
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    });
    let plan_handle = PlanHandle {
        id: "run-1".to_string(),
        plan_dir: state.workdir.join("plans").join("active-plan"),
        members: vec!["active-plan".to_string()],
        status: crate::state::RunStatus::running(),
        handle,
        cancel,
        max_usd: None,
        started_at: chrono::Utc::now(),
    };
    state
        .runs
        .write()
        .await
        .insert("active-plan".to_string(), Run::Plan(plan_handle));

    let body = axum::body::Bytes::from(r#"{"toml":"[meta]\ntitle=\"x\"\n"}"#);
    let result = put_plan_source(State(state), Path("active-plan".into()), body).await;
    let err = match result {
        Err(e) => e,
        Ok(_) => panic!("active run should cause 409 but returned Ok"),
    };

    assert_eq!(err.status, axum::http::StatusCode::CONFLICT);
    assert_eq!(err.code, "conflict");
}

/// Run git in `dir` and return its trimmed stdout.
fn run_git(dir: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// gap-0d64d5: a Graph task's diff is the result its run recorded (the
/// accepted attempt commit against its parent); an attempt held for
/// review shows the change it waits with, and a decision on it is
/// recorded for that attempt instead of merging anything.
#[tokio::test]
async fn task_diff_reads_the_graph_task_result() {
    let (dir, state) = test_state_with_runtime(recording_runtime_for_plan("plan-a"));
    let repo = dir.path();
    run_git(repo, &["init", "--quiet", "-b", "main"]);
    for (key, value) in [
        ("user.name", "Operator"),
        ("user.email", "operator@example.test"),
        ("commit.gpgsign", "false"),
    ] {
        run_git(repo, &["config", key, value]);
    }
    std::fs::write(repo.join("README.md"), "base\n").expect("write");
    run_git(repo, &["add", "-A"]);
    run_git(repo, &["commit", "--quiet", "-m", "base"]);
    std::fs::write(repo.join("README.md"), "base\nmore\n").expect("write");
    std::fs::write(repo.join("feature.txt"), "feature\n").expect("write");
    run_git(repo, &["add", "-A"]);
    run_git(repo, &["commit", "--quiet", "-m", "roko: plan-a/T1"]);
    let commit = run_git(repo, &["rev-parse", "HEAD"]);
    let graph = repo.join(".roko/state/graph/plan-a");
    std::fs::create_dir_all(&graph).expect("graph state");
    let record = json!({
        "graph_id": "plan-a",
        "run_id": "run-1",
        "node_id": "T1",
        "tick": 1,
        "signals": [{ "tags": {
            "plan_id": "plan-a",
            "task_id": "T1",
            "workspace.attempt_commit": commit,
            "workspace.plan_branch": "roko/plan/plan-a",
        }}],
    });
    std::fs::write(graph.join("activities.jsonl"), format!("{record}\n")).expect("log");

    let Json(diff) = task_diff(
        State(Arc::clone(&state)),
        Path(("plan-a".to_string(), "T1".to_string())),
    )
    .await
    .expect("the task's diff");
    assert_eq!(diff["source"], "graph", "{diff}");
    assert_eq!(diff["commit"], commit.as_str());
    assert_eq!(diff["branch"], "roko/plan/plan-a");
    let files = diff["files"].as_array().expect("files");
    let paths: Vec<&str> = files.iter().filter_map(|f| f["path"].as_str()).collect();
    assert_eq!(paths, ["README.md", "feature.txt"], "{diff}");
    assert_eq!(diff["total_additions"], 2);
    assert!(
        files[1]["patch"]
            .as_str()
            .is_some_and(|p| p.contains("+feature"))
    );

    // An attempt held for review: the diff is the one it waits with.
    let hold_path = roko_fs::RokoLayout::for_project(repo).review_hold("plan-a", "T1");
    std::fs::create_dir_all(hold_path.parent().expect("hold dir")).expect("hold dir");
    let hold = json!({
        "plan_id": "plan-a",
        "task_id": "T1",
        "attempt_key": "run-1:plan-a:T1:2",
        "branch": "roko/attempt/attempt-1",
        "base": commit,
        "numstat": "1\t0\tnext.txt\n",
        "patch": "diff --git a/next.txt b/next.txt\nnew file mode 100644\n--- /dev/null\n+++ b/next.txt\n@@ -0,0 +1 @@\n+next\n",
    });
    std::fs::write(&hold_path, hold.to_string()).expect("hold");
    let Json(held) = task_diff(
        State(Arc::clone(&state)),
        Path(("plan-a".to_string(), "T1".to_string())),
    )
    .await
    .expect("the held diff");
    assert_eq!(held["source"], "review_hold", "{held}");
    assert_eq!(held["status"], "awaiting_approval");
    assert_eq!(held["files"][0]["path"], "next.txt");
    assert_eq!(held["files"][0]["status"], "added");

    // A decision on the held attempt is recorded for it; nothing merges.
    let Json(reply) = submit_review(
        State(Arc::clone(&state)),
        Path(("plan-a".to_string(), "T1".to_string())),
        ValidJson(ReviewDecision {
            decision: "reject".to_string(),
            comment: "keep it smaller".to_string(),
        }),
    )
    .await
    .expect("review");
    assert_eq!(reply["status"], "rejected");
    assert_eq!(reply["held"], true);
    let log = std::fs::read_to_string(roko_fs::RokoLayout::for_project(repo).reviews_log())
        .expect("review log");
    let entry: Value = serde_json::from_str(log.lines().last().expect("an entry")).expect("json");
    assert_eq!(entry["attempt_key"], "run-1:plan-a:T1:2");
    assert_eq!(entry["decision"], "rejected");
    assert_eq!(entry["comment"], "keep it smaller");
    assert_eq!(run_git(repo, &["rev-parse", "HEAD"]), commit);
}

fn recording_runtime_for_plan(plan_id: &str) -> Arc<RecordingRuntime> {
    Arc::new(RecordingRuntime {
        calls: Arc::new(Mutex::new(Vec::new())),
        notify: Arc::new(Notify::new()),
        success: true,
        call_count: Arc::new(AtomicUsize::new(0)),
        group: None,
        last_options: Arc::new(Mutex::new(None)),
        known_plan_id: Some(plan_id.to_string()),
        plan_tasks: vec![],
        summary_estimated_minutes: None,
    })
}

#[tokio::test]
async fn validate_plan_rejects_path_traversal() {
    let runtime = recording_runtime_for_plan("x");
    let (_dir, state) = test_state_with_runtime(runtime);

    let err = validate_plan(
        State(state),
        Path("../etc/passwd".into()),
        axum::body::Bytes::new(),
    )
    .await
    .expect_err("path traversal should be rejected");

    assert_eq!(err.status, axum::http::StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn validate_plan_returns_200_for_disk_source() {
    let runtime = recording_runtime_for_plan("my-plan");
    let (_dir, state) = test_state_with_runtime(runtime);

    let Json(payload) = validate_plan(
        State(state),
        Path("my-plan".into()),
        axum::body::Bytes::new(),
    )
    .await
    .expect("disk validation should return 200");

    assert!(payload.get("valid").is_some(), "response must have 'valid'");
    assert!(
        payload.get("errors").is_some(),
        "response must have 'errors'"
    );
    assert!(
        payload.get("warnings").is_some(),
        "response must have 'warnings'"
    );
    assert!(
        payload.get("diagnostics").is_some(),
        "response must have 'diagnostics'"
    );
}

#[tokio::test]
async fn validate_plan_returns_200_for_toml_body() {
    let runtime = recording_runtime_for_plan("my-plan");
    let (_dir, state) = test_state_with_runtime(runtime);

    let body = axum::body::Bytes::from(r#"{"toml":"[meta]\ntitle=\"Test\"\n"}"#);
    let Json(payload) = validate_plan(State(state), Path("my-plan".into()), body)
        .await
        .expect("toml body validation should return 200");

    assert!(
        payload["valid"].as_bool().is_some(),
        "valid field must be a boolean"
    );
    assert!(
        payload.get("diagnostics").is_some(),
        "diagnostics field must be present"
    );
}

#[tokio::test]
async fn validate_plan_returns_400_for_malformed_body() {
    let runtime = recording_runtime_for_plan("my-plan");
    let (_dir, state) = test_state_with_runtime(runtime);

    // Body is non-empty but not valid JSON.
    let body = axum::body::Bytes::from(&b"not-valid-json"[..]);
    let err = validate_plan(State(state), Path("my-plan".into()), body)
        .await
        .expect_err("malformed body should return 400");

    assert_eq!(err.status, axum::http::StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn validate_plan_returns_404_for_missing_plan() {
    let runtime = recording_runtime_for_plan("known-plan");
    let (_dir, state) = test_state_with_runtime(runtime);

    let err = validate_plan(
        State(state),
        Path("unknown-plan".into()),
        axum::body::Bytes::new(),
    )
    .await
    .expect_err("missing plan should return 404");

    assert_eq!(err.status, axum::http::StatusCode::NOT_FOUND);
}

/// bug-7a08a8: a run that `roko plan run` would refuse says which errors keep
/// it from running, not only how many, and keeps the report in `details`.
#[test]
fn plan_run_rejected_names_the_errors() {
    let validation = crate::plan_types::PlanValidationDto::from_diagnostics(vec![
        crate::plan_types::PlanDiagnosticDto {
            severity: "error".to_string(),
            rule_id: "PLAN_045".to_string(),
            task_id: Some("T2".to_string()),
            message: "task 'T2' has open questions, so its plan cannot run; answer each in the \
                      spec, then delete it from open_questions:\n- Should n cap the list?"
                .to_string(),
        },
    ]);
    let error = plan_run_rejected("plan 'wordy-top'", &validation);
    assert_eq!(error.status, axum::http::StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        error.message,
        "plan 'wordy-top' failed validation with 1 error(s); fix them before running it\n- \
         PLAN_045: task 'T2' has open questions, so its plan cannot run; answer each in the \
         spec, then delete it from open_questions:\n  - Should n cap the list?"
    );
    assert!(error.details.is_some(), "{error:?}");
}

/// bug-7a08a8: a plan a chat host asks for over `/mcp` is generated as one
/// nobody reviews before it runs; one asked for over HTTP is not.
#[tokio::test]
async fn a_chat_host_plan_is_generated_for_a_chat_host() {
    for (origin, kinds) in [
        (
            crate::runtime::RunOrigin::Mcp {
                client: "hermes".into(),
            },
            vec!["plan_generate_chat_host", "plan_generate"],
        ),
        (crate::runtime::RunOrigin::Http, vec!["plan_generate"]),
    ] {
        let runtime = Arc::new(RecordingRuntime {
            calls: Arc::new(Mutex::new(Vec::new())),
            notify: Arc::new(Notify::new()),
            success: true,
            call_count: Arc::new(AtomicUsize::new(0)),
            group: None,
            last_options: Arc::new(Mutex::new(None)),
            known_plan_id: None,
            plan_tasks: vec![],
            summary_estimated_minutes: None,
        });
        let notify = Arc::clone(&runtime.as_ref().notify);
        let calls = Arc::clone(&runtime.as_ref().calls);
        let (_dir, state) = test_state_with_runtime(runtime);

        let notified = notify.notified();
        let (op_id, _) = start_plan_generation(
            &state,
            "Build a widget library".into(),
            &origin,
            None,
            GenerationCap::resolve(&state, None),
            None,
        )
        .await;
        tokio::time::timeout(std::time::Duration::from_secs(1), notified)
            .await
            .expect("runtime should be called");
        wait_for_operation_task(&state, &op_id).await;

        let recorded: Vec<&str> = calls
            .lock()
            .expect("lock calls")
            .iter()
            .map(|call| call.kind)
            .collect();
        assert_eq!(recorded, kinds, "{origin:?}");
    }
}

/// bug-a0432b (gap-1f08f4): a finished plan generation's status reports what
/// writing the plan cost, so a chat host can show it and count it.
#[tokio::test]
async fn plan_generation_status_reports_its_cost() {
    let runtime = Arc::new(RecordingRuntime {
        calls: Arc::new(Mutex::new(Vec::new())),
        notify: Arc::new(Notify::new()),
        success: true,
        call_count: Arc::new(AtomicUsize::new(0)),
        group: None,
        last_options: Arc::new(Mutex::new(None)),
        known_plan_id: None,
        plan_tasks: vec![],
        summary_estimated_minutes: None,
    });
    let (_dir, state) = test_state_with_runtime(runtime);
    let origin = crate::runtime::RunOrigin::Mcp {
        client: "hermes".into(),
    };
    let (op_id, slug) = start_plan_generation(
        &state,
        "Build a widget library".into(),
        &origin,
        None,
        GenerationCap::resolve(&state, None),
        None,
    )
    .await;

    let status = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Some(op) = state.runs.read().await.operation(&op_id)
                && op.status.state.is_terminal()
            {
                return op.status.clone();
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the operation finishes");
    assert_eq!(
        status.state,
        crate::state::RunState::Succeeded,
        "the generation completes, got {status:?}"
    );
    let result = status.result.expect("the generation's result");
    assert_eq!(result["slug"], slug.as_str(), "{result}");
    assert_eq!(result["cost_usd"], 0.0125, "{result}");
}

/// A runtime whose plan generation reports its first stage, waits at `gate`,
/// then reports its last stage and writes the plan (gap-11d870).
struct StagedRuntime {
    gate: Arc<Notify>,
}

#[async_trait::async_trait]
impl CliRuntime for StagedRuntime {
    async fn run_once(
        &self,
        _workdir: &std::path::Path,
        _prompt: &str,
    ) -> anyhow::Result<RunResult> {
        anyhow::bail!("a staged plan generation runs nothing")
    }

    async fn generate_plan_reporting(
        &self,
        workdir: &std::path::Path,
        slug: &str,
        _prompt: &str,
        _for_chat_host: bool,
        _options: crate::runtime::PlanGenerationOptions,
        progress: crate::runtime::ProgressReporter,
    ) -> anyhow::Result<crate::runtime::PlanGenerationResult> {
        let stage = |stage: &str, cost_usd: f64| {
            json!({
                "stage": stage,
                "attempt": 1,
                "attempts": 1,
                "model": "planner",
                "calls": 1,
                "cost_usd": cost_usd,
            })
        };
        progress(stage("planning", 0.0));
        self.gate.notified().await;
        progress(stage("recording", 0.0125));
        let plans_root = workdir.join("plans");
        Ok(crate::runtime::PlanGenerationResult {
            plan_targets: vec![plans_root.join(slug)],
            plans_root,
            artifacts: Vec::new(),
            cost_usd: 0.0125,
            source_checks: None,
            repairs: vec!["T1: added `core/CMakeLists.txt` to its files".to_string()],
        })
    }

    async fn load_plan_summary(
        &self,
        _workdir: &std::path::Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<crate::plan_types::PlanSummaryDto>> {
        Ok(Some(serde_json::from_value(json!({
            "id": plan_id,
            "title": "Widgets",
            "task_count": 1,
            "tasks_done": 0,
            "tasks_failed": 0,
            "completed": false,
            "status": "ready",
            "old_format": false,
        }))?))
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

    fn dashboard_scaffold(&self, _workdir: &std::path::Path) -> DashboardInfo {
        DashboardInfo {
            rendered: String::new(),
        }
    }
}

/// gap-11d870: while a plan is written, its operation's status says what the
/// generation is doing and for how long; once it ends, the status keeps the
/// last stage beside the result.
#[tokio::test]
async fn plan_generation_status_reports_its_stage() {
    let gate = Arc::new(Notify::new());
    let runtime = Arc::new(StagedRuntime {
        gate: Arc::clone(&gate),
    });
    let (_dir, state) = test_state_with_runtime(runtime);
    let app = build_router(
        Arc::clone(&state),
        &[],
        ServeAuthConfig {
            enabled: false,
            ..ServeAuthConfig::default()
        },
    );
    let (op_id, _slug) = start_plan_generation(
        &state,
        "Build a widget library".into(),
        &crate::runtime::RunOrigin::Http,
        None,
        GenerationCap::resolve(&state, None),
        None,
    )
    .await;
    let status = |app: axum::Router| {
        let uri = format!("/api/operations/{op_id}");
        async move {
            let response = app
                .oneshot(
                    Request::builder()
                        .uri(uri)
                        .body(Body::empty())
                        .expect("request"),
                )
                .await
                .expect("response");
            let bytes = to_bytes(response.into_body(), usize::MAX)
                .await
                .expect("body");
            serde_json::from_slice::<Value>(&bytes).expect("status json")
        }
    };
    let wait_for = |done: fn(&Value) -> bool| {
        let app = app.clone();
        let status = &status;
        async move {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    let current = status(app.clone()).await;
                    if done(&current) {
                        return current;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the operation reaches the state")
        }
    };

    let running = wait_for(|status| status.get("progress").is_some()).await;
    assert_eq!(running["status"], "running", "{running}");
    assert_eq!(running["progress"]["stage"], "planning", "{running}");
    assert_eq!(running["progress"]["attempt"], 1, "{running}");
    assert_eq!(running["progress"]["cost_usd"], 0.0, "{running}");
    assert!(running["elapsed_secs"].is_u64(), "{running}");

    gate.notify_one();
    let done = wait_for(|status| status["status"] != "running").await;
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["result"]["cost_usd"], 0.0125, "{done}");
    // gap-0fb7d9: and what roko changed in its planner's draft.
    assert_eq!(
        done["result"]["repairs"],
        json!(["T1: added `core/CMakeLists.txt` to its files"]),
        "{done}"
    );
    assert_eq!(done["progress"]["stage"], "recording", "{done}");
    assert!(done.get("elapsed_secs").is_none(), "{done}");
}

/// bug-a0f01e: a finished plan generation's status, with its result and its
/// last progress, outlives its handle's collection and a restart.
#[tokio::test]
async fn plan_generation_status_outlives_its_handle() {
    let gate = Arc::new(Notify::new());
    // The staged generation runs straight through.
    gate.notify_one();
    let (dir, state) = test_state_with_runtime(Arc::new(StagedRuntime { gate }));
    let (op_id, slug) = start_plan_generation(
        &state,
        "Build a widget library".into(),
        &crate::runtime::RunOrigin::Http,
        None,
        GenerationCap::resolve(&state, None),
        None,
    )
    .await;
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while state.runs.read().await.operation(&op_id).is_some() {
            state.gc_completed_handles().await;
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("handle GC drops the finished generation");

    let reported = |state: Arc<AppState>| {
        let uri = format!("/api/operations/{op_id}");
        async move {
            let app = build_router(
                state,
                &[],
                ServeAuthConfig {
                    enabled: false,
                    ..ServeAuthConfig::default()
                },
            );
            let response = app
                .oneshot(
                    Request::builder()
                        .uri(uri)
                        .body(Body::empty())
                        .expect("request"),
                )
                .await
                .expect("response");
            let bytes = to_bytes(response.into_body(), usize::MAX)
                .await
                .expect("body");
            serde_json::from_slice::<Value>(&bytes).expect("status json")
        }
    };
    let collected = reported(Arc::clone(&state)).await;
    drop(state);
    let deploy_backend =
        Arc::from(create_backend("manual", None, None, None).expect("manual backend"));
    let restarted = Arc::new(
        AppState::new(
            dir.path().to_path_buf(),
            Arc::new(NoOpRuntime),
            roko_core::config::schema::RokoConfig::default(),
            deploy_backend,
        )
        .expect("AppState::new"),
    );
    let restarted = reported(restarted).await;
    for status in [collected, restarted] {
        assert_eq!(status["status"], "completed", "{status}");
        assert_eq!(status["result"]["slug"], slug.as_str(), "{status}");
        assert_eq!(status["result"]["cost_usd"], 0.0125, "{status}");
        assert_eq!(status["progress"]["stage"], "recording", "{status}");
        assert!(status.get("elapsed_secs").is_none(), "{status}");
    }
}

/// Sets its flag when it is dropped before it is disarmed: a planner call
/// whose future a cancel dropped, as a CLI planner's child is killed when its
/// future is. A call that ends disarms it.
struct DropFlag(Option<Arc<std::sync::atomic::AtomicBool>>);

impl DropFlag {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for DropFlag {
    fn drop(&mut self) {
        if let Some(flag) = &self.0 {
            flag.store(true, Ordering::SeqCst);
        }
    }
}

/// A runtime whose plan write reports its first planner call settled, at
/// stage `planning`, or (`saving`) reports that it saves its plan, then waits
/// at `gate`. A saving write writes its plan once `gate` opens; `dropped`
/// says whether a cancel dropped the write (bug-36ce72).
struct HeldWriteRuntime {
    saving: bool,
    gate: Arc<Notify>,
    dropped: Arc<std::sync::atomic::AtomicBool>,
}

impl HeldWriteRuntime {
    fn new(saving: bool) -> Self {
        Self {
            saving,
            gate: Arc::new(Notify::new()),
            dropped: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }
}

#[async_trait::async_trait]
impl CliRuntime for HeldWriteRuntime {
    async fn run_once(
        &self,
        _workdir: &std::path::Path,
        _prompt: &str,
    ) -> anyhow::Result<RunResult> {
        anyhow::bail!("a held plan write runs nothing")
    }

    async fn generate_plan_reporting(
        &self,
        workdir: &std::path::Path,
        slug: &str,
        _prompt: &str,
        _for_chat_host: bool,
        _options: crate::runtime::PlanGenerationOptions,
        progress: crate::runtime::ProgressReporter,
    ) -> anyhow::Result<crate::runtime::PlanGenerationResult> {
        let mut call = DropFlag(Some(Arc::clone(&self.dropped)));
        progress(json!({
            "stage": if self.saving { "recording" } else { "planning" },
            "attempt": 1,
            "attempts": 1,
            "model": "planner",
            "calls": 1,
            "cost_usd": 0.0375,
            "max_usd": 2.0,
        }));
        self.gate.notified().await;
        call.disarm();
        let plan_dir = workdir.join("plans").join(slug);
        std::fs::create_dir_all(&plan_dir)?;
        std::fs::write(plan_dir.join("tasks.toml"), "[meta]\n")?;
        Ok(crate::runtime::PlanGenerationResult {
            plan_targets: vec![plan_dir],
            plans_root: workdir.join("plans"),
            artifacts: Vec::new(),
            cost_usd: 0.0375,
            source_checks: None,
            repairs: Vec::new(),
        })
    }

    async fn load_plan_summary(
        &self,
        workdir: &std::path::Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<crate::plan_types::PlanSummaryDto>> {
        if !workdir.join("plans").join(plan_id).exists() {
            return Ok(None);
        }
        Ok(Some(serde_json::from_value(json!({
            "id": plan_id,
            "title": "Widgets",
            "task_count": 1,
            "tasks_done": 0,
            "tasks_failed": 0,
            "completed": false,
            "status": "ready",
            "old_format": false,
        }))?))
    }

    async fn list_plans(
        &self,
        _workdir: &std::path::Path,
    ) -> anyhow::Result<Vec<crate::plan_types::PlanSummaryDto>> {
        Ok(Vec::new())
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

    fn dashboard_scaffold(&self, _workdir: &std::path::Path) -> DashboardInfo {
        DashboardInfo {
            rendered: String::new(),
        }
    }
}

/// `method` on `uri` through the router, with auth off: the status and JSON
/// body.
async fn route_json(
    state: &Arc<AppState>,
    method: &str,
    uri: &str,
) -> (axum::http::StatusCode, Value) {
    let app = build_router(
        Arc::clone(state),
        &[],
        ServeAuthConfig {
            enabled: false,
            ..ServeAuthConfig::default()
        },
    );
    let response = app
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// Start a plan write on `state` and wait until it reports its first
/// progress: its operation id and its plan's id.
async fn held_write(state: &Arc<AppState>) -> (String, String) {
    let (op_id, slug) = start_plan_generation(
        state,
        "Build a widget library".into(),
        &crate::runtime::RunOrigin::Http,
        None,
        GenerationCap::resolve(state, None),
        None,
    )
    .await;
    let uri = format!("/api/operations/{op_id}");
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while route_json(state, "GET", &uri)
            .await
            .1
            .get("progress")
            .is_none()
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the write reports its progress");
    (op_id, slug)
}

/// bug-36ce72: `POST /api/plans/{id}/cancel`, the route a run's cancel
/// takes, stops a plan write named by its operation id or by its plan's id.
/// It answers 200 with `cancelled` and what the write's settled calls cost,
/// the planner call is dropped, no plan directory is left, the operation's
/// status says `cancelled`, and `plan_generate.cancelled` is on the event
/// stream. A second cancel answers the same, as already ended.
#[tokio::test]
async fn the_cancel_route_stops_a_plan_write() {
    for by_plan_id in [false, true] {
        let runtime = Arc::new(HeldWriteRuntime::new(false));
        let (dir, state) = test_state_with_runtime(Arc::clone(&runtime) as Arc<dyn CliRuntime>);
        let (op_id, slug) = held_write(&state).await;
        let name = if by_plan_id { &slug } else { &op_id };

        let (status, body) = route_json(&state, "POST", &format!("/api/plans/{name}/cancel")).await;
        assert_eq!(status, axum::http::StatusCode::OK, "{body}");
        assert_eq!(body["cancelled"], true, "{body}");
        assert_eq!(body["state"], "cancelled", "{body}");
        assert_eq!(body["run_id"], op_id.as_str(), "{body}");
        assert_eq!(body["plan_id"], slug.as_str(), "{body}");
        assert_eq!(body["cost_usd"], 0.0375, "{body}");
        assert!(
            runtime.dropped.load(Ordering::SeqCst),
            "the planner call is stopped"
        );
        assert!(!dir.path().join("plans").join(&slug).exists());

        let (_, operation) = route_json(&state, "GET", &format!("/api/operations/{op_id}")).await;
        assert_eq!(operation["status"], "cancelled", "{operation}");
        assert_eq!(operation["progress"]["cost_usd"], 0.0375, "{operation}");
        let cancelled_events = state
            .state_hub
            .replay_from(0)
            .into_iter()
            .filter(|envelope| {
                matches!(
                    &envelope.payload,
                    roko_core::DashboardEvent::EventLogEntry { event_type, plan_id, .. }
                        if event_type == "plan_generate.cancelled" && *plan_id == slug
                )
            })
            .count();
        assert_eq!(cancelled_events, 1);

        let (status, again) =
            route_json(&state, "POST", &format!("/api/plans/{op_id}/cancel")).await;
        assert_eq!(status, axum::http::StatusCode::OK, "{again}");
        assert_eq!(again["state"], "cancelled", "{again}");
        assert_eq!(again["already_ended"], true, "{again}");
    }
}

/// bug-36ce72: a cancel that comes while a plan write saves its plan lets
/// the write end as it would have. The plan is written whole, the operation
/// completes, and the cancel waits for it, then answers 409: the write had
/// already written its plan.
#[tokio::test]
async fn a_cancel_never_stops_a_plan_write_being_saved() {
    let runtime = Arc::new(HeldWriteRuntime::new(true));
    let (dir, state) = test_state_with_runtime(Arc::clone(&runtime) as Arc<dyn CliRuntime>);
    let (op_id, slug) = held_write(&state).await;

    let cancel = tokio::spawn({
        let state = Arc::clone(&state);
        let uri = format!("/api/plans/{op_id}/cancel");
        async move { route_json(&state, "POST", &uri).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(!cancel.is_finished(), "the cancel waits for the save");
    runtime.gate.notify_one();
    let (status, body) = cancel.await.expect("the cancel answers");
    assert_eq!(status, axum::http::StatusCode::CONFLICT, "{body}");
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|message| message.contains("had already written it")),
        "{body}"
    );
    assert!(!runtime.dropped.load(Ordering::SeqCst));
    assert!(
        dir.path()
            .join("plans")
            .join(&slug)
            .join("tasks.toml")
            .is_file()
    );
    let (_, operation) = route_json(&state, "GET", &format!("/api/operations/{op_id}")).await;
    assert_eq!(operation["status"], "completed", "{operation}");
}

/// gap-6774b5: `GET /api/plans?writing=true` lists a plan being written, until
/// the write ends: a row with the plan summary's fields, `status: "writing"`
/// and no tasks, its request's first line as its title, and what the write is
/// doing and has spent. Without `writing`, the list is the plans on disk alone.
#[tokio::test]
async fn the_plan_list_shows_a_plan_being_written() {
    let runtime = Arc::new(HeldWriteRuntime::new(false));
    let (_dir, state) = test_state_with_runtime(Arc::clone(&runtime) as Arc<dyn CliRuntime>);
    let (op_id, slug) = held_write(&state).await;

    let (status, listed) = route_json(&state, "GET", "/api/plans").await;
    assert_eq!(status, axum::http::StatusCode::OK, "{listed}");
    assert_eq!(listed, json!([]));

    let (status, listed) = route_json(&state, "GET", "/api/plans?writing=true").await;
    assert_eq!(status, axum::http::StatusCode::OK, "{listed}");
    let rows = listed.as_array().expect("a plan list");
    assert_eq!(rows.len(), 1, "{listed}");
    let row = &rows[0];
    assert_eq!(row["id"], slug.as_str(), "{row}");
    assert_eq!(row["title"], "Build a widget library", "{row}");
    assert_eq!(row["status"], "writing", "{row}");
    assert_eq!(row["task_count"], 0, "{row}");
    assert_eq!(row["tasks_done"], 0, "{row}");
    assert_eq!(row["completed"], false, "{row}");
    let writing = &row["writing"];
    assert_eq!(writing["run_id"], op_id.as_str(), "{row}");
    assert_eq!(writing["stage"], "planning", "{row}");
    assert_eq!(writing["calls"], 1, "{row}");
    assert_eq!(writing["cost_usd"], 0.0375, "{row}");
    assert_eq!(writing["max_usd"], 2.0, "{row}");
    assert!(writing["elapsed_secs"].is_u64(), "{row}");

    let (status, _) = route_json(&state, "POST", &format!("/api/plans/{op_id}/cancel")).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let (_, listed) = route_json(&state, "GET", "/api/plans?writing=true").await;
    assert_eq!(listed, json!([]));
}

/// A runtime whose plan has one check of its own and opts out of the
/// workspace's rungs (bug-35c1f3).
struct PlanChecksRuntime;

#[async_trait::async_trait]
impl CliRuntime for PlanChecksRuntime {
    async fn run_once(
        &self,
        _workdir: &std::path::Path,
        _prompt: &str,
    ) -> anyhow::Result<RunResult> {
        anyhow::bail!("a plan with checks of its own runs nothing here")
    }

    async fn load_plan_tasks(
        &self,
        _workdir: &std::path::Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<crate::plan_types::PlanTasksDto>> {
        Ok(Some(crate::plan_types::PlanTasksDto {
            plan_id: plan_id.to_string(),
            task_count: 0,
            tasks: Vec::new(),
            title: None,
            max_parallel: 1,
            plan_checks: vec![crate::plan_types::PlanTaskVerifyDto {
                phase: "plan".to_string(),
                command: "tools/check.sh".to_string(),
                fail_msg: None,
                timeout_ms: None,
            }],
            workspace_rungs: false,
            workspace_rung_names: Vec::new(),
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

    fn dashboard_scaffold(&self, _workdir: &std::path::Path) -> DashboardInfo {
        DashboardInfo {
            rendered: String::new(),
        }
    }
}

/// bug-35c1f3: `GET /api/plans/{id}/tasks` says what else roko checks, as
/// the plan's tasks record does (gap-c1726f): the plan's own checks
/// (`plan_checks`), and whether its tasks run the workspace's rungs.
#[tokio::test]
async fn plan_tasks_route_names_the_plans_own_checks() {
    let (_dir, state) = test_state_with_runtime(Arc::new(PlanChecksRuntime));
    let (status, body) = route_json(&state, "GET", "/api/plans/demo/tasks").await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    assert_eq!(
        body["plan_checks"],
        json!([{ "phase": "plan", "command": "tools/check.sh" }]),
        "{body}"
    );
    assert_eq!(body["workspace_rungs"], false, "{body}");
}

/// SERVE-04: what `GET /api/plans/{id}/tasks` puts on the wire is the runtime's `PlanTasksDto`, key
/// for key: every task as the DTO serializes it, and `title` present as null when the plan has
/// none, as the portal, the CLI and the plugin read it.
#[tokio::test]
async fn plan_tasks_route_sends_the_dto_as_it_serializes() {
    let runtime = recording_runtime_for_plan("demo");
    let dto = runtime
        .load_plan_tasks(std::path::Path::new("."), "demo")
        .await
        .expect("load")
        .expect("the plan");
    let (_dir, state) = test_state_with_runtime(runtime);
    let (status, body) = route_json(&state, "GET", "/api/plans/demo/tasks").await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");

    assert_eq!(body["tasks"], json!(dto.tasks), "{body}");
    assert_eq!(body["plan_id"], "demo", "{body}");
    assert_eq!(body["task_count"], 1, "{body}");
    assert_eq!(body["max_parallel"], 1, "{body}");
    assert!(body["title"].is_null(), "{body}");
    let mut keys: Vec<&str> = body
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "max_parallel",
            "plan_checks",
            "plan_id",
            "task_count",
            "tasks",
            "title",
            "workspace_rung_names",
            "workspace_rungs"
        ],
        "{body}"
    );
}

/// PORT-08: `GET /api/plans/{id}/tasks` names the workspace rungs each task runs after its own
/// steps, the required `[[gates.rungs]]` that run a command, so a surface counts CHECKS from the
/// tasks route alone (design system §4.8) instead of reading the whole config, which needs the
/// config-edit permission. A plan that opts out of the rungs lists none.
#[tokio::test]
async fn plan_tasks_route_names_the_workspace_rungs() {
    let config = roko_core::config::schema::RokoConfig::from_toml(
        r#"
[[gates.rungs]]
name = "compile"
command = "cargo check --workspace"

[[gates.rungs]]
name = "bench"
command = "cargo bench"
required = false
"#,
    )
    .expect("config parses");

    let (_dir, state) = test_state_with_runtime(recording_runtime_for_plan("demo"));
    state.store_roko_config(config.clone());
    let (status, body) = route_json(&state, "GET", "/api/plans/demo/tasks").await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    assert_eq!(body["workspace_rung_names"], json!(["compile"]), "{body}");

    let (_dir, state) = test_state_with_runtime(Arc::new(PlanChecksRuntime));
    state.store_roko_config(config);
    let (status, body) = route_json(&state, "GET", "/api/plans/demo/tasks").await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    assert_eq!(body["workspace_rung_names"], json!([]), "{body}");
}

// ── The portal's golden plan replies (gap-03c060) ────────────────────

/// The portal's golden plan (`apps/portal/src/test/wire/`): `greeting`, two tasks and a two-step
/// plan check, whose one run passed both tasks. roko-core's `tests/portal_wire.rs` writes that
/// run's events and snapshot; this runtime gives the routes the plan's tasks, summary and
/// checkpoint, so [`the_portal_s_golden_plan_replies_match_what_serve_sends`] can write the plan
/// replies from what the routes send.
struct GoldenPlanRuntime;

impl GoldenPlanRuntime {
    /// The run the plan's checkpoint records.
    const RUN_ID: &'static str = "31e52490-4366-4ca8-9aa5-7e1e81b45fc1";
}

#[async_trait::async_trait]
impl CliRuntime for GoldenPlanRuntime {
    async fn run_once(
        &self,
        _workdir: &std::path::Path,
        _prompt: &str,
    ) -> anyhow::Result<RunResult> {
        anyhow::bail!("the golden plan only answers reads")
    }

    async fn load_plan_summary(
        &self,
        _workdir: &std::path::Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<crate::plan_types::PlanSummaryDto>> {
        Ok(Some(crate::plan_types::PlanSummaryDto {
            id: plan_id.to_string(),
            title: "Say hello from the command line".to_string(),
            task_count: 2,
            tasks_done: 2,
            tasks_failed: 0,
            completed: true,
            status: "completed".to_string(),
            superseded_by: None,
            fixture: false,
            old_format: false,
            last_error: None,
            group: None,
            estimated_minutes: Some(12),
        }))
    }

    async fn load_plan_tasks(
        &self,
        _workdir: &std::path::Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<crate::plan_types::PlanTasksDto>> {
        use crate::plan_types::{PlanTaskDto, PlanTaskVerifyDto};

        let step = |phase: &str, command: &str| PlanTaskVerifyDto {
            phase: phase.to_string(),
            command: command.to_string(),
            fail_msg: None,
            timeout_ms: None,
        };
        let tasks = vec![
            PlanTaskDto {
                id: "T1".to_string(),
                title: "Write the greeting module".to_string(),
                description: Some(
                    "Write src/greeting.rs with a greet() that says hello.".to_string(),
                ),
                role: Some("implementer".to_string()),
                tier: "focused".to_string(),
                status: "pending".to_string(),
                depends_on: Vec::new(),
                files: vec!["src/greeting.rs".to_string()],
                completed: false,
                verify_phases: vec!["test".to_string()],
                model_hint: None,
                estimated_minutes: Some(5),
                verify: vec![PlanTaskVerifyDto {
                    fail_msg: Some("the greeting tests fail".to_string()),
                    timeout_ms: Some(600_000),
                    ..step("test", "cargo test -p greeting")
                }],
            },
            PlanTaskDto {
                id: "T2".to_string(),
                title: "Add the command-line entry point".to_string(),
                description: None,
                role: None,
                tier: "focused".to_string(),
                status: "pending".to_string(),
                depends_on: vec!["T1".to_string()],
                files: vec!["src/main.rs".to_string()],
                completed: false,
                verify_phases: vec!["build".to_string()],
                model_hint: None,
                estimated_minutes: None,
                verify: vec![step("build", "cargo build")],
            },
        ];
        Ok(Some(crate::plan_types::PlanTasksDto {
            plan_id: plan_id.to_string(),
            task_count: tasks.len(),
            tasks,
            title: Some("Say hello from the command line".to_string()),
            max_parallel: 2,
            plan_checks: vec![
                step("plan", "cargo build --workspace"),
                step("plan", "cargo test --workspace"),
            ],
            workspace_rungs: false,
            workspace_rung_names: Vec::new(),
        }))
    }

    async fn checkpoint_run(
        &self,
        _workdir: &std::path::Path,
        _plan_dir: &std::path::Path,
    ) -> anyhow::Result<Option<crate::runtime::CheckpointRun>> {
        Ok(Some(crate::runtime::CheckpointRun {
            run_id: Self::RUN_ID.to_string(),
            status: "succeeded".to_string(),
            passed_tasks: vec!["T1".to_string(), "T2".to_string()],
            tasks_left: Vec::new(),
            resumable: false,
            delivery_pending: false,
            continues: false,
            reason: None,
            spent_usd: Some(0.875),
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

    fn dashboard_scaffold(&self, _workdir: &std::path::Path) -> DashboardInfo {
        DashboardInfo {
            rendered: String::new(),
        }
    }
}

/// Rewrites the portal's golden files instead of comparing with them, as roko-core's
/// `tests/portal_wire.rs` does.
const UPDATE_PORTAL_WIRE: &str = "ROKO_UPDATE_PORTAL_WIRE";

/// `value` with every object's keys sorted, so a golden file reads the same whichever map order
/// a build of serde_json keeps.
fn sorted_keys(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key, sorted_keys(value)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted_keys).collect()),
        other => other,
    }
}

/// Compare `reply` with the portal's golden file `name`, or rewrite the file when
/// [`UPDATE_PORTAL_WIRE`] is set.
fn check_portal_golden(name: &str, reply: Value) {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/portal/src/test/wire");
    let path = dir.join(name);
    if std::env::var_os(UPDATE_PORTAL_WIRE).is_some() {
        let mut document =
            serde_json::to_string_pretty(&sorted_keys(reply)).expect("format the reply");
        document.push('\n');
        std::fs::write(&path, document).expect("write the golden file");
        return;
    }
    let golden: Value = serde_json::from_str(
        &std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display())),
    )
    .expect("the golden file is JSON");
    // Compared as JSON, not text: a map's key order is not part of the wire.
    assert!(
        golden == reply,
        "{} no longer matches what roko serve sends:\n{}\nIf the change is deliberate, rewrite \
         it with {UPDATE_PORTAL_WIRE}=1 cargo test -p roko-serve --lib \
         the_portal_s_golden_plan_replies_match_what_serve_sends, then run the portal's tests \
         (npx vitest run src/test/wire.test.ts in apps/portal); the portal may need the change \
         too.",
        path.display(),
        serde_json::to_string_pretty(&reply).unwrap_or_default()
    );
}

/// gap-03c060: the portal's golden plan replies are what `GET /api/plans/{id}/tasks` and
/// `GET /api/plans/{id}` send for its golden run, written by this test
/// (`ROKO_UPDATE_PORTAL_WIRE=1`) and compared with on every run, so a serve change to either
/// reply fails here, naming the portal's file, instead of passing both CI jobs. The run's
/// cap and the time serve accepted it come from its run handle, pinned here: the run started
/// 500 ms before its first event (roko-core's `tests/portal_wire.rs`, `T0`).
#[tokio::test]
async fn the_portal_s_golden_plan_replies_match_what_serve_sends() {
    let (_dir, state) = test_state_with_runtime(Arc::new(GoldenPlanRuntime));
    let started_at =
        chrono::DateTime::<chrono::Utc>::from_timestamp_millis(1_779_999_999_500).expect("a time");
    state.runs.write().await.insert(
        "greeting".to_string(),
        Run::Plan(PlanHandle {
            id: GoldenPlanRuntime::RUN_ID.to_string(),
            plan_dir: state.workdir.join("plans/greeting"),
            members: vec!["greeting".to_string()],
            status: crate::state::RunStatus::ended(crate::state::RunState::Succeeded, None),
            handle: tokio::spawn(async {}),
            cancel: CancelToken::new(),
            max_usd: Some(3.0),
            started_at,
        }),
    );

    let (status, tasks) = route_json(&state, "GET", "/api/plans/greeting/tasks").await;
    assert_eq!(status, axum::http::StatusCode::OK, "{tasks}");
    check_portal_golden("plan-tasks.json", tasks);

    let (status, detail) = route_json(&state, "GET", "/api/plans/greeting").await;
    assert_eq!(status, axum::http::StatusCode::OK, "{detail}");
    check_portal_golden("plan-detail.json", detail);
}

/// gap-2cd0ec: a resumed run's plan detail says how long the run's earlier
/// parts ran (`last_run.carried_ms`), as its manifest records them, beside
/// when serve accepted the part `started_at` names, so a host adds the two
/// up to the run's TIME (the design system's §4.8). Phase 6's shape: the
/// run's own first part, then two resumes serve ran under their own ids.
#[tokio::test]
async fn a_resumed_runs_last_run_says_what_its_earlier_parts_ran() {
    use roko_learn::telemetry::RunProvenanceManifest;
    use roko_learn::telemetry::records::RunInvocation;

    let (_dir, state) = test_state_with_runtime(Arc::new(GoldenPlanRuntime));
    let run_id = GoldenPlanRuntime::RUN_ID;
    let mut manifest = RunProvenanceManifest::new(run_id, "plan_run");
    for (index_run_id, ran) in [
        (run_id, Some(711_416)),
        ("serve-2", Some(120_000)),
        ("serve-3", None),
    ] {
        let inv = manifest.begin_invocation(RunInvocation {
            started_at: "2026-11-12T10:00:00.000Z".to_string(),
            index_run_id: Some(index_run_id.to_string()),
            ..RunInvocation::default()
        });
        if let Some(ms) = ran {
            manifest.end_invocation(inv, "2026-11-12T11:00:00.000Z", "failed", ms);
        }
    }
    manifest
        .store(&state.layout.run_dir(run_id))
        .expect("store the manifest");
    let carried = || async {
        let (status, detail) = route_json(&state, "GET", "/api/plans/greeting").await;
        assert_eq!(status, axum::http::StatusCode::OK, "{detail}");
        detail["last_run"]["carried_ms"].clone()
    };
    let hold = |id: &str, live: bool| PlanHandle {
        id: id.to_string(),
        plan_dir: state.workdir.join("plans/greeting"),
        members: vec!["greeting".to_string()],
        status: if live {
            crate::state::RunStatus::running()
        } else {
            crate::state::RunStatus::ended(crate::state::RunState::Failed, None)
        },
        handle: tokio::spawn(async move {
            if live {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            }
        }),
        cancel: CancelToken::new(),
        max_usd: None,
        started_at: chrono::Utc::now(),
    };

    // Serve holds no run of the plan: the parts before the run's latest.
    assert_eq!(carried().await, 831_416);
    // Serve's live run is the third part.
    let mut runs = state.runs.write().await;
    runs.insert("greeting".to_string(), Run::Plan(hold("serve-3", true)));
    drop(runs);
    assert_eq!(carried().await, 831_416);
    // Serve holds the second part, which has ended: the first part's.
    let mut runs = state.runs.write().await;
    runs.insert("greeting".to_string(), Run::Plan(hold("serve-2", false)));
    drop(runs);
    assert_eq!(carried().await, 711_416);
    // A run of the plan the manifest has no part of yet carries nothing it
    // could add to its own start.
    let mut runs = state.runs.write().await;
    runs.insert("greeting".to_string(), Run::Plan(hold("serve-4", true)));
    drop(runs);
    assert_eq!(carried().await, Value::Null);
}

/// PORTAL-14: `GET /api/plans/{id}` names what a run of the plan may spend
/// when its request sets no cap, the workspace's `[budget] max_plan_usd`, as
/// `plan_cap_usd`, so a host measures SPENT against it from the reply that
/// names the run's own cap; null when the workspace sets none.
#[tokio::test]
async fn plan_detail_names_the_workspaces_plan_cap() {
    let (_dir, state) = test_state_with_runtime(Arc::new(GoldenPlanRuntime));
    let (status, detail) = route_json(&state, "GET", "/api/plans/greeting").await;
    assert_eq!(status, axum::http::StatusCode::OK, "{detail}");
    assert_eq!(
        detail.get("plan_cap_usd"),
        Some(&Value::Null),
        "no plan cap set: {detail}"
    );

    let mut config = (*state.load_roko_config()).clone();
    config.budget.max_plan_usd = 3.0;
    state.roko_config.store(Arc::new(config));
    let (status, detail) = route_json(&state, "GET", "/api/plans/greeting").await;
    assert_eq!(status, axum::http::StatusCode::OK, "{detail}");
    assert_eq!(detail["plan_cap_usd"], 3.0, "{detail}");
}

// ── Shutdown (ASYNC-01) ──────────────────────────────────────────────

/// How long an [`UntilStopped`] run goes on when nothing stops it, so a
/// server that never stops it fails its test instead of hanging it.
const UNSTOPPED_RUN_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

/// A plan runtime whose runs work on a blocking thread, as the Graph
/// runtime's do (`spawn_blocking`), until their cancel token fires, but for
/// at least `deaf_for`, as work that does not look at its token does; then
/// take `settle` to stop and return unsuccessful, as a stopped Graph run
/// does. It keeps each run's token.
struct UntilStopped {
    tokens: Arc<Mutex<Vec<CancelToken>>>,
    settle: std::time::Duration,
    deaf_for: std::time::Duration,
}

impl UntilStopped {
    fn new(settle: std::time::Duration, deaf_for: std::time::Duration) -> Arc<Self> {
        Arc::new(Self {
            tokens: Arc::default(),
            settle,
            deaf_for,
        })
    }

    /// The tokens of the runs started so far.
    fn tokens(&self) -> Vec<CancelToken> {
        self.tokens.lock().expect("lock tokens").clone()
    }
}

#[async_trait::async_trait]
impl CliRuntime for UntilStopped {
    async fn run_once(
        &self,
        _workdir: &std::path::Path,
        _prompt: &str,
    ) -> anyhow::Result<RunResult> {
        anyhow::bail!("UntilStopped only runs plans")
    }

    async fn load_plan_summary(
        &self,
        _workdir: &std::path::Path,
        plan_id: &str,
    ) -> anyhow::Result<Option<crate::plan_types::PlanSummaryDto>> {
        Ok(Some(crate::plan_types::PlanSummaryDto {
            id: plan_id.to_string(),
            title: "A plan that runs until it is stopped".to_string(),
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

    async fn run_plan_with_options(
        &self,
        _workdir: &std::path::Path,
        _plan_target: &std::path::Path,
        options: PlanRunOptions,
    ) -> anyhow::Result<PlanExecutionResult> {
        let cancel = options.cancel.expect("a plan run serve starts has a token");
        self.tokens
            .lock()
            .expect("lock tokens")
            .push(cancel.clone());
        let (settle, deaf_for) = (self.settle, self.deaf_for);
        tokio::task::spawn_blocking(move || {
            let started = std::time::Instant::now();
            while (started.elapsed() < deaf_for || !cancel.is_cancelled())
                && started.elapsed() < UNSTOPPED_RUN_LIMIT
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            std::thread::sleep(settle);
        })
        .await?;
        Ok(PlanExecutionResult {
            success: false,
            output_text: None,
            gate_results: Vec::new(),
        })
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

    fn dashboard_scaffold(&self, _workdir: &std::path::Path) -> DashboardInfo {
        DashboardInfo {
            rendered: String::new(),
        }
    }
}

/// ASYNC-01: stopping serve stops its live plan run. The run's cancel token
/// is a child of the server's, so the shutdown reaches it, and the shutdown
/// returns only once the run has settled. The run ends `interrupted`: nobody
/// cancelled it, serve stopped while it ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_interrupts_a_live_plan_run_and_waits_for_it() {
    let runtime = UntilStopped::new(
        std::time::Duration::from_millis(300),
        std::time::Duration::ZERO,
    );
    let (_dir, state) = test_state_with_runtime(runtime.clone());
    let started = start_plan_run(&state, "held".into(), false)
        .await
        .expect("start the run");
    wait_until(|| !runtime.tokens().is_empty()).await;

    let report = tokio::time::timeout(std::time::Duration::from_secs(30), state.shutdown())
        .await
        .expect("the shutdown returns");

    assert!(
        runtime.tokens()[0].is_cancelled(),
        "the shutdown cancelled the run"
    );
    assert_eq!(report.stopped, [started.run_id.clone()], "{report:?}");
    assert!(report.unsettled.is_empty(), "{report:?}");
    let Json(status) = plan_status(State(Arc::clone(&state)), Path(started.run_id.clone()))
        .await
        .expect("the run's status");
    assert_eq!(status["status"], "interrupted", "{status}");
    assert_eq!(status["finished"], true, "{status}");
}

/// ASYNC-01: the shutdown waits for a run only as long as its grace: one
/// whose work does not stop when its token fires is reported unsettled, so
/// the process can end it. No run starts once the shutdown has begun.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_reports_a_run_that_ignores_its_cancel_and_starts_no_more() {
    let runtime = UntilStopped::new(std::time::Duration::ZERO, std::time::Duration::from_secs(3));
    let (_dir, state) = test_state_with_runtime(runtime.clone());
    let started = start_plan_run(&state, "stubborn".into(), false)
        .await
        .expect("start the run");
    wait_until(|| !runtime.tokens().is_empty()).await;

    let begun = std::time::Instant::now();
    let report = state
        .shutdown_within(std::time::Duration::from_millis(300))
        .await;
    assert!(begun.elapsed() >= std::time::Duration::from_millis(300));
    assert!(
        begun.elapsed() < std::time::Duration::from_secs(3),
        "it waited for the run past its grace"
    );
    assert_eq!(report.unsettled, [started.run_id.clone()], "{report:?}");
    assert!(report.stopped.is_empty(), "{report:?}");
    assert!(
        runtime.tokens()[0].is_cancelled(),
        "the run was told to stop"
    );

    let Err(refused) = start_plan_run(&state, "next".into(), false).await else {
        panic!("no run starts while serve shuts down");
    };
    assert_eq!(refused.status, axum::http::StatusCode::CONFLICT);
    assert!(
        refused.message.contains("shutting down"),
        "{}",
        refused.message
    );
    assert_eq!(runtime.tokens().len(), 1, "the refused run never ran");
}

/// The messages of the `error` events `state`'s bus carries.
fn bus_errors(state: &AppState) -> Vec<String> {
    state
        .event_bus
        .replay_from(0)
        .into_iter()
        .filter_map(|envelope| match envelope.payload {
            ServerEvent::Error { message } => Some(message),
            _ => None,
        })
        .collect()
}

/// bug-7256b9: a plan run that ends unsuccessful because it was cancelled
/// publishes no "completed with task-level failures" error: the person chose
/// to stop it, and nothing failed. The run here settles as soon as its token
/// fires, so its task ends on its own, not by the cancel route's abort.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_run_publishes_no_task_failure_error() {
    let runtime = UntilStopped::new(std::time::Duration::ZERO, std::time::Duration::ZERO);
    let (_dir, state) = test_state_with_runtime(runtime.clone());
    let started = start_plan_run(&state, "stopped".into(), false)
        .await
        .expect("start the run");
    wait_until(|| !runtime.tokens().is_empty()).await;

    runtime.tokens()[0].cancel();
    let status = ended_plan_status(&state, "stopped").await;

    assert_eq!(status["run_id"], started.run_id.as_str(), "{status}");
    assert_eq!(status["status"], "cancelled", "{status}");
    let errors = bus_errors(&state);
    assert!(
        errors.iter().all(|message| !message.contains("failures")),
        "{errors:?}"
    );
}

/// gap-67db90: a run waiting in the queue when serve stops never starts, and
/// says so. The shutdown takes it off the queue and ends it in its own index,
/// `interrupted`, with why, so a later serve over the workspace answers its id
/// instead of 404.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_queued_at_shutdown_ends_interrupted_with_its_reason() {
    let runtime = UntilStopped::new(std::time::Duration::ZERO, std::time::Duration::ZERO);
    let (dir, state) = test_state_with_runtime(runtime.clone());
    start_plan_run(&state, "live".into(), false)
        .await
        .expect("start the run");
    wait_until(|| !runtime.tokens().is_empty()).await;
    let waiting = start_plan_run(&state, "waiting".into(), false)
        .await
        .expect("queue a run behind it");
    assert_eq!(waiting.queued, Some(1));

    let report = state.shutdown().await;
    assert!(report.unsettled.is_empty(), "{report:?}");
    assert_eq!(runtime.tokens().len(), 1, "the queued run never started");

    let later = Arc::new(
        AppState::new(
            dir.path().to_path_buf(),
            runtime.clone(),
            roko_core::config::schema::RokoConfig::default(),
            Arc::from(create_backend("manual", None, None, None).expect("manual backend")),
        )
        .expect("a later serve's state"),
    );
    let summary = crate::routes::runs::summarize_run(&later, &waiting.run_id)
        .await
        .expect("a later serve knows the queued run");
    assert_eq!(summary["state"], "interrupted", "{summary}");
    assert_eq!(summary["active"], false, "{summary}");
    assert_eq!(
        summary["interrupted"]["reason"],
        crate::interrupted_runs::SERVE_STOPPED_BEFORE_START_REASON,
        "{summary}"
    );
}

/// bug-7256b9: nor does a plan run serve's shutdown stopped (ASYNC-01): it
/// ends `interrupted`, and nothing failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_the_shutdown_stops_publishes_no_task_failure_error() {
    let runtime = UntilStopped::new(std::time::Duration::ZERO, std::time::Duration::ZERO);
    let (_dir, state) = test_state_with_runtime(runtime.clone());
    start_plan_run(&state, "stopped".into(), false)
        .await
        .expect("start the run");
    wait_until(|| !runtime.tokens().is_empty()).await;

    let report = state.shutdown().await;

    assert!(report.unsettled.is_empty(), "{report:?}");
    let errors = bus_errors(&state);
    assert!(
        errors.iter().all(|message| !message.contains("failures")),
        "{errors:?}"
    );
}
