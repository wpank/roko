//! [`Compose`](roko_core::Compose) implementations — assemble signals into
//! structured outputs under resource budgets.
//!
//! This crate provides:
//!
//! - [`PromptSection`] — typed payload for a labeled, priority-tagged prompt fragment
//! - [`PromptComposer`] — combines sections into a final prompt under a token budget
//! - [`SectionScorer`] and [`GoalDirectedHeuristicScorer`] — rank sections by
//!   priority/recency or goal-directed heuristic relevance, respectively
//!
//! # Design principle
//!
//! Composers do not read files. The app layer reads files, converts them
//! into `Signal<PromptSection>`s, and passes them to the composer. This is
//! the strict I/O boundary from `02-anti-patterns.md` (rule #8).

// Compose: trait-bound literal returns, float arithmetic, and long assembly functions.
#![allow(
    clippy::derive_partial_eq_without_eq,
    clippy::float_cmp,
    clippy::manual_midpoint,
    clippy::needless_collect,
    clippy::too_many_lines,
    clippy::unnecessary_literal_bound
)]

pub mod error;

pub mod agents_md;
pub mod attention;
pub mod auction;
pub mod budget;
pub mod budget_predictor;
pub mod compaction;
pub mod context_assembler;
pub mod context_mesh;
pub mod conventions;
pub mod cost_attribution;
#[cfg(feature = "cross-cut-functors")]
pub mod cross_cut;
#[cfg(feature = "cross-cut-functors")]
pub mod daimon_functor;
#[cfg(feature = "cross-cut-functors")]
pub mod dreams_functor;
pub mod enrichment;
pub mod foraging;
pub mod gate_feedback;
#[cfg(feature = "cross-cut-functors")]
pub mod memory_functor;
#[cfg(feature = "cross-cut-functors")]
pub mod natural_transforms;
pub mod prompt;
pub mod prompt_assembly_service;
pub mod role_prompts;
#[cfg(feature = "cross-cut-functors")]
pub mod safety_functor;
pub mod scorer;
pub mod strategy;
pub mod system_prompt_builder;
pub mod templates;
pub mod token_counter;

pub use agents_md::AgentsMd;
pub use attention::{
    ModelAttentionCurves, PositionAttentionModel, dynamic_placement, placement_adjusted_score,
};
pub use auction::{
    ArbitrationMechanism, CrossCutArbitrationResult, CrossCutDecisionKind, CrossCutId,
    CrossCutRecommendation, resolve_by_priority, resolve_by_vcg,
};
#[cfg(feature = "cross-cut-functors")]
pub use auction::{CrossCutArbitration, CrossCutArbitrator};
pub use budget::{AdjustedBudget, Complexity, adjusted_adaptive_budget_for, adjusted_budget_for};
pub use budget_predictor::{BudgetPredictor, SectionInfluence, TaskFeatures};
pub use compaction::{ChatMessage, CompactionPolicy, compact_history};
pub use context_assembler::{ContextAssembler, ContextChunk, ContextSource, PadState, TaskInput};
pub use context_mesh::{ContextMesh, SharedContextEntry};
pub use conventions::{ProjectConventions, detect_conventions};
pub use cost_attribution::{CostAttribution, SectionCost};
#[cfg(feature = "cross-cut-functors")]
pub use cross_cut::{CrossCutContext, CrossCutFunctor, CrossCutResult, EnrichedCell, LoopStep};
#[cfg(feature = "cross-cut-functors")]
pub use daimon_functor::{DaimonFunctor, PROSPECT_ALPHA, PROSPECT_LAMBDA, prospect_value};
#[cfg(feature = "cross-cut-functors")]
pub use dreams_functor::{DreamConsumptionReport, DreamOutputConsumer, DreamsFunctor};
pub use error::ComposeError;
pub use foraging::{
    MultiPatchForager, RetrievalSignal, SourceForagingProfile, estimate_context_sufficiency,
    should_stop_searching, social_foraging_boost,
};
pub use gate_feedback::{GateFeedback, MAX_GATE_FEEDBACK_LINES};
#[cfg(feature = "cross-cut-functors")]
pub use memory_functor::MemoryFunctor;
#[cfg(feature = "cross-cut-functors")]
pub use natural_transforms::{
    DaimonAssessment, DreamAffectInput, DreamConsolidationInput, GateFailureCascade, MemoryOutcome,
    NaturalTransformation, eta_DM, eta_DN, eta_MD, eta_MN, eta_ND, eta_NM,
    run_gate_failure_cascade,
};
pub use prompt::{
    AttentionBidder, COMPOSITION_MANIFEST_TAG, CacheLayer, CandidateScoreResult,
    CompositionManifest, ContextStrategy, ExcludedSectionMeta, IncludedSectionMeta, Placement,
    PromptBuild, PromptComposer, PromptSection, ScoredSignalMeta, SectionPriority, estimate_tokens,
};
pub use prompt_assembly_service::PromptAssemblyService;
pub use role_prompts::{
    BuiltinRolePolicy, DEFAULT_CONVENTIONS_SUFFIX, MANIFEST_BACKED_CORE_ROLES, RolePromptSource,
    RoleSystemPromptSpec, TaskContext, builtin_prompt_policy_for,
    builtin_role_policy_from_manifest, builtin_role_policy_manifest_for, builtin_role_profile_for,
    manifest_backed_core_roles, role_identity_for, role_prompt_source_for,
    tool_allowlist_instructions,
};
#[cfg(feature = "cross-cut-functors")]
pub use safety_functor::SafetyFunctor;
pub use scorer::{ActiveInferenceScorer, GoalDirectedHeuristicScorer, SectionScorer};
pub use strategy::CompositionStrategy;
pub use system_prompt_builder::{
    FILE_CONTEXT_HEADING, SystemPromptBuilder, section_heading_for_name,
};
pub use templates::{
    ConductorTemplate, ImplementerInput, ImplementerLanguage, ImplementerTemplate, PlanSlice,
    PromptBudget, QuickFixInput, QuickFixTemplate, QuickReviewerInput, QuickReviewerTemplate,
    RefactorerTemplate, ResearcherTemplate, Reviewer, ReviewerInput, ReviewerTemplate,
    RolePromptTemplate, ScribeInput, ScribeTemplate, budget_for, language_workspace_guidance,
    scribe::ScribeVariant,
};
pub use token_counter::TokenCounter;
