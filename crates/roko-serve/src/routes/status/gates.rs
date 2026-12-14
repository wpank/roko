//! Verify summary and per-gate history endpoints.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use serde_json::Value;

use crate::error::ApiError;
use crate::runtime_projection::{ProjectionQuery, RuntimeProjectionSet};
use crate::state::AppState;

use super::helpers::MAX_JSONL_RESULTS;

/// `GET /api/gates/summary` — aggregate gate verdicts from canonical projections.
pub async fn gate_summary(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let projections = RuntimeProjectionSet::load(&state).await?;
    Ok(Json(projections.gate_summary(&ProjectionQuery::default())))
}

/// `GET /api/gates/:gate_name/history` — time series of pass/fail results for one gate.
pub async fn gate_history(
    State(state): State<Arc<AppState>>,
    Path(gate_name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let projections = RuntimeProjectionSet::load(&state).await?;
    let query = ProjectionQuery {
        gate: Some(gate_name.clone()),
        limit: Some(MAX_JSONL_RESULTS),
        ..ProjectionQuery::default()
    };
    let history = projections.gate_history(&query);
    let total = history.get("total").and_then(Value::as_u64).unwrap_or(0);
    if total == 0 {
        return Err(ApiError::not_found(format!("gate '{gate_name}' not found")));
    }

    Ok(Json(history))
}
