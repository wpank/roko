//! Capture episodes: what a call made outside a Graph run records about
//! itself.
//!
//! A capture is a model call, or a search API request, that no Graph run
//! made: `roko research`, plan writing (`roko plan generate`, `roko run
//! --plan`), agent exec (`roko_cli::agent_exec::persist_capture_episode`)
//! and `roko bench`'s proxy instances. No check settles it; its caller sets
//! the episode's `success`. [`LearningRuntime`] therefore records only what a
//! capture can know:
//!
//! - the episode, in `.roko/episodes.jsonl`, and the records derived from it
//!   for the query surfaces: its efficiency summary, gate outcomes, retry
//!   outcome, knowledge seed and provider/model outcome;
//! - its cost, in `costs.jsonl`, and for bench its efficiency event.
//!
//! Its caller records the provider's health, since it has the failure's text
//! to classify (`roko_cli::learning_helpers::record_persisted_provider_outcome`),
//! and may install an episode-completion hook: the capture path distils the
//! episode there, when `[learning] distill_ungated` allows it.
//!
//! A capture updates no learned state. The cascade router, the prompt
//! experiments, skills, playbooks and their rules, post-gate reflections,
//! section effectiveness and latency stats are written from settled verdicts
//! on the Graph path, or by nothing (find-e6f156, the lead's decision of
//! 2026-12-11). The crate doc names each `.roko/learn` store's writer.
//!
//! The affect appraisal that stamps each episode (`pad`,
//! `affect_confidence`) belongs to the daimon feature and keeps that
//! feature's rule: an attempt with a learning label moves the affect state,
//! and every episode carries the state it reads.
//!
//! The sub-modules:
//!
//! - [`records`]: durable JSONL schemas, the path layout and the error type.
//! - [`episode_helpers`]: pure extractors that pull typed values from episode metadata.
//! - [`persistence`]: async JSONL append/read, project snapshot readers, and query filters.
//! - [`cfactor_snapshot`]: C-Factor sub-score computation from episodes and knowledge records.

// ── Sub-modules ───────────────────────────────────────────────────────

pub mod cfactor_snapshot;
pub mod episode_helpers;
pub mod persistence;
pub mod records;

// ── Re-exports (the flat public API) ──────────────────────────────────

pub use cfactor_snapshot::refresh_cfactor_snapshot;
pub use persistence::{
    ProjectLearningSnapshot, project_episode_paths, read_efficiency_events,
    read_efficiency_summaries, read_gate_outcomes, read_knowledge_seeds,
    read_project_efficiency_events, read_project_episodes_lossy, read_project_learning_snapshot,
    read_project_runtime_feedback_snapshot, read_retry_outcomes, read_runtime_feedback_snapshot,
    resolve_project_episode_path,
};
pub use records::{
    ApplyStatus, ArtifactValidationReport, CompletedRunInput, EfficiencyScope,
    EfficiencySummaryRecord, GateOutcomeRecord, GenerationOutcome, GenerationSourceCheck,
    GenerationSourceChecks, GenerationSpecQuality, KnowledgeSeedEvidence, KnowledgeSeedRecord,
    LearningPaths, LearningRuntimeError, LearningUpdate, RUNTIME_FEEDBACK_SCHEMA_VERSION,
    RetryOutcomeRecord, RetryOutcomeStatus, RuntimeFeedbackQuery, RuntimeFeedbackSnapshot,
    RuntimeFeedbackWrite,
};

// ── Internal imports ──────────────────────────────────────────────────

use std::path::{Path, PathBuf};
use std::sync::Arc;

use roko_daimon::{AffectEngine as _, AffectEvent, DaimonState, queue_wait_arousal};

use crate::costs_log::CostsLog;
use crate::efficiency::AgentEfficiencyEvent;
use crate::episode_logger::{Episode, EpisodeLogger};
use crate::provider_model_outcome::{ProviderModelOutcomeRecord, ProviderModelOutcomeStore};

use episode_helpers::{
    GateCounts as GateCountsInner, backfill_gate_counts, derive_cost_record, extra_bool,
    gate_counts_from_episode,
};
use persistence::append_jsonl_record;

type EpisodeCompletionHook = Arc<dyn Fn(Episode) + Send + Sync>;

/// Where a recorder whose learning root is `learn_root` keeps its affect
/// state: a project's `.roko/daimon/affect.json`, beside its `.roko/learn`,
/// or `daimon/affect.json` inside any other root
/// ([`LearningPaths::under`]), so that a recorder opened on a directory of
/// its own writes nothing outside it (bug-d5cddf).
fn affect_state_path(learn_root: &Path) -> PathBuf {
    let roko_dir = learn_root
        .parent()
        .filter(|parent| {
            learn_root.file_name() == Some(std::ffi::OsStr::new("learn"))
                && parent.file_name() == Some(std::ffi::OsStr::new(".roko"))
        })
        .unwrap_or(learn_root);
    roko_dir.join("daimon").join("affect.json")
}

// ── LearningRuntime ───────────────────────────────────────────────────

/// The capture path's recorder: it appends a capture's episode, the records
/// derived from it and its cost, and updates no learned state (see the
/// module doc).
pub struct LearningRuntime {
    paths: LearningPaths,
    episode_logger: EpisodeLogger,
    costs_log: CostsLog,
    provider_model_outcomes: ProviderModelOutcomeStore,
    affect_engine: parking_lot::Mutex<DaimonState>,
    episode_completion_hook: Option<EpisodeCompletionHook>,
}

impl LearningRuntime {
    /// Open a recorder that writes under `paths`.
    ///
    /// # Errors
    ///
    /// Returns an error if a directory or log cannot be created.
    pub async fn open(paths: LearningPaths) -> Result<Self, LearningRuntimeError> {
        tokio::fs::create_dir_all(&paths.root).await?;
        let affect_path = affect_state_path(&paths.root);
        if let Some(parent) = affect_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let episode_logger = EpisodeLogger::new(&paths.episodes_jsonl);
        let costs_log = CostsLog::open_creating(&paths.costs_jsonl).await?;
        let provider_model_outcomes =
            ProviderModelOutcomeStore::open_creating(&paths.provider_model_outcomes_jsonl).await?;

        Ok(Self {
            paths,
            episode_logger,
            costs_log,
            provider_model_outcomes,
            affect_engine: parking_lot::Mutex::new(DaimonState::load_or_new(&affect_path)),
            episode_completion_hook: None,
        })
    }

    /// Open a recorder with the default path layout under `root`.
    ///
    /// # Errors
    ///
    /// As [`Self::open`].
    pub async fn open_under(root: impl Into<PathBuf>) -> Result<Self, LearningRuntimeError> {
        Self::open(LearningPaths::for_runtime_root(root)).await
    }

    /// Open the recorder for a project, writing episodes only to the
    /// canonical root `.roko/episodes.jsonl` log.
    ///
    /// # Errors
    ///
    /// Returns an error if the project layout cannot be created, or as
    /// [`Self::open`].
    pub async fn open_for_project(workdir: impl AsRef<Path>) -> Result<Self, LearningRuntimeError> {
        let workdir = workdir.as_ref();
        roko_fs::RokoLayout::for_project(workdir)
            .ensure_dirs()
            .await?;
        Self::open(LearningPaths::for_project(workdir)).await
    }

    /// Borrow configured paths.
    #[must_use]
    pub const fn paths(&self) -> &LearningPaths {
        &self.paths
    }

    /// Install a callback that runs after a completed episode is
    /// persisted.
    ///
    /// The callback is synchronous so it can enqueue background work
    /// without holding up the recorder.
    pub fn set_episode_completion_hook<F>(&mut self, hook: F)
    where
        F: Fn(Episode) + Send + Sync + 'static,
    {
        self.episode_completion_hook = Some(Arc::new(hook));
    }

    /// Append an efficiency event to `efficiency.jsonl`, with its summary
    /// and its provider/model outcome.
    ///
    /// # Errors
    ///
    /// Returns an error on serialization or write failure.
    pub async fn append_efficiency_event(
        &self,
        event: &AgentEfficiencyEvent,
    ) -> Result<(), LearningRuntimeError> {
        append_jsonl_record(&self.paths.efficiency_jsonl, event).await?;
        let summary = EfficiencySummaryRecord::from_efficiency_event(event, EfficiencyScope::Turn);
        append_jsonl_record(&self.paths.efficiency_summaries_jsonl, &summary).await?;
        if let Some(outcome) = ProviderModelOutcomeRecord::from_efficiency_event(event) {
            self.provider_model_outcomes.append(&outcome).await?;
        }
        Ok(())
    }

    /// Persist one capture: its episode, the records derived from it, and its
    /// cost.
    ///
    /// An episode whose gates all skipped is a blocked attempt, not a pass:
    /// it is logged as failed, with `all gates skipped` unless it names a
    /// reason of its own.
    ///
    /// # Errors
    ///
    /// Returns an error when the episode or one of its records cannot be
    /// appended.
    pub async fn record_completed_run(
        &self,
        mut input: CompletedRunInput,
    ) -> Result<LearningUpdate, LearningRuntimeError> {
        let mut update = LearningUpdate::default();

        let gate_counts = gate_counts_from_episode(&input.episode);
        let skip_only = gate_counts.is_some_and(GateCountsInner::has_only_skipped);
        if let Some(counts) = gate_counts {
            backfill_gate_counts(&mut input.episode, counts);
        }
        if skip_only {
            input.episode.success = false;
            if input
                .episode
                .failure_reason
                .as_ref()
                .is_none_or(|reason| reason.trim().is_empty())
            {
                input.episode.failure_reason = Some("all gates skipped".to_string());
            }
            input.episode.extra.insert(
                "provider_model_outcome_status".to_string(),
                serde_json::json!("blocked"),
            );
        }

        input.episode.attach_all_fingerprints();
        self.apply_affect_signature(&mut input.episode);
        self.episode_logger.append(&input.episode).await?;
        update.episode_logged = ApplyStatus::Applied;
        if let Some(hook) = &self.episode_completion_hook {
            hook(input.episode.clone());
        }

        let cost_record = match input.cost_record {
            Some(record) => Some(record),
            None => derive_cost_record(&input.episode, input.provider.as_deref()),
        };
        if let Some(record) = cost_record {
            self.costs_log.append(&record).await?;
            update.cost_logged = ApplyStatus::Applied;
            if input.provider.is_none() {
                input.provider = Some(record.provider);
            }
        }

        if let Some(outcome) =
            ProviderModelOutcomeRecord::from_episode(&input.episode, input.provider.as_deref())
        {
            self.provider_model_outcomes.append(&outcome).await?;
            update.provider_model_outcome_recorded = ApplyStatus::Applied;
        }

        let derived = self.append_derived_episode_feedback(&input.episode).await?;
        if derived.efficiency_summaries > 0 {
            update.efficiency_summary_recorded = ApplyStatus::Applied;
        }
        update.gate_outcomes_recorded = derived.gate_outcomes;
        if derived.retry_outcomes > 0 {
            update.retry_outcome_recorded = ApplyStatus::Applied;
        }
        if derived.knowledge_seeds > 0 {
            update.knowledge_seed_recorded = ApplyStatus::Applied;
        }

        Ok(update)
    }

    /// Append the records the query surfaces read, derived from `episode`.
    async fn append_derived_episode_feedback(
        &self,
        episode: &Episode,
    ) -> Result<RuntimeFeedbackWrite, LearningRuntimeError> {
        let mut write = RuntimeFeedbackWrite::default();

        let summary = EfficiencySummaryRecord::from_episode(episode);
        append_jsonl_record(&self.paths.efficiency_summaries_jsonl, &summary).await?;
        write.efficiency_summaries = 1;

        let gate_outcomes = GateOutcomeRecord::from_episode(episode);
        for outcome in &gate_outcomes {
            append_jsonl_record(&self.paths.gate_outcomes_jsonl, outcome).await?;
        }
        write.gate_outcomes = gate_outcomes.len();

        if let Some(retry_outcome) = RetryOutcomeRecord::from_episode(episode) {
            append_jsonl_record(&self.paths.retry_outcomes_jsonl, &retry_outcome).await?;
            write.retry_outcomes = 1;
        }

        let artifact_valid = extra_bool(episode, "artifact_valid").unwrap_or(true);
        if artifact_valid {
            if let Some(seed) = KnowledgeSeedRecord::from_successful_episode(episode) {
                append_jsonl_record(&self.paths.knowledge_seeds_jsonl, &seed).await?;
                write.knowledge_seeds = 1;
            }
        } else {
            tracing::info!(
                task_id = %episode.task_id,
                episode_id = %episode.episode_id,
                "Withholding knowledge seed: artifact_valid=false in episode extra"
            );
        }

        Ok(write)
    }

    // ── Affect ────────────────────────────────────────────────────────

    fn apply_affect_signature(&self, episode: &mut Episode) {
        let task_key = if episode.task_id.trim().is_empty() {
            episode.agent_id.clone()
        } else {
            episode.task_id.clone()
        };
        let mut engine = self.affect_engine.lock();
        // An attempt without a learning label (S01 §4.1) moves no affect.
        let skip_only = episode.learning_success().is_none()
            || gate_counts_from_episode(episode).is_some_and(GateCountsInner::has_only_skipped);
        if !skip_only {
            for (rung, verdict) in episode.gate_verdicts.iter().enumerate() {
                let _ = engine.appraise(AffectEvent::GateResult {
                    plan_id: String::new(),
                    task_id: task_key.clone(),
                    passed: verdict.passed,
                    rung: rung as u32,
                });
            }
            if episode.success {
                let _ = engine.appraise(AffectEvent::TaskOutcome {
                    task_id: task_key.clone(),
                    succeeded: true,
                });
            } else {
                let _ = engine.appraise(AffectEvent::TaskOutcome {
                    task_id: task_key.clone(),
                    succeeded: false,
                });
            }
        }
        let state = engine.query();
        episode.extra.insert("pad".to_string(), serde_json::json!({ "pleasure": state.pad.pleasure, "arousal": state.pad.arousal, "dominance": state.pad.dominance }));
        episode.extra.insert(
            "affect_confidence".to_string(),
            serde_json::json!(state.confidence),
        );
    }

    // ── Affect queries ────────────────────────────────────────────────

    /// Return the current arousal value tracked for a task key.
    pub fn task_arousal(&self, task_id: impl AsRef<str>) -> f64 {
        let _ = task_id.as_ref();
        self.affect_engine.lock().query().pad.arousal
    }

    /// Return the current task confidence tracked for a task key.
    pub fn task_confidence(&self, task_id: impl AsRef<str>) -> f64 {
        let _ = task_id.as_ref();
        self.affect_engine.lock().query().confidence
    }

    /// Return the current task arousal with queue-wait motivation applied.
    pub fn task_arousal_with_queue_wait(&self, task_id: impl AsRef<str>, queued_hours: f64) -> f64 {
        let base = self.task_arousal(task_id);
        let bump = queue_wait_arousal(queued_hours);
        (base + bump).clamp(-1.0, 1.0)
    }
}

// ── Tests ─────────────────────────────────────────────────────────────

#[cfg(test)]
#[path = "runtime_feedback_tests.rs"]
mod tests;
