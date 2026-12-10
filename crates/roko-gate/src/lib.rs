//! Verification gates for Roko: the checks, the failure analysis and the
//! deep-audit machinery a run uses to decide whether an attempt's work is
//! done.
//!
//! A gate is a [`Verify`](roko_core::Verify) impl: it reads a
//! [`GatePayload`] from its input signal, runs a real tool against
//! `payload.working_dir` (a compiler, a test runner, a linter, a shell
//! command) and returns a [`Verdict`](roko_core::Verdict).
//!
//! # Which gates run where
//!
//! Four callers run gates, and they use different parts of this crate. Read
//! this map before assuming a gate runs on a plan task.
//!
//! ## 1. A Graph plan task (the default path)
//!
//! roko-cli's `GraphTaskDispatcher::run_verify_steps`
//! (`graph_task_dispatch/verification.rs`) checks every attempt of every
//! plan task, `roko run` one-task plans included. It does not run the rung
//! ladder below. It runs:
//!
//! - the task's authored `[[verify]]` steps, then the workspace
//!   `[[gates.rungs]]` commands the task's work-domain pack selects
//!   (`graph_task_dispatch/pack_rungs.rs`), each as a [`ShellGate`]
//!   (`bash -c <command>`) under the run's compile lock;
//! - pack rungs of other kinds once those pass: [`schema_gate`] (`schema`),
//!   [`evidence_judge`] with [`AgentJudgeOracle`] (`judge`),
//!   [`check_citations`] (`citations`); a `bench` verify step's output goes
//!   through [`BenchmarkRegressionGate::judge_output`](benchmark_gate::BenchmarkRegressionGate::judge_output),
//!   and an advisory judge step through [`llm_judge_gate`];
//! - analysis for the retry feedback and the verdict record:
//!   [`classify_step_failure`] and [`compile_errors`], [`parse_test_counts`],
//!   [`analyze_diff`], [`attempt_diff`]'s gaming screens, [`spec_quality`],
//!   [`error_patterns`], [`process_reward`] (which ends a try whose steps
//!   keep failing early) and [`adaptive_threshold`];
//! - the deep-audit lottery over green attempts: [`audit`].
//!
//! ## 2. `ProductionGateService`: the 7-rung ladder
//!
//! [`ProductionGateService`] runs the canonical ladder through
//! [`rung_dispatch::run_canonical_rung`] over [`GatePipelineBuilder`]:
//!
//! | Rung | Index | Gates |
//! |------|-------|-------|
//! | `Compile` | 0 | [`CompileGate`] |
//! | `Lint` | 1 | [`ClippyGate`] |
//! | `Test` | 2 | [`TestGate`] |
//! | `Symbol` | 3 | [`SymbolGate`](symbol_gate::SymbolGate) |
//! | `GeneratedTest` | 4 | [`GeneratedTestGate`](generated_test_gate::GeneratedTestGate) + [`VerifyChainGate`](verify_chain_gate::VerifyChainGate) |
//! | `PropertyTest` | 5 | [`PropertyTestGate`](property_test_gate::PropertyTestGate) + [`FactCheckGate`] |
//! | `Integration` | 6 | [`LlmJudgeGate`](llm_judge_gate::LlmJudgeGate) + [`IntegrationGate`](integration_gate::IntegrationGate) |
//!
//! Only two callers reach it: `roko plan run --rich-topology` (off by
//! default; the rich topology's `plan.gate` nodes are roko-graph's
//! `PlanGateCell`, served by roko-cli's `RunnerProductionGateAdapter`) and
//! `roko audit` re-runs (decision 7102). A default run never touches rungs
//! 3 to 6 or their gates. [`rung_selector`] picks rungs by
//! [`PlanComplexity`], and roko-cli's `runner/cargo_command.rs` reads the
//! selected rung labels.
//!
//! ## 3. Other runners
//!
//! - roko-acp runs [`CompileGate`], then [`TestGate`], then [`ClippyGate`]
//!   itself after an editor session's turn (`roko-acp/src/runner.rs`).
//! - roko-serve's `ServiceFactory` builds a [`GateService`] as its bundle's
//!   `GateRunner`; nothing calls that runner yet.
//! - roko-serve's bench route runs a [`ShellGate`].
//!
//! ## 4. Kept only for tests
//!
//! - roko-cli's `run_gate_once` (`runner/gate_dispatch.rs`), the deleted
//!   Runner-v2 loop's rung executor, pins behaviour [`ProductionGateService`]
//!   does not have yet (gap-c42c8e). It uses [`VerdictPublisher`], [`DiffGate`]
//!   and the rung-dispatch helpers.
//! - [`graph_cell::GatePipelineCell`] wraps [`ProductionGateRunner`] as a Graph
//!   cell; production uses roko-graph's `PlanGateCell` instead.
//!
//! Parked behind features: `spc` (the `spc`, `hotelling` and `pelt` modules)
//! and `chaos`.

// Gate crate: many gate structs with trait-bound literal returns, numeric thresholds,
// and long verification functions. These lints are pervasive and structural.
#![allow(
    clippy::collection_is_never_read,
    clippy::literal_string_with_formatting_args,
    clippy::manual_clamp,
    clippy::derivable_impls,
    clippy::derive_partial_eq_without_eq,
    clippy::missing_fields_in_debug,
    clippy::module_name_repetitions,
    clippy::needless_range_loop,
    clippy::redundant_closure,
    clippy::struct_field_names,
    clippy::too_many_lines,
    clippy::unnecessary_literal_bound,
    clippy::unreadable_literal
)]

pub mod adaptive_threshold;

/// Chaos engineering / fault injection framework for evaluation testing.
///
/// Compiled only when the `chaos` feature is enabled. Activate with:
/// `cargo test -p roko-gate --features chaos`
/// and set `ROKO_CHAOS_MODE=1` to opt in at runtime.
#[cfg(feature = "chaos")]
pub mod chaos;

pub mod acceptance_contract;
pub mod agent_judge;
pub mod artifact_store;
pub mod attempt_diff;
pub mod audit;
/// Criterion benchmark regression detection: parse JSON output, compare against baselines.
pub mod benchmark_gate;
mod cancel_safe_command;
#[cfg(all(test, unix))]
mod check_env_probe;
pub mod citation_gate;
pub mod clippy_gate;
pub mod compile;
/// Structured compile error classification: parse cargo JSON, classify by category.
pub mod compile_errors;
pub mod diff_gate;
pub mod error;
pub mod error_patterns;
pub mod evidence_judge;
pub mod fact_check;
pub mod feedback;
pub mod gate_env;
pub mod gate_pipeline;
pub mod gate_service;
pub mod generated_test_gate;
/// Graph-compatible Cell wrapper for the production gate pipeline (#250).
pub mod graph_cell;
/// Multi-gate joint anomaly detection via Hotelling's T-squared (GATE-08).
#[cfg(feature = "spc")]
pub mod hotelling;
pub mod integration_gate;
pub mod judge_calibration;
pub mod llm_judge_gate;
pub mod output_text;
pub mod payload;
/// PELT (Pruned Exact Linear Time) offline change point detection (P1-13).
#[cfg(feature = "spc")]
pub mod pelt;
pub mod process_reward;
/// Production gate request types shared between Runner-v2 and Graph (#250).
pub mod production_request;
/// Production gate service trait and implementation (#250/#275).
pub mod production_service;
/// Production gate verdict types shared between Runner-v2 and Graph (#250).
pub mod production_verdict;
pub mod property_test_gate;
/// Shared gate metadata, status conversion, and alias/rung resolution.
pub mod registry;
pub mod review_verdict;
pub mod rung_dispatch;
pub mod rung_selector;
pub mod schema_gate;
pub mod shell;
/// Statistical Process Control extensions: CUSUM, EWMA Control Chart, BOCPD (GATE-01).
#[cfg(feature = "spc")]
pub mod spc;
/// Static spec-quality score for task specs: speclint's `sq-2` rules (S07.7).
pub mod spec_quality;
pub mod symbol_gate;
pub mod test_gate;
pub mod verdict_publisher;
pub mod verify_chain_gate;
pub mod verify_shell;

pub use acceptance_contract::{
    AcceptanceContract, AcceptanceDecision, AcceptanceIssue, AcceptanceOutcome, GateRequirement,
    GateRequirementKind, NoStubRequirement, ParityLedgerRequirement, ParityLedgerRequirementRow,
    RecoveryRequirement, RequiredNextAction, ReviewVerdictEvidence, ReviewVerdictRequirement,
    StructuredAgentOutputRequirement,
};
pub use adaptive_threshold::{AdaptiveThresholds, RungStats, TOTAL_RUNGS};
pub use agent_judge::AgentJudgeOracle;
pub use artifact_store::ArtifactStore;
pub use benchmark_gate::{BenchmarkComparison, BenchmarkRegressionGate};
/// Run a check command in a process group of its own that dies with its
/// future (bug-7b62ff).
pub use cancel_safe_command::output as output_in_own_group;
pub use citation_gate::{
    Citation, CitationResolver, HttpCitationResolver, Resolution, check_citations,
    extract_citations,
};
pub use clippy_gate::ClippyGate;
pub use compile::CompileGate;
pub use compile_errors::{
    CompileError, CompileErrorSummary, ErrorCategory, FailureClass, GateFailureAction,
    GateFailureClassification, GateFailureKind, GateFailureRecord, GateRetryPolicy,
    classify_error_code, classify_gate_failure, classify_step_failure, parse_cargo_json,
    parse_plain_stderr, render_failure_classification, structured_gate_failure, verdict_timed_out,
};
pub use diff_gate::{DiffAnalysis, DiffGate, DiffPayload, analyze_diff};
pub use error::GateError;
pub use error_patterns::{
    FailurePatternRecord, error_key, extract_error_digest, records_from_classification,
    records_from_parsed_review_verdict,
};
pub use fact_check::{FactCheckGate, SearchHit, SearchOracle};
pub use feedback::{FeedbackItem, GateFeedback, Severity, feedback_for_agent};
pub use gate_env::{
    check_env_error, inherit_gate_env, inherit_gate_env_from, inherit_gate_env_std,
};
pub use gate_pipeline::{ComposedGatePipeline, GateComposition, GatePipeline};
pub use gate_service::GateService;
#[cfg(feature = "spc")]
pub use hotelling::{HotellingDetector, JointAnomalyResult};
pub use payload::{BuildSystem, GatePayload, TestSelector};
pub use process_reward::{
    AggregateMethod, ProcessRewardModel, ReasoningStep, StepVerdict, TurnSnapshot,
};
pub use registry::{
    GateKind, GateRegistry, GateSpec, GateStatus, TEST_PHASE_NAMES, is_deterministic_gate,
    rung_for_gate_name, rung_for_verify_phase,
};
pub use review_verdict::{
    ParsedReviewVerdict, ReviewParseSource, ReviewVerdict, ReviewVerdictContext,
    parse_structured_review_verdict,
};
pub use rung_dispatch::{
    GatePipelineBuilder, RungExecutionConfig, RungExecutionInputs, run_canonical_rung,
    run_diff_gate, run_rung,
};
pub use rung_selector::{PlanComplexity, Rung, RungCaps, is_selected, select_rungs};
pub use shell::{OutputLine, OutputStream, ShellGate};
#[cfg(feature = "spc")]
pub use spc::{
    BocpdDetector, ChangePoint, ControlStatus, CusumDetector, CusumShift, EwmaControlChart,
    SpcAlert, SpcDetector,
};
pub use test_gate::{TestGate, parse_test_counts};
pub use verdict_publisher::VerdictPublisher;

// ─── Production pipeline types (#250 / #275) ────────────────────────────────
pub use graph_cell::{GatePipelineCell, GatePipelineCellInput, GraphEventProgressSink};
pub use production_request::{GateTaskContextSpec, ProductionGateRequest, VerifyStepSpec};
pub use production_service::{
    GatePipelineProgress, NoopProgressSink, ProductionGateRunner, ProductionGateService,
    ProgressSink,
};
pub use production_verdict::{
    EvidenceRef, PipelineOutcome, ProductionGateRungVerdict, ProductionGateVerdictV1, RungState,
    VERDICT_SCHEMA_VERSION,
};
