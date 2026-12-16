//! Durable model-call feedback recording helpers.
//!
//! This module centralizes the common persistence sequence used by direct
//! model-call surfaces: write efficiency feedback, update provider health, and
//! save cascade-router observations under `.roko/learn`. [`ModelCallJournal`]
//! journals those observations in the learning WAL before they are applied,
//! and [`load_recovered_router`] replays what a writer that is gone journaled
//! but never saved.
//!
//! A capture (chat, an ACP prompt, `roko research`, plan writing) records its
//! call without the router: [`ModelCallFeedbackRecorder::without_cascade_router`].
//! The router is learned state, and the Graph path owns it (find-e6f156).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use parking_lot::Mutex;
use roko_core::Result;
use roko_core::foundation::{FeedbackEvent, FeedbackSink};
use roko_core::task::TaskCategory;

use crate::cascade::types::OVERRIDE_LEARNING_RATE;
use crate::cascade_router::{CascadeRouter, normalized_cost_and_latency, outcome_reward};
use crate::error::LearnError;
use crate::feedback_service::FeedbackService;
use crate::guarded_commit::CommitDecision;
use crate::model_router::{
    CONTEXT_DIM, RewardWeights, RoutingContext, compute_routing_reward_with_weights,
};
use crate::prompt_experiment::ExperimentStore;
use crate::provider_health::{ErrorClass, record_outcome_in_file};
use crate::router_commit::RouterGuard;
use crate::runtime_feedback::LearningPaths;
use crate::wal::{self, WalEntry, WalSegment};

/// Metrics and identity for one model call.
#[derive(Debug, Clone)]
pub struct ModelCallFeedback {
    /// Optional workflow run id.
    pub run_id: Option<String>,
    /// Optional request id for correlating this call with caller logs.
    pub request_id: Option<String>,
    /// Prompt section ids included in the request.
    pub prompt_section_ids: Vec<String>,
    /// Knowledge ids included in the request.
    pub knowledge_ids: Vec<String>,
    /// Model slug used for learning and cascade-router observations.
    pub model: String,
    /// Provider id used for feedback and persisted provider health.
    pub provider: String,
    /// Caller role or surface, for example `dispatch_v2`.
    pub role: String,
    /// Input tokens reported by the provider.
    pub input_tokens: u64,
    /// Output tokens reported by the provider.
    pub output_tokens: u64,
    /// Cost reported by the provider.
    pub cost_usd: f64,
    /// End-to-end model-call latency in milliseconds.
    pub latency_ms: u64,
    /// Learning outcome for this call or workflow stage.
    pub success: bool,
    /// Provider transport outcome. When omitted, uses [`Self::success`].
    pub provider_success: Option<bool>,
    /// Classified error kind (e.g. `"rate_limit"`, `"timeout"`).
    /// `None` on success. A failure's provider-health record takes its class
    /// ([`ErrorClass::from_kind`]).
    pub error_class: Option<String>,
    /// Model the provider reported serving the call; `None` when it named
    /// none.
    pub model_reported: Option<String>,
    /// Key of the attempt the call belongs to, when the caller has one.
    pub attempt_key: Option<String>,
}

impl ModelCallFeedback {
    /// Total tokens reported by the provider.
    #[must_use]
    pub const fn token_usage(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }

    fn provider_health_success(&self) -> bool {
        self.provider_success.unwrap_or(self.success)
    }
}

/// Recorder for direct model-call learning persistence.
pub struct ModelCallFeedbackRecorder {
    learn_dir: PathBuf,
    cascade_journal: Arc<ModelCallJournal>,
    cascade_router: Option<Arc<CascadeRouter>>,
    save_cascade_router: bool,
    /// Whether each call is also recorded in `costs.jsonl` (bug-c1f6b8).
    record_costs: bool,
    /// Whether each call's outcome is written to `provider-health.json`; off
    /// when the caller records provider health itself (backlog 1114).
    write_provider_health: bool,
    /// Whether a call's knowledge ids feed knowledge feedback; off for a run
    /// that holds learned state fixed (bug-eaa318).
    knowledge_feedback: bool,
}

impl ModelCallFeedbackRecorder {
    /// Create a recorder rooted at a workspace/project directory.
    #[must_use]
    pub fn from_workdir(workdir: &Path, model_slugs: Vec<String>) -> Self {
        Self::from_learn_dir(workdir.join(".roko").join("learn"), model_slugs)
    }

    /// Create a recorder rooted directly at a `.roko/learn` directory. Its
    /// router is loaded once the snapshot holds what a crashed writer
    /// journaled ([`load_recovered_router`]).
    #[must_use]
    pub fn from_learn_dir(learn_dir: PathBuf, model_slugs: Vec<String>) -> Self {
        let cascade_journal = ModelCallJournal::for_learn_dir(&learn_dir);
        let cascade_router = (!model_slugs.is_empty()).then(|| {
            Arc::new(load_recovered_router(
                cascade_journal.snapshot_path(),
                model_slugs,
            ))
        });
        Self {
            learn_dir,
            cascade_journal: Arc::new(cascade_journal),
            cascade_router,
            save_cascade_router: true,
            record_costs: false,
            write_provider_health: true,
            knowledge_feedback: true,
        }
    }

    /// Create a recorder using an existing in-memory cascade router.
    ///
    /// This is useful for long-lived services that keep one router in memory
    /// and need direct model-call observations to update that same instance.
    #[must_use]
    pub fn with_cascade_router(learn_dir: PathBuf, cascade_router: Arc<CascadeRouter>) -> Self {
        Self {
            cascade_journal: Arc::new(ModelCallJournal::for_learn_dir(&learn_dir)),
            learn_dir,
            cascade_router: Some(cascade_router),
            save_cascade_router: true,
            record_costs: false,
            write_provider_health: true,
            knowledge_feedback: true,
        }
    }

    /// Create a recorder without cascade-router observation.
    #[must_use]
    pub fn without_cascade_router(learn_dir: PathBuf) -> Self {
        Self {
            cascade_journal: Arc::new(ModelCallJournal::for_learn_dir(&learn_dir)),
            learn_dir,
            cascade_router: None,
            save_cascade_router: false,
            record_costs: false,
            write_provider_health: true,
            knowledge_feedback: true,
        }
    }

    /// Also record each call as a cost record in `costs.jsonl`
    /// ([`FeedbackService::with_cost_records`]), for a caller whose calls
    /// nothing else costs (bug-c1f6b8).
    #[must_use]
    pub const fn with_cost_records(mut self) -> Self {
        self.record_costs = true;
        self
    }

    /// Leave provider health to the caller, which records each call's
    /// outcome in a registry of its own, so that a call is counted once
    /// (backlog 1114).
    #[must_use]
    pub const fn without_provider_health(mut self) -> Self {
        self.write_provider_health = false;
        self
    }

    /// Keep each call's knowledge ids on its efficiency row, but record no
    /// knowledge feedback for them ([`FeedbackService::without_knowledge_feedback`]):
    /// for a run that holds learned state fixed (decision 2218, bug-eaa318).
    #[must_use]
    pub const fn without_knowledge_feedback(mut self) -> Self {
        self.knowledge_feedback = false;
        self
    }

    /// Record model-call feedback, provider health, and cascade observation.
    /// Provider health is left to a caller that records it itself
    /// ([`Self::without_provider_health`]).
    ///
    /// The cascade observation is journaled in the learning WAL before it is
    /// applied, and dropped from the journal once the router snapshot is
    /// saved.
    ///
    /// # Errors
    ///
    /// Returns an error if any durable write fails.
    pub async fn record(&self, feedback: ModelCallFeedback) -> Result<()> {
        if self.write_provider_health {
            self.record_provider_health(&feedback)?;
        }

        let mut feedback_service = FeedbackService::new(self.learn_dir.clone());
        if self.record_costs {
            feedback_service = feedback_service.with_cost_records();
        }
        if !self.knowledge_feedback {
            feedback_service = feedback_service.without_knowledge_feedback();
        }
        if let Some(router) = &self.cascade_router {
            feedback_service = feedback_service
                .with_cascade_router(Arc::clone(router))
                .with_cascade_journal(Arc::clone(&self.cascade_journal));
        }

        let token_usage = feedback.token_usage();
        feedback_service
            .record(FeedbackEvent::ModelCall {
                run_id: feedback.run_id,
                request_id: feedback.request_id,
                prompt_section_ids: feedback.prompt_section_ids,
                knowledge_ids: feedback.knowledge_ids,
                model: Some(feedback.model),
                provider: Some(feedback.provider),
                token_usage: Some(token_usage),
                cost: Some(feedback.cost_usd),
                role: feedback.role,
                input_tokens: feedback.input_tokens,
                output_tokens: feedback.output_tokens,
                cost_usd: feedback.cost_usd,
                latency_ms: feedback.latency_ms,
                success: feedback.success,
                error_class: feedback.error_class.clone(),
                model_reported: feedback.model_reported,
                attempt_key: feedback.attempt_key,
                cache_hit: false,
            })
            .await?;
        feedback_service.flush_async().await?;

        if self.save_cascade_router
            && let Some(router) = &self.cascade_router
        {
            self.cascade_journal.save(router).map_err(|e| {
                roko_core::error::RokoError::Io(std::io::Error::other(e.to_string()))
            })?;
        }

        Ok(())
    }

    /// Persist the call's provider outcome, a failure under the class its
    /// [`ModelCallFeedback::error_class`] names (backlog 1114).
    fn record_provider_health(&self, feedback: &ModelCallFeedback) -> Result<()> {
        let error = feedback
            .error_class
            .as_deref()
            .map_or(ErrorClass::Unknown, ErrorClass::from_kind);
        record_provider_outcome_at(
            &self.learn_dir,
            &feedback.provider,
            feedback.provider_health_success(),
            error,
        )
    }
}

/// Persist one provider-health outcome under a `.roko/learn` directory, a
/// failure under the class `error`. A caller with only the failure's text
/// classifies it with [`ErrorClass::from_failure_text`]; there is no wrapper
/// that records every failure as [`ErrorClass::Unknown`] (bug-9ca6d7).
///
/// The outcome is recorded in the health file in one transaction under its
/// lock ([`record_outcome_in_file`]), so processes that record the same
/// provider at once each count (bug-c3c2dc).
///
/// # Errors
///
/// Returns an error when the health registry directory or JSON file cannot be
/// written.
pub fn record_provider_outcome_at(
    learn_dir: &Path,
    provider: &str,
    success: bool,
    error: ErrorClass,
) -> Result<()> {
    let provider = provider.trim();
    if provider.is_empty() {
        return Ok(());
    }
    record_outcome_in_file(
        &learn_dir.join("provider-health.json"),
        provider,
        success,
        error,
    )?;
    Ok(())
}

/// Record a model-call reward observation on an existing cascade router.
///
/// Nothing is journaled: a router whose owner saves it should observe through
/// [`ModelCallJournal::observe_model_call`] instead.
pub fn observe_model_call_on_router(
    router: &CascadeRouter,
    model: &str,
    role: &str,
    success: bool,
    latency_ms: u64,
) {
    let Some(model_idx) = router.model_index_for_slug(model) else {
        tracing::debug!("model {model} not in cascade router slug list, skipping observe");
        return;
    };

    router.observe_outcome(
        model_call_context_vec(role, latency_ms),
        model_idx,
        model_call_reward(success),
        success,
    );
}

/// A task attempt's settled outcome on the model it ran, as a routing
/// observation reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TaskOutcome {
    /// Whether it is a success: its learning label.
    pub success: bool,
    /// What it cost, in USD.
    pub cost_usd: f64,
    /// How long it took, in milliseconds.
    pub duration_ms: u64,
}

/// One outcome [`ModelCallJournal`] journals and applies: its reward, success
/// and the share of a full observation it carries, and the task category
/// whose per-category counts it moves too (bug-a6a3cd).
struct JournaledOutcome {
    reward: f64,
    success: bool,
    weight: f64,
    category: Option<TaskCategory>,
}

/// Write-ahead journal for the cascade observations of a Graph run's routing
/// outcomes (bug-dfb28f) and of the model-call surfaces that observe the
/// router (feedback Path B: the vision loop, serve).
///
/// Those surfaces load `cascade-router.json`, observe calls and save the
/// snapshot again. An observation applied but not yet saved used to be lost
/// on a crash or a failed save (find-0dc1d5). The journal appends each
/// observation to its own WAL segment beside the snapshot before applying
/// it, and truncates the segment once a saved snapshot holds its
/// observations. The segment stays locked while the journal lives, so
/// [`load_recovered_router`] replays it only once its writer is gone: each
/// observation is saved by its writer or replayed after a crash, never both
/// (bug-84de98).
#[derive(Debug)]
pub struct ModelCallJournal {
    snapshot_path: PathBuf,
    segments_dir: PathBuf,
    /// The journal's WAL segment, created on its first observation. Holding
    /// the lock also keeps `save` from truncating an observation that the
    /// snapshot it writes does not hold.
    segment: Mutex<Option<WalSegment>>,
}

impl ModelCallJournal {
    /// Journal for the router saved at `snapshot_path`, in a WAL segment
    /// beside it.
    #[must_use]
    pub fn for_snapshot(snapshot_path: &Path) -> Self {
        Self {
            snapshot_path: snapshot_path.to_path_buf(),
            segments_dir: snapshot_path.with_file_name(wal::SEGMENTS_DIR),
            segment: Mutex::new(None),
        }
    }

    /// Journal for the router saved as `cascade-router.json` under a
    /// `.roko/learn` directory.
    #[must_use]
    pub fn for_learn_dir(learn_dir: &Path) -> Self {
        Self::for_snapshot(&learn_dir.join("cascade-router.json"))
    }

    /// The router snapshot that [`Self::save`] writes.
    #[must_use]
    pub fn snapshot_path(&self) -> &Path {
        &self.snapshot_path
    }

    /// Journal one model call, then apply it to `router`: reward 1 on
    /// success, a failed trial with reward 0 otherwise.
    pub fn observe_model_call(
        &self,
        router: &CascadeRouter,
        model: &str,
        role: &str,
        success: bool,
        latency_ms: u64,
    ) {
        self.observe(
            router,
            model,
            model_call_context_vec(role, latency_ms),
            model_call_reward(success),
            success,
        );
    }

    /// Journal an observation, then apply it to `router`.
    ///
    /// When the WAL cannot be written the observation is still applied, and
    /// is then only as durable as the next snapshot save.
    pub fn observe(
        &self,
        router: &CascadeRouter,
        model_slug: &str,
        context_features: Vec<f64>,
        reward: f64,
        success: bool,
    ) {
        self.observe_weighted(router, model_slug, context_features, reward, success, 1.0);
    }

    /// Journal the settled outcome of a task that ran on the model the
    /// router picked, then apply it to `router`. A success earns the
    /// multi-objective reward at its cost and latency, and a failure 0,
    /// since its cost and latency bought nothing (bug-8da8ba). The outcome
    /// also moves `ctx`'s task category counts (bug-a83a6e). A Graph run
    /// records its routing outcomes through it (bug-dfb28f).
    pub fn observe_task_outcome(
        &self,
        router: &CascadeRouter,
        model_slug: &str,
        ctx: &RoutingContext,
        success: bool,
        cost_usd: f64,
        duration_ms: u64,
    ) {
        let outcome = TaskOutcome {
            success,
            cost_usd,
            duration_ms,
        };
        self.observe_weighted_task_outcome(router, model_slug, ctx, outcome, 1.0);
    }

    /// Journal the settled outcome of a task that ran on an operator's
    /// override, then apply it to `router` as
    /// [`CascadeRouter::record_override_outcome`] does: the reward of
    /// [`Self::observe_task_outcome`], at an override's dampened weight
    /// (bug-f68404). The category counts move in full, as for any outcome.
    pub fn observe_override_outcome(
        &self,
        router: &CascadeRouter,
        model_slug: &str,
        ctx: &RoutingContext,
        success: bool,
        cost_usd: f64,
        duration_ms: u64,
    ) {
        let outcome = TaskOutcome {
            success,
            cost_usd,
            duration_ms,
        };
        self.observe_weighted_task_outcome(
            router,
            model_slug,
            ctx,
            outcome,
            OVERRIDE_LEARNING_RATE,
        );
    }

    /// Journal a task's settled `outcome` on `model_slug` at `weight` (0.0 to
    /// 1.0) of a full observation, then apply it to `router` as
    /// [`CascadeRouter::record_weighted_outcome`] does: the reward of
    /// [`Self::observe_task_outcome`], a full confidence trial, and a
    /// `LinUCB` update scaled by `weight`. The category counts move in full,
    /// as for any outcome. A ladder rung's draw among its models credits its
    /// outcome so, at the draw's inverse-propensity weight (gap-51d2ca); a
    /// replay repeats the weight.
    pub fn observe_weighted_task_outcome(
        &self,
        router: &CascadeRouter,
        model_slug: &str,
        ctx: &RoutingContext,
        outcome: TaskOutcome,
        weight: f64,
    ) {
        let TaskOutcome {
            success,
            cost_usd,
            duration_ms,
        } = outcome;
        let reward = task_outcome_reward(success, cost_usd, duration_ms);
        let outcome = JournaledOutcome {
            reward,
            success,
            weight,
            category: Some(ctx.task_category),
        };
        self.journal_observation(router, model_slug, ctx.to_features(), outcome);
    }

    /// Journal the retraction of a success that a routing outcome credited
    /// to `model_slug`, then apply it to `router`
    /// ([`CascadeRouter::retract_success`], in `category`'s stats too): a
    /// later verdict relabeled the attempt a failure. Journaled as the
    /// outcome it undoes was, it survives a crash before the router is
    /// saved (bug-583e50).
    ///
    /// When the WAL cannot be written the retraction is still applied, and
    /// is then only as durable as the next snapshot save.
    pub fn retract_success(
        &self,
        router: &CascadeRouter,
        model_slug: &str,
        category: TaskCategory,
    ) {
        // An untracked model's outcome was not journaled, so neither is its
        // retraction.
        if router.model_index_for_slug(model_slug).is_none() {
            router.retract_success(model_slug, category);
            return;
        }
        let entry = WalEntry::SuccessRetraction {
            model_slug: model_slug.to_string(),
            category: Some(category),
            ts_ms: Utc::now().timestamp_millis(),
        };
        // Journaled and applied under the lock, as an observation is.
        let mut segment = self.segment.lock();
        if let Err(error) = wal::append_to_segment(&mut segment, &self.segments_dir, &entry) {
            tracing::warn!(
                dir = %self.segments_dir.display(),
                %error,
                "[wal] success retraction not journaled -- not durable until the next save"
            );
        }
        router.retract_success(model_slug, category);
    }

    /// Journal an observation that carries `weight` (0.0 to 1.0) of a full
    /// one, then apply it to `router`
    /// ([`CascadeRouter::observe_weighted_outcome`]).
    ///
    /// When the WAL cannot be written the observation is still applied, and
    /// is then only as durable as the next snapshot save.
    pub fn observe_weighted(
        &self,
        router: &CascadeRouter,
        model_slug: &str,
        context_features: Vec<f64>,
        reward: f64,
        success: bool,
        weight: f64,
    ) {
        let outcome = JournaledOutcome {
            reward,
            success,
            weight,
            category: None,
        };
        self.journal_observation(router, model_slug, context_features, outcome);
    }

    /// [`Self::observe_weighted`] for an outcome that also moves
    /// `outcome.category`'s per-category counts (bug-a6a3cd). Journaling and
    /// both updates happen under the journal's lock, so a save sees the
    /// counts with the journaled observation or neither, and a replay counts
    /// them once (bug-a83a6e).
    fn journal_observation(
        &self,
        router: &CascadeRouter,
        model_slug: &str,
        context_features: Vec<f64>,
        outcome: JournaledOutcome,
    ) {
        let JournaledOutcome {
            reward,
            success,
            weight,
            category,
        } = outcome;
        let Some(model_idx) = router.model_index_for_slug(model_slug) else {
            tracing::debug!("model {model_slug} not in cascade router slug list, skipping observe");
            // An untracked model's outcome is not journaled, but its category
            // counts still move (audit #84).
            if let Some(category) = category {
                router.record_category_outcome(model_slug, category, success);
            }
            return;
        };
        let weight = weight.clamp(0.0, 1.0);

        let entry = WalEntry::ModelCallObservation {
            id: uuid::Uuid::new_v4().to_string(),
            model_slug: model_slug.to_string(),
            context_features: context_features.clone(),
            model_idx: Some(model_idx),
            reward,
            success,
            weight,
            category,
            ts_ms: Utc::now().timestamp_millis(),
        };

        // Journal and apply under the lock, so `save` never truncates an
        // observation that the snapshot it writes does not hold. This is the
        // update `CascadeRouter::replay_weighted_observation` repeats on
        // replay.
        let mut segment = self.segment.lock();
        if let Err(error) = wal::append_to_segment(&mut segment, &self.segments_dir, &entry) {
            tracing::warn!(
                dir = %self.segments_dir.display(),
                %error,
                "[wal] model-call observation not journaled -- learning not durable this entry"
            );
        }
        router.observe_weighted_outcome(&context_features, model_idx, reward, success, weight);
        if let Some(category) = category {
            router.record_category_outcome(model_slug, category, success);
        }
    }

    /// Save `router` to the snapshot, then truncate the journal's segment:
    /// the snapshot holds its observations now.
    ///
    /// # Errors
    ///
    /// Returns an error when the snapshot cannot be written. The segment then
    /// keeps the observations, and [`load_recovered_router`] replays them if
    /// this writer is gone before a later save holds them.
    pub fn save(&self, router: &CascadeRouter) -> std::result::Result<(), LearnError> {
        let mut segment = self.segment.lock();
        router.save(&self.snapshot_path)?;
        truncate_segment(&mut segment);
        Ok(())
    }

    /// [`Self::save`] under guard (P21, 8136): the merge is proposed to the
    /// router's guarded store under the snapshot's lock, and a rollback
    /// writes the last-known-good version back, into the snapshot and into
    /// `router`. Decision 8103 runs it once per run, at the run's end.
    ///
    /// # Errors
    ///
    /// As [`crate::router_commit::save_guarded`]; the segment then keeps the
    /// observations, as after a failed [`Self::save`].
    pub fn save_guarded(
        &self,
        router: &CascadeRouter,
        guard: &RouterGuard,
    ) -> std::result::Result<CommitDecision, LearnError> {
        let mut segment = self.segment.lock();
        let decision = crate::router_commit::save_guarded(router, &self.snapshot_path, guard)?;
        truncate_segment(&mut segment);
        Ok(decision)
    }
}

/// Truncate a journal's segment once the snapshot holds its observations,
/// or a rollback dropped them.
fn truncate_segment(segment: &mut Option<WalSegment>) {
    if let Some(segment) = segment.as_mut()
        && let Err(error) = segment.truncate()
    {
        tracing::warn!(
            path = %segment.path().display(),
            %error,
            "[wal] segment not truncated -- a replay may count these observations twice"
        );
    }
}

/// Load the router saved at `snapshot_path` for `model_slugs`, once the
/// snapshot holds what the learning WAL beside it journaled but no snapshot
/// saved: the observations of writers that are gone, such as a Graph run
/// that crashed before it saved its router (bug-dfb28f). A live writer's
/// segment is left to that writer.
#[must_use]
pub fn load_recovered_router(snapshot_path: &Path, model_slugs: Vec<String>) -> CascadeRouter {
    if let Some(learn_dir) = snapshot_path.parent() {
        let mut paths = LearningPaths::under(learn_dir);
        paths.cascade_router_json = snapshot_path.to_path_buf();
        recover_wal(&paths);
    }
    CascadeRouter::load_or_new(snapshot_path, model_slugs)
}

/// Drop what the learning WAL beside the router saved at `snapshot_path`
/// journaled for the router and no snapshot saved, after a rollback put a
/// kept version back in `snapshot_path` (gap-775aa6). A crashed writer's
/// segment would otherwise replay those observations over the restored file
/// at the next [`load_recovered_router`]. The WAL's other entries are
/// replayed as a load replays them, and a live writer's segment is left to
/// that writer.
pub fn discard_unsaved_router_observations(snapshot_path: &Path) {
    if let Some(learn_dir) = snapshot_path.parent() {
        let mut paths = LearningPaths::under(learn_dir);
        paths.cascade_router_json = snapshot_path.to_path_buf();
        discard_router_wal(&paths);
    }
}

/// Save what the learning WAL beside `paths.cascade_router_json` holds but
/// no snapshot does yet. [`load_recovered_router`] calls it before it loads
/// the router.
///
/// The WAL is the shared `wal.jsonl` and the segments whose writers are gone.
/// A live writer's segment is left to that writer, which saves its entries
/// itself; replaying them as well would count them twice (bug-84de98).
/// Cascade observations are replayed by a router that tracks every model the
/// entries name, not the models the loader routes between, so a loader with
/// a narrower model list keeps the other models' entries (bug-7a2630); the
/// snapshot merge leaves the models it does not track alone. The WAL is
/// emptied only once the snapshots that hold its entries are saved.
///
/// No writer produces `CascadeObservation` or `ExperimentOutcome` entries; an
/// older WAL can hold them, and they are replayed with the rest.
fn recover_wal(paths: &LearningPaths) {
    replay_learning_wal(paths, true);
}

/// Empty the learning WAL of the router's observations without replaying
/// them, once a person has rolled the router back to a kept version
/// (gap-775aa6): replayed over the restored snapshot, a gone writer's
/// observations would undo the rollback. The WAL's other entries are
/// replayed as [`recover_wal`] replays them, and a live writer's segment is
/// left to that writer, whose next save merges only what it learns after.
fn discard_router_wal(paths: &LearningPaths) {
    replay_learning_wal(paths, false);
}

/// [`recover_wal`], replaying the router's observations or, without
/// `replay_router`, dropping them.
fn replay_learning_wal(paths: &LearningPaths, replay_router: bool) {
    let mut entries = wal::replay_wal(&paths.wal_jsonl).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "[wal] shared WAL unreadable -- leaving it");
        Vec::new()
    });
    let shared_entries = entries.len();
    let orphans = wal::orphaned_segments(&paths.wal_segments_dir).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "[wal] segment scan failed -- replaying the shared WAL only");
        Vec::new()
    });
    for orphan in &orphans {
        entries.extend(orphan.entries().iter().cloned());
    }

    if !entries.is_empty() {
        tracing::info!(entries = entries.len(), "[wal] replaying learning WAL");
        let cascade_saved =
            !replay_router || save_recovered_observations(&paths.cascade_router_json, &entries);
        let experiments_saved =
            save_recovered_experiment_outcomes(&paths.experiments_json, &entries);
        if !(cascade_saved && experiments_saved) {
            tracing::warn!(
                "[wal] retaining entries because one or more replay snapshots did not commit"
            );
            return;
        }
    }
    if shared_entries > 0
        && let Err(e) = wal::truncate_wal(&paths.wal_jsonl)
    {
        tracing::warn!(error = %e, "[wal] truncate after replay failed");
    }
    for orphan in orphans {
        if let Err(e) = orphan.remove() {
            tracing::warn!(error = %e, "[wal] replayed segment not removed");
        }
    }
}

/// A cascade router update journaled in the WAL.
enum RecoveredUpdate<'a> {
    /// An observation.
    Observation(RecoveredObservation<'a>),
    /// A success that a hindsight relabel retracted from the model's
    /// confidence stats (bug-583e50), and from `category`'s counts when the
    /// entry names one (bug-a6a3cd).
    Retraction {
        model_slug: &'a str,
        category: Option<TaskCategory>,
    },
}

impl<'a> RecoveredUpdate<'a> {
    /// The model the update is for.
    fn model_slug(&self) -> &'a str {
        match self {
            Self::Observation(observation) => observation.model_slug,
            Self::Retraction { model_slug, .. } => model_slug,
        }
    }
}

/// A cascade observation journaled in the WAL.
struct RecoveredObservation<'a> {
    model_slug: &'a str,
    context_features: &'a [f64],
    reward: f64,
    success: bool,
    /// Share of a full observation its `LinUCB` update carried.
    weight: f64,
    /// Task category whose per-category counts it moved too (bug-a6a3cd).
    category: Option<TaskCategory>,
}

/// The cascade router update `entry` journals, unless a saved snapshot
/// already holds it.
fn recovered_update<'a>(
    entry: &'a WalEntry,
    folded: &HashSet<&str>,
) -> Option<RecoveredUpdate<'a>> {
    // A retraction undoes a success replayed before it, or one that the
    // snapshot holds already.
    if let WalEntry::SuccessRetraction {
        model_slug,
        category,
        ..
    } = entry
    {
        return Some(RecoveredUpdate::Retraction {
            model_slug,
            category: *category,
        });
    }
    recovered_observation(entry, folded).map(RecoveredUpdate::Observation)
}

/// The cascade observation `entry` journals, unless a saved snapshot already
/// holds it.
fn recovered_observation<'a>(
    entry: &'a WalEntry,
    folded: &HashSet<&str>,
) -> Option<RecoveredObservation<'a>> {
    match entry {
        WalEntry::CascadeObservation {
            model_slug,
            context_features,
            reward,
            success,
            category,
            ..
        } => Some(RecoveredObservation {
            model_slug,
            context_features,
            reward: *reward,
            success: *success,
            weight: 1.0,
            category: *category,
        }),
        // A model-call surface or a Graph run journaled this observation,
        // but no saved snapshot contains it (find-0dc1d5, bug-dfb28f).
        WalEntry::ModelCallObservation {
            id,
            model_slug,
            context_features,
            reward,
            success,
            weight,
            category,
            ..
        } if !folded.contains(id.as_str()) => Some(RecoveredObservation {
            model_slug,
            context_features,
            reward: *reward,
            success: *success,
            weight: *weight,
            category: *category,
        }),
        _ => None,
    }
}

/// Replay the cascade router updates in `entries`, in order, into the
/// snapshot at `snapshot_path`, and report whether the snapshot now holds
/// them.
///
/// The replaying router tracks exactly the models the entries name, so no
/// entry is skipped as an unknown model (bug-7a2630).
fn save_recovered_observations(snapshot_path: &Path, entries: &[WalEntry]) -> bool {
    let folded = wal::folded_model_call_ids(entries);
    let updates = entries
        .iter()
        .filter_map(|entry| recovered_update(entry, &folded))
        .collect::<Vec<_>>();
    let mut models: Vec<String> = Vec::new();
    for update in &updates {
        if !models.iter().any(|model| model == update.model_slug()) {
            models.push(update.model_slug().to_string());
        }
    }
    if models.is_empty() {
        return true;
    }

    let router = CascadeRouter::load_or_new(snapshot_path, models);
    for update in &updates {
        let observation = match update {
            RecoveredUpdate::Observation(observation) => observation,
            RecoveredUpdate::Retraction {
                model_slug,
                category: Some(category),
            } => {
                router.retract_success(model_slug, *category);
                continue;
            }
            RecoveredUpdate::Retraction {
                model_slug,
                category: None,
            } => {
                router.replay_retraction(model_slug);
                continue;
            }
        };
        let Some(model_idx) = router.model_index_for_slug(observation.model_slug) else {
            continue;
        };
        router.replay_weighted_observation(
            observation.model_slug,
            observation.context_features,
            model_idx,
            observation.reward,
            observation.success,
            observation.weight,
        );
        if let Some(category) = observation.category {
            router.record_category_outcome(observation.model_slug, category, observation.success);
        }
    }
    match router.save(snapshot_path) {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(error = %e, "[wal] cascade-router snapshot after replay failed");
            false
        }
    }
}

/// Replay the prompt experiment outcomes in `entries` into the store at
/// `experiments_path`, and report whether the store now holds them.
fn save_recovered_experiment_outcomes(experiments_path: &Path, entries: &[WalEntry]) -> bool {
    let outcomes = entries
        .iter()
        .filter_map(|entry| match entry {
            WalEntry::ExperimentOutcome {
                variant_id,
                success,
                ..
            } => Some((variant_id.as_str(), *success)),
            _ => None,
        })
        .collect::<Vec<_>>();
    if outcomes.is_empty() {
        return true;
    }
    match ExperimentStore::transaction(experiments_path, |latest| {
        // Legacy WAL records predate attempt/experiment scoping. Preserve
        // their historical global lookup during replay; new assignments
        // settle through the scoped attempt API.
        for (variant_id, success) in &outcomes {
            latest.replay_outcome(variant_id, *success);
        }
        Ok(())
    }) {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(error = %e, "[wal] experiment transaction after replay failed");
            false
        }
    }
}

/// A settled task's routing reward: the multi-objective reward of a success
/// at its cost and latency, and 0 for a failure, whose cost and latency
/// bought nothing (bug-8da8ba).
fn task_outcome_reward(success: bool, cost_usd: f64, duration_ms: u64) -> f64 {
    let (cost, latency) = normalized_cost_and_latency(cost_usd, duration_ms);
    let reward = compute_routing_reward_with_weights(1.0, cost, latency, &RewardWeights::default());
    outcome_reward(success, reward)
}

fn model_call_reward(success: bool) -> f64 {
    if success { 1.0 } else { 0.0 }
}

fn model_call_context_vec(role: &str, latency_ms: u64) -> Vec<f64> {
    let role_feature = simple_role_hash(role);
    let latency_feature = (latency_ms as f64 / 60_000.0).min(1.0);
    let mut context_vec = vec![0.0; CONTEXT_DIM];

    context_vec[0] = role_feature;
    context_vec[1] = latency_feature;
    context_vec[16] = 1.0;

    context_vec
}

fn simple_role_hash(role: &str) -> f64 {
    let hash: u32 = role.bytes().fold(0u32, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(u32::from(b))
    });
    f64::from(hash % 1000) / 1000.0
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use roko_core::foundation::{FeedbackEvent, FeedbackSink};
    use tempfile::tempdir;

    use super::{ModelCallFeedback, ModelCallFeedbackRecorder, ModelCallJournal};
    use crate::cascade_router::CascadeRouter;
    use crate::feedback_service::FeedbackService;
    use crate::model_router::RoutingContext;
    use crate::wal::replay_wal;

    fn model_call(model: &str, success: bool) -> FeedbackEvent {
        FeedbackEvent::ModelCall {
            run_id: None,
            request_id: None,
            prompt_section_ids: Vec::new(),
            knowledge_ids: Vec::new(),
            model: Some(model.to_string()),
            provider: None,
            token_usage: None,
            cost: None,
            role: "implementer".to_string(),
            input_tokens: 100,
            output_tokens: 20,
            cost_usd: 0.01,
            latency_ms: 1_500,
            success,
            error_class: None,
            model_reported: None,
            attempt_key: None,
            cache_hit: false,
        }
    }

    /// The router a process that starts after the writers above loads: the
    /// snapshot under `learn_dir`, once it holds what a writer that is gone
    /// journaled ([`super::load_recovered_router`]).
    fn reopen(learn_dir: &Path, models: Vec<String>) -> CascadeRouter {
        super::load_recovered_router(&learn_dir.join("cascade-router.json"), models)
    }

    /// Entries journaled in the WAL segments under `learn_dir`, whether their
    /// writers live or not.
    fn journaled_entries(learn_dir: &Path) -> usize {
        let Ok(listing) = std::fs::read_dir(learn_dir.join(crate::wal::SEGMENTS_DIR)) else {
            return 0;
        };
        listing
            .map(|segment| {
                let path = segment.expect("segment").path();
                replay_wal(&path).expect("read segment").len()
            })
            .sum()
    }

    #[tokio::test]
    async fn model_call_observation_replayed_from_wal() {
        // find-0dc1d5: Path B observations that no saved snapshot contains
        // (the process died before saving) are replayed from the WAL.
        let tmp = tempdir().expect("tempdir");
        let learn_dir = tmp.path().join("learn");
        std::fs::create_dir_all(&learn_dir).expect("learn dir");
        let models = vec!["model-a".to_string(), "model-b".to_string()];
        {
            let router = Arc::new(CascadeRouter::new(models.clone()));
            let journal = Arc::new(ModelCallJournal::for_learn_dir(&learn_dir));
            let service = FeedbackService::new(learn_dir.clone())
                .with_cascade_router(Arc::clone(&router))
                .with_cascade_journal(journal);
            service
                .record(model_call("model-a", false))
                .await
                .expect("record failed call");
            service
                .record(model_call("model-b", true))
                .await
                .expect("record successful call");
            assert_eq!(router.total_observations(), 2, "applied in memory");
        }

        let router = reopen(&learn_dir, models);
        assert_eq!(router.total_observations(), 2);
        let confidence = router.confidence_snapshot();
        assert_eq!(confidence["model-a"], (1, 0));
        assert_eq!(confidence["model-b"], (1, 1));
        assert_eq!(
            journaled_entries(&learn_dir),
            0,
            "the replayed segment is removed once the snapshot holds it"
        );
    }

    #[tokio::test]
    async fn model_call_observation_replayed_from_wal_only_until_folded() {
        // find-0dc1d5: once a saved snapshot contains an observation, the
        // save drops it from the journal, so a replay cannot count it twice.
        let tmp = tempdir().expect("tempdir");
        let learn_dir = tmp.path().join("learn");
        let models = vec!["model-a".to_string()];
        let router = CascadeRouter::new(models.clone());
        let journal = ModelCallJournal::for_learn_dir(&learn_dir);

        journal.observe_model_call(&router, "model-a", "implementer", true, 1_000);
        journal.save(&router).expect("save snapshot");
        journal.observe_model_call(&router, "model-a", "implementer", false, 1_000);
        // The process dies before the failure reaches a snapshot.
        drop(journal);

        let reloaded = reopen(&learn_dir, models);
        assert_eq!(reloaded.total_observations(), 2);
        assert_eq!(reloaded.confidence_snapshot()["model-a"], (2, 1));
    }

    /// find-ae87a1: the journal writes a model's index only where the
    /// writing router tracks the model. An untracked model's call is not
    /// journaled, so no entry credits it index 0; an entry with no index
    /// leaves the field out, and an older entry's index still parses.
    #[test]
    fn wal_records_no_model_index_for_an_unknown_slug() {
        use crate::wal::WalEntry;

        let tmp = tempdir().expect("tempdir");
        let learn_dir = tmp.path().join("learn");
        let router = CascadeRouter::new(vec!["model-a".to_string(), "model-b".to_string()]);
        let journal = ModelCallJournal::for_learn_dir(&learn_dir);

        journal.observe_model_call(&router, "model-untracked", "implementer", true, 1_000);
        journal.observe_model_call(&router, "model-b", "implementer", true, 1_000);

        let segments = std::fs::read_dir(learn_dir.join(crate::wal::SEGMENTS_DIR)).expect("wal");
        let entries: Vec<WalEntry> = segments
            .flat_map(|segment| replay_wal(&segment.expect("segment").path()).expect("read"))
            .collect();
        let [
            WalEntry::ModelCallObservation {
                model_slug,
                model_idx,
                ..
            },
        ] = entries.as_slice()
        else {
            panic!("one model-call observation, for model-b: {entries:?}");
        };
        assert_eq!(model_slug, "model-b");
        assert!(model_idx.is_some());
        assert_eq!(*model_idx, router.model_index_for_slug("model-b"));

        let unindexed = WalEntry::ModelCallObservation {
            id: "obs-unindexed".to_string(),
            model_slug: "model-c".to_string(),
            context_features: Vec::new(),
            model_idx: None,
            reward: 1.0,
            success: true,
            weight: 1.0,
            category: None,
            ts_ms: 1,
        };
        let line = serde_json::to_string(&unindexed).expect("serialize");
        assert!(!line.contains("model_idx"), "{line}");
        let old = r#"{"kind":"cascade_observation","model_slug":"model-a","context_features":[],"model_idx":0,"reward":1.0,"success":true,"ts_ms":1}"#;
        let WalEntry::CascadeObservation { model_idx, .. } =
            serde_json::from_str(old).expect("an older entry parses")
        else {
            panic!("a cascade observation");
        };
        assert_eq!(model_idx, Some(0));
    }

    #[tokio::test]
    async fn retraction_survives_a_crash() {
        // bug-583e50: a run retracts, after a hindsight relabel, a success
        // an earlier run saved, then dies before it saves its router. The
        // journal replays the retraction after the run's failure, and the
        // snapshot keeps it, though it holds fewer successes than before.
        let tmp = tempdir().expect("tempdir");
        let learn_dir = tmp.path().join("learn");
        let models = vec!["model-a".to_string()];
        let ctx = RoutingContext::default();
        {
            let router = CascadeRouter::new(models.clone());
            let journal = ModelCallJournal::for_learn_dir(&learn_dir);
            journal.observe_task_outcome(&router, "model-a", &ctx, true, 0.02, 30_000);
            journal.save(&router).expect("the earlier run saves");
        }
        {
            let journal = ModelCallJournal::for_learn_dir(&learn_dir);
            let router = CascadeRouter::load_or_new(journal.snapshot_path(), models.clone());
            // A later attempt fails and is blamed on the success.
            journal.observe_task_outcome(&router, "model-a", &ctx, false, 0.02, 30_000);
            journal.retract_success(&router, "model-a", ctx.task_category);
            assert_eq!(router.confidence_snapshot()["model-a"], (2, 0));
            // The run dies before it saves its router.
        }

        let reloaded = reopen(&learn_dir, models);
        assert_eq!(reloaded.confidence_snapshot()["model-a"], (2, 0));
        assert_eq!(
            journaled_entries(&learn_dir),
            0,
            "the replayed segment is removed"
        );
    }

    #[tokio::test]
    async fn journaled_category_counts_survive_a_crash() {
        // bug-a6a3cd: a Graph run's routing outcome moves its task category's
        // counts, and so does a hindsight retraction. The journal names the
        // category, so the replay after a crash moves them as the run did.
        let tmp = tempdir().expect("tempdir");
        let learn_dir = tmp.path().join("learn");
        let models = vec!["model-a".to_string()];
        let ctx = RoutingContext::default();
        let category = ctx.task_category;
        let key = ("model-a".to_string(), category.label().to_string());
        {
            let router = CascadeRouter::new(models.clone());
            let journal = ModelCallJournal::for_learn_dir(&learn_dir);
            journal.observe_task_outcome(&router, "model-a", &ctx, true, 0.02, 30_000);
            journal.save(&router).expect("the earlier run saves");
        }
        {
            let journal = ModelCallJournal::for_learn_dir(&learn_dir);
            let router = CascadeRouter::load_or_new(journal.snapshot_path(), models.clone());
            journal.observe_task_outcome(&router, "model-a", &ctx, false, 0.02, 30_000);
            journal.retract_success(&router, "model-a", category);
            assert_eq!(router.category_stats_snapshot()[&key], (2, 0));
            // The run dies before it saves its router.
        }

        let reloaded = reopen(&learn_dir, models);
        assert_eq!(reloaded.category_stats_snapshot()[&key], (2, 0));
    }

    #[tokio::test]
    async fn category_counted_once_across_a_save() {
        // bug-a83a6e: the journal moves a task outcome's category counts under
        // its lock, with the observation. A save therefore holds both or
        // neither, and the replay after a crash counts each outcome once.
        let tmp = tempdir().expect("tempdir");
        let learn_dir = tmp.path().join("learn");
        let models = vec!["model-a".to_string()];
        let ctx = RoutingContext::default();
        let key = ("model-a".to_string(), ctx.task_category.label().to_string());
        {
            let router = CascadeRouter::new(models.clone());
            let journal = ModelCallJournal::for_learn_dir(&learn_dir);
            journal.observe_task_outcome(&router, "model-a", &ctx, true, 0.02, 30_000);
            assert_eq!(
                router.category_stats_snapshot()[&key],
                (1, 1),
                "the journal moves the category counts itself"
            );
            journal.save(&router).expect("save");
            journal.observe_override_outcome(&router, "model-a", &ctx, false, 0.02, 30_000);
            // The run dies before it saves again.
        }

        let reloaded = reopen(&learn_dir, models);
        assert_eq!(reloaded.category_stats_snapshot()[&key], (2, 1));
        assert_eq!(reloaded.confidence_snapshot()["model-a"], (2, 1));
    }

    #[tokio::test]
    async fn a_running_writers_unsaved_observations_are_counted_once() {
        // bug-84de98: an opener leaves a live writer's journaled observations
        // to that writer, which saves them once.
        let tmp = tempdir().expect("tempdir");
        let learn_dir = tmp.path().join("learn");
        let models = vec!["model-a".to_string()];
        let router = CascadeRouter::new(models.clone());
        let journal = ModelCallJournal::for_learn_dir(&learn_dir);
        journal.observe_model_call(&router, "model-a", "implementer", true, 1_000);
        journal.observe_model_call(&router, "model-a", "implementer", false, 1_000);

        // Another process opens its learning runtime while the writer runs.
        let opener = reopen(&learn_dir, models.clone());
        assert_eq!(
            opener.total_observations(),
            0,
            "a live writer's entries are its own to save"
        );
        drop(opener);

        journal.save(&router).expect("the writer saves");
        drop(journal);
        let after = reopen(&learn_dir, models);
        assert_eq!(after.total_observations(), 2);
        let confidence = after.confidence_snapshot();
        assert_eq!(confidence["model-a"], (2, 1));
    }

    #[test]
    fn the_wal_is_truncated_after_every_save() {
        // bug-7a2630: a long-lived writer such as serve truncates its segment
        // after every save, so the WAL stays bounded while it runs.
        let tmp = tempdir().expect("tempdir");
        let learn_dir = tmp.path().join("learn");
        let router = CascadeRouter::new(vec!["model-a".to_string()]);
        let journal = ModelCallJournal::for_learn_dir(&learn_dir);
        for round in 1..=3 {
            journal.observe_model_call(&router, "model-a", "implementer", true, 1_000);
            journal.observe_model_call(&router, "model-a", "implementer", false, 1_000);
            assert_eq!(
                journaled_entries(&learn_dir),
                2,
                "round {round}: journaled until saved"
            );
            journal.save(&router).expect("save");
            assert_eq!(
                journaled_entries(&learn_dir),
                0,
                "round {round}: the save truncates the segment"
            );
        }
        let saved =
            CascadeRouter::load_or_new(journal.snapshot_path(), vec!["model-a".to_string()]);
        assert_eq!(saved.confidence_snapshot()["model-a"], (6, 3));
    }

    #[tokio::test]
    async fn wal_replay_keeps_entries_for_untracked_models() {
        // bug-7a2630: an opener that tracks fewer models than the WAL names
        // still saves every entry, so a wider router later sees them all.
        let tmp = tempdir().expect("tempdir");
        let learn_dir = tmp.path().join("learn");
        let models = vec!["model-a".to_string(), "model-b".to_string()];
        {
            let router = CascadeRouter::new(models.clone());
            let journal = ModelCallJournal::for_learn_dir(&learn_dir);
            journal.observe_model_call(&router, "model-a", "implementer", true, 1_000);
            journal.observe_model_call(&router, "model-b", "implementer", false, 1_000);
            // The writer dies before it saves.
        }

        let narrow = reopen(&learn_dir, vec!["model-a".to_string()]);
        let narrow_confidence = narrow.confidence_snapshot();
        assert_eq!(narrow_confidence["model-a"], (1, 1));
        drop(narrow);

        let wide = reopen(&learn_dir, models);
        let confidence = wide.confidence_snapshot();
        assert_eq!(confidence["model-a"], (1, 1));
        assert_eq!(
            confidence["model-b"],
            (1, 0),
            "the narrower opener kept model-b's entry"
        );
        assert_eq!(wide.total_observations(), 2);
    }

    #[test]
    fn a_shared_wal_of_cascade_observations_is_replayed_once() {
        // No writer produces `CascadeObservation` entries, but a shared
        // `wal.jsonl` from before per-writer segments can hold them: the
        // first load replays them into the snapshot and empties the WAL.
        use crate::wal::{WalEntry, WalWriter};

        let tmp = tempdir().expect("tempdir");
        let learn_dir = tmp.path().join("learn");
        std::fs::create_dir_all(&learn_dir).expect("learn dir");
        let wal_path = learn_dir.join("wal.jsonl");
        {
            let mut writer = WalWriter::open(&wal_path).expect("open the shared WAL");
            for i in 0..5_i64 {
                writer
                    .append(&WalEntry::CascadeObservation {
                        model_slug: "claude-sonnet-4-5".into(),
                        context_features: vec![0.0; 18],
                        model_idx: Some(0),
                        reward: 0.8,
                        success: i % 2 == 0,
                        category: None,
                        ts_ms: 1000 + i,
                    })
                    .expect("append");
            }
        }

        let models = || vec!["claude-sonnet-4-5".to_string()];
        let router = reopen(&learn_dir, models());
        assert_eq!(router.total_observations(), 5);
        assert_eq!(router.confidence_snapshot()["claude-sonnet-4-5"], (5, 3));
        assert_eq!(
            WalWriter::open(&wal_path).expect("reopen").entry_count(),
            0,
            "the replayed WAL is emptied"
        );
        assert_eq!(reopen(&learn_dir, models()).total_observations(), 5);
    }

    #[test]
    fn a_recorder_routes_with_what_a_crashed_writer_journaled() {
        // bug-8a78e1: chat, the vision loop and serve's template dispatch
        // build their recorder's router from the snapshot once it holds a
        // crashed writer's journal.
        let tmp = tempdir().expect("tempdir");
        let learn_dir = tmp.path().join("learn");
        let models = vec!["model-a".to_string()];
        {
            let router = CascadeRouter::new(models.clone());
            let journal = ModelCallJournal::for_learn_dir(&learn_dir);
            journal.observe_model_call(&router, "model-a", "implementer", true, 1_000);
            // The writer dies before it saves.
        }

        let recorder = ModelCallFeedbackRecorder::from_learn_dir(learn_dir.clone(), models);
        let router = recorder
            .cascade_router
            .as_ref()
            .expect("the recorder's router");
        assert_eq!(router.confidence_snapshot()["model-a"], (1, 1));
        assert_eq!(journaled_entries(&learn_dir), 0, "the journal was replayed");
    }

    #[tokio::test]
    async fn recorder_writes_feedback_health_and_cascade_router() {
        let tmp = tempdir().expect("tempdir");
        let recorder =
            ModelCallFeedbackRecorder::from_workdir(tmp.path(), vec!["model-slug".to_string()]);

        recorder
            .record(ModelCallFeedback {
                run_id: None,
                request_id: Some("request-1".to_string()),
                prompt_section_ids: Vec::new(),
                knowledge_ids: Vec::new(),
                model: "model-slug".to_string(),
                provider: "provider-id".to_string(),
                role: "test_role".to_string(),
                input_tokens: 12,
                output_tokens: 34,
                cost_usd: 0.056,
                latency_ms: 789,
                success: true,
                provider_success: None,
                error_class: None,
                model_reported: None,
                attempt_key: None,
            })
            .await
            .expect("record feedback");

        let learn_dir = tmp.path().join(".roko/learn");
        let efficiency =
            std::fs::read_to_string(learn_dir.join("efficiency.jsonl")).expect("efficiency");
        assert!(efficiency.contains("\"kind\":\"model_call\""));
        assert!(efficiency.contains("\"model\":\"model-slug\""));
        assert!(efficiency.contains("\"provider\":\"provider-id\""));

        let provider_health =
            std::fs::read_to_string(learn_dir.join("provider-health.json")).expect("health");
        assert!(provider_health.contains("provider_id"));

        let cascade =
            std::fs::read_to_string(learn_dir.join("cascade-router.json")).expect("cascade");
        assert!(cascade.contains("model-slug"));
    }

    /// bug-c3c2dc: recorders that write one provider's outcomes at once, as
    /// agent exec, chat and Graph dispatch do from their own processes, each
    /// count; a refused request is not recorded.
    #[test]
    fn concurrent_recorders_count_every_outcome() {
        use crate::provider_health::{CircuitState, ErrorClass, ProviderHealthRegistry};

        let tmp = tempdir().expect("tempdir");
        let learn_dir = tmp.path().join(".roko/learn");
        let recorders: Vec<_> = (0..8)
            .map(|_| {
                let learn_dir = learn_dir.clone();
                std::thread::spawn(move || {
                    for _ in 0..5 {
                        super::record_provider_outcome_at(
                            &learn_dir,
                            "provider-x",
                            false,
                            ErrorClass::Timeout,
                        )
                        .expect("record a failure");
                    }
                })
            })
            .collect();
        for recorder in recorders {
            recorder.join().expect("a recorder");
        }
        super::record_provider_outcome_at(&learn_dir, "provider-x", false, ErrorClass::Refused)
            .expect("a refusal is not recorded");

        let saved = ProviderHealthRegistry::load_or_new(&learn_dir.join("provider-health.json"))
            .get("provider_x");
        assert_eq!(saved.total_requests, 40, "{saved:?}");
        assert_eq!(saved.consecutive_failures, 40, "{saved:?}");
        assert_eq!(saved.state, CircuitState::Open);
    }
}
