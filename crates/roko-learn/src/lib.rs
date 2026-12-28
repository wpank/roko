//! Learning for roko: the stores a run learns into and the policies that read
//! them back.
//!
//! roko-learn is a library, not a runtime. Graph runs drive it from roko-cli:
//! `graph_execution/plan_runner.rs` builds the run's feedback sinks
//! (`runtime_feedback/` there) and the per-attempt code in `graph_task_dispatch/`
//! calls these stores directly. Shared JSON stores under `.roko/learn/` are
//! written through a locked read-merge-write (`roko_fs::with_locked_json_transaction`),
//! so roko serve and a plan run can share a workspace without losing updates.
//!
//! # Modules, by who uses them
//!
//! Graph runs:
//! - records and audit: [`telemetry`] (attempt lines, settled verdicts, the run
//!   manifest, decision and exposure rows), [`loop_audit`] (the M2 loop auditor
//!   and the loop census), [`run_metrics`], [`routing_log`], [`efficiency`],
//!   [`costs_db`], [`costs_log`], [`episode_logger`] (`.roko/episodes.jsonl`),
//!   [`hdc_fingerprint`];
//! - model routing: [`cascade_router`] (with [`cascade`]) over [`model_router`]'s
//!   LinUCB, saved through [`model_call_feedback`]'s journal, the [`wal`] and
//!   [`router_commit`]'s guarded commit ([`guarded_commit`]);
//! - providers: [`provider_health`], [`provider_failover`], [`latency`];
//! - prompts and checks: [`playbook`], [`section_effect`], [`prompt_experiment`],
//!   [`reflex_store`], [`error_pattern_store`], [`hindsight`], [`failure_text`],
//!   [`error_enrichment`];
//! - controllers and forecasts: [`homeostasis`] (M1), [`self_model`] (M3),
//!   [`oracles`], [`tier_limits`], [`task_estimate`].
//!
//! Capture episodes (research, plan writing, agent exec, bench): [`runtime_feedback`]'s
//! `LearningRuntime`, which records a capture and trains nothing.
//!
//! Views and roko serve: [`aggregate`], [`anomaly`],
//! [`cfactor`], [`cost_projection`], [`cost_table`], [`events`], [`feedback_service`],
//! [`gate_gaming`], [`post_gate_reflection`],
//! [`provider_model_outcome`], [`retrieval_outcome`], [`section_outcome`].
//!
//! Every path that calls a paid model (plan runs, chat, ACP, research, plan
//! writing, the vision loop, roko serve, distillation): [`spend_ceilings`],
//! the daily and session ceilings checked before each call, over
//! [`costs_log`].
//!
//! Other crates: [`conductor`] (roko-conductor),
//! [`heuristics`] and [`pattern_discovery`] (roko-dreams, roko-neuro),
//! [`hdc_clustering`] (roko-neuro), [`skill_library`] (prompting, roko-compose).
//!
//! Internal helpers: [`bandits`] (the EWC regularizer LinUCB's arms carry),
//! [`bayesian_confidence`], [`calibration_policy`], [`pareto`], [`verdict_scorer`],
//! [`prediction`], [`timeout_tracker`], [`playbook_rules`], [`error`];
//! `active_inference` behind the `active-inference` feature.
//!
//! # Who writes each store
//!
//! Learned state, what a later dispatch reads back to choose, changes only
//! from a settled verdict on the Graph path. A capture (research, plan
//! writing, agent exec, bench, chat, an ACP prompt) has no verdict: its
//! caller sets `success`. It records what it can know (its episode, its
//! cost, its provider's health) and trains nothing (find-e6f156, decided
//! 2026-12-11). Paths are under `.roko/learn/` unless they say otherwise.
//!
//! | Store | Writer | Rule |
//! |---|---|---|
//! | `.roko/episodes.jsonl` | Graph runs (roko-cli `EpisodeSink`); captures ([`runtime_feedback::LearningRuntime`], ACP) | append-only; a learner reads the episode's `learning_label` |
//! | `costs.jsonl` | every paid model call: Graph runs, captures, chat, ACP prompts, roko serve, distillation, each through [`costs_log::CostsLog`], the log's one locked appender | append-only, a row per call or unit of calls; a rotated archive's rows count for their day, and the daily ceiling ([`spend_ceilings`]) reads the day again before every model call |
//! | `efficiency.jsonl` | every priced model call: Graph runs, captures, chat, distillation | append-only, a row per call |
//! | `efficiency-summaries.jsonl`, `gate-outcomes.jsonl`, `retry-outcomes.jsonl`, `knowledge-seeds.jsonl`, `provider-model-outcomes.jsonl` | captures ([`runtime_feedback::LearningRuntime`]) | append-only records derived from the capture's episode |
//! | `provider-health.json` | the provider-call boundary: Graph dispatch, captures, ACP, serve ([`provider_health`]) | locked merge; the newest record per provider wins |
//! | `cascade-router.json`, `wal/` | Graph runs: the routing sink journals each settled outcome, and the run saves the router at its end ([`model_call_feedback::ModelCallJournal`]). Calls outside Graph runs (captures, chat, ACP, the vision loop, bench, roko serve) only read it (find-c4e0f8) | the router learns from its own picks' learning labels (decision 4111); a locked delta merge |
//! | `experiments.json` | Graph runs (roko-cli `graph_task_dispatch/prompt_experiment.rs`). An ACP prompt draws no arm, and roko serve's template dispatch and feedback settle no trial (find-c4e0f8) | a locked transaction; a trial settles once |
//! | `playbooks/` | Graph runs (`VerifiedPlaybookSink`, attempt outcomes, hindsight) | verified passes |
//! | `section-effects.json` | Graph runs, through [`feedback_service`] | model-call outcomes by prompt section |
//! | `gate-thresholds.json` | Graph runs (roko-cli `graph_task_dispatch/gate_learning.rs`) | `GateThresholds::update_locked` |
//! | the controllers' and auditors' stores (homeostasis, self-model, loop audit, run metrics, section bandit, reflexes, error patterns, knowledge feedback) | Graph runs | settled verdicts |
//! | `c-factor.jsonl` | `roko status`, `roko knowledge`, `roko bench` ([`runtime_feedback::refresh_cfactor_snapshot`]) | a snapshot appended on request |
//! | `skills.json`, `playbook-rules.toml`, `post-gate-reflections.json`, `latency-stats.json` | none: prompting, `roko learn` and model routing read them | learned state that no Graph-path learner writes |

#![deny(missing_docs)]
// Learning crate: numerics/telemetry-heavy with many trait impls returning literal &str,
// collapsible if chains in analysis code, and long aggregation functions.
#![allow(
    clippy::collapsible_if,
    clippy::collection_is_never_read,
    clippy::derivable_impls,
    clippy::derive_partial_eq_without_eq,
    clippy::float_cmp,
    clippy::implicit_hasher,
    clippy::iter_cloned_collect,
    clippy::many_single_char_names,
    clippy::needless_borrow,
    clippy::needless_collect,
    clippy::needless_continue,
    clippy::needless_range_loop,
    clippy::redundant_closure,
    clippy::struct_field_names,
    clippy::too_long_first_doc_paragraph,
    clippy::too_many_lines,
    clippy::unnecessary_literal_bound,
    clippy::question_mark,
    clippy::use_self
)]

/// Active inference helpers for tier routing support.
#[cfg(feature = "active-inference")]
pub mod active_inference;
/// Efficiency trend aggregation helpers for JSONL telemetry.
pub mod aggregate;
pub mod anomaly;
pub mod bandits;
/// Bayesian confidence updating using Beta-Binomial conjugate model (AS-07).
pub mod bayesian_confidence;
/// Bus-backed calibration policy for predict-publish-correct loop (LEARN-09).
pub mod calibration_policy;
/// Extracted submodules for cascade router types, helpers, and persistence.
pub mod cascade;
pub mod cascade_router;
pub mod cfactor;
/// Learned intervention policy for conductor retries and aborts.
pub mod conductor;
/// Pre-dispatch cost projection for budget estimation.
pub mod cost_projection;
pub mod cost_table;
pub mod costs_db;
pub mod costs_log;
pub mod efficiency;
pub mod episode_logger;
/// Crate-level error types.
pub mod error;
/// Cheap pre-processing of noisy gate failures into retry-ready diagnoses.
pub mod error_enrichment;
/// Persistent storage for error patterns discovered during plan execution.
pub mod error_pattern_store;
/// Unified learning events emitted by routing, evaluation, and runtime feedback.
pub mod events;
/// What a failed check printed: its failure lines, its failing test cases
/// and a failure-first excerpt for the retry (bug-3e3d08).
pub mod failure_text;
/// Concrete feedback sink for workflow learning telemetry.
pub mod feedback_service;
/// Guarded commit (P21): last-known-good snapshots of learned stores,
/// held-out and anchor checks, and rollback.
pub mod guarded_commit;
pub mod hdc_clustering;
/// HDC fingerprint helpers for episode memory.
pub mod hdc_fingerprint;
/// Heuristic, worldview, and research-provenance shells for learning parity.
pub mod heuristics;
/// Append-only hindsight corrections for recent episode outcomes.
pub mod hindsight;
/// M1, the ultrastable controller (S06): task resolutions, essential
/// variables, change detectors and the controller's parts.
pub mod homeostasis;
/// Rolling latency EMAs and percentiles for routing feedback.
pub mod latency;
pub mod loop_audit;
/// Durable direct model-call feedback recorder.
pub mod model_call_feedback;
pub mod model_router;
/// Domain-specific Oracle implementations (Chain, Coding, Research) and witness verification.
pub mod oracles;
pub mod pareto;
pub mod pattern_discovery;
pub mod playbook;
pub mod playbook_rules;
/// Structured post-gate reflections and reflection-derived playbook candidates.
pub mod post_gate_reflection;
pub mod prediction;
pub mod prompt_experiment;
/// Provider failover, the policy every dispatch path shares (gap-28ceb9).
pub mod provider_failover;
pub mod provider_health;
/// Provider/model pass-rate outcome telemetry for future routing bandits.
pub mod provider_model_outcome;
/// T0 reflex store — condition-action pairs learned from T2 episode promotions.
pub mod reflex_store;
/// RAG-10: Retrieval outcome JSONL telemetry with gate-pass correlation.
pub mod retrieval_outcome;
/// Guarded commit for the cascade router: held-out and anchor checks before
/// its snapshot is replaced (P21, 8136).
pub mod router_commit;
/// Append-only routing-decision audit log for explainability and dashboards.
pub mod routing_log;
/// Structured run-metrics persistence for plan runs.
pub mod run_metrics;
pub mod runtime_feedback;
/// The one Beta sampler roko-learn's Thompson draws use.
pub(crate) mod sampling;
pub mod section_effect;
/// Prompt/context section outcome telemetry for future adaptive policy.
pub mod section_outcome;
/// M3: the calibrated self-model that forecasts each arm's pass, false-green, cost and latency.
pub mod self_model;
pub mod skill_library;
pub mod spend_ceilings;
/// Cost and time estimates for plan tasks on the model ladder, from similar tasks' recent attempts.
pub mod task_estimate;
pub mod telemetry;
/// Turn caps and attempt timeouts per task tier, learned from settled attempts.
pub mod tier_limits;
/// P3-24: Timeout auto-adjustment tracker and EMA-based suggestions.
pub mod timeout_tracker;
/// Verdict-aware scoring and routing history for gate-verdict re-entry (GATE-05).
pub mod verdict_scorer;
/// Write-Ahead Log for crash-safe learning state persistence.
pub mod wal;

/// Gate gaming detector — flags rising pass rates paired with falling quality.
pub mod gate_gaming;

pub use error::LearnError;
pub use feedback_service::{FeedbackService, KnowledgeOutcome};
pub use gate_gaming::{GamingAlert, GamingObservation, GateGamingDetector};
