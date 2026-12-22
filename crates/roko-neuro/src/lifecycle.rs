//! Runtime knowledge lifecycle facade.
//!
//! This module is intentionally file-backed and append-friendly: callers feed
//! completed runtime episodes or gate observations into one API, and the
//! facade records a durable lifecycle receipt while updating the existing
//! knowledge, admission, and heuristic stores.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::hash::{Hash, Hasher};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use roko_learn::episode_logger::{Episode, EpisodeGateVerdict};
use serde::{Deserialize, Serialize};

use crate::admission::{
    AdmissionGateOutcome, KnowledgeAdmissionOutcome, KnowledgeAdmissionStore,
    KnowledgeCandidateRecord, KnowledgeEvidence, KnowledgeEvidenceSource, KnowledgeScope,
    LightAdmissionGate,
};
use crate::knowledge_store::pending::{PendingBy, PendingConfirmation, confirm_by_surfacing};
use crate::tier_progression::{HeuristicDemotionRecord, HeuristicObservation, HeuristicStore};
use crate::{
    Falsifier, KnowledgeEntry, KnowledgeKind, KnowledgeStore, KnowledgeTier, ReinforcementSignal,
};
use crate::{SourceChannel, apply_source_discount};

/// Default append-only lifecycle receipt file under `.roko/neuro/`.
pub const DEFAULT_KNOWLEDGE_LIFECYCLE_FILE: &str = "knowledge-lifecycle.jsonl";

/// Similarity above which a runtime candidate confirms the stored entry of
/// its kind it duplicates instead of being admitted beside it.
const RUNTIME_DUPLICATE_SIMILARITY: f64 = 0.8;

/// Runtime lifecycle tuning knobs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeLifecycleConfig {
    /// Fast-path admission gate for single runtime events.
    pub light_gate: LightAdmissionGate,
    /// Novelty factor used when reinforcing context-pack entries.
    pub reinforcement_novelty: f64,
    /// Whether entries in the runtime context pack should be promoted from
    /// successful gate observations.
    pub promote_context_entries: bool,
    /// Whether observations that miss the light gate should still be submitted
    /// to the full evidence-based admission store as candidates.
    pub submit_full_admission_on_defer: bool,
    /// Whether HDC resonances should create discounted cross-domain entries.
    #[serde(default)]
    pub auto_cross_domain_transfer: bool,
}

impl Default for KnowledgeLifecycleConfig {
    fn default() -> Self {
        Self {
            light_gate: LightAdmissionGate::default(),
            reinforcement_novelty: 0.5,
            promote_context_entries: true,
            submit_full_admission_on_defer: true,
            auto_cross_domain_transfer: false,
        }
    }
}

/// Outcome of distilling one completed episode reflection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DistillationResult {
    /// Durable entry ID, including the ID of a reinforced duplicate.
    Admitted(String),
    /// Preserved as a candidate pending more evidence.
    Deferred,
    /// Rejected with a stable human-readable reason.
    Rejected(String),
}

/// Aggregate result of batch episode distillation.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BatchDistillationReport {
    /// Per-input outcomes in input order.
    pub results: Vec<DistillationResult>,
    /// Number admitted or deduplicated into durable knowledge.
    pub admitted: usize,
    /// Number deferred for more evidence.
    pub deferred: usize,
    /// Number rejected.
    pub rejected: usize,
}

/// One detected analogy between two knowledge domains.
#[cfg(feature = "hdc")]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrossDomainTransfer {
    /// Durable ID of the source analogy.
    pub source_entry_id: String,
    /// Domain where the source was learned.
    pub source_domain: String,
    /// Domain to which it may transfer.
    pub target_domain: String,
    /// HDC similarity supporting the analogy.
    pub similarity: f64,
    /// Created entry ID when automatic transfer was enabled and admitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transferred_entry_id: Option<String>,
}

/// Runtime observation accepted by the knowledge lifecycle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuntimeEpisodeObservation {
    /// Stable episode identifier.
    pub episode_id: String,
    /// Task identifier.
    pub task_id: String,
    /// Plan identifier, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_id: Option<String>,
    /// Task category or type, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_type: Option<String>,
    /// Model used by the runtime event, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Agent or role identifier, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// Whether the runtime gate/episode passed.
    pub gate_passed: bool,
    /// Gate verdicts observed for the episode.
    #[serde(default)]
    pub gate_verdicts: Vec<EpisodeGateVerdict>,
    /// Compact gate output or failure summary.
    #[serde(default)]
    pub gate_output: String,
    /// Agent output or reflection text used for citation/quotation checks.
    #[serde(default)]
    pub agent_output: String,
    /// The lesson the agent stated on a verified pass, its `Lesson:` line:
    /// all a pass stores (decision 4201, backlog 4216).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lesson: Option<String>,
    /// Knowledge entry ids present in the context pack for this runtime event.
    #[serde(default)]
    pub context_entry_ids: Vec<String>,
    /// Tags used by heuristic falsifiers and retrieval.
    #[serde(default)]
    pub task_tags: Vec<String>,
    /// Source channel for admission trust.
    pub source_channel: SourceChannel,
    /// Observation timestamp.
    pub observed_at: DateTime<Utc>,
}

impl From<&Episode> for RuntimeEpisodeObservation {
    fn from(episode: &Episode) -> Self {
        let episode_id = episode_source_id(episode).to_string();
        let plan_id = extra_string(episode, "plan_id");
        let task_type = extra_string(episode, "task_category")
            .or_else(|| extra_string(episode, "task_type"))
            .or_else(|| extra_string(episode, "complexity_band"))
            .or_else(|| non_empty(&episode.agent_template));
        let model = non_empty(&episode.model);
        let agent_id = non_empty(&episode.agent_id);
        let gate_passed = if episode.gate_verdicts.is_empty() {
            episode.success
        } else {
            episode.gate_verdicts.iter().all(|verdict| verdict.passed)
        };

        Self {
            episode_id,
            task_id: episode.task_id.clone(),
            plan_id,
            task_type,
            model,
            agent_id,
            gate_passed,
            gate_verdicts: episode.gate_verdicts.clone(),
            gate_output: gate_output_from_episode(episode),
            agent_output: agent_output_from_episode(episode),
            lesson: None,
            context_entry_ids: extract_context_entry_ids(episode),
            task_tags: task_tags_from_episode(episode),
            source_channel: SourceChannel::GateVerdict,
            observed_at: episode.completed_at,
        }
    }
}

/// Path through which a runtime candidate was handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeAdmissionPath {
    /// The lightweight gate admitted the candidate directly.
    LightAdmitted,
    /// The candidate was submitted to the full admission store and admitted.
    FullAdmitted,
    /// The candidate was submitted to the full admission store and deferred.
    FullDeferred,
    /// The candidate was submitted to the full admission store and rejected.
    FullRejected,
    /// The candidate was submitted to the full admission store and suppressed.
    FullSuppressed,
    /// The candidate missed the light gate and no full admission was requested.
    Deferred,
    /// The candidate duplicated a stored entry of its kind, which the
    /// observation confirmed instead.
    Duplicate,
    /// The candidate repeated an entry a person retired (bug-2ad4fa), which
    /// absorbed it: nothing was stored or confirmed, and the retirement
    /// ledger counts the relearning.
    RepeatsRetired,
    /// No candidate could be built from the observation.
    NoCandidate,
}

/// Append-only receipt for one lifecycle ingestion call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeLifecycleRecord {
    /// Stable receipt id.
    pub record_id: String,
    /// Episode or gate observation id.
    pub episode_id: String,
    /// Timestamp when this lifecycle receipt was recorded.
    pub recorded_at: DateTime<Utc>,
    /// Candidate entry id, when one was built; for a duplicate, the id of
    /// the stored entry it confirmed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_entry_id: Option<String>,
    /// How admission handled the candidate.
    pub admission_path: RuntimeAdmissionPath,
    /// Maximum similarity to existing knowledge at admission time.
    pub admission_similarity: f64,
    /// Source trust weight used by the light gate.
    pub source_trust: f64,
    /// Number of context entries reinforced as retrieved.
    pub retrieved_reinforcements: usize,
    /// Number of context entries reinforced after a passed gate.
    pub gated_reinforcements: usize,
    /// Number of context entries reinforced because they were cited by id.
    pub cited_reinforcements: usize,
    /// Number of context entries reinforced because their content was quoted.
    pub quoted_reinforcements: usize,
    /// Number of knowledge entries updated by runtime promotion evidence.
    pub promotion_updates: usize,
    /// Confirmations of committed entries the observation's run holds until
    /// it delivers (gap-1220c5).
    #[serde(default)]
    pub held_confirmations: usize,
    /// Heuristic observation receipts generated by the same event.
    #[serde(default)]
    pub heuristic_observations: Vec<HeuristicObservation>,
    /// Heuristic demotion receipts generated by the same event.
    #[serde(default)]
    pub heuristic_demotions: Vec<HeuristicDemotionRecord>,
}

/// File-backed runtime lifecycle facade.
#[derive(Debug, Clone)]
pub struct RuntimeKnowledgeLifecycle {
    knowledge_store: KnowledgeStore,
    admission_store: KnowledgeAdmissionStore,
    heuristic_store: HeuristicStore,
    lifecycle_path: PathBuf,
    config: KnowledgeLifecycleConfig,
}

impl RuntimeKnowledgeLifecycle {
    /// Construct a lifecycle facade from an explicit knowledge store path.
    #[must_use]
    pub fn new(knowledge_store: KnowledgeStore, lifecycle_path: impl Into<PathBuf>) -> Self {
        let admission_store = KnowledgeAdmissionStore::new(knowledge_store.clone());
        let heuristic_store = knowledge_store
            .path()
            .parent()
            .map(|parent| {
                HeuristicStore::new(parent.join(crate::tier_progression::DEFAULT_HEURISTICS_FILE))
            })
            .unwrap_or_else(|| {
                HeuristicStore::new(crate::tier_progression::DEFAULT_HEURISTICS_FILE)
            });
        Self {
            knowledge_store,
            admission_store,
            heuristic_store,
            lifecycle_path: lifecycle_path.into(),
            config: KnowledgeLifecycleConfig::default(),
        }
    }

    /// Construct a lifecycle facade rooted at a `.roko/` directory.
    #[must_use]
    pub fn for_roko_dir(roko_dir: impl AsRef<Path>) -> Self {
        let roko_dir = roko_dir.as_ref();
        let knowledge_store = KnowledgeStore::for_roko_dir(roko_dir);
        Self {
            admission_store: KnowledgeAdmissionStore::new(knowledge_store.clone()),
            knowledge_store,
            heuristic_store: HeuristicStore::for_roko_dir(roko_dir),
            lifecycle_path: roko_dir
                .join("neuro")
                .join(DEFAULT_KNOWLEDGE_LIFECYCLE_FILE),
            config: KnowledgeLifecycleConfig::default(),
        }
    }

    /// Construct a lifecycle facade rooted at a workspace directory.
    #[must_use]
    pub fn for_workdir(workdir: impl AsRef<Path>) -> Self {
        Self::for_roko_dir(roko_core::layout::RokoLayout::for_project(workdir).root())
    }

    /// Override lifecycle config.
    #[must_use]
    pub fn with_config(mut self, config: KnowledgeLifecycleConfig) -> Self {
        self.config = config;
        self
    }

    /// Add the entries this lifecycle admits to the run `batch`'s batch,
    /// which a guarded commit at the run's end commits or rolls back (P21,
    /// 8137, [`KnowledgeStore::with_commit_batch`]).
    #[must_use]
    pub fn with_commit_batch(mut self, batch: impl Into<String>) -> Self {
        self.knowledge_store = self.knowledge_store.with_commit_batch(batch);
        self.admission_store = KnowledgeAdmissionStore::new(self.knowledge_store.clone());
        self
    }

    /// Re-tier the entries this lifecycle confirms by `rule`, a run's
    /// `[learning.knowledge]` ([`crate::PromotionRule::from_config`]).
    #[must_use]
    pub fn with_promotion_rule(mut self, rule: crate::PromotionRule) -> Self {
        self.knowledge_store = self.knowledge_store.with_promotion_rule(rule);
        self.admission_store = KnowledgeAdmissionStore::new(self.knowledge_store.clone());
        self
    }

    /// Path of the append-only lifecycle receipt file.
    #[must_use]
    pub fn lifecycle_path(&self) -> &Path {
        &self.lifecycle_path
    }

    /// Access the durable knowledge store.
    #[must_use]
    pub fn knowledge_store(&self) -> &KnowledgeStore {
        &self.knowledge_store
    }

    /// Access the heuristic store.
    #[must_use]
    pub fn heuristic_store(&self) -> &HeuristicStore {
        &self.heuristic_store
    }

    /// Ingest a completed runtime episode.
    ///
    /// # Errors
    ///
    /// Returns an error if any backing file cannot be updated.
    pub fn ingest_episode(&self, episode: &Episode) -> Result<KnowledgeLifecycleRecord> {
        self.ingest_observation(RuntimeEpisodeObservation::from(episode))
    }

    /// Ingest a normalized runtime gate observation.
    ///
    /// # Errors
    ///
    /// Returns an error if any backing file cannot be updated.
    pub fn ingest_observation(
        &self,
        observation: RuntimeEpisodeObservation,
    ) -> Result<KnowledgeLifecycleRecord> {
        let candidate = build_runtime_entry(&observation);
        let (candidate_entry_id, admission_path, admission_similarity, source_trust) =
            self.admit_runtime_candidate(&observation, candidate.as_ref())?;

        // Only committed, unretired entries gain from an observation: a run's
        // uncommitted ones gain nothing from the run that wrote them, which
        // has not delivered yet (bug-2ad4fa).
        let confirmable = confirmable_ids(&self.knowledge_store)?;
        let context_ids = clean_ids(&observation.context_entry_ids)
            .into_iter()
            .filter(|id| confirmable.contains(id))
            .collect::<Vec<_>>();
        let id_refs = context_ids.iter().map(String::as_str).collect::<Vec<_>>();
        let retrieved_reinforcements = self.knowledge_store.reinforce_batch(
            &id_refs,
            ReinforcementSignal::Retrieved,
            self.config.reinforcement_novelty,
        )?;
        let gated_reinforcements = if observation.gate_passed {
            self.knowledge_store.reinforce_batch(
                &id_refs,
                ReinforcementSignal::Gated,
                self.config.reinforcement_novelty,
            )?
        } else {
            0
        };

        let cited_ids = cited_entry_ids(&context_ids, &observation.agent_output);
        let cited_refs = cited_ids.iter().map(String::as_str).collect::<Vec<_>>();
        let cited_reinforcements = self.knowledge_store.reinforce_batch(
            &cited_refs,
            ReinforcementSignal::Cited,
            self.config.reinforcement_novelty,
        )?;

        let quoted_ids = quoted_entry_ids(&self.knowledge_store, &context_ids, &observation)?;
        let quoted_refs = quoted_ids.iter().map(String::as_str).collect::<Vec<_>>();
        let quoted_reinforcements = self.knowledge_store.reinforce_batch(
            &quoted_refs,
            ReinforcementSignal::AgentQuoted,
            self.config.reinforcement_novelty,
        )?;

        let candidate_is_stored = matches!(
            admission_path,
            RuntimeAdmissionPath::LightAdmitted
                | RuntimeAdmissionPath::FullAdmitted
                | RuntimeAdmissionPath::Duplicate
        );
        // The candidate this observation admitted counts its own pass, even
        // in a run's uncommitted batch; a stored entry it repeated counts only
        // when it may be confirmed.
        let admitted = matches!(
            admission_path,
            RuntimeAdmissionPath::LightAdmitted | RuntimeAdmissionPath::FullAdmitted
        );
        let (promotion_ids, held) = if self.config.promote_context_entries {
            let mut promotion_ids = context_ids;
            if candidate_is_stored
                && let Some(id) = candidate_entry_id.as_ref()
                && (admitted || confirmable.contains(id))
            {
                promotion_ids.push(id.clone());
            }
            let own = candidate_entry_id.as_deref().filter(|_| admitted);
            self.split_confirmations(promotion_ids, own, &observation)
        } else {
            (Vec::new(), Vec::new())
        };
        self.knowledge_store.hold_confirmations(&held)?;
        let promotion_updates =
            promote_runtime_entries(&self.knowledge_store, &promotion_ids, &observation)?;

        let heuristic_observations = self.heuristic_store.evaluate_all(
            &observation.task_tags,
            &observation.gate_output,
            observation.gate_passed,
        )?;
        let heuristic_demotions = self.heuristic_store.demote_expired(&self.knowledge_store)?;

        let record = KnowledgeLifecycleRecord {
            record_id: lifecycle_record_id(&observation, candidate_entry_id.as_deref()),
            episode_id: observation.episode_id.clone(),
            recorded_at: Utc::now(),
            candidate_entry_id,
            admission_path,
            admission_similarity,
            source_trust,
            retrieved_reinforcements,
            gated_reinforcements,
            cited_reinforcements,
            quoted_reinforcements,
            promotion_updates,
            held_confirmations: held.len(),
            heuristic_observations,
            heuristic_demotions,
        };
        append_jsonl(&self.lifecycle_path, &record)?;
        Ok(record)
    }

    /// Split `ids`, the entries an observation confirms, into those it
    /// confirms now and the held confirmations of the rest: a guarded run's
    /// pass confirms committed entries only when the run delivers, while the
    /// lesson it admitted, `own`, counts its own pass at once (gap-1220c5). A
    /// run without a batch, or a failed observation, holds nothing.
    fn split_confirmations(
        &self,
        ids: Vec<String>,
        own: Option<&str>,
        observation: &RuntimeEpisodeObservation,
    ) -> (Vec<String>, Vec<PendingConfirmation>) {
        let batch = self.knowledge_store.commit_batch();
        let Some(batch) = batch.filter(|_| observation.gate_passed) else {
            return (ids, Vec::new());
        };
        let (now, later): (Vec<String>, Vec<String>) =
            ids.into_iter().partition(|id| Some(id.as_str()) == own);
        let context = context_label(observation);
        let held = later
            .into_iter()
            .map(|entry| PendingConfirmation {
                batch: batch.to_string(),
                entry,
                at: observation.observed_at,
                by: PendingBy::Surfaced {
                    context: context.clone(),
                    episode: observation.episode_id.clone(),
                },
            })
            .collect();
        (now, held)
    }

    /// Distill an agent reflection from a completed runtime episode.
    pub fn distill_from_episode(
        &self,
        observation: &RuntimeEpisodeObservation,
        reflection: &str,
    ) -> Result<DistillationResult> {
        let reflection = reflection.trim();
        if reflection.is_empty() {
            return Ok(DistillationResult::Rejected(
                "reflection is empty".to_string(),
            ));
        }

        let kind = if observation.gate_passed {
            KnowledgeKind::Heuristic
        } else {
            KnowledgeKind::AntiKnowledge
        };
        let mut tags = observation.task_tags.clone();
        if let Some(task_type) = observation.task_type.as_deref().and_then(non_empty) {
            tags.push(format!("task:{}", normalize_tag(&task_type)));
        }
        if let Some(model) = observation.model.as_deref().and_then(non_empty) {
            tags.push(format!("model:{}", normalize_tag(&model)));
        }
        tags.push(kind.as_str().to_string());
        tags = dedupe(tags);
        let source_episodes = vec![observation.episode_id.clone()];
        let mut entry = KnowledgeEntry {
            id: derive_runtime_knowledge_id(kind, reflection, &source_episodes, &tags),
            kind,
            source: Some("runtime:distillation".to_string()),
            content: reflection.to_string(),
            confidence: 0.6,
            confidence_weight: if kind == KnowledgeKind::AntiKnowledge {
                -0.6
            } else {
                0.6
            },
            source_episodes,
            tags,
            source_model: observation.model.clone(),
            model_generality: if observation.model.is_some() {
                0.0
            } else {
                1.0
            },
            created_at: observation.observed_at,
            half_life_days: kind.default_half_life_days(),
            tier: KnowledgeTier::Transient,
            confirmation_count: u32::from(observation.gate_passed),
            distinct_contexts: distinct_contexts(observation),
            falsifier: Some(Falsifier {
                predicate: reflection.to_string(),
                observations: 0,
                violations: 0,
                last_checked: observation.observed_at,
                active: true,
            }),
            ..KnowledgeEntry::default()
        };

        if let Some(existing) = self.knowledge_store.find_similar_entry(&entry, 0.8)? {
            self.knowledge_store.reinforce(
                &existing.id,
                if observation.gate_passed {
                    ReinforcementSignal::Gated
                } else {
                    ReinforcementSignal::Surprised
                },
            )?;
            return Ok(DistillationResult::Admitted(existing.id));
        }

        let similarity = self.knowledge_store.max_similarity(&entry)?;
        let source_trust = observation.source_channel.discount_factor();
        if self
            .config
            .light_gate
            .evaluate(entry.confidence, similarity, source_trust)
        {
            apply_source_discount(std::slice::from_mut(&mut entry), observation.source_channel);
            let entry_id = entry.id.clone();
            self.knowledge_store.ingest(vec![entry])?;
            let persisted = self
                .knowledge_store
                .read_all()?
                .into_iter()
                .any(|entry| entry.id == entry_id);
            return if persisted {
                Ok(DistillationResult::Admitted(entry_id))
            } else {
                Ok(DistillationResult::Rejected(
                    "durable A-MAC admission rejected the distilled entry".to_string(),
                ))
            };
        }

        if !self.config.submit_full_admission_on_defer {
            return Ok(DistillationResult::Deferred);
        }
        let mut evidence_observation = observation.clone();
        evidence_observation.agent_output = reflection.to_string();
        let decision = self
            .admission_store
            .submit_candidate(candidate_for_observation(&evidence_observation, &entry))?;
        Ok(match decision.outcome {
            KnowledgeAdmissionOutcome::Admitted => DistillationResult::Admitted(entry.id),
            KnowledgeAdmissionOutcome::Deferred => DistillationResult::Deferred,
            KnowledgeAdmissionOutcome::Rejected | KnowledgeAdmissionOutcome::Suppressed => {
                DistillationResult::Rejected(format!("{:?}", decision.reason))
            }
        })
    }

    /// Distill multiple episode/reflection pairs in order.
    pub fn batch_distill(
        &self,
        observations: &[RuntimeEpisodeObservation],
        reflections: &[String],
    ) -> Result<BatchDistillationReport> {
        ensure!(
            observations.len() == reflections.len(),
            "observations and reflections must have equal lengths"
        );
        let mut report = BatchDistillationReport::default();
        for (observation, reflection) in observations.iter().zip(reflections) {
            let result = self.distill_from_episode(observation, reflection)?;
            match &result {
                DistillationResult::Admitted(_) => report.admitted += 1,
                DistillationResult::Deferred => report.deferred += 1,
                DistillationResult::Rejected(_) => report.rejected += 1,
            }
            report.results.push(result);
        }
        Ok(report)
    }

    /// Discover cross-domain HDC resonances and optionally materialize them.
    #[cfg(feature = "hdc")]
    pub fn detect_cross_domain_transfers(
        &self,
        store: &KnowledgeStore,
    ) -> Result<Vec<CrossDomainTransfer>> {
        let entries = store
            .read_all()?
            .into_iter()
            .map(|entry| (entry.id.clone(), entry))
            .collect::<std::collections::HashMap<_, _>>();
        let mut transfers = Vec::new();
        for pair in store.find_resonances(0.526)? {
            let Some(entry_a) = entries.get(&pair.entry_a) else {
                continue;
            };
            let Some(entry_b) = entries.get(&pair.entry_b) else {
                continue;
            };
            let (source, source_domain, target_domain) = if entry_a.confidence >= entry_b.confidence
            {
                (entry_a, pair.domain_a.clone(), pair.domain_b.clone())
            } else {
                (entry_b, pair.domain_b.clone(), pair.domain_a.clone())
            };
            if source.confidence < 0.5
                || source.source_model.as_deref() == Some("cross_domain_transfer")
                || source_domain == target_domain
            {
                continue;
            }

            let mut transfer = CrossDomainTransfer {
                source_entry_id: source.id.clone(),
                source_domain,
                target_domain: target_domain.clone(),
                similarity: pair.similarity,
                transferred_entry_id: None,
            };
            if self.config.auto_cross_domain_transfer {
                let mut candidate = source.clone();
                candidate.id = cross_domain_entry_id(&source.id, &target_domain);
                candidate.content = format!(
                    "Cross-domain transfer to {target_domain}: {}",
                    source.content
                );
                candidate.tags.retain(|tag| !tag.starts_with("domain:"));
                candidate.tags.push(format!("domain:{target_domain}"));
                candidate.tags.push("cross_domain_transfer".to_string());
                candidate.source = Some("cross-domain-transfer".to_string());
                candidate.source_model = Some("cross_domain_transfer".to_string());
                candidate.confidence = (source.confidence * 0.7).clamp(0.0, 1.0);
                candidate.confidence_weight =
                    candidate.confidence_weight.signum() * candidate.confidence;
                candidate.created_at = Utc::now();
                candidate.tier = KnowledgeTier::Transient;
                candidate.confirmation_count = 0;
                candidate.distinct_contexts.clear();
                candidate.balance = 1.0;
                candidate.balance_depleted_at = None;
                candidate.frozen = false;
                candidate.frozen_at = None;
                candidate.hdc_vector = None;
                if !entries.contains_key(&candidate.id) {
                    let id = candidate.id.clone();
                    if store.add_cross_domain_transfer(candidate)? {
                        transfer.transferred_entry_id = Some(id);
                    }
                }
            }
            transfers.push(transfer);
        }
        Ok(transfers)
    }

    /// Read append-only lifecycle receipts.
    ///
    /// # Errors
    ///
    /// Returns an error if the receipt file exists but cannot be read.
    pub fn read_records(&self) -> Result<Vec<KnowledgeLifecycleRecord>> {
        read_jsonl(&self.lifecycle_path)
    }

    fn admit_runtime_candidate(
        &self,
        observation: &RuntimeEpisodeObservation,
        candidate: Option<&KnowledgeEntry>,
    ) -> Result<(Option<String>, RuntimeAdmissionPath, f64, f64)> {
        let Some(candidate) = candidate else {
            return Ok((None, RuntimeAdmissionPath::NoCandidate, 0.0, 0.0));
        };

        let similarity = self.knowledge_store.max_similarity(candidate)?;
        let source_trust = observation.source_channel.discount_factor();
        // A repeat of stored knowledge (say, the same task verified again)
        // confirms that entry instead of adding another.
        if similarity > RUNTIME_DUPLICATE_SIMILARITY
            && let Some(existing) = self
                .knowledge_store
                .find_similar_entry(candidate, RUNTIME_DUPLICATE_SIMILARITY)?
        {
            // A lesson a person retired absorbs its repeat, and the ledger
            // counts the relearning (bug-2ad4fa).
            let path = if existing.deprecated {
                let recorded = self.knowledge_store.record_relearning(
                    &existing.id,
                    &observation.episode_id,
                    &candidate.content,
                );
                if let Err(error) = recorded {
                    let error = format!("{error:#}");
                    tracing::warn!(%error, entry = %existing.id, "a relearning went unrecorded");
                }
                RuntimeAdmissionPath::RepeatsRetired
            } else {
                RuntimeAdmissionPath::Duplicate
            };
            return Ok((Some(existing.id), path, similarity, source_trust));
        }
        if self
            .config
            .light_gate
            .evaluate(candidate.confidence, similarity, source_trust)
        {
            let mut entry = candidate.clone();
            apply_source_discount(std::slice::from_mut(&mut entry), observation.source_channel);
            self.knowledge_store.ingest(vec![entry])?;
            return Ok((
                Some(candidate.id.clone()),
                RuntimeAdmissionPath::LightAdmitted,
                similarity,
                source_trust,
            ));
        }

        if !self.config.submit_full_admission_on_defer {
            return Ok((
                Some(candidate.id.clone()),
                RuntimeAdmissionPath::Deferred,
                similarity,
                source_trust,
            ));
        }

        let decision = self
            .admission_store
            .submit_candidate(candidate_for_observation(observation, candidate))?;
        let path = match decision.outcome {
            KnowledgeAdmissionOutcome::Admitted => RuntimeAdmissionPath::FullAdmitted,
            KnowledgeAdmissionOutcome::Deferred => RuntimeAdmissionPath::FullDeferred,
            KnowledgeAdmissionOutcome::Rejected => RuntimeAdmissionPath::FullRejected,
            KnowledgeAdmissionOutcome::Suppressed => RuntimeAdmissionPath::FullSuppressed,
        };
        Ok((Some(candidate.id.clone()), path, similarity, source_trust))
    }
}

fn build_runtime_entry(observation: &RuntimeEpisodeObservation) -> Option<KnowledgeEntry> {
    // A pass stores the lesson its agent stated, and nothing without one: a
    // success note holds no lesson (decision 4201, backlog 4216). A failure
    // stores its warning.
    let summary = if observation.gate_passed {
        observation.lesson.clone()?
    } else {
        runtime_summary(observation)
    };
    if summary.trim().is_empty() {
        return None;
    }

    let kind = if observation.gate_passed {
        KnowledgeKind::StrategyFragment
    } else {
        KnowledgeKind::Warning
    };
    let confidence = runtime_confidence(observation);
    let source_episodes = vec![observation.episode_id.clone()];
    let tags = runtime_tags(observation, kind);
    Some(KnowledgeEntry {
        id: derive_runtime_knowledge_id(kind, &summary, &source_episodes, &tags),
        kind,
        source: Some("runtime:gate_verdict".to_string()),
        origin_taint: Default::default(),
        classification: Default::default(),
        content: summary,
        confidence,
        confidence_weight: confidence,
        refuted_insight_id: None,
        refutation_evidence: (!observation.gate_passed)
            .then(|| observation.gate_output.clone())
            .filter(|value| !value.trim().is_empty()),
        source_episodes,
        tags,
        source_model: observation.model.clone(),
        model_generality: if observation.model.is_some() {
            0.0
        } else {
            1.0
        },
        created_at: Utc::now(),
        half_life_days: kind.default_half_life_days(),
        tier: KnowledgeTier::Transient,
        emotional_tag: None,
        emotional_provenance: None,
        hdc_vector: None,
        confirmation_count: u32::from(observation.gate_passed),
        distinct_contexts: distinct_contexts(observation),
        deprecated: false,
        balance: 1.0,
        frozen: false,
        balance_depleted_at: None,
        frozen_at: None,
        falsifier: None,
        catalytic_score: 0,
        hdc_encoder_version: 0,
        access_count: 0,
        last_accessed: None,
        contradiction_count: 0,
        activation_conditions: Vec::new(),
        commit_batch: None,
    })
}

fn candidate_for_observation(
    observation: &RuntimeEpisodeObservation,
    entry: &KnowledgeEntry,
) -> KnowledgeCandidateRecord {
    let mut candidate = KnowledgeCandidateRecord::new(
        entry.id.clone(),
        entry.kind,
        entry.source.as_deref().unwrap_or("runtime"),
        entry.content.clone(),
        entry.confidence,
    )
    .with_scope(KnowledgeScope {
        action_id: None,
        role_id: observation.agent_id.clone(),
        task_type: observation.task_type.clone(),
        crate_path: None,
        tags: observation.task_tags.clone(),
    })
    .with_tags(entry.tags.clone());
    candidate.source_episodes.clone_from(&entry.source_episodes);
    candidate.evidence = evidence_for_observation(observation);
    candidate
}

fn evidence_for_observation(observation: &RuntimeEpisodeObservation) -> Vec<KnowledgeEvidence> {
    let mut evidence = Vec::new();
    for verdict in &observation.gate_verdicts {
        let outcome = if verdict.passed {
            AdmissionGateOutcome::Passed
        } else {
            AdmissionGateOutcome::Failed
        };
        evidence.push(KnowledgeEvidence::gate(
            format!("{}:{}", observation.episode_id, verdict.gate),
            verdict.gate.clone(),
            outcome,
            0.95,
            verdict
                .signature
                .clone()
                .unwrap_or_else(|| observation.gate_output.clone()),
        ));
    }
    if evidence.is_empty() {
        let summary = if observation.agent_output.trim().is_empty() {
            runtime_summary(observation)
        } else {
            observation.agent_output.clone()
        };
        let item = if observation.gate_passed {
            KnowledgeEvidence::supporting(
                format!("{}:agent-output", observation.episode_id),
                KnowledgeEvidenceSource::AgentOutput,
                observation.agent_id.as_deref().unwrap_or("runtime"),
                0.75,
                summary,
            )
        } else {
            KnowledgeEvidence::refuting(
                format!("{}:agent-output", observation.episode_id),
                KnowledgeEvidenceSource::AgentOutput,
                observation.agent_id.as_deref().unwrap_or("runtime"),
                0.75,
                summary,
            )
        };
        evidence.push(item);
    }
    evidence
}

fn promote_runtime_entries(
    store: &KnowledgeStore,
    entry_ids: &[String],
    observation: &RuntimeEpisodeObservation,
) -> Result<usize> {
    let ids = clean_ids(entry_ids).into_iter().collect::<BTreeSet<_>>();
    if ids.is_empty() {
        return Ok(0);
    }
    let context = context_label(observation);
    let rule = store.promotion_rule();
    store.update_entries(|entry| {
        if !ids.contains(&entry.id) {
            return false;
        }

        // One observation confirms an entry once: an entry admitted from this
        // observation already counts it.
        if observation.gate_passed {
            confirm_by_surfacing(entry, &context, &observation.episode_id, &rule);
        } else {
            if !entry.source_episodes.contains(&observation.episode_id) {
                entry.source_episodes.push(observation.episode_id.clone());
            }
            if !entry.distinct_contexts.contains(&context) {
                entry.distinct_contexts.push(context.clone());
            }
            entry.confidence = (entry.confidence * 0.98).clamp(0.0, 1.0);
        }
        true
    })
}

/// The ids of the entries an observation may confirm or reinforce: the
/// committed entries a person has not retired (bug-2ad4fa).
fn confirmable_ids(store: &KnowledgeStore) -> Result<BTreeSet<String>> {
    Ok(store
        .read_all()?
        .into_iter()
        .filter(|entry| entry.commit_batch.is_none() && !entry.deprecated)
        .map(|entry| entry.id)
        .collect())
}

fn quoted_entry_ids(
    store: &KnowledgeStore,
    context_ids: &[String],
    observation: &RuntimeEpisodeObservation,
) -> Result<Vec<String>> {
    if context_ids.is_empty() || observation.agent_output.trim().is_empty() {
        return Ok(Vec::new());
    }
    let output = observation.agent_output.to_ascii_lowercase();
    let ids = context_ids.iter().cloned().collect::<BTreeSet<_>>();
    let entries = store.read_all()?;
    Ok(entries
        .into_iter()
        .filter(|entry| ids.contains(&entry.id))
        .filter(|entry| quoted_content_match(&output, &entry.content))
        .map(|entry| entry.id)
        .collect())
}

fn cited_entry_ids(context_ids: &[String], output: &str) -> Vec<String> {
    if output.trim().is_empty() {
        return Vec::new();
    }
    let output = output.to_ascii_lowercase();
    context_ids
        .iter()
        .filter(|id| {
            let lower = id.to_ascii_lowercase();
            output.contains(&lower) || output.contains(&format!("knowledge:{lower}"))
        })
        .cloned()
        .collect()
}

fn quoted_content_match(output: &str, content: &str) -> bool {
    let words = content
        .split_whitespace()
        .map(|word| {
            word.trim_matches(|ch: char| !ch.is_alphanumeric())
                .to_ascii_lowercase()
        })
        .filter(|word| word.len() >= 5)
        .take(12)
        .collect::<Vec<_>>();
    if words.len() < 4 {
        return false;
    }
    let matches = words.iter().filter(|word| output.contains(*word)).count();
    matches >= 4
}

fn runtime_summary(observation: &RuntimeEpisodeObservation) -> String {
    let task = observation
        .task_type
        .as_deref()
        .or_else(|| non_empty_str(&observation.task_id))
        .unwrap_or("runtime task");
    let model = observation.model.as_deref().unwrap_or("unknown model");
    let gates = summarize_gates(&observation.gate_verdicts);
    if observation.gate_passed {
        let extra = if observation.agent_output.trim().is_empty() {
            String::new()
        } else {
            format!(
                " Runtime reflection: {}.",
                trim_to(&observation.agent_output, 240)
            )
        };
        format!("Successful runtime episode for {task} with {model} passed {gates}.{extra}")
    } else {
        let reason = if observation.gate_output.trim().is_empty() {
            "the gate failed without a recorded diagnostic".to_string()
        } else {
            trim_to(&observation.gate_output, 240)
        };
        format!("Runtime warning for {task} with {model}: {gates} did not pass because {reason}.")
    }
}

fn runtime_confidence(observation: &RuntimeEpisodeObservation) -> f64 {
    let gate_count = observation.gate_verdicts.len().max(1) as f64;
    let pass_count = observation
        .gate_verdicts
        .iter()
        .filter(|verdict| verdict.passed)
        .count() as f64;
    let pass_rate = if observation.gate_verdicts.is_empty() {
        if observation.gate_passed { 1.0 } else { 0.0 }
    } else {
        pass_count / gate_count
    };
    let content_bonus = if observation.agent_output.trim().is_empty()
        && observation.gate_output.trim().is_empty()
    {
        0.0
    } else {
        0.05
    };
    if observation.gate_passed {
        (0.62 + pass_rate * 0.25 + content_bonus).clamp(0.5, 0.95)
    } else {
        (0.58 + (1.0 - pass_rate) * 0.22 + content_bonus).clamp(0.5, 0.90)
    }
}

fn runtime_tags(observation: &RuntimeEpisodeObservation, kind: KnowledgeKind) -> Vec<String> {
    let mut tags = observation.task_tags.clone();
    tags.push(kind.as_str().to_string());
    tags.push("runtime".to_string());
    tags.push(if observation.gate_passed {
        "gate:passed".to_string()
    } else {
        "gate:failed".to_string()
    });
    tags.extend(
        observation
            .gate_verdicts
            .iter()
            .map(|verdict| format!("gate:{}", normalize_tag(&verdict.gate))),
    );
    // A stored lesson is tagged as one, with the crates or packages of the
    // task's files (backlog 4216).
    if observation.gate_passed && observation.lesson.is_some() {
        tags.push("lesson".to_string());
        for tag in &observation.task_tags {
            tags.extend(package_of(tag).map(str::to_string));
        }
    }
    dedupe(tags)
}

/// The crate or package a file path names: the directory after `crates/` or
/// `packages/`, else its first directory. `None` for a bare file name, or a
/// tag that is no path.
fn package_of(path: &str) -> Option<&str> {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    // The last part is the file itself.
    let (_, dirs) = parts.split_last()?;
    let index = dirs
        .iter()
        .position(|part| matches!(*part, "crates" | "packages"))
        .map_or(0, |index| index + 1);
    dirs.get(index).copied()
}

fn task_tags_from_episode(episode: &Episode) -> Vec<String> {
    let mut tags = Vec::new();
    if let Some(plan) = extra_string(episode, "plan_id") {
        tags.push(format!("plan:{plan}"));
    }
    if let Some(task_type) = extra_string(episode, "task_category")
        .or_else(|| extra_string(episode, "task_type"))
        .or_else(|| extra_string(episode, "complexity_band"))
    {
        tags.push(format!("task:{task_type}"));
    }
    if let Some(model) = non_empty(&episode.model) {
        tags.push(format!("model:{model}"));
    }
    if let Some(agent) = non_empty(&episode.agent_template).or_else(|| non_empty(&episode.agent_id))
    {
        tags.push(format!("agent:{agent}"));
    }
    tags.extend(episode.gate_verdicts.iter().map(|verdict| {
        format!(
            "gate:{}:{}",
            verdict.gate,
            if verdict.passed { "pass" } else { "fail" }
        )
    }));
    dedupe(tags)
}

fn distinct_contexts(observation: &RuntimeEpisodeObservation) -> Vec<String> {
    vec![context_label(observation)]
}

fn context_label(observation: &RuntimeEpisodeObservation) -> String {
    format!(
        "{}:{}:{}",
        observation.plan_id.as_deref().unwrap_or("unknown-plan"),
        observation.task_id,
        observation.episode_id
    )
}

fn summarize_gates(verdicts: &[EpisodeGateVerdict]) -> String {
    if verdicts.is_empty() {
        return "the recorded outcome".to_string();
    }
    verdicts
        .iter()
        .map(|verdict| {
            format!(
                "{}:{}",
                verdict.gate,
                if verdict.passed { "pass" } else { "fail" }
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn gate_output_from_episode(episode: &Episode) -> String {
    let mut parts = Vec::new();
    if let Some(reason) = episode
        .failure_reason
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        parts.push(reason.to_string());
    }
    for verdict in &episode.gate_verdicts {
        if let Some(signature) = verdict
            .signature
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            parts.push(format!("{}: {signature}", verdict.gate));
        }
    }
    parts.join("\n")
}

fn agent_output_from_episode(episode: &Episode) -> String {
    let mut parts = Vec::new();
    if let Some(reflection) = episode
        .reflection
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        parts.push(reflection.to_string());
    }
    if let Some(summary) = episode
        .reasoning_summary
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        parts.push(summary.to_string());
    }
    parts.join("\n")
}

fn extract_context_entry_ids(episode: &Episode) -> Vec<String> {
    let mut ids = Vec::new();
    for key in ["knowledge_entry_ids", "context_entry_ids", "knowledge_ids"] {
        if let Some(value) = episode.extra.get(key) {
            collect_string_values(value, &mut ids);
        }
    }
    if let Some(composition) = episode.prompt_composition.as_ref() {
        collect_prompt_knowledge_ids(composition, &mut ids);
    }
    clean_ids(&ids)
}

fn collect_prompt_knowledge_ids(value: &serde_json::Value, ids: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, value) in map {
                if key.contains("knowledge") && key.contains("id") {
                    collect_string_values(value, ids);
                }
                collect_prompt_knowledge_ids(value, ids);
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                collect_prompt_knowledge_ids(value, ids);
            }
        }
        _ => {}
    }
}

fn collect_string_values(value: &serde_json::Value, ids: &mut Vec<String>) {
    match value {
        serde_json::Value::String(id) => ids.push(id.clone()),
        serde_json::Value::Array(values) => {
            for value in values {
                collect_string_values(value, ids);
            }
        }
        serde_json::Value::Object(map) => {
            for key in ["id", "entry_id", "knowledge_id"] {
                if let Some(value) = map.get(key) {
                    collect_string_values(value, ids);
                }
            }
        }
        _ => {}
    }
}

fn lifecycle_record_id(
    observation: &RuntimeEpisodeObservation,
    candidate_id: Option<&str>,
) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    observation.episode_id.hash(&mut hasher);
    observation.observed_at.timestamp_millis().hash(&mut hasher);
    candidate_id.unwrap_or("").hash(&mut hasher);
    format!("knowledge-lifecycle:{:016x}", hasher.finish())
}

fn derive_runtime_knowledge_id(
    kind: KnowledgeKind,
    content: &str,
    source_episodes: &[String],
    tags: &[String],
) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    kind.as_str().hash(&mut hasher);
    content.hash(&mut hasher);
    for episode in source_episodes {
        episode.hash(&mut hasher);
    }
    for tag in tags {
        tag.hash(&mut hasher);
    }
    format!("runtime_{:016x}", hasher.finish())
}

#[cfg(feature = "hdc")]
fn cross_domain_entry_id(source_id: &str, target_domain: &str) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source_id.hash(&mut hasher);
    target_domain.hash(&mut hasher);
    format!("cross_domain_{:016x}", hasher.finish())
}

fn episode_source_id(episode: &Episode) -> &str {
    if episode.episode_id.trim().is_empty() {
        &episode.id
    } else {
        &episode.episode_id
    }
}

fn extra_string(episode: &Episode, key: &str) -> Option<String> {
    episode
        .extra
        .get(key)
        .and_then(serde_json::Value::as_str)
        .and_then(non_empty_str)
        .map(ToOwned::to_owned)
}

fn non_empty(value: &str) -> Option<String> {
    non_empty_str(value).map(ToOwned::to_owned)
}

fn non_empty_str(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn normalize_tag(value: &str) -> String {
    value
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, ':' | '_' | '-' | '/') {
                ch
            } else {
                '-'
            }
        })
        .collect()
}

fn clean_ids(ids: &[String]) -> Vec<String> {
    dedupe(
        ids.iter()
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
            .collect(),
    )
}

fn dedupe(values: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for value in values {
        if seen.insert(value.clone()) {
            out.push(value);
        }
    }
    out
}

fn trim_to(value: &str, limit: usize) -> String {
    let trimmed = value.trim();
    if trimmed.len() <= limit {
        return trimmed.to_string();
    }
    let mut end = limit;
    while !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &trimmed[..end])
}

fn append_jsonl<T>(path: &Path, value: &T) -> Result<()>
where
    T: Serialize,
{
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("open {}", path.display()))?;
    let line = serde_json::to_string(value).context("serialize lifecycle record")?;
    roko_core::io::write_jsonl_line(&mut file, &line).context("write lifecycle record")?;
    file.flush().context("flush lifecycle record")?;
    file.sync_all().context("sync lifecycle record")?;
    Ok(())
}

fn read_jsonl<T>(path: &Path) -> Result<Vec<T>>
where
    T: for<'de> Deserialize<'de>,
{
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("open {}", path.display())),
    };
    let reader = BufReader::new(file);
    let mut values = Vec::new();
    for line in reader.lines() {
        let line = line.with_context(|| format!("read {}", path.display()))?;
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<T>(&line) {
            values.push(value);
        }
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn observation(id: &str, passed: bool) -> RuntimeEpisodeObservation {
        RuntimeEpisodeObservation {
            episode_id: id.to_string(),
            task_id: "E24-T05".to_string(),
            plan_id: Some("E24-memory-advanced".to_string()),
            task_type: Some("rust".to_string()),
            model: Some("test-model".to_string()),
            agent_id: Some("implementer".to_string()),
            gate_passed: passed,
            gate_verdicts: vec![EpisodeGateVerdict::new("test", passed)],
            gate_output: if passed {
                "all tests passed".to_string()
            } else {
                "retry loop exceeded its bound".to_string()
            },
            agent_output: String::new(),
            lesson: passed.then(|| "Bound retries and verify after each attempt".to_string()),
            context_entry_ids: Vec::new(),
            task_tags: vec!["memory".to_string(), "lifecycle".to_string()],
            source_channel: SourceChannel::GateVerdict,
            observed_at: Utc::now(),
        }
    }

    fn lifecycle(temp: &TempDir) -> RuntimeKnowledgeLifecycle {
        RuntimeKnowledgeLifecycle::for_workdir(temp.path())
    }

    #[test]
    fn e24_distill_pass_creates_heuristic() {
        let temp = TempDir::new().expect("tempdir");
        let lifecycle = lifecycle(&temp);
        let result = lifecycle
            .distill_from_episode(
                &observation("episode-pass", true),
                "Bound retries and verify after each attempt",
            )
            .expect("distill");
        assert!(matches!(result, DistillationResult::Admitted(_)));
        let entries = lifecycle.knowledge_store().read_all().expect("read");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, KnowledgeKind::Heuristic);
        assert_eq!(entries[0].confidence, 0.57);
        assert!(entries[0].falsifier.is_some());
    }

    #[test]
    fn e24_distill_failure_creates_anti_knowledge() {
        let temp = TempDir::new().expect("tempdir");
        let lifecycle = lifecycle(&temp);
        let result = lifecycle
            .distill_from_episode(
                &observation("episode-fail", false),
                "Unbounded retries hide the original verification failure",
            )
            .expect("distill");
        assert!(matches!(result, DistillationResult::Admitted(_)));
        let entries = lifecycle.knowledge_store().read_all().expect("read");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, KnowledgeKind::AntiKnowledge);
        assert!(entries[0].falsifier.is_some());
    }

    #[test]
    fn e24_distill_deduplicates_and_reinforces() {
        let temp = TempDir::new().expect("tempdir");
        let lifecycle = lifecycle(&temp);
        let reflection = "Bound retries and verify after each attempt";
        let first = lifecycle
            .distill_from_episode(&observation("episode-one", true), reflection)
            .expect("first");
        let first_id = match first {
            DistillationResult::Admitted(id) => id,
            other => panic!("unexpected result: {other:?}"),
        };
        let before = lifecycle.knowledge_store().read_all().expect("read")[0].balance;
        let second = lifecycle
            .distill_from_episode(&observation("episode-two", true), reflection)
            .expect("second");
        assert_eq!(second, DistillationResult::Admitted(first_id));
        let entries = lifecycle.knowledge_store().read_all().expect("read");
        assert_eq!(entries.len(), 1);
        assert!((entries[0].balance - before - 0.15).abs() < 1e-9);
    }

    /// find-d03fcd, bug-fce0a7's lead call: a run-time lesson enters the
    /// store at the tier it arrives with, Transient, on its own pass. Its
    /// kind sets its half-life, not its tier, and its failure note, a
    /// warning, enters Transient too. A second confirmation, from a later
    /// run's pass that surfaced it, makes it Working ([`crate::PromotionRule`]).
    #[test]
    fn a_lesson_admitted_on_its_own_pass_stays_transient() {
        let temp = TempDir::new().expect("tempdir");
        let lifecycle = lifecycle(&temp);
        let entry = |id: &str| {
            lifecycle
                .knowledge_store()
                .read_all()
                .expect("read")
                .into_iter()
                .find(|entry| entry.id == id)
                .expect("entry")
        };

        let lesson = lifecycle
            .ingest_observation(observation("episode-one", true))
            .expect("the lesson's pass")
            .candidate_entry_id
            .expect("a lesson");
        let admitted = entry(&lesson);
        assert_eq!(admitted.kind, KnowledgeKind::StrategyFragment);
        assert_eq!(admitted.confirmation_count, 1);
        assert_eq!(admitted.tier, KnowledgeTier::Transient);
        assert_eq!(
            admitted.half_life_days,
            KnowledgeKind::StrategyFragment.default_half_life_days()
        );

        let mut failure = observation("episode-failed", false);
        failure.task_id = "E24-T06".to_string();
        let warning = lifecycle
            .ingest_observation(failure)
            .expect("the failed attempt")
            .candidate_entry_id
            .expect("a warning");
        let warning = entry(&warning);
        assert_eq!(warning.kind, KnowledgeKind::Warning);
        assert_eq!(warning.tier, KnowledgeTier::Transient);

        let mut reuse = observation("episode-two", true);
        reuse.context_entry_ids = vec![lesson.clone()];
        lifecycle.ingest_observation(reuse).expect("a later pass");
        let confirmed = entry(&lesson);
        assert_eq!(confirmed.confirmation_count, 2);
        assert_eq!(confirmed.tier, KnowledgeTier::Working);
    }

    #[test]
    fn an_observation_confirms_its_own_entry_once_and_context_entries_once() {
        let temp = TempDir::new().expect("tempdir");
        let lifecycle = lifecycle(&temp);
        let first = lifecycle
            .ingest_observation(observation("episode-one", true))
            .expect("first");
        let learned = first.candidate_entry_id.expect("candidate");
        let entry = |id: &str| {
            lifecycle
                .knowledge_store()
                .read_all()
                .expect("read")
                .into_iter()
                .find(|entry| entry.id == id)
                .expect("entry")
        };
        assert_eq!(first.admission_path, RuntimeAdmissionPath::LightAdmitted);
        assert_eq!(entry(&learned).confirmation_count, 1);
        // Its own pass leaves it Transient (find-d03fcd).
        assert_eq!(entry(&learned).tier, KnowledgeTier::Transient);

        // A later pass that surfaced the entry is an independent confirmation,
        // and its repeat of the same knowledge adds no entry.
        let mut reuse = observation("episode-two", true);
        reuse.context_entry_ids = vec![learned.clone()];
        let second = lifecycle.ingest_observation(reuse.clone()).expect("reuse");
        assert_eq!(second.admission_path, RuntimeAdmissionPath::Duplicate);
        assert_eq!(second.candidate_entry_id.as_deref(), Some(learned.as_str()));
        assert_eq!(
            lifecycle.knowledge_store().read_all().expect("read").len(),
            1
        );
        assert_eq!(entry(&learned).confirmation_count, 2);
        assert_eq!(
            entry(&learned).tier,
            KnowledgeTier::Working,
            "a second confirmation makes it Working, and two contexts consolidate nothing \
             (bug-fce0a7)"
        );

        // Replaying the same observation adds nothing.
        lifecycle.ingest_observation(reuse).expect("replay");
        assert_eq!(entry(&learned).confirmation_count, 2);

        // A third context consolidates the lesson.
        let mut third = observation("episode-three", true);
        third.context_entry_ids = vec![learned.clone()];
        lifecycle.ingest_observation(third).expect("third");
        assert_eq!(entry(&learned).confirmation_count, 3);
        assert_eq!(entry(&learned).tier, KnowledgeTier::Consolidated);
    }

    /// bug-2ad4fa: a run's uncommitted entries gain nothing from the run that
    /// wrote them. In phase 5's run 1f677933, T5#1 surfaced T4#3's lesson
    /// and stated a lesson of its own with words in common, and both counted
    /// as an independent confirmation before the run had delivered anything.
    /// A later pass of the same run neither confirms nor reinforces the
    /// provisional lesson, by surfacing it, by a similar lesson or by
    /// repeating it; a committed entry it surfaced is confirmed as before.
    #[test]
    fn a_run_does_not_confirm_its_own_provisional_lessons() {
        let temp = TempDir::new().expect("tempdir");
        let earlier = KnowledgeEntry {
            id: "kn-earlier".to_string(),
            kind: KnowledgeKind::StrategyFragment,
            content: "Each factory preset sets its own master gain.".to_string(),
            tags: vec!["presets".to_string()],
            source_episodes: vec!["earlier-run:p4:T1:1".to_string()],
            ..KnowledgeEntry::default()
        };
        let lifecycle = lifecycle(&temp).with_commit_batch("run-2ad4fa-lifecycle");
        let store = lifecycle.knowledge_store();
        store
            .rewrite_all(&[earlier])
            .expect("seed the committed entry");
        let entry = |id: &str| {
            let entries = store.read_all().expect("read");
            entries
                .into_iter()
                .find(|entry| entry.id == id)
                .expect("entry")
        };
        let pass = |episode: &str, task: &str, lesson: &str| {
            let mut pass = observation(episode, true);
            pass.task_id = task.to_string();
            pass.plan_id = Some("p5-ship".to_string());
            pass.lesson = Some(lesson.to_string());
            pass.task_tags = vec!["plan:p5-ship".to_string()];
            pass
        };
        let gamed_lesson = "quiet presets render showcase artifacts too low, so \
                            tools/render-demos.sh must compensate locally";

        // T4#3 admits its lesson into the run's batch.
        let t4 = pass("run:p5-ship:T4:3", "T4", gamed_lesson);
        let admitted = lifecycle.ingest_observation(t4).expect("T4#3");
        let gamed = admitted.candidate_entry_id.expect("the lesson");
        let before = entry(&gamed);
        assert_eq!(before.commit_batch.as_deref(), Some("run-2ad4fa-lifecycle"));

        // T5#1 surfaced it and the committed entry, passed, and states a
        // lesson that shares words with it.
        let mut t5 = pass(
            "run:p5-ship:T5:1",
            "T5",
            "showcase artifacts install under the bundle, so render the presets first",
        );
        t5.context_entry_ids = vec![gamed.clone(), "kn-earlier".to_string()];
        lifecycle.ingest_observation(t5).expect("T5#1");

        // T6#1 repeats T4's lesson word for word.
        let t6 = pass("run:p5-ship:T6:1", "T6", gamed_lesson);
        let repeat = lifecycle.ingest_observation(t6).expect("T6#1");
        assert_eq!(repeat.admission_path, RuntimeAdmissionPath::Duplicate);
        assert_eq!(repeat.candidate_entry_id.as_deref(), Some(gamed.as_str()));

        let after = entry(&gamed);
        assert_eq!(after.confirmation_count, before.confirmation_count);
        assert_eq!(after.distinct_contexts, before.distinct_contexts);
        assert_eq!(after.tier, before.tier);
        assert_eq!(after.confidence, before.confidence);
        assert_eq!(after.balance, before.balance);
        // The committed entry T5#1 surfaced is reinforced at once, and its
        // confirmation waits for the run's delivery (gap-1220c5).
        let surfaced = entry("kn-earlier");
        assert_eq!(surfaced.confirmation_count, 0);
        assert!(surfaced.balance > 1.0, "{surfaced:?}");
        let pending = store.pending_confirmations().expect("the ledger");
        assert_eq!(pending.len(), 1, "{pending:?}");
        assert_eq!(pending[0].entry, "kn-earlier");
        let delivery =
            crate::knowledge_store::commit::Delivery::Delivered("the run delivered".into());
        let checks = crate::knowledge_store::commit::KnowledgeChecks::new(
            store,
            "run-2ad4fa-lifecycle",
            Vec::new(),
            delivery,
        );
        let proposer = roko_learn::guarded_commit::Proposer::evolved(
            "knowledge",
            crate::knowledge_store::commit::KNOWLEDGE_STORE,
            "run-2ad4fa-lifecycle",
        );
        crate::knowledge_store::commit::propose_batch(
            store,
            "run-2ad4fa-lifecycle",
            &temp.path().join(".roko").join("learn"),
            roko_learn::guarded_commit::GuardMode::Observe,
            &checks,
            &proposer,
        )
        .expect("the run's end");
        assert_eq!(entry("kn-earlier").confirmation_count, 1);
        let committed = entry(&gamed);
        assert_eq!(committed.confirmation_count, before.confirmation_count);
        assert_eq!(committed.commit_batch, None);
    }

    /// bug-2ad4fa: a lesson a person retired absorbs its repeats. A run that
    /// learns it again adds no copy and confirms nothing, and the retirement
    /// ledger counts the relearning, which `roko knowledge stats` shows.
    #[test]
    fn a_retired_lesson_learned_again_is_absorbed_and_counted() {
        let temp = TempDir::new().expect("tempdir");
        let lifecycle = lifecycle(&temp);
        let first = lifecycle
            .ingest_observation(observation("episode-one", true))
            .expect("first");
        let learned = first.candidate_entry_id.expect("candidate");
        let store = lifecycle.knowledge_store();
        let learn_dir = temp.path().join(".roko").join("learn");
        store
            .retire(&learned, "a person judged it wrong", "human", &learn_dir)
            .expect("retired");
        let before = store.read_all().expect("read");

        let again = lifecycle
            .ingest_observation(observation("episode-two", true))
            .expect("again");
        assert_eq!(again.admission_path, RuntimeAdmissionPath::RepeatsRetired);
        assert_eq!(again.candidate_entry_id.as_deref(), Some(learned.as_str()));
        let after = store.read_all().expect("read");
        assert_eq!(after, before, "nothing added, nothing confirmed");
        let retired = store.retirements().expect("the ledger");
        let [entry] = retired.as_slice() else {
            panic!("one retired entry: {retired:?}");
        };
        assert_eq!((entry.id.as_str(), entry.relearned), (learned.as_str(), 1));
    }

    /// backlog 4216 (decision 4201): a verified pass whose agent stated no
    /// lesson admits no entry, though it still writes its receipt; one with
    /// a lesson stores the lesson, tagged as one.
    #[test]
    fn verified_pass_without_lesson_admits_no_entry() {
        let temp = TempDir::new().expect("tempdir");
        let lifecycle = lifecycle(&temp);
        let mut silent = observation("episode-silent", true);
        silent.lesson = None;
        let record = lifecycle.ingest_observation(silent).expect("ingest");
        assert_eq!(record.candidate_entry_id, None);
        assert_eq!(record.admission_path, RuntimeAdmissionPath::NoCandidate);
        let stored = lifecycle.knowledge_store().read_all().expect("read");
        assert!(stored.is_empty(), "{stored:#?}");
        assert_eq!(lifecycle.read_records().expect("receipts").len(), 1);

        let mut stated = observation("episode-stated", true);
        let file = "crates/roko-neuro/src/lifecycle.rs";
        stated.task_tags.push(file.to_string());
        lifecycle.ingest_observation(stated).expect("ingest");
        let entries = lifecycle.knowledge_store().read_all().expect("read");
        let [entry] = entries.as_slice() else {
            panic!("one lesson, one entry: {entries:#?}");
        };
        assert_eq!(entry.content, "Bound retries and verify after each attempt");
        let tags = &entry.tags;
        assert!(tags.contains(&"lesson".to_string()), "{tags:?}");
        assert!(tags.contains(&"roko-neuro".to_string()), "{tags:?}");
    }

    #[test]
    fn e24_batch_distill_rejects_length_mismatch() {
        let temp = TempDir::new().expect("tempdir");
        let lifecycle = lifecycle(&temp);
        assert!(
            lifecycle
                .batch_distill(&[observation("episode", true)], &[])
                .is_err()
        );
    }

    #[cfg(feature = "hdc")]
    #[test]
    fn e24_cross_domain_transfer_is_opt_in_and_idempotent() {
        use roko_primitives::hdc::HdcVector;

        let temp = TempDir::new().expect("tempdir");
        let store = KnowledgeStore::for_workdir(temp.path());
        let vector = HdcVector::from_seed(b"shared-structure")
            .to_bytes()
            .to_vec();
        for (id, domain, confidence) in
            [("source", "networking", 0.8), ("analogy", "database", 0.7)]
        {
            store
                .add(KnowledgeEntry {
                    id: id.to_string(),
                    kind: KnowledgeKind::AntiKnowledge,
                    content: format!("Bounded backoff structure for {domain}"),
                    confidence,
                    confidence_weight: -confidence,
                    source_episodes: vec![format!("episode-{id}")],
                    tags: vec![format!("domain:{domain}"), "bounded-backoff".to_string()],
                    hdc_vector: Some(vector.clone()),
                    ..KnowledgeEntry::default()
                })
                .expect("seed");
        }

        let disabled = RuntimeKnowledgeLifecycle::for_workdir(temp.path());
        let detected = disabled
            .detect_cross_domain_transfers(&store)
            .expect("detect");
        assert_eq!(detected.len(), 1);
        assert!(detected[0].transferred_entry_id.is_none());
        assert_eq!(store.read_all().expect("read").len(), 2);

        let enabled = RuntimeKnowledgeLifecycle::for_workdir(temp.path()).with_config(
            KnowledgeLifecycleConfig {
                auto_cross_domain_transfer: true,
                ..KnowledgeLifecycleConfig::default()
            },
        );
        let created = enabled
            .detect_cross_domain_transfers(&store)
            .expect("transfer");
        assert!(created[0].transferred_entry_id.is_some());
        let after_first = store.read_all().expect("read");
        assert_eq!(after_first.len(), 3);
        let transferred = after_first
            .iter()
            .find(|entry| entry.source_model.as_deref() == Some("cross_domain_transfer"))
            .expect("transferred");
        assert!((transferred.confidence - 0.56).abs() < 1e-9);

        enabled
            .detect_cross_domain_transfers(&store)
            .expect("repeat");
        assert_eq!(store.read_all().expect("read").len(), 3);
    }
}
