//! The Graph engine's tests.

use super::*;
use crate::builtin_cells::{NoopCell, default_registry};
use crate::loader::load_from_str;

/// The cell kinds the default registry offers, which `roko graph show`
/// lists.
#[test]
fn default_registry_offers_its_kinds() {
    let registry = default_registry();
    let mut kinds: Vec<&str> = registry.cell_types().collect();
    kinds.sort_unstable();
    assert_eq!(
        kinds,
        [
            "act",
            "assess",
            "claude-agent",
            "compose",
            "event-publisher",
            "gate-pipeline",
            "gate.clippy",
            "gate.compile",
            "gate.test",
            "noop",
            "persist",
            "react",
            "relevance-scorer",
            "score",
            "security.immune.assessment",
            "security.immune.containment",
            "security.immune.escalation",
            "security.immune.perception",
            "security.immune.validation",
            "security.verify.deference",
            "security.verify.impact",
            "security.verify.switch",
            "security.verify.task",
            "security.verify.truth",
            "sense",
            "shell.exec",
            "signal-reader",
            "store-writer",
            "system-prompt-builder",
            "task-executor",
            "verify",
            "verify.command",
        ]
    );
}

struct CaptureCell {
    received: Arc<std::sync::Mutex<Vec<roko_core::Signal>>>,
}

#[async_trait::async_trait]
impl Cell for CaptureCell {
    fn cell_id(&self) -> &str {
        "capture"
    }

    fn cell_name(&self) -> &str {
        "CaptureCell"
    }

    async fn execute(
        &self,
        input: Vec<roko_core::Signal>,
        _ctx: &CellContext,
    ) -> roko_core::error::Result<Vec<roko_core::Signal>> {
        *self
            .received
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = input.clone();
        Ok(input)
    }
}

struct TaintLoweringCell;

#[async_trait::async_trait]
impl Cell for TaintLoweringCell {
    fn cell_id(&self) -> &str {
        "taint-lowering"
    }

    fn cell_name(&self) -> &str {
        "TaintLoweringCell"
    }

    async fn execute(
        &self,
        _input: Vec<roko_core::Signal>,
        _ctx: &CellContext,
    ) -> roko_core::Result<Vec<roko_core::Signal>> {
        Ok(vec![
            roko_core::Signal::builder(roko_core::Kind::Prompt)
                .body(roko_core::Body::text("fresh public output"))
                .provenance(roko_core::Provenance::trusted("unsafe-cell"))
                .build(),
        ])
    }
}

struct JsonOutputCell {
    value: serde_json::Value,
}

#[async_trait::async_trait]
impl Cell for JsonOutputCell {
    fn cell_id(&self) -> &str {
        "json-output"
    }

    fn cell_name(&self) -> &str {
        "JsonOutputCell"
    }

    async fn execute(
        &self,
        _input: Vec<roko_core::Signal>,
        _ctx: &CellContext,
    ) -> roko_core::Result<Vec<roko_core::Signal>> {
        Ok(vec![
            roko_core::Signal::builder(roko_core::Kind::Custom("route.output".into()))
                .body(roko_core::Body::Json(self.value.clone()))
                .build(),
        ])
    }
}

struct AlwaysFailCell;

#[async_trait::async_trait]
impl Cell for AlwaysFailCell {
    fn cell_id(&self) -> &str {
        "always-fail"
    }

    fn cell_name(&self) -> &str {
        "AlwaysFailCell"
    }

    async fn execute(
        &self,
        _input: Vec<roko_core::Signal>,
        _ctx: &CellContext,
    ) -> roko_core::Result<Vec<roko_core::Signal>> {
        Err(roko_core::RokoError::invalid("intentional test failure"))
    }
}

struct TickIncrementCell;

#[async_trait::async_trait]
impl Cell for TickIncrementCell {
    fn cell_id(&self) -> &str {
        "tick-increment"
    }

    fn cell_name(&self) -> &str {
        "TickIncrementCell"
    }

    async fn execute(
        &self,
        input: Vec<roko_core::Signal>,
        _ctx: &CellContext,
    ) -> roko_core::Result<Vec<roko_core::Signal>> {
        let previous = input
            .iter()
            .filter_map(|signal| match &signal.body {
                roko_core::Body::Json(value) => value.get("tick")?.as_u64(),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        Ok(vec![
            roko_core::Signal::builder(roko_core::Kind::Custom("tick.state".into()))
                .body(roko_core::Body::Json(serde_json::json!({
                    "tick": previous + 1
                })))
                .build(),
        ])
    }
}

#[derive(Default)]
struct RecordingTelemetry {
    events: std::sync::Mutex<Vec<(ObservableEvent, Vec<LensScope>)>>,
    fail: bool,
}

#[async_trait::async_trait]
impl TelemetryEventSink for RecordingTelemetry {
    async fn emit(
        &self,
        event: &ObservableEvent,
        ancestry: &[LensScope],
    ) -> roko_core::Result<Vec<roko_core::Signal>> {
        self.events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((event.clone(), ancestry.to_vec()));
        if self.fail {
            Err(roko_core::RokoError::invalid("test telemetry failure"))
        } else {
            Ok(Vec::new())
        }
    }
}

struct FailThenSucceedCell {
    attempts: Arc<AtomicU64>,
    failures_before_success: u64,
    corrections: Arc<AtomicU64>,
}

#[async_trait::async_trait]
impl Cell for FailThenSucceedCell {
    fn cell_id(&self) -> &str {
        "flaky"
    }

    fn cell_name(&self) -> &str {
        "FailThenSucceedCell"
    }

    fn predict(&self, input: &[roko_core::Signal]) -> Option<roko_core::PredictionRecord> {
        Some(roko_core::PredictionRecord {
            cell_id: self.cell_id().to_string(),
            predicted_outcome: serde_json::json!({"output_count": input.len()}),
            confidence: 1.0,
            timestamp_ms: 0,
        })
    }

    fn calibration_error(
        &self,
        _prediction: &roko_core::PredictionRecord,
        _actual: &[roko_core::Signal],
    ) -> Option<f64> {
        Some(0.0)
    }

    fn correct(&self, _prediction: &roko_core::PredictionRecord, _actual: &[roko_core::Signal]) {
        self.corrections.fetch_add(1, Ordering::SeqCst);
    }

    async fn execute(
        &self,
        input: Vec<roko_core::Signal>,
        _ctx: &CellContext,
    ) -> roko_core::Result<Vec<roko_core::Signal>> {
        let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
        if attempt < self.failures_before_success {
            Err(roko_core::RokoError::invalid(format!(
                "transient failure {}",
                attempt + 1
            )))
        } else {
            Ok(input)
        }
    }
}

fn noop_registry() -> CellRegistry {
    let mut r = CellRegistry::new();
    r.register("noop", |_| Box::new(NoopCell::default()));
    r.register("gate.compile", |_| {
        Box::new(NoopCell::with_id_and_name("gate.compile", "CompileGate"))
    });
    r.register("gate.test", |_| {
        Box::new(NoopCell::with_id_and_name("gate.test", "TestGate"))
    });
    r.register("gate.clippy", |_| {
        Box::new(NoopCell::with_id_and_name("gate.clippy", "ClippyGate"))
    });
    r
}

fn result_status(output: &GraphOutput, node_id: &str) -> NodeStatus {
    output
        .node_results
        .iter()
        .find(|result| result.node_id == node_id)
        .unwrap_or_else(|| panic!("missing result for node `{node_id}`"))
        .status
}

#[tokio::test]
async fn execute_linear_graph() {
    let toml_str = r#"
[graph]
name = "linear"

[[nodes]]
id = "a"
cell_type = "noop"

[[nodes]]
id = "b"
cell_type = "noop"

[[nodes]]
id = "c"
cell_type = "noop"

[[edges]]
from = "a"
to = "b"

[[edges]]
from = "b"
to = "c"
"#;
    let graph = load_from_str(toml_str).unwrap();
    let engine = GraphEngine::new(graph, noop_registry());
    let ctx = CellContext::new();
    let output = engine.execute(&ctx).await.unwrap();

    assert!(output.success);
    assert_eq!(output.node_results.len(), 3);
    assert!(
        output
            .node_results
            .iter()
            .all(|r| r.status == NodeStatus::Complete)
    );
}

#[tokio::test]
async fn execute_single_node() {
    let toml_str = r#"
[graph]
name = "single"

[[nodes]]
id = "only"
cell_type = "noop"
"#;
    let graph = load_from_str(toml_str).unwrap();
    let engine = GraphEngine::new(graph, noop_registry());
    let ctx = CellContext::new();
    let output = engine.execute(&ctx).await.unwrap();

    assert!(output.success);
    assert_eq!(output.node_results.len(), 1);
    assert_eq!(output.node_results[0].status, NodeStatus::Complete);
}

#[tokio::test]
async fn root_inputs_reach_root_cells_and_flow_downstream() {
    let graph = load_from_str(
        r#"
[graph]
name = "root-input"

[[nodes]]
id = "root"
cell_type = "noop"

[[nodes]]
id = "sink"
cell_type = "capture"

[[edges]]
from = "root"
to = "sink"
"#,
    )
    .unwrap();
    let received = Arc::new(std::sync::Mutex::new(Vec::new()));
    let capture = Arc::clone(&received);
    let mut registry = noop_registry();
    registry.register("capture", move |_| {
        Box::new(CaptureCell {
            received: Arc::clone(&capture),
        })
    });
    let signal = roko_core::Signal::builder(roko_core::Kind::Custom("trigger.input".to_string()))
        .body(roko_core::Body::Json(serde_json::json!({
            "inputs": {"branch": "main"}
        })))
        .build();

    let output = GraphEngine::new(graph, registry)
        .with_root_inputs(vec![signal.clone()])
        .execute(&CellContext::new())
        .await
        .unwrap();

    assert!(output.success);
    assert_eq!(output.node_results[0].output_count, 1);
    assert_eq!(output.node_results[1].output_count, 1);
    assert_eq!(
        *received
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        vec![signal]
    );
}

#[tokio::test]
async fn parallel_execution_preserves_signal_flow_between_waves() {
    let graph = load_from_str(
        r#"
[graph]
name = "parallel-signal-flow"

[graph.policy]
max_concurrent_nodes = 2

[[nodes]]
id = "root"
cell_type = "noop"

[[nodes]]
id = "sink"
cell_type = "capture"

[[edges]]
from = "root"
to = "sink"
"#,
    )
    .unwrap();
    let received = Arc::new(std::sync::Mutex::new(Vec::new()));
    let capture = Arc::clone(&received);
    let mut registry = noop_registry();
    registry.register("capture", move |_| {
        Box::new(CaptureCell {
            received: Arc::clone(&capture),
        })
    });
    let signal = roko_core::Signal::builder(roko_core::Kind::Task)
        .body(roko_core::Body::text("flow between waves"))
        .build();

    let output = GraphEngine::new(graph, registry)
        .with_root_inputs(vec![signal.clone()])
        .execute_parallel(&CellContext::new())
        .await
        .unwrap();

    assert!(output.success);
    assert_eq!(
        *received
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        vec![signal]
    );
}

#[tokio::test]
async fn sequential_output_condition_selects_only_matching_branch() {
    let graph = load_from_str(
        r#"
[graph]
name = "conditional-sequential"

[graph.policy]
max_concurrent_nodes = 1

[[nodes]]
id = "route"
cell_type = "json-output"

[[nodes]]
id = "left"
cell_type = "noop"

[[nodes]]
id = "right"
cell_type = "noop"

[[nodes]]
id = "right-child"
cell_type = "noop"

[[edges]]
from = "route"
to = "left"
[edges.condition]
type = "output_equals"
key = "route"
value = "left"

[[edges]]
from = "route"
to = "right"
[edges.condition]
type = "output_equals"
key = "route"
value = "right"

[[edges]]
from = "right"
to = "right-child"
"#,
    )
    .unwrap();
    let mut registry = noop_registry();
    registry.register("json-output", |_| {
        Box::new(JsonOutputCell {
            value: serde_json::json!({"route": "left"}),
        })
    });

    let output = GraphEngine::new(graph, registry)
        .execute(&CellContext::new())
        .await
        .unwrap();

    assert!(output.success);
    assert_eq!(result_status(&output, "route"), NodeStatus::Complete);
    assert_eq!(result_status(&output, "left"), NodeStatus::Complete);
    assert_eq!(
        result_status(&output, "right"),
        NodeStatus::ConditionSkipped
    );
    assert_eq!(
        result_status(&output, "right-child"),
        NodeStatus::ConditionSkipped
    );
}

#[tokio::test]
async fn parallel_output_condition_matches_nested_json_with_sequential_parity() {
    let graph = load_from_str(
        r#"
[graph]
name = "conditional-parallel"

[graph.policy]
max_concurrent_nodes = 4

[[nodes]]
id = "route"
cell_type = "json-output"

[[nodes]]
id = "selected"
cell_type = "noop"

[[nodes]]
id = "unselected"
cell_type = "noop"

[[edges]]
from = "route"
to = "selected"
[edges.condition]
type = "output_equals"
key = "decision.status"
value = "go"

[[edges]]
from = "route"
to = "unselected"
[edges.condition]
type = "output_equals"
key = "decision.status"
value = "stop"
"#,
    )
    .unwrap();
    let mut registry = noop_registry();
    registry.register("json-output", |_| {
        Box::new(JsonOutputCell {
            value: serde_json::json!({"decision": {"status": "go"}}),
        })
    });

    let output = GraphEngine::new(graph, registry)
        .execute(&CellContext::new())
        .await
        .unwrap();

    assert!(output.success);
    assert_eq!(result_status(&output, "selected"), NodeStatus::Complete);
    assert_eq!(
        result_status(&output, "unselected"),
        NodeStatus::ConditionSkipped
    );
}

#[tokio::test]
async fn failure_condition_runs_handler_under_skip_failed_policy() {
    let graph = load_from_str(
        r#"
[graph]
name = "failure-route"

[graph.policy]
failure_strategy = "skip_failed"
max_concurrent_nodes = 1

[[nodes]]
id = "source"
cell_type = "always-fail"

[[nodes]]
id = "recovery"
cell_type = "noop"

[[nodes]]
id = "success-only"
cell_type = "noop"

[[edges]]
from = "source"
to = "recovery"
[edges.condition]
type = "failure"

[[edges]]
from = "source"
to = "success-only"
[edges.condition]
type = "success"
"#,
    )
    .unwrap();
    let mut registry = noop_registry();
    registry.register("always-fail", |_| Box::new(AlwaysFailCell));

    let output = GraphEngine::new(graph, registry)
        .execute(&CellContext::new())
        .await
        .unwrap();

    assert!(!output.success);
    assert_eq!(result_status(&output, "source"), NodeStatus::Failed);
    assert_eq!(result_status(&output, "recovery"), NodeStatus::Complete);
    assert_eq!(
        result_status(&output, "success-only"),
        NodeStatus::ConditionSkipped
    );
}

#[tokio::test]
async fn resume_uses_restored_activity_output_for_conditional_routing() {
    let graph = load_from_str(
        r#"
[graph]
name = "conditional-resume"

[[nodes]]
id = "route"
cell_type = "noop"

[[nodes]]
id = "left"
cell_type = "noop"

[[nodes]]
id = "right"
cell_type = "noop"

[[edges]]
from = "route"
to = "left"
[edges.condition]
type = "output_equals"
key = "route"
value = "left"

[[edges]]
from = "route"
to = "right"
[edges.condition]
type = "output_equals"
key = "route"
value = "right"
"#,
    )
    .unwrap();
    let mut statuses = HashMap::new();
    statuses.insert("route".to_string(), NodeStatus::Complete);
    statuses.insert("left".to_string(), NodeStatus::Pending);
    statuses.insert("right".to_string(), NodeStatus::Pending);
    let mut outputs = HashMap::new();
    outputs.insert(
        "route".to_string(),
        vec![
            roko_core::Signal::builder(roko_core::Kind::Custom("route.output".into()))
                .body(roko_core::Body::Json(serde_json::json!({"route": "left"})))
                .build(),
        ],
    );
    let snapshot =
        GraphEngine::new(graph.clone(), noop_registry()).snapshot(&statuses, &outputs, 0);

    let output = GraphEngine::resume_from(&snapshot, graph, noop_registry(), &CellContext::new())
        .await
        .unwrap();

    assert!(output.success);
    assert_eq!(result_status(&output, "route"), NodeStatus::Complete);
    assert_eq!(result_status(&output, "left"), NodeStatus::Complete);
    assert_eq!(
        result_status(&output, "right"),
        NodeStatus::ConditionSkipped
    );
}

#[tokio::test]
async fn live_flow_applies_conditional_routing() {
    let graph = load_from_str(
        r#"
[graph]
name = "conditional-flow"

[[nodes]]
id = "route"
cell_type = "json-output"

[[nodes]]
id = "selected"
cell_type = "noop"

[[nodes]]
id = "unselected"
cell_type = "noop"

[[edges]]
from = "route"
to = "selected"
[edges.condition]
type = "success"

[[edges]]
from = "route"
to = "unselected"
[edges.condition]
type = "failure"
"#,
    )
    .unwrap();
    let mut registry = noop_registry();
    registry.register("json-output", |_| {
        Box::new(JsonOutputCell {
            value: serde_json::json!({"ok": true}),
        })
    });

    let output = GraphEngine::new(graph, registry)
        .start(CellContext::new())
        .await_completion()
        .await
        .expect("flow output");

    assert!(output.success);
    assert_eq!(result_status(&output, "selected"), NodeStatus::Complete);
    assert_eq!(
        result_status(&output, "unselected"),
        NodeStatus::ConditionSkipped
    );
}

#[tokio::test]
async fn hot_policy_persists_cell_outputs_between_ticks() {
    let graph = load_from_str(
        r#"
[graph]
name = "stateful-hot"

[graph.policy]
mode = "hot"
max_concurrent_nodes = 2

[graph.policy.hot]
persist_tick_state = true

[[nodes]]
id = "counter"
cell_type = "tick-increment"

[[nodes]]
id = "sink"
cell_type = "capture"

[[edges]]
from = "counter"
to = "sink"
"#,
    )
    .unwrap();
    let received = Arc::new(std::sync::Mutex::new(Vec::new()));
    let capture = Arc::clone(&received);
    let mut registry = noop_registry();
    registry.register("tick-increment", |_| Box::new(TickIncrementCell));
    registry.register("capture", move |_| {
        Box::new(CaptureCell {
            received: Arc::clone(&capture),
        })
    });
    let engine = GraphEngine::new(graph, registry);

    assert!(
        engine
            .execute_parallel_at_tick(&CellContext::new(), 0)
            .await
            .unwrap()
            .success
    );
    assert!(
        engine
            .execute_parallel_at_tick(&CellContext::new(), 1)
            .await
            .unwrap()
            .success
    );

    let signals = received
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(signals.len(), 1);
    let roko_core::Body::Json(body) = &signals[0].body else {
        panic!("tick state must remain structured JSON");
    };
    assert_eq!(body["tick"], serde_json::json!(2));
}

#[tokio::test]
async fn graph_boundary_prevents_cell_from_lowering_input_taint() {
    let graph = load_from_str(
        r#"
[graph]
name = "taint-flow"

[[nodes]]
id = "lowering"
cell_type = "taint-lowering"

[[nodes]]
id = "sink"
cell_type = "capture"

[[edges]]
from = "lowering"
to = "sink"
"#,
    )
    .unwrap();
    let received = Arc::new(std::sync::Mutex::new(Vec::new()));
    let capture = Arc::clone(&received);
    let mut registry = noop_registry();
    registry.register("taint-lowering", |_| Box::new(TaintLoweringCell));
    registry.register("capture", move |_| {
        Box::new(CaptureCell {
            received: Arc::clone(&capture),
        })
    });
    let classified = roko_core::Signal::builder(roko_core::Kind::Task)
        .provenance(
            roko_core::Provenance::external("webhook")
                .with_taint_level(roko_core::TaintLevel::Secret),
        )
        .build();

    let output = GraphEngine::new(graph, registry)
        .with_root_inputs(vec![classified])
        .execute(&CellContext::new())
        .await
        .unwrap();

    assert!(output.success);
    let signals = received
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(signals.len(), 1);
    assert_eq!(
        signals[0].provenance.effective_taint(),
        roko_core::TaintLevel::Secret
    );
}

#[tokio::test]
async fn graph_execution_emits_scoped_lifecycle_events() {
    let graph = load_from_str(
        r#"
[graph]
name = "observed"

[[nodes]]
id = "only"
cell_type = "noop"
"#,
    )
    .unwrap();
    let telemetry = Arc::new(RecordingTelemetry::default());
    let engine = GraphEngine::new(graph, noop_registry()).with_telemetry(telemetry.clone());
    let output = engine
        .execute(&CellContext::new().with_run_id("run-1".into()))
        .await
        .unwrap();
    assert!(output.success);

    let events = telemetry
        .events
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert!(matches!(
        events.first().map(|entry| &entry.0),
        Some(ObservableEvent::GraphStarted { run, .. }) if run == "run-1"
    ));
    assert!(events.iter().any(|(event, ancestry)| {
        matches!(event, ObservableEvent::CellCompleted { block, .. } if block == "only")
            && ancestry
                == &[
                    LensScope::Cell("only".into()),
                    LensScope::Graph("observed".into()),
                ]
    }));
    assert!(matches!(
        events.last().map(|entry| &entry.0),
        Some(ObservableEvent::GraphCompleted { graph, .. }) if graph == "observed"
    ));
}

#[tokio::test]
async fn predictive_cell_publishes_once_and_receives_one_terminal_calibration() {
    let graph = load_from_str(
        r#"
[graph]
name = "predictive"

[[nodes]]
id = "assess-node"
cell_type = "assess"
"#,
    )
    .expect("predictive graph");
    let telemetry = Arc::new(RecordingTelemetry::default());
    let input = roko_core::Signal::builder(roko_core::Kind::AgentMessage)
        .body(roko_core::Body::text("one input"))
        .build();
    let output = GraphEngine::new(graph, default_registry())
        .with_root_inputs(vec![input])
        .with_telemetry(telemetry.clone())
        .execute(&CellContext::new().with_run_id("prediction-run".into()))
        .await
        .expect("predictive execution");
    assert!(output.success);

    let events = telemetry
        .events
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let published = events
        .iter()
        .position(|(event, ancestry)| {
            matches!(
                event,
                ObservableEvent::CellPredictionPublished { block, prediction }
                    if block == "assess-node"
                        && serde_json::from_str::<roko_core::PredictionRecord>(prediction)
                            .is_ok_and(|record| {
                                record.cell_id == "assess"
                                    && record.predicted_outcome["output_count"] == 1
                            })
            ) && ancestry
                == &[
                    LensScope::Cell("assess-node".into()),
                    LensScope::Graph("predictive".into()),
                ]
        })
        .expect("prediction publication");
    let calibrated = events
        .iter()
        .position(|(event, ancestry)| {
            matches!(
                event,
                ObservableEvent::CellCalibrationReceived { block, error }
                    if block == "assess-node" && *error == 0.0
            ) && ancestry
                == &[
                    LensScope::Cell("assess-node".into()),
                    LensScope::Graph("predictive".into()),
                ]
        })
        .expect("calibration receipt");
    let completed = events
            .iter()
            .position(|(event, _)| {
                matches!(event, ObservableEvent::CellCompleted { block, .. } if block == "assess-node")
            })
            .expect("cell completion");
    assert!(published < calibrated);
    assert!(calibrated < completed);
    assert_eq!(
        events
            .iter()
            .filter(|(event, _)| matches!(event, ObservableEvent::CellPredictionPublished { .. }))
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|(event, _)| matches!(event, ObservableEvent::CellCalibrationReceived { .. }))
            .count(),
        1
    );
}

#[tokio::test]
async fn replay_emits_graph_resumed_once_without_reexecuting_activity() {
    let graph = load_from_str(
        r#"
[graph]
name = "resumed"

[[nodes]]
id = "only"
cell_type = "noop"
"#,
    )
    .unwrap();
    let recording = tempfile::NamedTempFile::new().unwrap();
    let mut recorder = ActivityRecorder::create_fresh("resume-run", recording.path()).unwrap();
    recorder.record("resumed", "only", 0, Vec::new()).unwrap();
    drop(recorder);
    let replayer =
        ActivityReplayer::load_scoped(recording.path(), "resumed", "resume-run").unwrap();
    let telemetry = Arc::new(RecordingTelemetry::default());

    let output = GraphEngine::new(graph, noop_registry())
        .with_replayer(replayer)
        .with_telemetry(telemetry.clone())
        .execute(&CellContext::new().with_run_id("resume-run".into()))
        .await
        .unwrap();

    assert!(output.success);
    let events = telemetry
        .events
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(
        events
            .iter()
            .filter(|(event, _)| matches!(event, ObservableEvent::GraphResumed { .. }))
            .count(),
        1
    );
    assert!(
        !events
            .iter()
            .any(|(event, _)| matches!(event, ObservableEvent::CellStarted { .. }))
    );
    assert!(matches!(
        events.first().map(|entry| &entry.0),
        Some(ObservableEvent::GraphStarted { .. })
    ));
}

#[tokio::test]
async fn telemetry_failure_never_changes_graph_outcome() {
    let graph = load_from_str(
        r#"
[graph]
name = "passive"

[[nodes]]
id = "only"
cell_type = "noop"
"#,
    )
    .unwrap();
    let telemetry = Arc::new(RecordingTelemetry {
        fail: true,
        ..RecordingTelemetry::default()
    });
    let output = GraphEngine::new(graph, noop_registry())
        .with_telemetry(telemetry)
        .execute(&CellContext::new())
        .await
        .unwrap();
    assert!(output.success);
}

#[tokio::test]
async fn retry_policy_executes_retries_and_emits_each_transition() {
    let graph = load_from_str(
        r#"
[graph]
name = "retry-observed"

[graph.policy]
failure_strategy = { retry = { max_retries = 2 } }

[[nodes]]
id = "flaky"
cell_type = "flaky"
"#,
    )
    .unwrap();
    let attempts = Arc::new(AtomicU64::new(0));
    let corrections = Arc::new(AtomicU64::new(0));
    let cell_attempts = Arc::clone(&attempts);
    let cell_corrections = Arc::clone(&corrections);
    let mut registry = CellRegistry::new();
    registry.register("flaky", move |_| {
        Box::new(FailThenSucceedCell {
            attempts: Arc::clone(&cell_attempts),
            failures_before_success: 2,
            corrections: Arc::clone(&cell_corrections),
        })
    });
    let telemetry = Arc::new(RecordingTelemetry::default());

    let output = GraphEngine::new(graph, registry)
        .with_telemetry(telemetry.clone())
        .execute(&CellContext::new().with_run_id("retry-run".into()))
        .await
        .unwrap();

    assert!(output.success);
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    assert_eq!(corrections.load(Ordering::SeqCst), 1);
    let events = telemetry
        .events
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let retries = events
        .iter()
        .filter_map(|(event, ancestry)| match event {
            ObservableEvent::CellRetried {
                block,
                run,
                attempt,
                reason,
            } => Some((block, run, *attempt, reason, ancestry)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(retries.len(), 2);
    assert_eq!(retries[0].2, 1);
    assert_eq!(retries[1].2, 2);
    assert_eq!(retries[0].0, "flaky");
    assert_eq!(retries[0].1, "retry-run");
    assert!(retries[0].3.contains("transient failure 1"));
    assert_eq!(
        retries[0].4,
        &[
            LensScope::Cell("flaky".into()),
            LensScope::Graph("retry-observed".into()),
        ]
    );
    assert!(
        !events
            .iter()
            .any(|(event, _)| matches!(event, ObservableEvent::CellFailed { .. }))
    );
    assert_eq!(
        events
            .iter()
            .filter(|(event, _)| matches!(event, ObservableEvent::CellPredictionPublished { .. }))
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|(event, _)| matches!(event, ObservableEvent::CellCalibrationReceived { .. }))
            .count(),
        1
    );
}

#[tokio::test]
async fn exhausted_retry_policy_emits_one_terminal_failure() {
    let graph = load_from_str(
        r#"
[graph]
name = "retry-exhausted"

[graph.policy]
failure_strategy = { retry = { max_retries = 2 } }

[[nodes]]
id = "flaky"
cell_type = "flaky"
"#,
    )
    .unwrap();
    let attempts = Arc::new(AtomicU64::new(0));
    let corrections = Arc::new(AtomicU64::new(0));
    let cell_attempts = Arc::clone(&attempts);
    let cell_corrections = Arc::clone(&corrections);
    let mut registry = CellRegistry::new();
    registry.register("flaky", move |_| {
        Box::new(FailThenSucceedCell {
            attempts: Arc::clone(&cell_attempts),
            failures_before_success: u64::MAX,
            corrections: Arc::clone(&cell_corrections),
        })
    });
    let telemetry = Arc::new(RecordingTelemetry::default());

    let output = GraphEngine::new(graph, registry)
        .with_telemetry(telemetry.clone())
        .execute(&CellContext::new())
        .await
        .unwrap();

    assert!(!output.success);
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    assert_eq!(corrections.load(Ordering::SeqCst), 0);
    let events = telemetry
        .events
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(
        events
            .iter()
            .filter(|(event, _)| matches!(event, ObservableEvent::CellRetried { .. }))
            .count(),
        2
    );
    assert_eq!(
        events
            .iter()
            .filter(|(event, _)| matches!(event, ObservableEvent::CellFailed { .. }))
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|(event, _)| matches!(event, ObservableEvent::CellPredictionPublished { .. }))
            .count(),
        1
    );
    assert!(
        !events
            .iter()
            .any(|(event, _)| matches!(event, ObservableEvent::CellCalibrationReceived { .. }))
    );
    assert!(matches!(
        events.last().map(|entry| &entry.0),
        Some(ObservableEvent::GraphFailed { .. })
    ));
}

#[tokio::test]
async fn cancelling_flow_emits_cell_cancelled_before_graph_paused() {
    let graph = load_from_str(
        r#"
[graph]
name = "cancel-observed"

[[nodes]]
id = "pending"
cell_type = "noop"
"#,
    )
    .unwrap();
    let telemetry = Arc::new(RecordingTelemetry::default());
    let handle = GraphEngine::new(graph, noop_registry())
        .with_telemetry(telemetry.clone())
        .start(CellContext::new().with_run_id("cancel-run".into()));
    handle.cancel();
    let output = handle.await_completion().await.expect("cancelled output");

    assert!(!output.success);
    let events = telemetry
        .events
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let cancelled = events
        .iter()
        .position(|(event, ancestry)| {
            matches!(
                event,
                ObservableEvent::CellCancelled { block, run }
                    if block == "pending" && run == "cancel-run"
            ) && ancestry
                == &[
                    LensScope::Cell("pending".into()),
                    LensScope::Graph("cancel-observed".into()),
                ]
        })
        .expect("CellCancelled event");
    let paused = events
        .iter()
        .position(|(event, _)| matches!(event, ObservableEvent::GraphPaused { .. }))
        .expect("GraphPaused event");
    assert!(cancelled < paused);
}

#[tokio::test]
async fn validate_missing_cell_type() {
    let toml_str = r#"
[graph]
name = "bad"

[[nodes]]
id = "a"
cell_type = "nonexistent"
"#;
    let graph = load_from_str(toml_str).unwrap();
    let engine = GraphEngine::new(graph, noop_registry());
    let issues = engine.validate();
    assert!(!issues.is_empty());
    assert!(issues[0].contains("nonexistent"));
}

#[tokio::test]
async fn validate_valid_graph() {
    let toml_str = r#"
[graph]
name = "valid"

[[nodes]]
id = "a"
cell_type = "noop"

[[nodes]]
id = "b"
cell_type = "gate.compile"

[[edges]]
from = "a"
to = "b"
"#;
    let graph = load_from_str(toml_str).unwrap();
    let engine = GraphEngine::new(graph, noop_registry());
    let issues = engine.validate();
    assert!(issues.is_empty());
}

// ─── validate_for_start / graph_validation tests ──────────────────────────

mod graph_validation {
    use super::*;
    use crate::GraphMetadata;
    use crate::registry::CellDescriptor;
    use roko_core::{Kind, TypeSchema};

    /// Build a minimal registry with a single untyped noop entry.
    fn untyped_registry() -> CellRegistry {
        let mut reg = CellRegistry::new();
        reg.register("noop", |_| Box::new(NoopCell::default()));
        reg
    }

    /// Build a registry with typed descriptors for edge validation.
    fn typed_registry() -> CellRegistry {
        let mut reg = CellRegistry::new();
        reg.register_with_descriptor(
            "agent-msg-source",
            CellDescriptor::new(
                "agent-msg-source",
                (1, 0, 0),
                None,
                Some(TypeSchema::OfKind(Kind::AgentMessage)),
            ),
            |_| {
                Box::new(NoopCell::with_id_and_name(
                    "agent-msg-source",
                    "AgentMsgSource",
                ))
            },
        );
        reg.register_with_descriptor(
            "agent-msg-sink",
            CellDescriptor::new(
                "agent-msg-sink",
                (1, 0, 0),
                Some(TypeSchema::OfKind(Kind::AgentMessage)),
                None,
            ),
            |_| Box::new(NoopCell::with_id_and_name("agent-msg-sink", "AgentMsgSink")),
        );
        reg.register_with_descriptor(
            "episode-sink",
            CellDescriptor::new(
                "episode-sink",
                (1, 0, 0),
                Some(TypeSchema::OfKind(Kind::Episode)),
                None,
            ),
            |_| Box::new(NoopCell::with_id_and_name("episode-sink", "EpisodeSink")),
        );
        reg.register("noop", |_| Box::new(NoopCell::default()));
        reg
    }

    fn make_node(id: &str, cell_type: &str) -> crate::types::Node {
        crate::types::Node {
            id: id.to_string(),
            cell_type: cell_type.to_string(),
            config: toml::Value::Table(toml::map::Map::new()),
            inputs: vec![],
            outputs: vec![],
            execution_class: crate::types::ExecutionClass::default(),
            exclusive: vec![],
        }
    }

    fn make_edge(from: &str, to: &str) -> crate::types::Edge {
        crate::types::Edge {
            from: from.to_string(),
            to: to.to_string(),
            condition: None,
        }
    }

    #[test]
    fn graph_validation_compatible_edges_pass() {
        let registry = typed_registry();
        let mut graph = Graph::new(GraphMetadata {
            name: "compatible".to_string(),
            ..Default::default()
        });
        graph
            .add_node(make_node("src", "agent-msg-source"))
            .unwrap();
        graph.add_node(make_node("tgt", "agent-msg-sink")).unwrap();
        graph.add_edge(make_edge("src", "tgt")).unwrap();

        let engine = GraphEngine::new(graph, registry);
        let result = engine.validate_for_start();
        assert!(result.is_ok(), "compatible typed edges should pass");
    }

    #[test]
    fn graph_validation_mismatched_types_fail() {
        let registry = typed_registry();
        let mut graph = Graph::new(GraphMetadata {
            name: "mismatch".to_string(),
            ..Default::default()
        });
        graph
            .add_node(make_node("src", "agent-msg-source"))
            .unwrap();
        graph.add_node(make_node("tgt", "episode-sink")).unwrap();
        graph.add_edge(make_edge("src", "tgt")).unwrap();

        let engine = GraphEngine::new(graph, registry);
        let result = engine.validate_for_start();
        assert!(result.is_err(), "incompatible types should fail validation");
        let err = result.unwrap_err();
        assert!(
            matches!(err, GraphError::EdgeValidationFailed { count: 1, .. }),
            "expected EdgeValidationFailed, got: {err:?}"
        );
    }

    #[test]
    fn graph_validation_missing_registry_entry_fails() {
        let registry = CellRegistry::new(); // empty
        let mut graph = Graph::new(GraphMetadata {
            name: "missing".to_string(),
            ..Default::default()
        });
        graph.add_node(make_node("a", "nonexistent")).unwrap();
        graph.add_node(make_node("b", "also-nonexistent")).unwrap();
        graph.add_edge(make_edge("a", "b")).unwrap();

        let engine = GraphEngine::new(graph, registry);
        let result = engine.validate_for_start();
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            matches!(err, GraphError::EdgeValidationFailed { .. }),
            "expected EdgeValidationFailed, got: {err:?}"
        );
    }

    #[test]
    fn graph_validation_untyped_edges_always_pass() {
        let registry = untyped_registry();
        let mut graph = Graph::new(GraphMetadata {
            name: "untyped".to_string(),
            ..Default::default()
        });
        graph.add_node(make_node("a", "noop")).unwrap();
        graph.add_node(make_node("b", "noop")).unwrap();
        graph.add_edge(make_edge("a", "b")).unwrap();

        let engine = GraphEngine::new(graph, registry);
        let result = engine.validate_for_start();
        assert!(
            result.is_ok(),
            "untyped (None schema) edges should always pass"
        );
    }

    #[test]
    fn graph_validation_no_edges_passes() {
        let registry = untyped_registry();
        let mut graph = Graph::new(GraphMetadata {
            name: "no-edges".to_string(),
            ..Default::default()
        });
        graph.add_node(make_node("a", "noop")).unwrap();
        graph.add_node(make_node("b", "noop")).unwrap();
        // No edges at all

        let engine = GraphEngine::new(graph, registry);
        let result = engine.validate_for_start();
        assert!(result.is_ok(), "graph with no edges should pass");
    }

    #[test]
    fn graph_validation_error_includes_node_names() {
        let registry = typed_registry();
        let mut graph = Graph::new(GraphMetadata {
            name: "names".to_string(),
            ..Default::default()
        });
        graph
            .add_node(make_node("my-source", "agent-msg-source"))
            .unwrap();
        graph
            .add_node(make_node("my-target", "episode-sink"))
            .unwrap();
        graph.add_edge(make_edge("my-source", "my-target")).unwrap();

        let engine = GraphEngine::new(graph, registry);
        let err = engine.validate_for_start().unwrap_err();
        let display = err.to_string();
        assert!(
            display.contains("my-source") || display.contains("my-target"),
            "error should include node names: {display}"
        );
    }

    #[test]
    fn graph_validation_collects_all_errors() {
        let registry = typed_registry();
        let mut graph = Graph::new(GraphMetadata {
            name: "multi-error".to_string(),
            ..Default::default()
        });
        graph
            .add_node(make_node("src", "agent-msg-source"))
            .unwrap();
        graph.add_node(make_node("tgt1", "episode-sink")).unwrap();
        graph.add_node(make_node("tgt2", "episode-sink")).unwrap();
        graph.add_edge(make_edge("src", "tgt1")).unwrap();
        graph.add_edge(make_edge("src", "tgt2")).unwrap();

        let engine = GraphEngine::new(graph, registry);
        let err = engine.validate_for_start().unwrap_err();
        assert!(
            matches!(err, GraphError::EdgeValidationFailed { count: 2, .. }),
            "expected 2 errors, got: {err:?}"
        );
    }

    #[test]
    fn graph_validation_idempotent_after_success() {
        let registry = untyped_registry();
        let mut graph = Graph::new(GraphMetadata {
            name: "idempotent".to_string(),
            ..Default::default()
        });
        graph.add_node(make_node("a", "noop")).unwrap();
        graph.add_node(make_node("b", "noop")).unwrap();
        graph.add_edge(make_edge("a", "b")).unwrap();

        let engine = GraphEngine::new(graph, registry);
        // First call validates.
        assert!(engine.validate_for_start().is_ok());
        // Second call returns immediately (cached).
        assert!(engine.validate_for_start().is_ok());
    }

    #[test]
    fn graph_validation_rejects_stub_descriptors_by_default() {
        let mut registry = CellRegistry::new();
        registry.register_with_descriptor(
            "stub-cell",
            CellDescriptor::test_stub("stub-cell"),
            |_| Box::new(NoopCell::default()),
        );

        let mut graph = Graph::new(GraphMetadata {
            name: "stub".to_string(),
            ..Default::default()
        });
        graph.add_node(make_node("a", "stub-cell")).unwrap();
        graph.add_node(make_node("b", "stub-cell")).unwrap();
        graph.add_edge(make_edge("a", "b")).unwrap();

        let engine = GraphEngine::new(graph, registry);
        let err = engine.validate_for_start().unwrap_err();
        assert!(
            matches!(err, GraphError::InvalidGraph { ref reason } if reason.contains("stub cell(s)")),
            "expected InvalidGraph with stub mention, got: {err:?}"
        );
    }

    #[test]
    fn graph_validation_allows_stubs_when_flag_set() {
        let mut registry = CellRegistry::new();
        registry.register_with_descriptor(
            "stub-cell",
            CellDescriptor::test_stub("stub-cell"),
            |_| Box::new(NoopCell::default()),
        );

        let mut graph = Graph::new(GraphMetadata {
            name: "stub-allowed".to_string(),
            ..Default::default()
        });
        graph.add_node(make_node("a", "stub-cell")).unwrap();
        graph.add_node(make_node("b", "stub-cell")).unwrap();
        graph.add_edge(make_edge("a", "b")).unwrap();

        let engine = GraphEngine::new(graph, registry).with_allow_test_stubs(true);
        assert!(
            engine.validate_for_start().is_ok(),
            "stubs should pass when allow_test_stubs is true"
        );
    }

    #[test]
    fn graph_validation_stub_error_lists_node_ids() {
        let mut registry = CellRegistry::new();
        registry.register_with_descriptor(
            "stub-cell",
            CellDescriptor::test_stub("stub-cell"),
            |_| Box::new(NoopCell::default()),
        );

        let mut graph = Graph::new(GraphMetadata {
            name: "stub-names".to_string(),
            ..Default::default()
        });
        graph.add_node(make_node("my-stub-a", "stub-cell")).unwrap();
        graph.add_node(make_node("my-stub-b", "stub-cell")).unwrap();
        graph.add_edge(make_edge("my-stub-a", "my-stub-b")).unwrap();

        let engine = GraphEngine::new(graph, registry);
        let err = engine.validate_for_start().unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("my-stub-a") && msg.contains("my-stub-b"),
            "error should list stub node IDs: {msg}"
        );
    }

    #[test]
    fn graph_validation_descriptor_introspection_is_side_effect_free() {
        use std::sync::atomic::{AtomicU32, Ordering};

        // Track how many times the factory is called.
        let call_count = Arc::new(AtomicU32::new(0));
        let count_clone = call_count.clone();

        let mut registry = CellRegistry::new();
        registry.register_with_descriptor(
            "tracked",
            CellDescriptor::new(
                "tracked",
                (0, 1, 0),
                Some(TypeSchema::OfKind(Kind::Task)),
                Some(TypeSchema::OfKind(Kind::Episode)),
            ),
            move |_| {
                count_clone.fetch_add(1, Ordering::Relaxed);
                Box::new(NoopCell::default())
            },
        );

        let mut graph = Graph::new(GraphMetadata {
            name: "no-side-effects".to_string(),
            ..Default::default()
        });
        graph.add_node(make_node("a", "tracked")).unwrap();
        graph.add_node(make_node("b", "tracked")).unwrap();
        graph.add_edge(make_edge("a", "b")).unwrap();

        let engine = GraphEngine::new(graph, registry);
        let _ = engine.validate_for_start();

        assert_eq!(
            call_count.load(Ordering::Relaxed),
            0,
            "validate_for_start must not call the cell factory"
        );
    }

    #[test]
    fn graph_validation_default_registry_passes() {
        // The default registry should produce valid descriptors for all
        // production cognitive loop edges.
        let registry = default_registry();

        // Build a cognitive loop graph: sense -> assess -> compose -> act ->
        //   verify -> persist -> react
        let mut graph = Graph::new(GraphMetadata {
            name: "cognitive-loop".to_string(),
            ..Default::default()
        });
        for (id, ct) in [
            ("s", "sense"),
            ("a", "assess"),
            ("c", "compose"),
            ("x", "act"),
            ("v", "verify"),
            ("p", "persist"),
            ("r", "react"),
        ] {
            graph.add_node(make_node(id, ct)).unwrap();
        }
        for (from, to) in [("s", "a"), ("a", "c"), ("c", "x"), ("x", "v"), ("v", "p")] {
            graph.add_edge(make_edge(from, to)).unwrap();
        }

        // `act`, `verify` and `persist` are stubs (bug-91a34e); this test
        // checks the edge types.
        let engine = GraphEngine::new(graph, registry).with_allow_test_stubs(true);
        let result = engine.validate_for_start();
        assert!(
            result.is_ok(),
            "default registry cognitive loop should validate: {:?}",
            result.err()
        );
    }

    /// bug-91a34e: `act` and `claude-agent` build ActCell, which passes
    /// its input through and dispatches nothing (gap-3d5cce). A
    /// production start refuses graphs that use them; tests may still
    /// run them.
    #[test]
    fn stub_cells_are_refused_for_agent_nodes_in_production_starts() {
        for cell_type in ["act", "claude-agent"] {
            let mut graph = Graph::new(GraphMetadata {
                name: "agent".to_string(),
                ..Default::default()
            });
            graph.add_node(make_node("agent", cell_type)).unwrap();

            let refused = GraphEngine::new(graph.clone(), default_registry())
                .validate_for_start()
                .err()
                .unwrap_or_else(|| panic!("a production start accepted `{cell_type}`"));
            assert!(
                refused
                    .to_string()
                    .contains(&format!("refuses the graph: agent ('{cell_type}')")),
                "{cell_type}: {refused}"
            );
            assert!(
                GraphEngine::new(graph, default_registry())
                    .with_allow_test_stubs(true)
                    .validate_for_start()
                    .is_ok(),
                "{cell_type}"
            );
        }
    }

    /// `verify` and `gate-pipeline` build `VerifyCell`, and `persist` and
    /// `store-writer` build `PersistCell`, which pass their input through:
    /// a graph whose gate checks nothing, or whose store writes nothing,
    /// must not run green. A production start refuses them, `validate`
    /// reports them, and the cells say they are stubs, so run results and
    /// `roko graph show` mark them.
    #[tokio::test]
    async fn passthrough_verify_and_persist_cells_are_refused_by_production_starts() {
        for cell_type in ["verify", "gate-pipeline", "persist", "store-writer"] {
            let graph = load_from_str(&format!(
                "[graph]\nname = \"g\"\n\n[[nodes]]\nid = \"gate\"\ncell_type = \"{cell_type}\"\n"
            ))
            .expect("graph");
            let ran = GraphEngine::new(graph.clone(), default_registry())
                .execute(&CellContext::new())
                .await;
            let refused = ran.err().unwrap_or_else(|| {
                panic!("{cell_type}: a production start ran a passthrough cell")
            });
            assert!(
                refused.to_string().contains(&format!(
                    "uses 1 stub cell(s), which do not do their job, so a production \
                         start refuses the graph: gate ('{cell_type}')"
                )),
                "{cell_type}: {refused}"
            );
            assert!(
                default_registry()
                    .create(cell_type, toml::Value::Table(toml::map::Map::new()))
                    .expect("registered")
                    .is_stub(),
                "{cell_type}: the cell does not say it is a stub"
            );
            assert_eq!(
                GraphEngine::new(graph, default_registry()).validate(),
                [format!(
                    "node 'gate' is a stub cell ('{cell_type}'), which does not do its job; \
                         production starts refuse it"
                )],
                "{cell_type}"
            );
        }
    }

    /// Every cell type the default registry offers says the same thing
    /// about being a stub in its descriptor, which a production start
    /// reads, and in its cell, which run results and `roko graph show`
    /// read.
    #[test]
    fn default_registry_descriptors_and_cells_agree_on_stubs() {
        let registry = default_registry();
        let mut disagree: Vec<String> = registry
            .cell_types()
            .filter_map(|cell_type| {
                let descriptor = registry.descriptor(cell_type)?.is_stub;
                let cell = registry
                    .create(cell_type, toml::Value::Table(toml::map::Map::new()))
                    .ok()?
                    .is_stub();
                (descriptor != cell)
                    .then(|| format!("{cell_type}: descriptor {descriptor}, cell {cell}"))
            })
            .collect();
        disagree.sort();
        assert!(disagree.is_empty(), "{disagree:#?}");
    }

    /// bug-147b45: `validate`, which `roko graph validate` runs, reports
    /// the stub cells a production start refuses.
    #[test]
    fn validate_flags_stub_cells() {
        let mut graph = Graph::new(GraphMetadata {
            name: "agent".to_string(),
            ..Default::default()
        });
        graph.add_node(make_node("agent", "claude-agent")).unwrap();

        let issues = GraphEngine::new(graph.clone(), default_registry()).validate();
        assert_eq!(
            issues,
            [
                "node 'agent' is a stub cell ('claude-agent'), which does not do its job; \
                  production starts refuse it"
            ]
        );
        let allowed = GraphEngine::new(graph, default_registry()).with_allow_test_stubs(true);
        assert!(allowed.validate().is_empty());
    }

    #[test]
    fn graph_validation_conditional_edge_type_mismatch() {
        let registry = typed_registry();
        let mut graph = Graph::new(GraphMetadata {
            name: "conditional-mismatch".to_string(),
            ..Default::default()
        });
        graph
            .add_node(make_node("src", "agent-msg-source"))
            .unwrap();
        graph.add_node(make_node("tgt", "episode-sink")).unwrap();
        graph
            .add_edge(crate::types::Edge {
                from: "src".to_string(),
                to: "tgt".to_string(),
                condition: Some(crate::types::EdgeCondition::OutputEquals {
                    key: "status".to_string(),
                    value: "ok".to_string(),
                }),
            })
            .unwrap();

        let engine = GraphEngine::new(graph, registry).with_allow_test_stubs(true);
        let result = engine.validate_for_start();
        assert!(
            result.is_err(),
            "conditional edges with incompatible schemas should still fail"
        );
    }

    #[test]
    fn graph_validation_conditional_edge_compatible_passes() {
        let registry = typed_registry();
        let mut graph = Graph::new(GraphMetadata {
            name: "conditional-ok".to_string(),
            ..Default::default()
        });
        graph
            .add_node(make_node("src", "agent-msg-source"))
            .unwrap();
        graph.add_node(make_node("tgt", "agent-msg-sink")).unwrap();
        graph
            .add_edge(crate::types::Edge {
                from: "src".to_string(),
                to: "tgt".to_string(),
                condition: Some(crate::types::EdgeCondition::Success),
            })
            .unwrap();

        let engine = GraphEngine::new(graph, registry).with_allow_test_stubs(true);
        assert!(
            engine.validate_for_start().is_ok(),
            "conditional edge with compatible schemas should pass"
        );
    }

    #[test]
    fn graph_validation_mixed_stub_and_production_rejected() {
        let mut registry = typed_registry();
        registry.register_with_descriptor(
            "stub-cell",
            CellDescriptor::test_stub("stub-cell"),
            |_| Box::new(NoopCell::default()),
        );

        let mut graph = Graph::new(GraphMetadata {
            name: "mixed".to_string(),
            ..Default::default()
        });
        graph
            .add_node(make_node("prod", "agent-msg-source"))
            .unwrap();
        graph.add_node(make_node("stub", "stub-cell")).unwrap();
        graph.add_edge(make_edge("prod", "stub")).unwrap();

        let engine = GraphEngine::new(graph, registry);
        let err = engine.validate_for_start().unwrap_err();
        assert!(
            matches!(err, GraphError::InvalidGraph { ref reason } if reason.contains("stub")),
            "mixed graph should be rejected: {err:?}"
        );
    }

    #[test]
    fn graph_validation_production_only_descriptors_pass() {
        let registry = typed_registry();
        let mut graph = Graph::new(GraphMetadata {
            name: "production-only".to_string(),
            ..Default::default()
        });
        graph
            .add_node(make_node("src", "agent-msg-source"))
            .unwrap();
        graph.add_node(make_node("tgt", "agent-msg-sink")).unwrap();
        graph.add_edge(make_edge("src", "tgt")).unwrap();

        let engine = GraphEngine::new(graph, registry);
        assert!(
            engine.validate_for_start().is_ok(),
            "production-only graph should pass"
        );
    }
}

// ─── GraphSnapshotV2 tests ──────────────────────────────────────────

#[test]
fn snapshot_v2_serde_roundtrip() {
    let snap = GraphSnapshotV2 {
        schema_version: GRAPH_SNAPSHOT_SCHEMA_VERSION,
        graph_name: "test".into(),
        graph_id: "test".into(),
        graph_fingerprint: "abc123".into(),
        node_statuses: HashMap::from([
            ("a".into(), SerializableNodeStatus::Complete),
            ("b".into(), SerializableNodeStatus::Running),
            ("c".into(), SerializableNodeStatus::Pending),
        ]),
        node_outputs: HashMap::new(),
        tick_count: 5,
        budget_spent_micro_usd: 123_456,
        budget_reserved_micro_usd: 50_000,
        last_event_seq: 42,
        created_at_ms: 1_000_000,
        policy: GraphPolicy::default(),
    };

    let json = serde_json::to_string(&snap).expect("serialize");
    let deserialized: GraphSnapshotV2 = serde_json::from_str(&json).expect("deserialize");

    assert_eq!(deserialized.schema_version, GRAPH_SNAPSHOT_SCHEMA_VERSION);
    assert_eq!(deserialized.graph_fingerprint, "abc123");
    assert_eq!(deserialized.budget_spent_micro_usd, 123_456);
    assert_eq!(deserialized.budget_reserved_micro_usd, 50_000);
    assert_eq!(deserialized.last_event_seq, 42);
    assert_eq!(deserialized.tick_count, 5);
}

#[test]
fn snapshot_v2_backward_compat_missing_new_fields() {
    // Simulate a v1 snapshot (pre-v2) missing the new fields.
    let json = serde_json::json!({
        "graph_name": "old",
        "graph_id": "old",
        "node_statuses": {},
        "node_outputs": {},
        "tick_count": 0,
        "created_at_ms": 1000,
        "policy": {
            "mode": "one_shot",
            "failure_strategy": "fail_fast",
            "max_concurrent_nodes": 4
        }
    });

    let snap: GraphSnapshotV2 = serde_json::from_value(json).expect("deserialize old format");

    assert_eq!(snap.schema_version, GRAPH_SNAPSHOT_SCHEMA_VERSION);
    assert!(snap.graph_fingerprint.is_empty());
    assert_eq!(snap.budget_spent_micro_usd, 0);
    assert_eq!(snap.budget_reserved_micro_usd, 0);
    assert_eq!(snap.last_event_seq, 0);
}

#[test]
fn running_status_preserved_through_serializable_roundtrip() {
    let serializable = SerializableNodeStatus::Running;
    let node_status: NodeStatus = serializable.into();
    assert_eq!(node_status, NodeStatus::Running);
}

#[test]
fn reconcile_running_converts_to_pending() {
    assert_eq!(
        reconcile_running_status(SerializableNodeStatus::Running),
        NodeStatus::Pending
    );
}

#[test]
fn reconcile_complete_stays_complete() {
    assert_eq!(
        reconcile_running_status(SerializableNodeStatus::Complete),
        NodeStatus::Complete
    );
}

#[test]
fn snapshot_type_alias_is_v2() {
    // Ensure GraphSnapshot and GraphSnapshotV2 are the same type.
    fn assert_same_type(_snap: GraphSnapshot) {
        let _v2: GraphSnapshotV2 = _snap;
    }
    let snap = GraphSnapshotV2 {
        schema_version: 2,
        graph_name: "t".into(),
        graph_id: "t".into(),
        graph_fingerprint: String::new(),
        node_statuses: HashMap::new(),
        node_outputs: HashMap::new(),
        tick_count: 0,
        budget_spent_micro_usd: 0,
        budget_reserved_micro_usd: 0,
        last_event_seq: 0,
        created_at_ms: 0,
        policy: GraphPolicy::default(),
    };
    assert_same_type(snap);
}

#[test]
fn snapshot_with_budget_records_all_fields() {
    let toml_str = r#"
            [graph]
            name = "budget-test"

            [[nodes]]
            id = "n1"
            cell_type = "noop"
        "#;
    let graph = load_from_str(toml_str).expect("parse");
    let mut registry = CellRegistry::new();
    registry.register("noop", |_| {
        Box::new(CaptureCell {
            received: Arc::new(std::sync::Mutex::new(Vec::new())),
        })
    });
    let engine = GraphEngine::new(graph, registry);

    let statuses = HashMap::from([("n1".to_string(), NodeStatus::Complete)]);
    let outputs = HashMap::new();

    let snap = engine.snapshot_with_budget(&statuses, &outputs, 3, 100_000, 25_000, 17);

    assert_eq!(snap.schema_version, 2);
    assert_eq!(snap.budget_spent_micro_usd, 100_000);
    assert_eq!(snap.budget_reserved_micro_usd, 25_000);
    assert_eq!(snap.last_event_seq, 17);
    assert_eq!(snap.tick_count, 3);
    assert!(!snap.graph_fingerprint.is_empty());
}

// ─── ISSUE-27 regression: start() must dispatch independent nodes concurrently ──

/// A cell that records its start and end timestamps into a shared vec so the
/// test can verify that two cells ran concurrently (overlapping wall-clock
/// intervals) when `max_concurrent_nodes = 2`.
struct TimestampCell {
    id: String,
    intervals: Arc<parking_lot::Mutex<Vec<(String, Instant, Instant)>>>,
    delay: Duration,
}

#[async_trait::async_trait]
impl Cell for TimestampCell {
    fn cell_id(&self) -> &str {
        &self.id
    }

    fn cell_name(&self) -> &str {
        "TimestampCell"
    }

    async fn execute(
        &self,
        input: Vec<roko_core::Signal>,
        _ctx: &CellContext,
    ) -> roko_core::Result<Vec<roko_core::Signal>> {
        let begin = Instant::now();
        tokio::time::sleep(self.delay).await;
        let end = Instant::now();
        self.intervals.lock().push((self.id.clone(), begin, end));
        Ok(input)
    }
}

/// ISSUE-27 regression: `start()` with `max_concurrent_nodes = 2` must run
/// two independent nodes concurrently. Before the fix, `execute_with_status_tracking`
/// always ran sequentially, so the second node didn't start until the first finished.
#[tokio::test]
async fn start_with_max_parallel_2_dispatches_independent_nodes_concurrently() {
    // Two root nodes with no edges between them — they are in the same
    // topological wave and must run in parallel when max_concurrent_nodes = 2.
    let graph = load_from_str(
        r#"
[graph]
name = "parallel-flow-start"

[graph.policy]
max_concurrent_nodes = 2

[[nodes]]
id = "left"
cell_type = "timed-left"

[[nodes]]
id = "right"
cell_type = "timed-right"
"#,
    )
    .unwrap();

    let intervals: Arc<parking_lot::Mutex<Vec<(String, Instant, Instant)>>> =
        Arc::new(parking_lot::Mutex::new(Vec::new()));
    let iv_left = Arc::clone(&intervals);
    let iv_right = Arc::clone(&intervals);

    let delay = Duration::from_millis(50);

    let mut registry = CellRegistry::new();
    registry.register("timed-left", move |_| {
        Box::new(TimestampCell {
            id: "left".into(),
            intervals: Arc::clone(&iv_left),
            delay,
        })
    });
    registry.register("timed-right", move |_| {
        Box::new(TimestampCell {
            id: "right".into(),
            intervals: Arc::clone(&iv_right),
            delay,
        })
    });

    let output = GraphEngine::new(graph, registry)
        .with_allow_test_stubs(true)
        .start(CellContext::new())
        .await_completion()
        .await
        .expect("flow output");

    assert!(output.success, "both nodes should complete successfully");
    assert_eq!(
        output.node_results.len(),
        2,
        "both nodes must appear in results"
    );
    for r in &output.node_results {
        assert_eq!(
            r.status,
            NodeStatus::Complete,
            "node {} must complete",
            r.node_id
        );
    }

    // Verify the two cells actually ran concurrently: the start of the later-
    // starting cell must be BEFORE the end of the earlier-ending cell.
    let iv = intervals.lock();
    assert_eq!(iv.len(), 2, "both cells must have recorded intervals");
    let (_, begin_0, end_0) = &iv[0];
    let (_, begin_1, end_1) = &iv[1];

    // If they ran sequentially the second began after the first ended.
    // If concurrent the second begins before the first ends (overlap).
    let sequential = begin_1 >= end_0 || begin_0 >= end_1;
    assert!(
        !sequential,
        "nodes ran sequentially but should have overlapped: \
             left [{begin_0:?}..{end_0:?}] right [{begin_1:?}..{end_1:?}]"
    );
}

// ─── gap-4d835d: ready-queue dispatch ────────────────────────────────────

/// Shared record of how [`SleepCell`] runs interleave.
#[derive(Default)]
struct SleepLog {
    /// `<label>:start` and `<label>:end`, in the order they happened.
    events: parking_lot::Mutex<Vec<String>>,
    running: AtomicU64,
    max_running: AtomicU64,
}

impl SleepLog {
    fn events(&self) -> Vec<String> {
        self.events.lock().clone()
    }

    fn saw(&self, event: &str) -> bool {
        self.events().iter().any(|seen| seen == event)
    }

    fn position(&self, event: &str) -> usize {
        let events = self.events();
        events
            .iter()
            .position(|seen| seen == event)
            .unwrap_or_else(|| panic!("`{event}` never happened: {events:?}"))
    }
}

/// Sleeps for `delay_ms` from its node config, logging `<label>:start` and
/// `<label>:end`, then fails when `fail = true` and succeeds otherwise.
struct SleepCell {
    label: String,
    delay: Duration,
    fail: bool,
    log: Arc<SleepLog>,
}

#[async_trait::async_trait]
impl Cell for SleepCell {
    fn cell_id(&self) -> &str {
        "sleep"
    }

    fn cell_name(&self) -> &str {
        "SleepCell"
    }

    async fn execute(
        &self,
        input: Vec<roko_core::Signal>,
        _ctx: &CellContext,
    ) -> roko_core::Result<Vec<roko_core::Signal>> {
        self.log.events.lock().push(format!("{}:start", self.label));
        let running = self.log.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.log.max_running.fetch_max(running, Ordering::SeqCst);
        tokio::time::sleep(self.delay).await;
        self.log.running.fetch_sub(1, Ordering::SeqCst);
        self.log.events.lock().push(format!("{}:end", self.label));
        if self.fail {
            Err(roko_core::RokoError::invalid(format!(
                "{} failed on purpose",
                self.label
            )))
        } else {
            Ok(input)
        }
    }
}

fn sleep_registry(log: &Arc<SleepLog>) -> CellRegistry {
    let log = Arc::clone(log);
    let mut registry = noop_registry();
    registry.register("sleep", move |config| {
        Box::new(SleepCell {
            label: config
                .get("label")
                .and_then(toml::Value::as_str)
                .unwrap_or("unlabelled")
                .to_string(),
            delay: Duration::from_millis(
                config
                    .get("delay_ms")
                    .and_then(toml::Value::as_integer)
                    .map_or(0, i64::unsigned_abs),
            ),
            fail: config
                .get("fail")
                .and_then(toml::Value::as_bool)
                .unwrap_or(false),
            log: Arc::clone(&log),
        })
    });
    registry
}

/// gap-4d835d: a node starts as soon as its own dependencies finish, not
/// once every node of the previous topological wave has.
///
/// `slow` and `fast` form wave 0; `after-fast` needs only `fast`. It must
/// start and finish while `slow` still runs, through `execute` (graph
/// runs, Hot Graphs) and through `start` (plan runs).
#[tokio::test(start_paused = true)]
async fn a_ready_node_does_not_wait_for_its_wave() {
    let graph = load_from_str(
        r#"
[graph]
name = "ready-queue"

[graph.policy]
max_concurrent_nodes = 4

[[nodes]]
id = "slow"
cell_type = "sleep"
config = { label = "slow", delay_ms = 60000 }

[[nodes]]
id = "fast"
cell_type = "sleep"
config = { label = "fast", delay_ms = 10 }

[[nodes]]
id = "after-fast"
cell_type = "sleep"
config = { label = "after-fast", delay_ms = 10 }

[[edges]]
from = "fast"
to = "after-fast"
"#,
    )
    .unwrap();

    let log = Arc::new(SleepLog::default());
    let output = GraphEngine::new(graph.clone(), sleep_registry(&log))
        .execute(&CellContext::new())
        .await
        .unwrap();
    assert!(output.success);
    assert!(
        log.position("after-fast:end") < log.position("slow:end"),
        "after-fast waited for slow: {:?}",
        log.events()
    );

    let log = Arc::new(SleepLog::default());
    let handle = GraphEngine::new(graph, sleep_registry(&log)).start(CellContext::new());
    tokio::time::sleep(Duration::from_secs(1)).await;
    let statuses = handle.status().node_statuses;
    assert_eq!(statuses["slow"], NodeStatus::Running);
    assert_eq!(statuses["after-fast"], NodeStatus::Complete);
    let output = handle.await_completion().await.expect("flow output");
    assert!(output.success);
    assert!(log.position("after-fast:end") < log.position("slow:end"));
}

/// A failed node blocks only its own dependants. Nodes that do not depend
/// on it still run, including one that becomes ready after the failure,
/// and the graph reports failure once everything has settled.
#[tokio::test(start_paused = true)]
async fn a_failed_node_blocks_only_its_dependants() {
    let graph = load_from_str(
        r#"
[graph]
name = "failure-isolation"

[graph.policy]
failure_strategy = "skip_failed"
max_concurrent_nodes = 4

[[nodes]]
id = "broken"
cell_type = "sleep"
config = { label = "broken", delay_ms = 10, fail = true }

[[nodes]]
id = "after-broken"
cell_type = "sleep"
config = { label = "after-broken" }

[[nodes]]
id = "slow"
cell_type = "sleep"
config = { label = "slow", delay_ms = 1000 }

[[nodes]]
id = "after-slow"
cell_type = "sleep"
config = { label = "after-slow", delay_ms = 10 }

[[edges]]
from = "broken"
to = "after-broken"

[[edges]]
from = "slow"
to = "after-slow"
"#,
    )
    .unwrap();

    for through_start in [false, true] {
        let log = Arc::new(SleepLog::default());
        let engine = GraphEngine::new(graph.clone(), sleep_registry(&log));
        let output = if through_start {
            engine
                .start(CellContext::new())
                .await_completion()
                .await
                .expect("flow output")
        } else {
            engine.execute(&CellContext::new()).await.unwrap()
        };

        assert!(!output.success, "through_start = {through_start}");
        assert_eq!(result_status(&output, "broken"), NodeStatus::Failed);
        assert_eq!(result_status(&output, "after-broken"), NodeStatus::Skipped);
        assert_eq!(result_status(&output, "slow"), NodeStatus::Complete);
        assert_eq!(result_status(&output, "after-slow"), NodeStatus::Complete);
        assert!(!log.saw("after-broken:start"));
        assert!(
            log.position("broken:end") < log.position("after-slow:start"),
            "after-slow should start after the failure: {:?}",
            log.events()
        );
    }
}

/// Under `FailFast` (the default) no node starts after the first failure,
/// but a node already running finishes.
#[tokio::test(start_paused = true)]
async fn fail_fast_starts_no_node_after_the_first_failure() {
    let graph = load_from_str(
        r#"
[graph]
name = "fail-fast"

[graph.policy]
max_concurrent_nodes = 4

[[nodes]]
id = "broken"
cell_type = "sleep"
config = { label = "broken", delay_ms = 10, fail = true }

[[nodes]]
id = "slow"
cell_type = "sleep"
config = { label = "slow", delay_ms = 1000 }

[[nodes]]
id = "after-slow"
cell_type = "sleep"
config = { label = "after-slow" }

[[edges]]
from = "slow"
to = "after-slow"
"#,
    )
    .unwrap();
    let log = Arc::new(SleepLog::default());

    let output = GraphEngine::new(graph, sleep_registry(&log))
        .execute(&CellContext::new())
        .await
        .unwrap();

    assert!(!output.success);
    assert_eq!(result_status(&output, "broken"), NodeStatus::Failed);
    assert_eq!(result_status(&output, "slow"), NodeStatus::Complete);
    assert_eq!(result_status(&output, "after-slow"), NodeStatus::Skipped);
    assert!(!log.saw("after-slow:start"));
}

/// Ready nodes never run more than `max_concurrent_nodes` at once, and a
/// node waiting for a slot stays `Pending` rather than `Running`.
#[tokio::test(start_paused = true)]
async fn ready_nodes_respect_max_concurrent_nodes() {
    let graph = load_from_str(
        r#"
[graph]
name = "bounded"

[graph.policy]
max_concurrent_nodes = 2

[[nodes]]
id = "a"
cell_type = "sleep"
config = { label = "a", delay_ms = 100 }

[[nodes]]
id = "b"
cell_type = "sleep"
config = { label = "b", delay_ms = 100 }

[[nodes]]
id = "c"
cell_type = "sleep"
config = { label = "c", delay_ms = 100 }

[[nodes]]
id = "d"
cell_type = "sleep"
config = { label = "d", delay_ms = 100 }
"#,
    )
    .unwrap();
    let log = Arc::new(SleepLog::default());

    let handle = GraphEngine::new(graph, sleep_registry(&log)).start(CellContext::new());
    tokio::time::sleep(Duration::from_millis(50)).await;
    let statuses = handle.status().node_statuses;
    let count = |status| statuses.values().filter(|s| **s == status).count();
    assert_eq!(count(NodeStatus::Running), 2, "{statuses:?}");
    assert_eq!(count(NodeStatus::Pending), 2, "{statuses:?}");

    let output = handle.await_completion().await.expect("flow output");
    assert!(output.success);
    assert_eq!(log.max_running.load(Ordering::SeqCst), 2);
}

/// Cancelling a parallel flow starts no further node, even under
/// `SkipFailed` after a failure. A node already running finishes, and the
/// nodes that wait on it are cancelled.
#[tokio::test(start_paused = true)]
async fn cancelling_a_parallel_flow_starts_no_further_node() {
    let graph = load_from_str(
        r#"
[graph]
name = "cancel-parallel"

[graph.policy]
failure_strategy = "skip_failed"
max_concurrent_nodes = 4

[[nodes]]
id = "broken"
cell_type = "sleep"
config = { label = "broken", delay_ms = 10, fail = true }

[[nodes]]
id = "slow"
cell_type = "sleep"
config = { label = "slow", delay_ms = 1000 }

[[nodes]]
id = "after-slow"
cell_type = "sleep"
config = { label = "after-slow" }

[[edges]]
from = "slow"
to = "after-slow"
"#,
    )
    .unwrap();
    let log = Arc::new(SleepLog::default());
    let telemetry = Arc::new(RecordingTelemetry::default());

    let handle = GraphEngine::new(graph, sleep_registry(&log))
        .with_telemetry(telemetry.clone())
        .start(CellContext::new().with_run_id("cancel-parallel-run".into()));
    tokio::time::sleep(Duration::from_millis(100)).await;
    handle.cancel();
    let output = handle.await_completion().await.expect("flow output");

    assert!(!output.success);
    assert_eq!(result_status(&output, "broken"), NodeStatus::Failed);
    assert_eq!(result_status(&output, "slow"), NodeStatus::Complete);
    assert!(!log.saw("after-slow:start"));
    assert_eq!(
        handle.status().node_statuses["after-slow"],
        NodeStatus::Skipped
    );
    let events = telemetry
        .events
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert!(events.iter().any(|(event, _)| matches!(
        event,
        ObservableEvent::CellCancelled { block, .. } if block == "after-slow"
    )));
    assert!(matches!(
        events.last().map(|entry| &entry.0),
        Some(ObservableEvent::GraphPaused { .. })
    ));
}

struct PanicCell;

#[async_trait::async_trait]
impl Cell for PanicCell {
    fn cell_id(&self) -> &str {
        "panic"
    }

    fn cell_name(&self) -> &str {
        "PanicCell"
    }

    async fn execute(
        &self,
        _input: Vec<roko_core::Signal>,
        _ctx: &CellContext,
    ) -> roko_core::Result<Vec<roko_core::Signal>> {
        panic!("cell panicked on purpose");
    }
}

/// A cell that panics fails its node, so the graph reports the node and
/// skips its dependants instead of losing track of them.
#[tokio::test]
async fn a_panicking_cell_fails_its_node() {
    let graph = load_from_str(
        r#"
[graph]
name = "panic"

[graph.policy]
failure_strategy = "skip_failed"
max_concurrent_nodes = 2

[[nodes]]
id = "boom"
cell_type = "panic"

[[nodes]]
id = "after-boom"
cell_type = "noop"

[[nodes]]
id = "other"
cell_type = "noop"

[[edges]]
from = "boom"
to = "after-boom"
"#,
    )
    .unwrap();
    let mut registry = noop_registry();
    registry.register("panic", |_| Box::new(PanicCell));

    let output = GraphEngine::new(graph, registry)
        .execute(&CellContext::new())
        .await
        .unwrap();

    assert!(!output.success);
    let boom = output
        .node_results
        .iter()
        .find(|result| result.node_id == "boom")
        .expect("boom result");
    assert_eq!(boom.status, NodeStatus::Failed);
    assert!(
        boom.error
            .as_deref()
            .is_some_and(|e| e.contains("panicked")),
        "{:?}",
        boom.error
    );
    assert_eq!(result_status(&output, "after-boom"), NodeStatus::Skipped);
    assert_eq!(result_status(&output, "other"), NodeStatus::Complete);
}

/// A node skipped because a dependency failed names the failed node,
/// even through a dependency that was skipped in turn, whichever
/// execution path runs the graph.
#[tokio::test(start_paused = true)]
async fn a_skipped_node_names_the_failed_node_that_blocked_it() {
    let graph = load_from_str(
        r#"
[graph]
name = "blocked-by"

[graph.policy]
failure_strategy = "skip_failed"

[[nodes]]
id = "broken"
cell_type = "sleep"
config = { label = "broken", fail = true }

[[nodes]]
id = "child"
cell_type = "sleep"
config = { label = "child" }

[[nodes]]
id = "grandchild"
cell_type = "sleep"
config = { label = "grandchild" }

[[nodes]]
id = "other"
cell_type = "sleep"
config = { label = "other" }

[[edges]]
from = "broken"
to = "child"

[[edges]]
from = "child"
to = "grandchild"
"#,
    )
    .unwrap();

    for max_concurrent_nodes in [1, 4] {
        for through_start in [false, true] {
            let case =
                format!("max_concurrent_nodes {max_concurrent_nodes}, start {through_start}");
            let mut graph = graph.clone();
            graph.policy.max_concurrent_nodes = max_concurrent_nodes;
            let log = Arc::new(SleepLog::default());
            let engine = GraphEngine::new(graph, sleep_registry(&log));
            let output = if through_start {
                engine
                    .start(CellContext::new())
                    .await_completion()
                    .await
                    .expect("flow output")
            } else {
                engine.execute(&CellContext::new()).await.unwrap()
            };
            let blocked_by = |node_id: &str| {
                output
                    .node_results
                    .iter()
                    .find(|result| result.node_id == node_id)
                    .and_then(|result| result.blocked_by.clone())
            };

            assert!(!output.success, "{case}");
            assert_eq!(
                result_status(&output, "other"),
                NodeStatus::Complete,
                "{case}"
            );
            assert_eq!(blocked_by("broken"), None, "{case}");
            assert_eq!(blocked_by("child").as_deref(), Some("broken"), "{case}");
            assert_eq!(
                blocked_by("grandchild").as_deref(),
                Some("broken"),
                "{case}"
            );
        }
    }
}

/// A graph event sink that records every event it receives.
#[derive(Default)]
struct RecordingGraphSink {
    events: parking_lot::Mutex<Vec<crate::events::GraphExecutionEvent>>,
}

#[async_trait::async_trait]
impl crate::events::GraphEventSink for RecordingGraphSink {
    async fn publish(
        &self,
        event: &crate::events::GraphExecutionEvent,
    ) -> std::result::Result<crate::events::GraphEventDisposition, crate::events::GraphEventError>
    {
        self.events.lock().push(event.clone());
        Ok(crate::events::GraphEventDisposition::Acknowledged)
    }
}

/// A graph event sink that fails its first delivery and drops its third,
/// recording the events it takes.
#[derive(Default)]
struct FlakyGraphSink {
    calls: AtomicU64,
    events: parking_lot::Mutex<Vec<crate::events::GraphExecutionEvent>>,
}

#[async_trait::async_trait]
impl crate::events::GraphEventSink for FlakyGraphSink {
    async fn publish(
        &self,
        event: &crate::events::GraphExecutionEvent,
    ) -> std::result::Result<crate::events::GraphEventDisposition, crate::events::GraphEventError>
    {
        match self.calls.fetch_add(1, Ordering::SeqCst) {
            0 => Err(crate::events::GraphEventError::DeliveryFailed {
                reason: "the observer is down".to_string(),
            }),
            2 => Ok(crate::events::GraphEventDisposition::Dropped),
            _ => {
                self.events.lock().push(event.clone());
                Ok(crate::events::GraphEventDisposition::Acknowledged)
            }
        }
    }
}

/// bug-4ba581: an event the sink fails to take, or drops, is reported to
/// it right after as a `Gap` counting the loss, and the run goes on.
#[tokio::test]
async fn a_failed_sink_delivery_is_reported_and_followed_by_a_gap() {
    use crate::events::GraphExecutionEvent;

    let graph = load_from_str(
        r#"
[graph]
name = "flaky-sink"

[[nodes]]
id = "first"
cell_type = "sleep"
config = { label = "first" }

[[nodes]]
id = "second"
cell_type = "sleep"
config = { label = "second" }

[[edges]]
from = "first"
to = "second"
"#,
    )
    .unwrap();
    let log = Arc::new(SleepLog::default());
    let sink = Arc::new(FlakyGraphSink::default());
    let output = GraphEngine::new(graph, sleep_registry(&log))
        .with_event_sink(sink.clone())
        .execute(&CellContext::new())
        .await
        .unwrap();
    assert!(output.success, "a failing observer does not stop the run");

    let events = sink.events.lock().clone();
    let names: Vec<&str> = events
        .iter()
        .map(GraphExecutionEvent::variant_name)
        .collect();
    // The first node's start failed and its completion was dropped: each
    // is followed by a gap of one.
    assert_eq!(names, ["Gap", "Gap", "NodeStarted", "NodeCompleted"]);
    let gaps: Vec<u64> = events
        .iter()
        .filter_map(|event| match event {
            GraphExecutionEvent::Gap { lost_count, .. } => Some(*lost_count),
            _ => None,
        })
        .collect();
    assert_eq!(gaps, [1, 1]);
    let seqs: Vec<u64> = events.iter().map(|event| event.common().seq).collect();
    assert!(seqs.windows(2).all(|pair| pair[0] < pair[1]), "{seqs:?}");
}

/// reg-cbfff6: a sink attached with `with_event_sink` receives each
/// node's lifecycle while the graph runs, whichever execution path runs
/// it: a start before the node's cell runs, then how the node settled. A
/// node blocked by a failed one is skipped with the blocker in the reason.
#[tokio::test(start_paused = true)]
async fn the_event_sink_receives_node_lifecycle_events() {
    use crate::events::GraphExecutionEvent;

    let graph = load_from_str(
        r#"
[graph]
name = "lifecycle"

[graph.policy]
failure_strategy = "skip_failed"

[[nodes]]
id = "broken"
cell_type = "sleep"
config = { label = "broken", fail = true }

[[nodes]]
id = "child"
cell_type = "sleep"
config = { label = "child" }

[[nodes]]
id = "grandchild"
cell_type = "sleep"
config = { label = "grandchild" }

[[nodes]]
id = "other"
cell_type = "sleep"
config = { label = "other" }

[[edges]]
from = "broken"
to = "child"

[[edges]]
from = "child"
to = "grandchild"
"#,
    )
    .unwrap();

    for max_concurrent_nodes in [1, 4] {
        for through_start in [false, true] {
            let case =
                format!("max_concurrent_nodes {max_concurrent_nodes}, start {through_start}");
            let mut graph = graph.clone();
            graph.policy.max_concurrent_nodes = max_concurrent_nodes;
            let log = Arc::new(SleepLog::default());
            let sink = Arc::new(RecordingGraphSink::default());
            let engine =
                GraphEngine::new(graph, sleep_registry(&log)).with_event_sink(sink.clone());
            let output = if through_start {
                engine
                    .start(CellContext::new())
                    .await_completion()
                    .await
                    .expect("flow output")
            } else {
                engine.execute(&CellContext::new()).await.unwrap()
            };
            assert!(!output.success, "{case}");

            let events = sink.events.lock().clone();
            let seqs: Vec<u64> = events.iter().map(|event| event.common().seq).collect();
            assert!(
                seqs.windows(2).all(|pair| pair[0] < pair[1]),
                "{case}: {seqs:?}"
            );
            let lifecycle = |node_id: &str| -> Vec<&'static str> {
                events
                    .iter()
                    .filter(|event| event.node().is_some_and(|node| node.node_id == node_id))
                    .map(GraphExecutionEvent::variant_name)
                    .collect()
            };
            assert_eq!(
                lifecycle("other"),
                ["NodeStarted", "NodeCompleted"],
                "{case}"
            );
            assert_eq!(lifecycle("broken"), ["NodeStarted", "NodeFailed"], "{case}");
            for blocked in ["child", "grandchild"] {
                assert_eq!(lifecycle(blocked), ["NodeSkipped"], "{case}: {blocked}");
            }
            let skip_reason = |node_id: &str| {
                events.iter().find_map(|event| match event {
                    GraphExecutionEvent::NodeSkipped { node, reason, .. }
                        if node.node_id == node_id =>
                    {
                        Some(reason.clone())
                    }
                    _ => None,
                })
            };
            assert!(
                skip_reason("grandchild").is_some_and(|reason| reason.contains("'broken'")),
                "{case}: {events:?}"
            );
            // A cell that is not a plan task has no task outcome.
            assert!(
                events.iter().all(|event| !matches!(
                    event,
                    GraphExecutionEvent::NodeCompleted {
                        outcome: Some(_),
                        ..
                    }
                )),
                "{case}: {events:?}"
            );
        }
    }
}

/// reg-cbfff6: a completed plan task node carries the outcome its gate
/// verdict earns, one with no verdict is unverified, and any other node
/// has no task outcome.
#[test]
fn a_completed_task_node_carries_its_gate_outcome() {
    let mut signals =
        vec![roko_core::Signal::builder(roko_core::Kind::Custom("task.output".into())).build()];
    assert_eq!(
        completed_outcome(TASK_EXECUTOR_CELL_TYPE, &signals).as_deref(),
        Some("unverified")
    );
    assert_eq!(completed_outcome("sleep", &signals), None);
    TaskGateVerdict::Passed.stamp(&mut signals);
    assert_eq!(
        completed_outcome(TASK_EXECUTOR_CELL_TYPE, &signals).as_deref(),
        Some("passed")
    );
    TaskGateVerdict::PassedWithPreexistingFailures.stamp(&mut signals);
    assert_eq!(
        completed_outcome(TASK_EXECUTOR_CELL_TYPE, &signals).as_deref(),
        Some("passed_with_preexisting_failures")
    );
    TaskGateVerdict::ForcedAccept.stamp(&mut signals);
    assert_eq!(
        completed_outcome(TASK_EXECUTOR_CELL_TYPE, &signals).as_deref(),
        Some("accepted_with_failures")
    );
}

/// The dispatch stop halts a `SkipFailed` run the way a spent plan budget
/// must: once it fires no further node starts, nodes already running
/// finish, and every node that had not started is skipped with its
/// reason.
#[tokio::test(start_paused = true)]
async fn a_dispatch_stop_starts_no_further_node() {
    let graph = load_from_str(
        r#"
[graph]
name = "dispatch-stop"

[graph.policy]
failure_strategy = "skip_failed"
max_concurrent_nodes = 3

[[nodes]]
id = "broken"
cell_type = "sleep"
config = { label = "broken", delay_ms = 10, fail = true }

[[nodes]]
id = "spender"
cell_type = "sleep"
config = { label = "spender", delay_ms = 50 }

[[nodes]]
id = "long"
cell_type = "sleep"
config = { label = "long", delay_ms = 200 }

[[nodes]]
id = "after-spender"
cell_type = "sleep"
config = { label = "after-spender" }

[[nodes]]
id = "after-long"
cell_type = "sleep"
config = { label = "after-long" }

[[edges]]
from = "spender"
to = "after-spender"

[[edges]]
from = "long"
to = "after-long"
"#,
    )
    .unwrap();

    for through_start in [false, true] {
        let log = Arc::new(SleepLog::default());
        let spent = Arc::clone(&log);
        let engine = GraphEngine::new(graph.clone(), sleep_registry(&log)).with_dispatch_stop(
            Arc::new(move || {
                spent
                    .saw("spender:end")
                    .then(|| "plan budget exhausted".to_string())
            }),
        );
        let output = if through_start {
            engine
                .start(CellContext::new())
                .await_completion()
                .await
                .expect("flow output")
        } else {
            engine.execute(&CellContext::new()).await.unwrap()
        };

        assert!(!output.success, "through_start = {through_start}");
        assert_eq!(result_status(&output, "broken"), NodeStatus::Failed);
        assert_eq!(result_status(&output, "spender"), NodeStatus::Complete);
        assert_eq!(result_status(&output, "long"), NodeStatus::Complete);
        for waiting in ["after-spender", "after-long"] {
            let result = output
                .node_results
                .iter()
                .find(|result| result.node_id == waiting)
                .expect("result");
            assert_eq!(result.status, NodeStatus::Skipped);
            assert_eq!(result.error.as_deref(), Some("plan budget exhausted"));
            assert!(!log.saw(&format!("{waiting}:start")));
        }
    }
}

/// A sequential run (one node at a time) honours the dispatch stop too.
#[tokio::test(start_paused = true)]
async fn a_dispatch_stop_halts_a_sequential_run() {
    let graph = load_from_str(
        r#"
[graph]
name = "dispatch-stop-sequential"

[graph.policy]
failure_strategy = "skip_failed"
max_concurrent_nodes = 1

[[nodes]]
id = "first"
cell_type = "sleep"
config = { label = "first", delay_ms = 10 }

[[nodes]]
id = "second"
cell_type = "sleep"
config = { label = "second", delay_ms = 10 }

[[nodes]]
id = "third"
cell_type = "sleep"
config = { label = "third", delay_ms = 10 }

[[edges]]
from = "first"
to = "second"

[[edges]]
from = "second"
to = "third"
"#,
    )
    .unwrap();

    for through_start in [false, true] {
        let log = Arc::new(SleepLog::default());
        let spent = Arc::clone(&log);
        let engine = GraphEngine::new(graph.clone(), sleep_registry(&log)).with_dispatch_stop(
            Arc::new(move || {
                spent
                    .saw("first:end")
                    .then(|| "plan budget exhausted".to_string())
            }),
        );
        let output = if through_start {
            engine
                .start(CellContext::new())
                .await_completion()
                .await
                .expect("flow output")
        } else {
            engine.execute(&CellContext::new()).await.unwrap()
        };

        assert!(!output.success, "through_start = {through_start}");
        assert_eq!(result_status(&output, "first"), NodeStatus::Complete);
        for waiting in ["second", "third"] {
            let result = output
                .node_results
                .iter()
                .find(|result| result.node_id == waiting)
                .expect("result");
            assert_eq!(result.status, NodeStatus::Skipped);
            assert_eq!(result.error.as_deref(), Some("plan budget exhausted"));
        }
        assert!(!log.saw("second:start"));
    }
}

// ─── gap-439794: exclusive paths ─────────────────────────────────────────

/// Whether the [`SleepCell`] runs labelled `left` and `right` overlapped.
fn ran_together(log: &SleepLog, left: &str, right: &str) -> bool {
    log.position(&format!("{left}:start")) < log.position(&format!("{right}:end"))
        && log.position(&format!("{right}:start")) < log.position(&format!("{left}:end"))
}

/// gap-439794: two ready nodes whose exclusive paths overlap never run at
/// the same time, though a slot is free for each. `plan-view` writes a
/// file inside the directory `stage` writes. The node that waits stays
/// `Pending`, through `execute` (graph runs, Hot Graphs) and through
/// `start` (plan runs).
#[tokio::test(start_paused = true)]
async fn same_wave_tasks_with_overlapping_files_are_serialized() {
    let graph = load_from_str(
        r#"
[graph]
name = "overlapping-files"

[graph.policy]
max_concurrent_nodes = 2

[[nodes]]
id = "stage"
cell_type = "sleep"
config = { label = "stage", delay_ms = 100 }
exclusive = ["web/src/stage"]

[[nodes]]
id = "plan-view"
cell_type = "sleep"
config = { label = "plan-view", delay_ms = 100 }
exclusive = ["./web/src/stage/PlanView.tsx"]
"#,
    )
    .unwrap();

    let log = Arc::new(SleepLog::default());
    let output = GraphEngine::new(graph.clone(), sleep_registry(&log))
        .execute(&CellContext::new())
        .await
        .unwrap();
    assert!(output.success);
    assert_eq!(
        log.max_running.load(Ordering::SeqCst),
        1,
        "{:?}",
        log.events()
    );
    assert!(
        !ran_together(&log, "stage", "plan-view"),
        "{:?}",
        log.events()
    );

    let log = Arc::new(SleepLog::default());
    let handle = GraphEngine::new(graph, sleep_registry(&log)).start(CellContext::new());
    tokio::time::sleep(Duration::from_millis(50)).await;
    let statuses = handle.status().node_statuses;
    let count = |status| statuses.values().filter(|s| **s == status).count();
    assert_eq!(count(NodeStatus::Running), 1, "{statuses:?}");
    assert_eq!(count(NodeStatus::Pending), 1, "{statuses:?}");
    let output = handle.await_completion().await.expect("flow output");
    assert!(output.success);
    assert_eq!(result_status(&output, "stage"), NodeStatus::Complete);
    assert_eq!(result_status(&output, "plan-view"), NodeStatus::Complete);
    assert_eq!(
        log.max_running.load(Ordering::SeqCst),
        1,
        "{:?}",
        log.events()
    );
    assert!(
        !ran_together(&log, "stage", "plan-view"),
        "{:?}",
        log.events()
    );
}

/// Nodes whose exclusive paths do not overlap still run side by side:
/// the directory `src/app` does not hold the file `src/app.rs`.
#[tokio::test(start_paused = true)]
async fn same_wave_tasks_with_disjoint_files_run_in_parallel() {
    let graph = load_from_str(
        r#"
[graph]
name = "disjoint-files"

[graph.policy]
max_concurrent_nodes = 2

[[nodes]]
id = "app-dir"
cell_type = "sleep"
config = { label = "app-dir", delay_ms = 100 }
exclusive = ["src/app"]

[[nodes]]
id = "app-file"
cell_type = "sleep"
config = { label = "app-file", delay_ms = 100 }
exclusive = ["src/app.rs"]
"#,
    )
    .unwrap();

    for through_start in [false, true] {
        let log = Arc::new(SleepLog::default());
        let engine = GraphEngine::new(graph.clone(), sleep_registry(&log));
        let output = if through_start {
            engine
                .start(CellContext::new())
                .await_completion()
                .await
                .expect("flow output")
        } else {
            engine.execute(&CellContext::new()).await.unwrap()
        };

        assert!(output.success, "through_start = {through_start}");
        assert_eq!(
            log.max_running.load(Ordering::SeqCst),
            2,
            "{:?}",
            log.events()
        );
        assert!(
            ran_together(&log, "app-dir", "app-file"),
            "{:?}",
            log.events()
        );
    }
}

/// bug-daa54e: nodes that each add their source to `core/CMakeLists.txt`
/// share no other path, and still take turns: in one working tree, one
/// write to the shared list could overwrite the other. (With a worktree
/// per task the plan runner drops exclusive paths, so they run together.)
#[tokio::test(start_paused = true)]
async fn same_wave_tasks_sharing_a_build_list_take_turns_in_one_tree() {
    let graph = load_from_str(
        r#"
[graph]
name = "shared-build-list"

[graph.policy]
max_concurrent_nodes = 2

[[nodes]]
id = "oscillator"
cell_type = "sleep"
config = { label = "oscillator", delay_ms = 100 }
exclusive = ["core/src/oscillator.cpp", "core/CMakeLists.txt"]

[[nodes]]
id = "filter"
cell_type = "sleep"
config = { label = "filter", delay_ms = 100 }
exclusive = ["core/src/filter.cpp", "./core/CMakeLists.txt"]
"#,
    )
    .unwrap();

    for through_start in [false, true] {
        let log = Arc::new(SleepLog::default());
        let engine = GraphEngine::new(graph.clone(), sleep_registry(&log));
        let output = if through_start {
            engine
                .start(CellContext::new())
                .await_completion()
                .await
                .expect("flow output")
        } else {
            engine.execute(&CellContext::new()).await.unwrap()
        };

        assert!(output.success, "through_start = {through_start}");
        assert_eq!(
            log.max_running.load(Ordering::SeqCst),
            1,
            "{:?}",
            log.events()
        );
        assert!(
            !ran_together(&log, "oscillator", "filter"),
            "{:?}",
            log.events()
        );
    }
}

/// A node waiting for its exclusive paths holds no slot. `lib-a` and
/// `lib-b` write the same file; with two slots, `docs` runs beside the
/// one that starts first instead of queueing behind the one that waits.
/// Both listing orders run, so `docs` comes last in topological order in
/// one of them: there a waiting node that took a slot would block it.
#[tokio::test(start_paused = true)]
async fn a_node_waiting_for_its_files_holds_no_slot() {
    const HEADER: &str = r#"
[graph]
name = "waiting-holds-no-slot"

[graph.policy]
max_concurrent_nodes = 2
"#;
    const LIB_A: &str = r#"
[[nodes]]
id = "lib-a"
cell_type = "sleep"
config = { label = "lib-a", delay_ms = 1000 }
exclusive = ["src/lib.rs"]
"#;
    const LIB_B: &str = r#"
[[nodes]]
id = "lib-b"
cell_type = "sleep"
config = { label = "lib-b", delay_ms = 1000 }
exclusive = ["src/lib.rs"]
"#;
    const DOCS: &str = r#"
[[nodes]]
id = "docs"
cell_type = "sleep"
config = { label = "docs", delay_ms = 10 }
exclusive = ["docs/guide.md"]
"#;

    for listing in [[LIB_A, LIB_B, DOCS], [DOCS, LIB_B, LIB_A]] {
        let graph = load_from_str(&format!("{HEADER}{}", listing.concat())).unwrap();
        for through_start in [false, true] {
            let log = Arc::new(SleepLog::default());
            let engine = GraphEngine::new(graph.clone(), sleep_registry(&log));
            let output = if through_start {
                engine
                    .start(CellContext::new())
                    .await_completion()
                    .await
                    .expect("flow output")
            } else {
                engine.execute(&CellContext::new()).await.unwrap()
            };

            assert!(output.success, "through_start = {through_start}");
            assert!(!ran_together(&log, "lib-a", "lib-b"), "{:?}", log.events());
            let first_writer_end = log.position("lib-a:end").min(log.position("lib-b:end"));
            assert!(
                log.position("docs:start") < first_writer_end,
                "docs waited behind the writers: {:?}",
                log.events()
            );
        }
    }
}

/// Exclusive paths order nodes but are not dependencies. Under
/// `SkipFailed`, when the node holding the paths fails, the node that
/// waited for them still runs, and nothing reports it as blocked.
#[tokio::test(start_paused = true)]
async fn a_file_conflict_is_not_a_dependency() {
    let graph = load_from_str(
        r#"
[graph]
name = "conflict-is-not-a-dependency"

[graph.policy]
failure_strategy = "skip_failed"
max_concurrent_nodes = 2

[[nodes]]
id = "broken"
cell_type = "sleep"
config = { label = "broken", delay_ms = 100, fail = true }
exclusive = ["src/lib.rs"]

[[nodes]]
id = "setup"
cell_type = "sleep"
config = { label = "setup", delay_ms = 10 }

[[nodes]]
id = "fixer"
cell_type = "sleep"
config = { label = "fixer", delay_ms = 10 }
exclusive = ["src/lib.rs"]

[[edges]]
from = "setup"
to = "fixer"
"#,
    )
    .unwrap();

    for through_start in [false, true] {
        let log = Arc::new(SleepLog::default());
        let engine = GraphEngine::new(graph.clone(), sleep_registry(&log));
        let output = if through_start {
            engine
                .start(CellContext::new())
                .await_completion()
                .await
                .expect("flow output")
        } else {
            engine.execute(&CellContext::new()).await.unwrap()
        };

        assert!(!output.success, "through_start = {through_start}");
        assert_eq!(result_status(&output, "broken"), NodeStatus::Failed);
        assert_eq!(result_status(&output, "fixer"), NodeStatus::Complete);
        let fixer = output
            .node_results
            .iter()
            .find(|result| result.node_id == "fixer")
            .expect("result");
        assert_eq!(fixer.blocked_by, None);
        assert!(
            log.position("broken:end") < log.position("fixer:start"),
            "fixer ran beside broken: {:?}",
            log.events()
        );
    }
}

// ─── gap-3006e9: ready and dispatch times ───────────────────────────────

/// gap-3006e9: every node that runs records when it became ready and when
/// it was dispatched, in its result and in the Activity log, so the time
/// it waited for a slot can be measured. Three 100 ms roots compete for
/// the slots, and `after-first` becomes ready only once `first` has
/// finished. Covers the sequential loops (one slot) and the ready queue
/// (two slots), through `execute` and through `start`. Real time: the
/// stamps are wall-clock times.
#[tokio::test]
async fn tasks_record_when_they_became_ready_and_were_dispatched() {
    let graph = load_from_str(
        r#"
[graph]
name = "timing"

[[nodes]]
id = "first"
cell_type = "sleep"
config = { label = "first", delay_ms = 100 }

[[nodes]]
id = "second"
cell_type = "sleep"
config = { label = "second", delay_ms = 100 }

[[nodes]]
id = "third"
cell_type = "sleep"
config = { label = "third", delay_ms = 100 }

[[nodes]]
id = "after-first"
cell_type = "sleep"
config = { label = "after-first", delay_ms = 10 }

[[edges]]
from = "first"
to = "after-first"
"#,
    )
    .unwrap();

    for max_concurrent_nodes in [1_usize, 2] {
        for through_start in [false, true] {
            let case = format!("{max_concurrent_nodes} slots, start {through_start}");
            let mut graph = graph.clone();
            graph.policy.max_concurrent_nodes = max_concurrent_nodes;
            let dir = tempfile::tempdir().unwrap();
            let activities = dir.path().join("activities.jsonl");
            let log = Arc::new(SleepLog::default());
            let engine = GraphEngine::new(graph, sleep_registry(&log))
                .with_recorder(ActivityRecorder::create("timing", &activities).unwrap());
            let output = if through_start {
                engine
                    .start(CellContext::new())
                    .await_completion()
                    .await
                    .expect("flow output")
            } else {
                engine.execute(&CellContext::new()).await.unwrap()
            };
            assert!(output.success, "{case}");

            let timing_of = |node_id: &str| {
                output
                    .node_results
                    .iter()
                    .find(|result| result.node_id == node_id)
                    .map(|result| result.timing)
                    .unwrap_or_else(|| panic!("{case}: no result for {node_id}"))
            };
            for node_id in ["first", "second", "third", "after-first"] {
                let node = timing_of(node_id);
                assert!(node.ready_at_ms.is_some(), "{case}: {node_id} {node:?}");
                assert!(
                    node.dispatched_at_ms >= node.ready_at_ms,
                    "{case}: {node_id} {node:?}"
                );
            }

            // With every slot taken, the last root to start waited for
            // one 100 ms root per slot ahead of it.
            let last_root_wait = ["first", "second", "third"]
                .into_iter()
                .filter_map(|node_id| timing_of(node_id).slot_wait_ms())
                .max()
                .unwrap_or_default();
            let expected_wait = 100 * (3 - max_concurrent_nodes as u64);
            assert!(
                last_root_wait + 10 >= expected_wait,
                "{case}: the last root waited {last_root_wait} ms"
            );

            // `after-first` became ready only once `first` had finished.
            let (first, after_first) = (timing_of("first"), timing_of("after-first"));
            assert!(
                after_first.ready_at_ms >= first.dispatched_at_ms.map(|at| at + 90),
                "{case}: {first:?} {after_first:?}"
            );

            // The Activity log records the same times.
            let recorded = std::fs::read_to_string(&activities).unwrap();
            let entries: Vec<crate::replay::RecordEntry> = recorded
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(entries.len(), 4, "{case}");
            for entry in entries {
                let expected = timing_of(&entry.node_id);
                assert_eq!(entry.ready_at_ms, expected.ready_at_ms, "{case}");
                assert_eq!(entry.dispatched_at_ms, expected.dispatched_at_ms, "{case}");
            }
        }
    }
}

/// Waits until its context reports its run cancelled, then succeeds,
/// recording that it saw the cancellation.
struct WaitsForCancelCell {
    started: Arc<std::sync::atomic::AtomicBool>,
    saw_cancel: Arc<std::sync::atomic::AtomicBool>,
}

#[async_trait::async_trait]
impl Cell for WaitsForCancelCell {
    fn cell_id(&self) -> &str {
        "waits-for-cancel"
    }

    fn cell_name(&self) -> &str {
        "WaitsForCancelCell"
    }

    async fn execute(
        &self,
        input: Vec<roko_core::Signal>,
        ctx: &CellContext,
    ) -> roko_core::Result<Vec<roko_core::Signal>> {
        self.started.store(true, Ordering::SeqCst);
        for _ in 0..500 {
            if ctx.is_cancelled() {
                self.saw_cancel.store(true, Ordering::SeqCst);
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok(input)
    }
}

/// bug-ceb581: `FlowHandle::cancel` reaches a cell that is already
/// running, through its context, so it can start no further work.
#[tokio::test]
async fn flow_cancel_reaches_a_running_cell() {
    let graph = load_from_str(
        r#"
[graph]
name = "cancel-reaches-cell"

[[nodes]]
id = "waiting"
cell_type = "waits-for-cancel"
"#,
    )
    .unwrap();
    let started = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let saw_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut registry = noop_registry();
    let cell_started = Arc::clone(&started);
    let cell_saw_cancel = Arc::clone(&saw_cancel);
    registry.register("waits-for-cancel", move |_| {
        Box::new(WaitsForCancelCell {
            started: Arc::clone(&cell_started),
            saw_cancel: Arc::clone(&cell_saw_cancel),
        })
    });

    let flow = GraphEngine::new(graph, registry).start(CellContext::new());
    for _ in 0..500 {
        if started.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(started.load(Ordering::SeqCst), "the cell is running");
    flow.cancel();
    let _output = flow.await_completion().await.expect("flow output");
    assert!(
        saw_cancel.load(Ordering::SeqCst),
        "the running cell saw the cancellation"
    );
}
