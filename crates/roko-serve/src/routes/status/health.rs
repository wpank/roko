//! Health, relay, parity, retention, and state-hub snapshot endpoints.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde_json::{Value, json};

use crate::error::ApiError;
use crate::routes::blocking::blocking_io;
use crate::runtime_projection::{ProjectionQuery, RuntimeProjectionSet};
use crate::state::AppState;
use roko_learn::provider_health::HealthState;

// ─── Degradation thresholds ─────────────────────────────────────────────────

/// Error rate above which a provider is classified as degraded.
const DEGRADED_ERROR_RATE_THRESHOLD: f64 = 0.1;

/// Latency p95 (milliseconds) above which a provider is classified as degraded.
const DEGRADED_LATENCY_P95_MS: f64 = 30_000.0;

/// `GET /api/health` — liveness check with live telemetry.
pub async fn health(State(state): State<Arc<AppState>>) -> (axum::http::StatusCode, Json<Value>) {
    let uptime_secs = state.started_at.elapsed().as_secs();
    // Use try_read() to avoid blocking on RwLock contention during plan runs,
    // which caused health-check timeouts and false "SERVE OFFLINE" in the demo UI.
    let (active_plans, active_runs) = state
        .runs
        .try_read()
        .map(|table| {
            let live_plans = table.plans().filter(|(_, plan)| plan.is_live()).count();
            (live_plans, table.prompts().count())
        })
        .unwrap_or((0, 0));
    let supervised = state.supervisor.count().await;
    let discovered = state
        .discovered_agents
        .try_read()
        .map(|r| r.len())
        .unwrap_or(0);
    let active_agents = supervised.max(discovered);
    let jwks_health = state.jwks_cache.cache_health().await;
    let jwks_configured = state.load_roko_config().serve.auth.privy_app_id.is_some();

    // Build a compact provider health summary from the tracker, using HealthState
    // for proper classification including degradation detection.
    let provider_snapshot = state.provider_health.snapshot();
    let providers_total = provider_snapshot.len();

    let mut providers_healthy = 0usize;
    let mut providers_degraded = 0usize;
    let mut providers_unhealthy = 0usize;

    for ps in &provider_snapshot {
        match ps.state {
            HealthState::Healthy => {
                // Even if the circuit breaker says healthy, check error rate and
                // latency p95 for degradation signals.
                let latency_stats = state.latency_registry.get_all_for_provider(&ps.provider);
                let error_rate = ps.error_rate();
                let p95 = latency_stats.p95_ms();

                if error_rate > DEGRADED_ERROR_RATE_THRESHOLD
                    || (latency_stats.observations >= 10 && p95 > DEGRADED_LATENCY_P95_MS)
                {
                    providers_degraded += 1;
                } else {
                    providers_healthy += 1;
                }
            }
            HealthState::Unhealthy { .. } => {
                providers_unhealthy += 1;
            }
            HealthState::Probing => {
                // Probing is a transitional state — classify as degraded since
                // the provider just came out of an unhealthy period.
                providers_degraded += 1;
            }
        }
    }

    let provider_summary = json!({
        "total": providers_total,
        "healthy": providers_healthy,
        "degraded": providers_degraded,
        "unhealthy": providers_unhealthy,
    });

    // Determine overall system status: "ok" / "degraded" / "unhealthy".
    // Missing or stale Privy keys only degrade the server: they stop JWT
    // sign-in, while API keys and every other route keep working, so an
    // identity-provider outage must not fail a liveness probe (find-a1284b).
    let jwks_impaired = jwks_configured && (jwks_health.fail_closed || jwks_health.stale);
    let status = if providers_total > 0 && providers_healthy == 0 && providers_degraded == 0 {
        "unhealthy"
    } else if providers_unhealthy > 0 || providers_degraded > 0 || jwks_impaired {
        "degraded"
    } else {
        "ok"
    };

    // Map health status to appropriate HTTP status codes so load balancers
    // and liveness probes can detect degraded/unhealthy states.
    let http_status = match status {
        "unhealthy" => axum::http::StatusCode::SERVICE_UNAVAILABLE,
        _ => axum::http::StatusCode::OK,
    };
    tracing::debug!(status, ?http_status, "health check response");

    (
        http_status,
        Json(json!({
            "status": status,
            "version": env!("CARGO_PKG_VERSION"),
            "features": crate::routes::FEATURES,
            "uptime_secs": uptime_secs,
            "active_plans": active_plans,
            "active_agents": active_agents,
            "active_runs": active_runs,
            "providers": provider_summary,
            "jwks": {
                "configured": jwks_configured,
                "fresh": jwks_health.fresh,
                "key_count": jwks_health.key_count,
                "age_secs": jwks_health.age_secs,
                "stale": jwks_health.stale,
                "fail_closed": jwks_health.fail_closed,
            },
            "statehub": {
                "cursor": format!("0x{:x}", state.state_hub.total_published()),
                "events_retained": state.state_hub.ring_len(),
                "snapshot": snapshot_health_summary(&state.state_hub.current_snapshot()),
            },
        })),
    )
}

/// `GET /api/relay/health` — return relay connection diagnostics.
pub async fn relay_health(State(state): State<Arc<AppState>>) -> Json<Value> {
    // Use try_read() to avoid blocking the Tokio worker thread under write
    // contention, consistent with the health() handler above.
    let health = state
        .relay_health
        .try_read()
        .map(|r| r.clone())
        .unwrap_or_default();
    tracing::debug!("relay_health: served via try_read");
    Json(serde_json::to_value(&health).unwrap_or_default())
}

/// `GET /api/parity` — return cross-surface parity matrix.
pub async fn parity_handler() -> Json<Value> {
    let matrix = crate::parity::build_parity_matrix();
    Json(serde_json::to_value(&matrix).unwrap_or_default())
}

/// `GET /api/retention` — return retention policies and any current violations.
///
/// Checking them walks `.roko/`'s directories, on the blocking pool.
pub async fn retention_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, ApiError> {
    let policies = crate::retention::default_retention_policies();
    let workdir = state.workdir.clone();
    let violations = blocking_io(move || Ok(crate::retention::check_retention(&workdir))).await?;
    let status = crate::retention::RetentionStatus {
        policies,
        violations,
    };
    Ok(Json(serde_json::to_value(&status).unwrap_or_default()))
}

/// `GET /api/statehub/snapshot` — return the current state-hub dashboard snapshot.
pub async fn statehub_snapshot(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, ApiError> {
    let projections = RuntimeProjectionSet::load(&state).await?;
    let dashboard = projections.project("dashboard", &ProjectionQuery::default())?;
    Ok(Json(projections.state_frame("dashboard", dashboard)))
}

fn snapshot_health_summary(snapshot: &roko_core::dashboard_snapshot::DashboardSnapshot) -> Value {
    json!({
        "plans_active": snapshot.stats.plans_active,
        "tasks_active": snapshot.stats.tasks_active,
        "agents_active": snapshot.stats.agents_active,
        "gates_passed": snapshot.stats.gates_passed,
        "gates_failed": snapshot.stats.gates_failed,
        "episodes_total": snapshot.stats.episodes_total,
        "errors_total": snapshot.stats.errors_total,
        "cost_usd_total": snapshot.stats.cost_usd_total,
    })
}
