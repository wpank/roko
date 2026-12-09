//! `roko-runtime` -- shared async runtime primitives for Roko.
//!
//! - **[`process`]**: process lifecycle management (spawn, track, kill, reap)
//!   behind `ProcessSupervisor`.
//! - **[`event_bus`]** and **[`pulse_bus`]**: typed, bounded broadcast
//!   channels with replay.
//! - **[`cancel`]**: cooperative cancellation tokens and shutdown
//!   coordination.
//! - **[`state_hub`]**: the push dashboard state (`DashboardEvent` in, a
//!   `watch` snapshot out) the TUI, SSE and WebSocket read, and
//!   [`state_snapshot`], the checksummed orchestration state snapshot.
//! - **[`run_registry`]**: each plan's runs under `.roko/runs/` and the
//!   new, resume or rerun decision.
//! - **[`run_report`]**: the report of a one-task `roko run`.
//! - **[`jsonl_logger`]**: serve's runtime-event log
//!   (`.roko/runtime-events.jsonl`); [`http_event_sink`] forwards events.
//! - **[`lens_executor`]** and the built-in lenses: the telemetry projections
//!   a graph's lenses compute, with [`telemetry_projection_aggregator`].
//! - **[`connector_runtime`]**: supervised HTTP JSON connectors.
//!
//! Parked behind cargo features (decision 9201, decision 12): the cognitive
//! clock (`cognitive-clock`: `heartbeat`, `heartbeat_attention`,
//! `heartbeat_probes`, `theta_consumer`, `delta_consumer`) and the channel
//! layer (`channels`: `platforms`, `adapters`, `channel_binding` and the
//! `reactive_agent` supervisor it runs on).
//!
//! # Design principles
//!
//! 1. **No domain types.** This crate knows nothing about agents, plans, gates, or TUI.
//!    It provides generic infrastructure that higher layers parameterise.
//! 2. **Tokio-native.** All primitives are `Send + Sync + 'static` and designed for
//!    multi-task Tokio runtimes.
//! 3. **Zero unsafe.** All concurrency goes through `tokio::sync` or `std::sync::atomic`.

#[cfg(feature = "channels")]
pub mod adapters;
pub mod builtin_lenses_derived;
pub mod builtin_lenses_health;
pub mod builtin_lenses_performance;
pub mod cancel;
#[cfg(feature = "channels")]
pub mod channel_binding;
pub mod connector_runtime;
#[cfg(feature = "cognitive-clock")]
pub mod delta_consumer;
pub mod demurrage_consumer;
pub mod event_bus;
#[cfg(feature = "cognitive-clock")]
pub mod heartbeat;
#[cfg(feature = "cognitive-clock")]
pub mod heartbeat_attention;
#[cfg(feature = "cognitive-clock")]
pub mod heartbeat_probes;
pub mod heartbeat_types;
pub mod http_event_sink;
pub mod jsonl_logger;
pub mod lens_executor;
pub mod lifecycle;
#[cfg(feature = "channels")]
pub mod platforms;
pub mod process;
pub mod projection;
pub mod pulse_bus;
/// Reactive agent lifecycle supervisor -- trigger-based wake/sleep loop.
/// Only the parked channel layer (`channel_binding`) runs on it.
#[cfg(feature = "channels")]
pub mod reactive_agent;
/// Plan-scoped run registry: tracks all runs for a plan with state.
pub mod run_registry;
pub mod run_report;
pub mod runtime_event_dashboard;
pub mod state_hub;
pub mod state_snapshot;
pub mod telemetry_projection_aggregator;
#[cfg(feature = "cognitive-clock")]
pub mod theta_consumer;

pub use builtin_lenses_derived::{
    AnomalyLens, CFactorLens, CollectiveIntelligenceLens, TrendLens, UsageLens,
};
pub use builtin_lenses_health::{
    BudgetLens, DriftLens, ErrorLens, TriggerLens, create_builtin_health_lens,
};
pub use builtin_lenses_performance::{
    EfficiencyLens, LatencyLens, QualityLens, RagPerformanceLens, VerifyLens,
};
pub use cancel::CancelToken;
pub use connector_runtime::{
    ConnectorRuntime, ConnectorRuntimeStatus, ConnectorSupervisionStatus,
    ConnectorSupervisorOptions, ConnectorSupervisorState, HttpJsonConnector, MAX_ENDPOINT_BYTES,
    MAX_HEADER_BYTES, MAX_HEALTH_INTERVAL_SECS, MAX_HTTP_JSON_BYTES, MAX_HTTP_TIMEOUT_MS,
    MAX_MANAGED_CONNECTORS, MAX_OPERATION_BYTES, MAX_QUERY_BYTES, MAX_RECONNECT_ATTEMPTS,
    MAX_RECONNECT_DELAY_MS, SharedConnectorRegistry,
};
// EffectServices retired with WorkflowEngine (#276)
pub use http_event_sink::HttpEventSink;
// Foundation types re-exported from roko-core for backwards compatibility
pub use jsonl_logger::JsonlLogger;
pub use lens_executor::{
    EventCostLens, LensBackpressurePolicy, LensBreakerConfig, LensDispatchReport,
    LensEnqueueOutcome, LensExecutionOutcome, LensExecutionRecord, LensExecutor, LensQueueConfig,
    LensRuntimeStatus, QueuedLensExecutor,
};
pub use lifecycle::{
    Agent, AgentLifecycleState, AgentProvisioningState, AgentState, ConfigDrift, DegradationStage,
    GitOpsConfig, GitOpsRetryPolicy, HealthProbeConfig, HookSpec, LifecycleHooks,
    LifecycleTransition, LifecycleTransitionReason, MachineLifecycleState, MeshRegistered,
    NeuroInitialized, ProbeHandler, ProbeSpec, Ready, ResourcesAllocated, RestartBackoff,
    RoutingConfigured, ToolsLoaded, Unvalidated, Validated,
};
pub use projection::{RunSummary, RuntimeProjection};
pub use pulse_bus::{PulseBus, PulseBusReceiver};
#[cfg(feature = "channels")]
pub use reactive_agent::{
    ReactiveAgentConfig, ReactiveAgentHandle, ReactiveAgentStatus, ReactiveAgentSupervisor,
    ReactiveHandler, ReactiveWakeEvent, TriggerCondition, WakeError, condition_for_any_trigger,
    condition_for_trigger_name,
};
pub use roko_core::RuntimeEvent;
pub use roko_core::foundation::{
    ChatMessage, EventConsumer, FeedbackEvent, FeedbackSink, GateConfig, GateReport, GateRunner,
    GateVerdict, MessageRole, ModelCallRequest, ModelCallResponse, ModelCaller, PromptAssembler,
    PromptSpec, ShellGateCommand, TokenUsage,
};
pub use run_registry::{
    ExecutionRunContext, RunIndex, RunIndexEntry, RunIntent, RunManifest, RunRegistry,
    RunRegistryError, RunScope, RunStartDecision, RunStatus, compute_plan_fingerprint,
    compute_task_graph_fingerprint, migrate_legacy_singleton,
};
pub use run_report::{GateOutcome, WorkflowOutcome, WorkflowRunReport};
pub use runtime_event_dashboard::{ProjectionResult, RuntimeEventDashboardProjector};
pub use state_hub::{
    DEFAULT_PROJECTION_HISTORY_CAPACITY, DEFAULT_PROJECTION_HISTORY_RETENTION, LensOperatorStatus,
    LensQueueSnapshot, LensRuntimeControl, LensRuntimeSnapshot, ProjectionState, SharedStateHub,
    StateHub, StateHubMaterializedSnapshot, StateHubSender, StateHubSnapshotProvenance,
    shared_state_hub,
};
pub use state_snapshot::{
    DurableDashboardProjection, DurableRunnerProjection, LEGACY_EXECUTOR_RELATIVE_PATH,
    MAX_DURABLE_RUNNER_PROJECTION_BYTES, RunnerProjectionSource, STATE_SNAPSHOT_RELATIVE_PATH,
    STATE_SNAPSHOT_VERSION, StateSnapshot, load_durable_dashboard_projection,
    load_durable_runner_projection, validate_state_snapshot,
};
// task_scheduler retired with WorkflowEngine
pub use telemetry_projection_aggregator::{
    LensPayload, LensSignalEnvelope, ProjectionUpdate, TelemetryProjectionAggregator,
    TelemetryProjectionError, TelemetryProjectionState,
};

#[cfg(test)]
mod contract_guards {
    use roko_core::RuntimeEvent;
    use roko_core::runtime_event::{RuntimeEventEnvelope, WorkflowOutcome};
    use std::path::{Path, PathBuf};

    fn runtime_src_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
    }

    fn rust_source_files(dir: &Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files.extend(rust_source_files(&path));
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
        files
    }

    fn runtime_source() -> String {
        rust_source_files(&runtime_src_dir())
            .into_iter()
            .map(|path| std::fs::read_to_string(path).unwrap())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn runtime_does_not_define_duplicate_foundation_contracts() {
        let source = runtime_source();
        let trait_prefix = "pub trait ";
        let struct_prefix = "pub struct ";

        for forbidden in [
            [trait_prefix, "AffectPolicy"].concat(),
            [trait_prefix, "DispatchModulation"].concat(),
            [struct_prefix, "DispatchModulation"].concat(),
        ] {
            assert!(
                !source.contains(&forbidden),
                "runtime must import foundation contract `{forbidden}` from roko-core"
            );
        }
    }

    #[test]
    fn jsonl_logger_does_not_serialize_events_as_debug_strings() {
        let source = std::fs::read_to_string(runtime_src_dir().join("jsonl_logger.rs")).unwrap();
        let debug_format = ["format!(\"", "{:", "?}", "\""].concat();
        let captured_debug = ["{", "event", ":", "?", "}"].concat();

        assert!(
            !source.contains(&debug_format),
            "jsonl logger must serialize events with serde_json, not Debug formatting"
        );
        assert!(
            !source.contains(&captured_debug),
            "jsonl logger must not use captured Debug formatting as an event contract"
        );
    }

    #[test]
    fn runtime_event_envelopes_round_trip_as_json() {
        let events = vec![
            RuntimeEvent::WorkflowStarted {
                run_id: "run-1".into(),
                template: "express".into(),
                prompt: "fix bug".into(),
            },
            RuntimeEvent::PhaseTransition {
                run_id: "run-1".into(),
                from: "plan".into(),
                to: "execute".into(),
            },
            RuntimeEvent::AgentSpawned {
                run_id: "run-1".into(),
                agent_id: "agent-1".into(),
                role: "implementer".into(),
                model: "model-1".into(),
            },
            RuntimeEvent::AgentOutput {
                run_id: "run-1".into(),
                agent_id: "agent-1".into(),
                chunk: "partial".into(),
            },
            RuntimeEvent::AgentCompleted {
                run_id: "run-1".into(),
                agent_id: "agent-1".into(),
                output: "done".into(),
                tokens_used: 42,
                cost_usd: 0.12,
            },
            RuntimeEvent::AgentFailed {
                run_id: "run-1".into(),
                agent_id: "agent-2".into(),
                error: "failed".into(),
            },
            RuntimeEvent::GateStarted {
                run_id: "run-1".into(),
                gate_name: "compile".into(),
                rung: 1,
            },
            RuntimeEvent::GatePassed {
                run_id: "run-1".into(),
                gate_name: "compile".into(),
                duration_ms: 250,
            },
            RuntimeEvent::GateFailed {
                run_id: "run-1".into(),
                gate_name: "test".into(),
                output: "failure".into(),
                duration_ms: 500,
            },
            RuntimeEvent::FeedbackRecorded {
                run_id: "run-1".into(),
                kind: "model_call".into(),
                summary: "recorded".into(),
            },
            RuntimeEvent::StateCheckpointed {
                run_id: "run-1".into(),
                path: ".roko/checkpoint.json".into(),
            },
            RuntimeEvent::WorkflowCompleted {
                run_id: "run-1".into(),
                outcome: WorkflowOutcome::Success {
                    commit_hash: Some("abc123".into()),
                },
            },
            RuntimeEvent::InferenceFirstToken {
                run_id: "run-1".into(),
                request_id: "req-ft".into(),
                model: "claude-sonnet".into(),
                agent_id: "agent-1".into(),
                ttft_ms: 1823,
            },
            RuntimeEvent::ToolCallStarted {
                run_id: "run-1".into(),
                agent_id: "agent-1".into(),
                tool: "read_file".into(),
                iteration: 1,
            },
            RuntimeEvent::ToolCallCompleted {
                run_id: "run-1".into(),
                agent_id: "agent-1".into(),
                tool: "read_file".into(),
                duration_ms: 12,
                success: true,
            },
            RuntimeEvent::TaskStarted {
                run_id: "run-1".into(),
                plan_id: "plan-1".into(),
                task_id: "task-1".into(),
                task_title: "Wire progress events".into(),
                role: "implementer".into(),
            },
            RuntimeEvent::TaskCompleted {
                run_id: "run-1".into(),
                plan_id: "plan-1".into(),
                task_id: "task-1".into(),
                passed: true,
                duration_ms: 47200,
                outcome: None,
            },
            RuntimeEvent::PipelinePhase {
                run_id: "run-1".into(),
                phase: "execute".into(),
                status: "started".into(),
            },
        ];

        for (seq, event) in events.into_iter().enumerate() {
            let run_id = event.run_id().to_string();
            let envelope = RuntimeEventEnvelope::new(run_id, seq as u64, "test", event);
            let json = serde_json::to_string(&envelope).unwrap();
            let round_tripped: RuntimeEventEnvelope = serde_json::from_str(&json).unwrap();
            assert_eq!(round_tripped, envelope);
        }
    }
}
