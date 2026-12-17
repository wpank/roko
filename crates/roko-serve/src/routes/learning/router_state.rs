//! The cost-tier endpoint: the T0/T1/T2 split of the cascade router's
//! trials (`.roko/learn/cascade-router.json`).

use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde::Serialize;

use crate::error::ApiError;
use crate::state::AppState;

/// `GET /api/learning/cost-tiers` — summarize T0/T1/T2 routing distribution.
pub async fn cost_tiers(
    State(state): State<Arc<AppState>>,
) -> Result<Json<CostTierResponse>, ApiError> {
    let path = roko_fs::RokoLayout::for_project(&state.workdir).cascade_router_path();
    let snapshot = read_cascade_snapshot(&path).await?;
    Ok(Json(build_cost_tier_response(snapshot)))
}

// ── helpers ──────────────────────────────────────────────────────────

/// Read and parse a cascade snapshot, or return `None` if the file is missing.
pub(crate) async fn read_cascade_snapshot(
    path: &std::path::Path,
) -> Result<Option<CascadeSnapshotData>, ApiError> {
    let content = match tokio::fs::read_to_string(path).await {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(e) => {
            return Err(ApiError::internal(format!("read {}: {e}", path.display())));
        }
    };

    let snapshot = serde_json::from_str::<CascadeSnapshotData>(&content)
        .map_err(|e| ApiError::internal(format!("parse {}: {e}", path.display())))?;
    Ok(Some(snapshot))
}

fn cost_tier_for_model(model: &str) -> &'static str {
    if model.contains("rust") || model.contains("fsm") || model.contains("haiku") {
        "T0"
    } else if model.contains("opus") || model.contains("premium") {
        "T2"
    } else {
        "T1"
    }
}

fn build_cost_tier_response(snapshot: Option<CascadeSnapshotData>) -> CostTierResponse {
    let snapshot = snapshot.unwrap_or_default();
    let mut t0 = 0_u64;
    let mut t1 = 0_u64;
    let mut t2 = 0_u64;

    for (model, stats) in snapshot.confidence_stats {
        match cost_tier_for_model(&model) {
            "T0" => t0 += stats.trials,
            "T1" => t1 += stats.trials,
            _ => t2 += stats.trials,
        }
    }

    let total = t0 + t1 + t2;
    let denom = (total as f64).max(f64::EPSILON);

    CostTierResponse {
        t0,
        t1,
        t2,
        total,
        sample_count: total,
        t0_pct: if total == 0 {
            0.0
        } else {
            (t0 as f64 / denom) * 100.0
        },
        t1_pct: if total == 0 {
            0.0
        } else {
            (t1 as f64 / denom) * 100.0
        },
        t2_pct: if total == 0 {
            0.0
        } else {
            (t2 as f64 / denom) * 100.0
        },
    }
}

// ── types ────────────────────────────────────────────────────────────

/// The part of the persisted cascade router the cost tiers read: each
/// model's trial count.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub(crate) struct CascadeSnapshotData {
    #[serde(default)]
    pub confidence_stats: HashMap<String, PersistedModelStatsData>,
}

/// One model's stats in the cascade router JSON.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub(crate) struct PersistedModelStatsData {
    #[serde(default)]
    pub trials: u64,
}

/// Structured API response for `GET /api/learning/cost-tiers`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct CostTierResponse {
    #[serde(rename = "T0")]
    t0: u64,
    #[serde(rename = "T1")]
    t1: u64,
    #[serde(rename = "T2")]
    t2: u64,
    total: u64,
    sample_count: u64,
    t0_pct: f64,
    t1_pct: f64,
    t2_pct: f64,
}
