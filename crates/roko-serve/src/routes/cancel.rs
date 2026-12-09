//! Stopping work: the one cancel behind `POST /api/run/{id}/cancel`, `POST /api/plans/{id}/cancel`
//! and the MCP `run_cancel` tool (9115).
//!
//! An id can name four kinds of work, each kept in its own part of [`AppState`]: a plan write
//! (`operations`), a gated prompt run (`active_runs`, or `prompt_queue` while it waits), a plan run
//! (`active_plans`, or `plan_queue`), and a run whose roko process stopped while it ran, which only
//! its index still knows. [`cancel_run`] looks for the id in that order and stops what it finds,
//! so every door gives the same answer for the same id:
//!
//! - `{ cancelled: true, run_id, state: "cancelled" }` for a run stopped now, with the plan
//!   write's `plan_id` and `cost_usd` for a write;
//! - `state: "interrupted"`, `already_ended`, `reason` and `ended_at` for a run that was over
//!   already (bug-dceafd);
//! - 409 for a run that already ended, a write that is saving its plan, or an agent's reply, which
//!   nothing can stop; 404 when nothing has the id.
//!
//! The MCP reply is a host contract (`{ run_id, state, reason? }`, docs/v3/26-HTTP-API.md); the
//! REST routes answer the same body.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use serde_json::{Value, json};

use crate::error::ApiError;
use crate::state::{AppState, RunState};

/// `POST /api/run/{id}/cancel` and `POST /api/plans/{id}/cancel`: stop what `id` names
/// ([`cancel_run`]). The plans route takes a plan id too, which names the plan's live or queued
/// run or the plan a running write writes.
pub(crate) async fn cancel_route(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    cancel_run(&state, &id).await.map(Json)
}

/// Stop the plan write, prompt run or plan run `id` names, or report the run whose process
/// stopped under it (see the module doc for the answers).
pub(crate) async fn cancel_run(state: &Arc<AppState>, id: &str) -> Result<Value, ApiError> {
    if let Some(cancelled) = super::plans::cancel_plan_write(state, id).await {
        return cancelled;
    }
    match super::run::cancel_background_run(state, id).await {
        Some(stopped) => {
            stopped.map_err(ApiError::conflict)?;
            Ok(stopped_now(id))
        }
        // A prompt run still waiting in the run queue (gap-9a8d66).
        None if super::run::cancel_queued_prompt_run(state, id).await => Ok(stopped_now(id)),
        None => super::plans::cancel_plan_run(state, id).await,
    }
}

/// The answer to a cancel that stopped run `run_id` now.
pub(crate) fn stopped_now(run_id: &str) -> Value {
    json!({
        "cancelled": true,
        "run_id": run_id,
        "state": RunState::Cancelled.as_str(),
    })
}
