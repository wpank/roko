//! Background operations listed by `GET /api/operations/{id}` (bug-a0f01e).
//!
//! [`spawn_operation`] starts one. It registers the handle in the run table
//! (`AppState::runs`) before the work can finish, records how the work
//! ended (`succeeded` or `failed`; a panic counts as failed), and only then
//! publishes `OperationCompleted`, so a client reacting to that event never
//! reads a stale `running` status.
//!
//! [`finish_operation`] records how any operation ended, in its handle and in
//! `.roko/state/operations.jsonl`, which keeps the newest
//! [`FINISHED_OPERATIONS_KEPT`] finished operations. The handle is collected
//! a minute after its work ends and lost on a restart; the kept record is not,
//! so the status routes still say how the operation ended
//! ([`finished_operation`]).
//!
//! The run table holds an operation's status as every run's, a [`RunStatus`]
//! (find-98b6e4). The kept record has a shape of its own, [`OperationRow`],
//! which older roko binaries read and write: `{"state": "completed", "result":
//! "<JSON text>"}`, `{"state": "failed", "error": "…"}` or `{"state":
//! "cancelled"}`. The two convert into each other here, at the file's edge
//! only, so a row an older binary wrote reads as it did, and a row this one
//! writes is one an older binary reads. `GET /api/operations/{id}` keeps that
//! shape's words too: a finished operation that succeeded is `completed`,
//! which the portal reads.
//!
//! An operation still going when serve shuts down ends `interrupted`
//! (`AppState::shutdown_within`): operations run on serve's runtime and end
//! with it, and its kept row is the only record a later serve can answer
//! from. The row is a `failed` one with the shutdown as its error and
//! `"interrupted": true`, a field older binaries ignore, so they read it as
//! failed and this one as interrupted.

use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::FutureExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::events::ServerEvent;
use crate::run_table::Run;
use crate::state::{AppState, OperationHandle, RunState, RunStatus};

/// How a background operation ended: an optional JSON result, or an error.
pub(crate) type OperationOutcome = Result<Option<Value>, String>;

/// Run `work` in the background as operation `id`, listed under `kind`.
///
/// The handle goes into the run table as the task starts
/// ([`crate::run_table::RunTable::spawn`]), so `work` cannot finish before it is
/// registered. When `work` returns, the operation becomes `succeeded` with its
/// result or `failed` with its error, and `OperationCompleted` is published
/// with `event_kind`.
pub(crate) async fn spawn_operation<F>(
    state: &Arc<AppState>,
    id: String,
    kind: String,
    event_kind: &'static str,
    work: F,
) where
    F: Future<Output = OperationOutcome> + Send + 'static,
{
    let task_state = Arc::clone(state);
    let task_id = id.clone();
    let task = async move {
        let outcome = AssertUnwindSafe(work)
            .catch_unwind()
            .await
            .unwrap_or_else(|_| Err(format!("{event_kind} operation panicked")));
        let success = outcome.is_ok();
        record_outcome(&task_state, &task_id, outcome).await;
        task_state
            .event_bus
            .publish(ServerEvent::OperationCompleted {
                op_id: task_id,
                kind: event_kind.into(),
                success,
            });
    };
    state.runs.write().await.spawn(id.clone(), task, |handle| {
        Run::Operation(OperationHandle {
            id,
            kind,
            status: RunStatus::running(),
            handle,
            started: std::time::Instant::now(),
            progress: None,
            write: None,
        })
    });
}

/// Set a registered operation's terminal status from its outcome.
async fn record_outcome(state: &AppState, id: &str, outcome: OperationOutcome) {
    let status = match outcome {
        Ok(result) => RunStatus::succeeded(result),
        Err(error) => RunStatus::ended(RunState::Failed, Some(error)),
    };
    finish_operation(state, id, status).await;
}

/// How many finished operations `.roko/state/operations.jsonl` keeps.
pub(crate) const FINISHED_OPERATIONS_KEPT: usize = 500;

/// The size at which the kept log rotates, in MB; the count cap keeps it
/// well below this.
const FINISHED_OPERATIONS_MAX_MB: u64 = 16;

/// A finished operation, read from the kept record of finished operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FinishedOperation {
    pub(crate) id: String,
    pub(crate) kind: String,
    /// How it ended; its `ended_at` is when.
    pub(crate) status: RunStatus,
    /// The last progress its producer reported (gap-11d870).
    pub(crate) progress: Option<Value>,
}

/// A row of `.roko/state/operations.jsonl`: a finished operation in the shape
/// every roko binary that reads the file reads, older ones included (see the
/// module doc).
#[derive(Debug, Serialize, Deserialize)]
struct OperationRow {
    id: String,
    kind: String,
    status: RowStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    progress: Option<Value>,
    finished_at: chrono::DateTime<chrono::Utc>,
}

/// An operation's status in a row of the kept record.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
enum RowStatus {
    /// Still executing. A row is written once its operation has ended, so
    /// only a row written by hand says so.
    Running,
    /// Ended and succeeded, with its JSON result as text.
    Completed { result: Option<String> },
    /// Failed, with why; `interrupted` when serve's shutdown stopped it
    /// (bug-a0f01e), which older binaries leave unread.
    Failed {
        error: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        interrupted: bool,
    },
    /// Stopped before it ended (bug-36ce72).
    Cancelled,
}

impl From<&FinishedOperation> for OperationRow {
    fn from(finished: &FinishedOperation) -> Self {
        let status = &finished.status;
        let row_status = match status.state {
            RunState::Queued | RunState::Running => RowStatus::Running,
            RunState::Succeeded => RowStatus::Completed {
                result: status.result.as_ref().map(Value::to_string),
            },
            RunState::Cancelled => RowStatus::Cancelled,
            // An operation ends succeeded, failed or cancelled, or interrupted
            // by serve's shutdown. Any other end is no success, and a row
            // says so in the words it has.
            RunState::Failed | RunState::Unverified | RunState::Interrupted => RowStatus::Failed {
                error: status
                    .error
                    .clone()
                    .unwrap_or_else(|| format!("the operation ended {}", status.state.as_str())),
                interrupted: status.state == RunState::Interrupted,
            },
        };
        Self {
            id: finished.id.clone(),
            kind: finished.kind.clone(),
            status: row_status,
            progress: finished.progress.clone(),
            finished_at: status.ended_at.unwrap_or_else(chrono::Utc::now),
        }
    }
}

impl From<OperationRow> for FinishedOperation {
    fn from(row: OperationRow) -> Self {
        let (state, result, error) = match row.status {
            RowStatus::Running => (RunState::Running, None, None),
            // A result that is not JSON text reads as none, as it always has.
            RowStatus::Completed { result } => (
                RunState::Succeeded,
                result.and_then(|result| serde_json::from_str(&result).ok()),
                None,
            ),
            RowStatus::Failed { error, interrupted } => {
                let state = if interrupted {
                    RunState::Interrupted
                } else {
                    RunState::Failed
                };
                (state, None, Some(error))
            }
            RowStatus::Cancelled => (RunState::Cancelled, None, None),
        };
        Self {
            id: row.id,
            kind: row.kind,
            status: RunStatus {
                state,
                result,
                error,
                ended_at: Some(row.finished_at),
            },
            progress: row.progress,
        }
    }
}

/// End operation `id` with `status`, a terminal one: in the kept record of
/// finished operations, which outlives the handle's collection and a
/// restart (bug-a0f01e), and then in its handle, so a status read from the
/// handle is already kept. An operation that was never registered keeps
/// nothing.
pub(crate) async fn finish_operation(state: &AppState, id: &str, status: RunStatus) {
    let finished = {
        let table = state.runs.read().await;
        let Some(operation) = table.operation(id) else {
            return;
        };
        FinishedOperation {
            id: id.to_string(),
            kind: operation.kind.clone(),
            status: status.clone(),
            progress: latest_progress(operation),
        }
    };
    let path = finished_operations_path(state);
    let kept = tokio::task::spawn_blocking(move || {
        keep_finished(&path, &finished, FINISHED_OPERATIONS_KEPT)
    })
    .await;
    if let Err(error) = kept
        .map_err(std::io::Error::other)
        .and_then(|result| result)
    {
        tracing::warn!(operation = id, %error, "the finished operation is not kept");
    }
    if let Some(operation) = state.runs.write().await.operation_mut(id) {
        operation.status = status;
    }
}

/// The kept record of finished operation `id`: the latest, should it have
/// ended twice. `None` when none is kept. The record is read on the blocking
/// pool: `run_status` asks for it on every poll of a collected operation.
pub(crate) async fn finished_operation(state: &AppState, id: &str) -> Option<FinishedOperation> {
    let (path, id) = (finished_operations_path(state), id.to_string());
    tokio::task::spawn_blocking(move || {
        let text = std::fs::read_to_string(path).ok()?;
        text.lines()
            .rev()
            .filter_map(|line| serde_json::from_str::<OperationRow>(line).ok())
            .find(|row| row.id == id)
            .map(FinishedOperation::from)
    })
    .await
    .ok()
    .flatten()
}

/// The latest progress `operation`'s producer reported, when it reports any.
pub(crate) fn latest_progress(operation: &OperationHandle) -> Option<Value> {
    let progress = operation.progress.as_ref()?.borrow().clone();
    (!progress.is_null()).then_some(progress)
}

/// An operation's status as `GET /api/operations/{id}` reports it, `state`
/// being the state it reports: `{id, kind, status, result?, error?,
/// elapsed_secs?, progress?}`. `status` is `running`, `completed` (the kept
/// record's and the portal's word for `succeeded`), `failed` or `cancelled`
/// (a stopped plan write, bug-36ce72). An operation serve's shutdown
/// interrupted is `failed`, with the shutdown as its error (bug-a0f01e).
pub(crate) fn status_json(
    id: &str,
    kind: &str,
    state: RunState,
    status: &RunStatus,
    elapsed_secs: Option<u64>,
    progress: Option<Value>,
) -> Value {
    let word = match state {
        RunState::Queued | RunState::Running => "running",
        RunState::Succeeded => "completed",
        RunState::Cancelled => "cancelled",
        RunState::Failed | RunState::Unverified | RunState::Interrupted => "failed",
    };
    let mut response = json!({ "id": id, "kind": kind, "status": word });
    if let Some(result) = status.result.as_ref().filter(|_| word == "completed") {
        response["result"] = result.clone();
    }
    if let Some(error) = status.error.as_ref().filter(|_| word == "failed") {
        response["error"] = json!(error);
    }
    if let Some(elapsed_secs) = elapsed_secs {
        response["elapsed_secs"] = json!(elapsed_secs);
    }
    if let Some(progress) = progress {
        response["progress"] = progress;
    }
    response
}

/// Where finished operations are kept.
fn finished_operations_path(state: &AppState) -> PathBuf {
    state.layout.state_dir().join("operations.jsonl")
}

/// Append `finished` to the kept log at `path`, as a row older binaries read,
/// then keep its newest `kept` records.
fn keep_finished(path: &Path, finished: &FinishedOperation, kept: usize) -> std::io::Result<()> {
    let line = serde_json::to_vec(&OperationRow::from(finished))?;
    roko_fs::log_rotation::append_jsonl_line_sync(path, &line, FINISHED_OPERATIONS_MAX_MB)?;
    roko_fs::log_rotation::compact_jsonl_to_latest_sync(path, kept)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use axum::Router;
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use roko_core::config::ServeAuthConfig;
    use roko_core::config::schema::RokoConfig;
    use serde_json::json;
    use tempfile::tempdir;
    use tower::ServiceExt;

    use crate::deploy::manual::ManualBackend;
    use crate::plan_types::{PlanSummaryDto, PlanTasksDto};
    use crate::routes::build_router;
    use crate::runtime::{
        CliRuntime, DashboardInfo, NoOpRuntime, PlanGenerationResult, RunResult, SessionStatusInfo,
    };

    /// Succeeds at every runtime call an operation producer makes, and serves
    /// an empty plan `demo` for plan chat.
    struct SucceedingRuntime;

    #[async_trait::async_trait]
    impl CliRuntime for SucceedingRuntime {
        async fn run_once(&self, _workdir: &Path, _prompt: &str) -> anyhow::Result<RunResult> {
            Ok(RunResult {
                success: true,
                output_text: None,
                usage: None,
                gate_results: Vec::new(),
            })
        }

        async fn generate_plan_from_prompt(
            &self,
            workdir: &Path,
            slug: &str,
            _prompt: &str,
        ) -> anyhow::Result<PlanGenerationResult> {
            let plans_root = workdir.join("plans");
            Ok(PlanGenerationResult {
                plan_targets: vec![plans_root.join(slug)],
                plans_root,
                artifacts: Vec::new(),
                cost_usd: 0.0,
                source_checks: None,
                repairs: Vec::new(),
            })
        }

        async fn load_plan_summary(
            &self,
            _workdir: &Path,
            plan_id: &str,
        ) -> anyhow::Result<Option<PlanSummaryDto>> {
            Ok(Some(serde_json::from_value(json!({
                "id": plan_id,
                "title": "Demo",
                "task_count": 0,
                "tasks_done": 0,
                "tasks_failed": 0,
                "completed": false,
                "status": "ready",
                "old_format": false,
            }))?))
        }

        async fn load_plan_tasks(
            &self,
            _workdir: &Path,
            plan_id: &str,
        ) -> anyhow::Result<Option<PlanTasksDto>> {
            Ok(Some(serde_json::from_value(json!({
                "plan_id": plan_id,
                "task_count": 0,
                "tasks": [],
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

        fn dashboard_scaffold(&self, _workdir: &Path) -> DashboardInfo {
            DashboardInfo {
                rendered: String::new(),
            }
        }
    }

    fn state_with(dir: &Path, runtime: Arc<dyn CliRuntime>) -> Arc<AppState> {
        Arc::new(
            AppState::new(
                dir.to_path_buf(),
                runtime,
                RokoConfig::default(),
                Arc::new(ManualBackend::default()),
            )
            .expect("AppState::new"),
        )
    }

    async fn panicking_work() -> OperationOutcome {
        panic!("work panicked")
    }

    async fn status_of(state: &AppState, id: &str) -> RunStatus {
        state
            .runs
            .read()
            .await
            .operation(id)
            .expect("the operation")
            .status
            .clone()
    }

    /// Wait until operation `id` leaves `running`, and return its status.
    async fn wait_terminal(state: &AppState, id: &str) -> RunStatus {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let status = status_of(state, id).await;
                if status.state.is_terminal() {
                    return status;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("operation {id} still running"))
    }

    #[tokio::test]
    async fn spawn_operation_records_completed_failed_and_panicked_work() {
        let dir = tempdir().expect("tempdir");
        let state = state_with(dir.path(), Arc::new(NoOpRuntime));

        spawn_operation(&state, "ok".into(), "test:ok".into(), "test", async {
            Ok::<_, String>(Some(json!({ "answer": 42 })))
        })
        .await;
        spawn_operation(&state, "err".into(), "test:err".into(), "test", async {
            Err::<Option<Value>, _>("boom".to_string())
        })
        .await;
        spawn_operation(
            &state,
            "panic".into(),
            "test:panic".into(),
            "test",
            panicking_work(),
        )
        .await;

        let ok = wait_terminal(&state, "ok").await;
        assert_eq!(ok.state, RunState::Succeeded, "{ok:?}");
        assert_eq!(ok.result, Some(json!({ "answer": 42 })), "{ok:?}");
        let err = wait_terminal(&state, "err").await;
        assert_eq!(err.state, RunState::Failed, "{err:?}");
        assert_eq!(err.error.as_deref(), Some("boom"), "{err:?}");
        let panicked = wait_terminal(&state, "panic").await;
        assert_eq!(panicked.state, RunState::Failed, "{panicked:?}");
        assert_eq!(
            panicked.error.as_deref(),
            Some("test operation panicked"),
            "{panicked:?}"
        );
        assert_eq!(
            state.runs.read().await.operation("ok").expect("op").kind,
            "test:ok"
        );

        let completed = state
            .event_bus
            .replay_from(0)
            .into_iter()
            .filter(|event| matches!(event.payload, ServerEvent::OperationCompleted { .. }))
            .count();
        assert_eq!(completed, 3, "one OperationCompleted per operation");
    }

    #[tokio::test]
    async fn every_producer_records_terminal_status() {
        let dir = tempdir().expect("tempdir");
        let state = state_with(dir.path(), Arc::new(SucceedingRuntime));
        let app = build_router(
            Arc::clone(&state),
            &[],
            ServeAuthConfig {
                enabled: false,
                ..ServeAuthConfig::default()
            },
        );

        // Every route that starts a background operation with spawn_operation (a plan write
        // records its own end).
        let producers = [("/api/plans/demo/chat", json!({ "message": "split T1" }))];
        let mut started = Vec::new();
        for (uri, body) in producers {
            let id = post_for_operation(&app, uri, body).await;
            started.push((uri, id));
        }

        for (uri, id) in started {
            let status = wait_terminal(&state, &id).await;
            assert_eq!(
                status.state,
                RunState::Succeeded,
                "{uri} left operation {id} as {status:?}"
            );
            let reported = get_json(&app, &format!("/api/operations/{id}")).await;
            assert_eq!(reported["status"], "completed", "{uri}: {reported}");
        }
    }

    /// bug-a0f01e: a finished operation's status outlives its handle. Once
    /// handle GC has dropped it, and after a restart, `GET
    /// /api/operations/{id}` still says how it ended: its result, or its error.
    #[tokio::test]
    async fn a_finished_operation_survives_collection_and_a_restart() {
        let dir = tempdir().expect("tempdir");
        let state = state_with(dir.path(), Arc::new(NoOpRuntime));
        spawn_operation(&state, "ok".into(), "test:ok".into(), "test", async {
            Ok::<_, String>(Some(json!({ "answer": 42 })))
        })
        .await;
        spawn_operation(&state, "err".into(), "test:err".into(), "test", async {
            Err::<Option<Value>, _>("boom".to_string())
        })
        .await;
        for id in ["ok", "err"] {
            wait_terminal(&state, id).await;
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            while state.runs.read().await.operations().next().is_some() {
                state.gc_completed_handles().await;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("handle GC drops both handles");

        let reported = |state: Arc<AppState>| async move {
            let app = build_router(
                state,
                &[],
                ServeAuthConfig {
                    enabled: false,
                    ..ServeAuthConfig::default()
                },
            );
            (
                get_json(&app, "/api/operations/ok").await,
                get_json(&app, "/api/operations/err").await,
            )
        };
        let collected = reported(Arc::clone(&state)).await;
        drop(state);
        let restarted = reported(state_with(dir.path(), Arc::new(NoOpRuntime))).await;
        for (ok, err) in [collected, restarted] {
            assert_eq!(ok["status"], "completed", "{ok}");
            assert_eq!(ok["kind"], "test:ok", "{ok}");
            assert_eq!(ok["result"]["answer"], 42, "{ok}");
            assert_eq!(err["status"], "failed", "{err}");
            assert_eq!(err["error"], "boom", "{err}");
        }
    }

    /// bug-a0f01e: an operation still running when serve shuts down ends
    /// `interrupted`, in its handle and in the kept record, so that after a
    /// restart `GET /api/operations/{id}` says how it ended instead of
    /// answering 404.
    #[tokio::test]
    async fn an_operation_running_at_shutdown_reads_ended_after_restart() {
        let dir = tempdir().expect("tempdir");
        let state = state_with(dir.path(), Arc::new(NoOpRuntime));
        spawn_operation(
            &state,
            "long".into(),
            "research".into(),
            "research",
            std::future::pending::<OperationOutcome>(),
        )
        .await;

        state.shutdown_within(Duration::from_millis(50)).await;
        let held = state
            .runs
            .read()
            .await
            .operation("long")
            .map(OperationHandle::state);
        assert_eq!(held, Some(RunState::Interrupted));
        drop(state);

        let restarted = state_with(dir.path(), Arc::new(NoOpRuntime));
        let app = build_router(
            Arc::clone(&restarted),
            &[],
            ServeAuthConfig {
                enabled: false,
                ..ServeAuthConfig::default()
            },
        );
        let status = get_json(&app, "/api/operations/long").await;
        assert_eq!(status["status"], "failed", "{status}");
        assert_eq!(status["kind"], "research", "{status}");
        assert_eq!(
            status["error"],
            crate::interrupted_runs::SERVE_STOPPED_OPERATION_REASON,
            "{status}"
        );
        let kept = finished_operation(&restarted, "long")
            .await
            .expect("the kept record");
        assert_eq!(kept.status.state, RunState::Interrupted);
    }

    /// bug-a0f01e: an interrupted operation's kept row is one an older
    /// binary reads: its status parses as the `failed` row it knows, with the
    /// shutdown as its error, and this binary reads it back as interrupted.
    #[test]
    fn an_interrupted_row_reads_as_failed_in_the_older_shape() {
        /// The row status older binaries read, before `interrupted` existed.
        #[allow(dead_code)]
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(rename_all = "snake_case", tag = "state")]
        enum OlderRowStatus {
            Running,
            Completed { result: Option<String> },
            Failed { error: String },
            Cancelled,
        }
        let finished = FinishedOperation {
            id: "op".to_string(),
            kind: "research".to_string(),
            status: RunStatus::ended(RunState::Interrupted, Some("serve stopped".to_string())),
            progress: None,
        };
        let row = serde_json::to_value(OperationRow::from(&finished)).expect("a row");
        assert_eq!(row["status"]["interrupted"], true, "{row}");
        let older: OlderRowStatus =
            serde_json::from_value(row["status"].clone()).expect("an older binary reads it");
        assert_eq!(
            older,
            OlderRowStatus::Failed {
                error: "serve stopped".to_string()
            }
        );
        let read_back: OperationRow = serde_json::from_value(row).expect("this binary reads it");
        let read_back = FinishedOperation::from(read_back);
        assert_eq!(read_back.status.state, RunState::Interrupted);
        assert_eq!(read_back.status.error.as_deref(), Some("serve stopped"));
    }

    /// bug-a0f01e: the kept record of finished operations holds only its
    /// newest entries.
    #[test]
    fn the_kept_record_holds_only_the_newest_operations() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("operations.jsonl");
        for id in ["a", "b", "c"] {
            let finished = FinishedOperation {
                id: id.to_string(),
                kind: "test".to_string(),
                status: RunStatus::ended(RunState::Failed, Some(id.to_string())),
                progress: None,
            };
            keep_finished(&path, &finished, 2).expect("kept");
        }
        let ids: Vec<String> = std::fs::read_to_string(&path)
            .expect("kept record")
            .lines()
            .map(|line| {
                serde_json::from_str::<OperationRow>(line)
                    .expect("a finished operation")
                    .id
            })
            .collect();
        assert_eq!(ids, ["b", "c"]);
    }

    /// POST `body` to `uri`, expect 202 Accepted, and return the operation id.
    async fn post_for_operation(app: &Router, uri: &str, body: Value) -> String {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .expect("request"),
            )
            .await
            .expect("response");
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body bytes");
        let payload: Value = serde_json::from_slice(&bytes).expect("json body");
        assert_eq!(status, StatusCode::ACCEPTED, "{uri}: {payload}");
        payload["id"]
            .as_str()
            .unwrap_or_else(|| panic!("{uri} returned no operation id: {payload}"))
            .to_string()
    }

    async fn get_json(app: &Router, uri: &str) -> Value {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body bytes");
        serde_json::from_slice(&bytes).expect("json body")
    }
}
