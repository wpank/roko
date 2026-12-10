//! Status, health, dashboard, disk, episodes, signals, gates, and operation endpoints.

mod dashboard;
mod disk;
mod episodes;
mod gates;
pub(super) mod health;
pub(super) mod helpers;

use std::sync::Arc;

use axum::Router;
use axum::routing::{delete, get, patch};

use crate::state::AppState;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/health", get(health::health))
        .route("/status", get(dashboard::session_status))
        .route("/dashboard", get(dashboard::dashboard))
        .route("/gates/summary", get(gates::gate_summary))
        .route("/gates/{gate_name}/history", get(gates::gate_history))
        .route("/episodes", get(episodes::episodes))
        .route("/signals", get(episodes::signals))
        .route("/signals/{id}/promote", patch(episodes::promote_signal))
        .route("/signals/{id}", delete(episodes::prune_signal))
        .route("/operations/{id}", get(dashboard::operation_status))
        .route("/relay/health", get(health::relay_health))
        .route("/truth_map", get(dashboard::truth_map_handler))
        .route("/retention", get(health::retention_handler))
        .route("/parity", get(health::parity_handler))
        .route("/statehub/snapshot", get(health::statehub_snapshot))
        .route("/statehub/events", get(health::statehub_events))
        .route("/status/disk", get(disk::disk_usage))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::body::Body as AxumBody;
    use axum::extract::{Path, Query, State};
    use axum::http::Request;
    use serde_json::Value;
    use tempfile::tempdir;
    use tower::ServiceExt;

    use crate::deploy::create_backend;
    use crate::routes::build_router;
    use crate::runtime::NoOpRuntime;
    use crate::state::AppState;
    use roko_core::config::ServeAuthConfig;
    use roko_core::{Body, Kind, Provenance, Signal, Verdict};

    use super::episodes;
    use super::gates;
    use super::health;

    fn gate_signal(gate: &str, passed: bool, duration_ms: u64) -> Value {
        let mut verdict = if passed {
            Verdict::pass(gate)
        } else {
            Verdict::fail(gate, "boom")
        };
        verdict.duration_ms = duration_ms;

        let signal = Signal::builder(Kind::GateVerdict)
            .body(
                Body::from_json(&verdict)
                    .expect("invariant: verdict helper should serialize test payloads"),
            )
            .provenance(Provenance::trusted("test"))
            .tag("gate", gate)
            .tag("passed", passed.to_string())
            .build();
        let mut signal = serde_json::to_value(signal)
            .expect("invariant: verdict helper should serialize signal envelopes");
        signal
            .as_object_mut()
            .expect("gate signal should be an object")
            .entry("tags")
            .or_insert_with(|| serde_json::json!({}));
        signal
    }

    fn gate_signal_with_rung(gate: &str, rung: u32, passed: bool, duration_ms: u64) -> Value {
        let mut signal = gate_signal(gate, passed, duration_ms);
        signal
            .as_object_mut()
            .expect("gate signal should be an object")
            .get_mut("tags")
            .and_then(Value::as_object_mut)
            .expect("tags should be an object")
            .insert("rung".into(), Value::from(rung));
        signal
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

    #[tokio::test]
    async fn gate_history_is_mounted_under_api_grouping() {
        let (dir, state) = test_state();
        let signals = dir.path().join(".roko").join("signals.jsonl");
        tokio::fs::create_dir_all(signals.parent().expect("signals parent"))
            .await
            .expect("create signals dir");
        let mut compile_early = gate_signal("compile", true, 120);
        compile_early
            .as_object_mut()
            .expect("gate signal should be an object")
            .insert("created_at_ms".into(), Value::from(10));
        let mut compile_late = gate_signal("compile", false, 300);
        compile_late
            .as_object_mut()
            .expect("gate signal should be an object")
            .insert("created_at_ms".into(), Value::from(20));
        let mut test = gate_signal("test", true, 200);
        test.as_object_mut()
            .expect("gate signal should be an object")
            .insert("created_at_ms".into(), Value::from(30));
        tokio::fs::write(
            &signals,
            [compile_early, compile_late, test]
                .into_iter()
                .map(|entry| entry.to_string())
                .collect::<Vec<_>>()
                .join("\n")
                + "\n",
        )
        .await
        .expect("write gate history");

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
                    .method("GET")
                    .uri("/api/gates/compile/history")
                    .body(AxumBody::empty())
                    .expect("request"),
            )
            .await
            .expect("gate history response");

        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("read body");
        let payload: Value = serde_json::from_slice(&body).expect("parse gate history response");
        assert!(
            payload["sources"]
                .as_array()
                .expect("sources should be an array")
                .iter()
                .any(|source| source.as_str() == Some(signals.display().to_string().as_str()))
        );
        assert_eq!(payload["total"], 2);
        let history = payload["history"]
            .as_array()
            .expect("invariant: gate history payload should contain a history array");
        assert_eq!(history.len(), 2);
        assert!(history.iter().all(|entry| entry["gate"] == "compile"));
    }

    #[tokio::test]
    async fn gate_summary_includes_rung_breakdown_under_api_grouping() {
        let (dir, state) = test_state();
        let signals = dir.path().join(".roko").join("signals.jsonl");
        tokio::fs::create_dir_all(signals.parent().expect("signals parent"))
            .await
            .expect("create signals dir");
        let mut compile_pass = gate_signal_with_rung("compile", 1, true, 120);
        compile_pass
            .as_object_mut()
            .expect("gate signal should be an object")
            .insert("created_at_ms".into(), Value::from(10));
        let mut compile_fail = gate_signal_with_rung("compile", 1, false, 300);
        compile_fail
            .as_object_mut()
            .expect("gate signal should be an object")
            .insert("created_at_ms".into(), Value::from(20));
        let mut test_pass = gate_signal_with_rung("test", 2, true, 200);
        test_pass
            .as_object_mut()
            .expect("gate signal should be an object")
            .insert("created_at_ms".into(), Value::from(30));
        tokio::fs::write(
            &signals,
            [compile_pass, compile_fail, test_pass]
                .into_iter()
                .map(|entry| entry.to_string())
                .collect::<Vec<_>>()
                .join("\n")
                + "\n",
        )
        .await
        .expect("write gate summary");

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
                    .method("GET")
                    .uri("/api/gates/summary")
                    .body(AxumBody::empty())
                    .expect("request"),
            )
            .await
            .expect("gate summary response");

        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("read body");
        let payload: Value = serde_json::from_slice(&body).expect("parse gate summary response");
        assert_eq!(payload["compile"]["total_runs"], 2);
        assert_eq!(payload["compile"]["pass_rate"], 0.5);
        assert_eq!(
            payload["rungs"]
                .as_array()
                .expect("invariant: gate summary payload should contain a rung array")
                .len(),
            2
        );
        assert_eq!(payload["rungs"][0]["rung"], 1);
        assert_eq!(payload["rungs"][0]["passed_runs"], 1);
        assert_eq!(payload["rungs"][0]["failed_runs"], 1);
        assert_eq!(payload["rungs"][1]["rung"], 2);
        assert_eq!(payload["rungs"][1]["passed_runs"], 1);
        assert_eq!(payload["rungs"][1]["failed_runs"], 0);
    }

    #[tokio::test]
    async fn health_reports_status_version_uptime_and_counts() {
        let (_dir, state) = test_state();

        let response = health::health(State(state.clone())).await;
        let body = response.1.0;

        assert_eq!(body["status"], "ok");
        assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(body["features"], serde_json::json!(crate::routes::FEATURES));
        assert!(body["uptime_secs"].as_u64().is_some());
        assert_eq!(body["active_plans"], 0);
        assert_eq!(body["active_agents"], 0);
        assert_eq!(body["active_runs"], 0);
        assert!(body["providers"].is_object());
        assert_eq!(body["providers"]["total"], 0);
        assert_eq!(body["providers"]["healthy"], 0);
        assert_eq!(body["providers"]["unhealthy"], 0);
        assert_eq!(body["jwks"]["configured"], false);
        assert_eq!(body["jwks"]["fresh"], false);
        assert_eq!(body["jwks"]["key_count"], 0);
        assert_eq!(body["jwks"]["fail_closed"], true);
    }

    /// Privy keys that cannot be fetched stop JWT sign-in, not the server:
    /// liveness stays 200 and the JWKS state is reported as degraded.
    #[tokio::test]
    async fn health_stays_live_when_configured_jwks_is_fail_closed() {
        let (_dir, state) = test_state();
        let mut config = (*state.load_roko_config()).clone();
        config.serve.auth.privy_app_id = Some("app-id".to_string());
        state.store_roko_config(config);

        let response = health::health(State(state)).await;
        assert_eq!(response.0, axum::http::StatusCode::OK);
        assert_eq!(response.1.0["status"], "degraded");
        assert_eq!(response.1.0["jwks"]["configured"], true);
        assert_eq!(response.1.0["jwks"]["fail_closed"], true);
    }

    #[tokio::test]
    async fn gate_history_returns_404_for_missing_gate() {
        let (_dir, state) = test_state();

        let err = gates::gate_history(State(state), Path("compile".into()))
            .await
            .expect_err("missing gate should fail");

        assert_eq!(err.status, axum::http::StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn gate_history_returns_404_for_corrupt_signal_log() {
        // RuntimeFeedbackProjection::load swallows signal-log parse errors
        // (resilient-read design) and returns an empty projection. The
        // gate_history handler therefore sees zero results and returns 404
        // rather than 500.
        let (dir, state) = test_state();
        let signals = dir.path().join(".roko").join("signals.jsonl");
        tokio::fs::create_dir_all(signals.parent().expect("signals parent"))
            .await
            .expect("create signals dir");
        tokio::fs::write(&signals, "{not-json}\n")
            .await
            .expect("write corrupt signals");

        let err = gates::gate_history(State(state), Path("compile".into()))
            .await
            .expect_err("no gate history should return an error");

        // Corrupt signals are silently skipped; the endpoint returns not_found
        // because there are no gate results for the named gate.
        assert_eq!(err.status, axum::http::StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn signals_returns_500_for_invalid_jsonl() {
        let (dir, state) = test_state();
        let signals_path = dir.path().join(".roko").join("signals.jsonl");
        tokio::fs::create_dir_all(signals_path.parent().expect("signals parent"))
            .await
            .expect("create signals dir");
        tokio::fs::write(&signals_path, "{not-json}\n")
            .await
            .expect("write corrupt signals");

        let err = episodes::signals(
            State(state),
            Query(episodes::SignalQuery { limit: Some(1) }),
        )
        .await
        .expect_err("corrupt signals should fail");

        assert_eq!(err.status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
    }

    /// gap-bfd447: a client that reloads mid-run or after it rebuilds each
    /// plan from this snapshot, so it must carry the plan's times, cost and
    /// accepted count.
    #[tokio::test]
    async fn statehub_snapshot_carries_each_plans_times_cost_and_accepted_count() {
        use roko_core::DashboardEvent;
        use roko_core::dashboard_snapshot::{PlanSetEntry, TASK_OUTCOME_ACCEPTED_WITH_FAILURES};

        let (_dir, state) = test_state();
        let hub = state.state_hub.sender();
        hub.publish(DashboardEvent::PlanSetLoaded {
            plans: vec![PlanSetEntry {
                plan_id: "hello".into(),
                title: "Hello world".into(),
                tasks_total: 1,
                ..PlanSetEntry::default()
            }],
        });
        hub.publish(DashboardEvent::PlanStarted {
            plan_id: "hello".into(),
            tasks_total: 1,
        });
        hub.publish(DashboardEvent::TaskStarted {
            plan_id: "hello".into(),
            task_id: "T01".into(),
            title: "Print hello".into(),
            phase: "implement".into(),
        });
        hub.publish(DashboardEvent::EfficiencyEvent {
            plan_id: "hello".into(),
            task_id: "T01".into(),
            attempt: None,
            metric: "cost_usd".into(),
            value: 0.125,
        });
        hub.publish(DashboardEvent::TaskCompleted {
            plan_id: "hello".into(),
            task_id: "T01".into(),
            outcome: TASK_OUTCOME_ACCEPTED_WITH_FAILURES.into(),
        });
        hub.publish(DashboardEvent::PlanCompleted {
            plan_id: "hello".into(),
            success: true,
        });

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
                    .method("GET")
                    .uri("/api/statehub/snapshot")
                    .body(AxumBody::empty())
                    .expect("request"),
            )
            .await
            .expect("snapshot response");
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("read body");
        let payload: Value = serde_json::from_slice(&body).expect("parse snapshot response");

        let plan = &payload["data"]["plans"]["hello"];
        let started = plan["started_at_ms"].as_u64().expect("started_at_ms");
        let finished = plan["finished_at_ms"].as_u64().expect("finished_at_ms");
        assert!(started > 0 && finished >= started, "{plan}");
        assert_eq!(plan["cost_usd"], 0.125);
        assert_eq!(plan["tasks_done"], 1);
        assert_eq!(plan["tasks_accepted_with_failures"], 1);
        assert_eq!(plan["phase"], "completed");
    }
}
