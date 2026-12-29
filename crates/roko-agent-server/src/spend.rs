//! A sidecar's turns held to its workspace's daily spend ceiling,
//! `[budget] max_daily_usd`, and counted toward it (gap-48fca4).
//!
//! A turn the sidecar serves (`POST /message`, a `/stream` message, a relay
//! message) is a paid model call outside a plan run. With a [`SidecarSpend`]
//! attached ([`crate::AgentServerBuilder::spend`]), the sidecar asks the day
//! before each turn, through `roko_learn::spend_ceilings`, the helper every
//! paid path asks, and refuses a turn the day admits no more of before its
//! agent is called. Each turn that answered writes its cost row, role
//! [`SIDECAR_ROLE`], to the workspace's `.roko/learn/costs.jsonl`, where the
//! day's ceiling, the other paths' admissions and `roko status` read spend.
//! A turn whose agent reported no cost for the tokens it used leaves the
//! day's spend unknown, which refuses the next turn while a ceiling is set:
//! the ceiling fails closed.
//!
//! The hold wraps the sidecar's dispatcher ([`SpendHeldDispatcher`]), so
//! every message path takes it, whatever dispatcher is attached.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use roko_agent::chat_types::{ChatRequest, ChatResponse, FinishReason};
use roko_agent::tool_loop::StreamEvent;
use roko_core::config::BudgetConfig;
use roko_learn::costs_db::CostRecord;
use roko_learn::costs_log::CostsLog;
use roko_learn::spend_ceilings::{DailyCeiling, Unlogged};
use tokio::sync::mpsc;

use crate::state::{DispatchLike, SidecarDispatchError};

/// The role a sidecar turn's cost row names.
pub const SIDECAR_ROLE: &str = "sidecar";

/// What holds a sidecar's turns to its workspace's daily spend ceiling, and
/// where their cost rows go.
#[derive(Debug, Clone)]
pub struct SidecarSpend {
    day: Arc<DailyCeiling>,
    costs: CostsLog,
    model: String,
    provider: String,
}

impl SidecarSpend {
    /// The turns of a sidecar whose agent runs `model` on `provider` in
    /// `workdir`, held to `budget`'s `max_daily_usd` (`0` holds them to
    /// nothing, and they are still counted).
    #[must_use]
    pub fn for_workspace(
        workdir: &Path,
        budget: &BudgetConfig,
        model: impl Into<String>,
        provider: impl Into<String>,
    ) -> Self {
        Self {
            day: DailyCeiling::for_workspace(workdir, budget),
            costs: CostsLog::at(roko_fs::RokoLayout::for_project(workdir).costs_path()),
            model: model.into(),
            provider: provider.into(),
        }
    }

    /// Refuse a turn once the day admits no further model call: its spend
    /// reached the ceiling, or is unknown.
    async fn admit(&self) -> Result<(), SidecarDispatchError> {
        self.day
            .admit_async(Unlogged::default())
            .await
            .map(|_| ())
            .map_err(|stop| SidecarDispatchError::SpendCeiling(stop.to_string()))
    }

    /// Write the cost row of `agent_id`'s turn that answered `response`,
    /// begun at `started`. Best-effort: a row that is not written is logged.
    async fn record(&self, agent_id: &str, response: &ChatResponse, started: Instant) {
        let model = response
            .metadata
            .model_used
            .as_deref()
            .unwrap_or(&self.model);
        let mut record = CostRecord::of_call(
            SIDECAR_ROLE,
            model,
            &self.provider,
            &response.usage,
            u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            !matches!(response.finish_reason, FinishReason::Error(_)),
        );
        record.session_id = agent_id.to_string();
        if let Err(error) = self.costs.append(&record).await {
            tracing::warn!(
                path = %self.costs.path().display(),
                %error,
                "a sidecar turn's cost row was not written (best-effort)"
            );
        }
    }
}

/// A sidecar's dispatcher held to its [`SidecarSpend`]: the dispatcher every
/// message path takes (`AgentSidecarState::message_dispatcher`).
pub(crate) struct SpendHeldDispatcher {
    pub(crate) inner: Arc<dyn DispatchLike>,
    pub(crate) spend: SidecarSpend,
    pub(crate) agent_id: String,
}

#[async_trait]
impl DispatchLike for SpendHeldDispatcher {
    async fn dispatch(&self, request: ChatRequest) -> Result<ChatResponse, SidecarDispatchError> {
        self.spend.admit().await?;
        let started = Instant::now();
        let response = self.inner.dispatch(request).await;
        if let Ok(response) = &response {
            self.spend.record(&self.agent_id, response, started).await;
        }
        response
    }

    async fn dispatch_streaming(
        &self,
        request: ChatRequest,
        event_tx: mpsc::Sender<StreamEvent>,
    ) -> Result<ChatResponse, SidecarDispatchError> {
        self.spend.admit().await?;
        let started = Instant::now();
        let response = self.inner.dispatch_streaming(request, event_tx).await;
        if let Ok(response) = &response {
            self.spend.record(&self.agent_id, response, started).await;
        }
        response
    }
}
