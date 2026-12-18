//! Adapter that maps Graph task events to conductor [`Signal`]s, and the
//! bounded [`ConductorRing`] they go into.
//!
//! The conductor watchers consume typed [`Signal`] streams (ghost-turn
//! signals, gate verdicts, compile diagnostics, plan phases).
//! The Graph dispatcher (`graph_task_dispatch/supervision.rs`) feeds the ring
//! through the pure mapping functions here: [`graph_task_event_to_signal`]
//! and [`graph_text_turn_signal`] for an attempt's live output, and
//! [`gate_verdict_signal`] and [`compile_diagnostic_signal`] for each
//! settled verify run ([`GateRun`]). They perform no IO and mutate no state.
//!
//! Only events that at least one conductor watcher consumes are mapped;
//! everything else returns `None` to avoid ring buffer churn.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use roko_core::{Body, Kind, Signal, TestCount};
use roko_graph::cells::{GraphTaskEvent, TaskDispatchOutcomeKind};

// ─── Tag key constants ──────────────────────────────────────────────────
//
// Reuse exactly the tag keys that the conductor watchers already read.
// Do NOT invent new keys here.

/// Tag key used by conductor watchers to identify the plan.
const PLAN_ID_TAG: &str = "plan_id";
/// Tag key for task identification.
const TASK_TAG: &str = "task";
/// Tag key for severity on intervention signals.
const SEVERITY_TAG: &str = "severity";

/// Custom kind string the ghost-turn watcher listens for.
const GHOST_TURN_KIND: &str = "conductor.ghost_turn";

// ─── GraphTaskEvent -> Signal ───────────────────────────────────────────

/// Tag key naming the attempt a Graph task signal belongs to.
pub const ATTEMPT_TAG: &str = "attempt";

/// Map a Graph [`GraphTaskEvent`] of `plan_id`/`task_id` to a [`Signal`] the
/// conductor can consume.
///
/// - `AttemptStarted` becomes a `dispatch` plan phase, which also names the
///   plan for the circuit breaker;
/// - `Text` becomes a turn in the ghost-turn watcher's schema, meaningful
///   unless it is empty ([`graph_text_turn_signal`] also marks repeats);
/// - `ToolCall` becomes a meaningful turn: acting ends a run of ghost turns;
/// - `AttemptTerminal` becomes a plan phase naming the outcome.
///
/// Gate verdicts are not Graph task events: the dispatcher reports each
/// settled verify run through [`gate_verdict_signal`] and
/// [`compile_diagnostic_signal`]. `ToolOutput`, `Progress` and `Usage` map
/// to `None`: no watcher reads them (the plan budget holds spend before
/// each model call).
#[must_use]
pub fn graph_task_event_to_signal(
    plan_id: &str,
    task_id: &str,
    event: &GraphTaskEvent,
) -> Option<Signal> {
    match event {
        GraphTaskEvent::AttemptStarted { attempt_id } => Some(
            Signal::builder(Kind::PlanPhase)
                .body(Body::text("dispatch"))
                .tag(PLAN_ID_TAG, plan_id)
                .tag(TASK_TAG, task_id)
                .tag("phase", "dispatch")
                .tag(ATTEMPT_TAG, attempt_id.as_str())
                .build(),
        ),
        GraphTaskEvent::Text { text } => {
            graph_text_turn_signal(plan_id, task_id, !text.trim().is_empty())
        }
        GraphTaskEvent::ToolCall { .. } => graph_text_turn_signal(plan_id, task_id, true),
        GraphTaskEvent::AttemptTerminal {
            attempt_id,
            outcome,
        } => {
            let outcome = attempt_outcome_label(*outcome);
            Some(
                Signal::builder(Kind::PlanPhase)
                    .body(Body::text(outcome))
                    .tag(PLAN_ID_TAG, plan_id)
                    .tag(TASK_TAG, task_id)
                    .tag("phase", "attempt_terminal")
                    .tag("outcome", outcome)
                    .tag(ATTEMPT_TAG, attempt_id.as_str())
                    .build(),
            )
        }
        GraphTaskEvent::Usage { .. }
        | GraphTaskEvent::ToolOutput { .. }
        | GraphTaskEvent::Progress { .. } => None,
    }
}

/// A Graph agent turn in the ghost-turn watcher's schema: `meaningful`
/// is false for an empty message, and for one that repeats the attempt's
/// previous message, which only the caller can tell.
#[must_use]
pub fn graph_text_turn_signal(plan_id: &str, task_id: &str, meaningful: bool) -> Option<Signal> {
    let body = Body::from_json(&serde_json::json!({
        "plan_id": plan_id,
        "task": task_id,
        "role": "Agent",
        "model": "",
        "cost_usd": 0.0,
        "duration_ms": 0,
        "changed_files_before": [],
        "changed_files_after": [],
        "net_new_changes": 0,
        "output_meaningful": meaningful,
        "wasted_cost": !meaningful,
    }))
    .ok()?;
    Some(
        Signal::builder(Kind::Custom(GHOST_TURN_KIND.into()))
            .body(body)
            .tag(PLAN_ID_TAG, plan_id)
            .tag(TASK_TAG, task_id)
            .build(),
    )
}

const fn attempt_outcome_label(outcome: TaskDispatchOutcomeKind) -> &'static str {
    match outcome {
        TaskDispatchOutcomeKind::Succeeded => "succeeded",
        TaskDispatchOutcomeKind::Failed => "failed",
        TaskDispatchOutcomeKind::Cancelled => "cancelled",
        TaskDispatchOutcomeKind::TimedOut => "timed_out",
    }
}

// ─── Settled gate runs -> Signal ────────────────────────────────────────

/// A settled gate run, as its `GateVerdict` signal reports it.
#[derive(Debug, Clone, Copy)]
pub struct GateRun<'a> {
    pub plan_id: &'a str,
    pub task_id: &'a str,
    /// The gate that settled the run.
    pub gate: &'a str,
    pub rung: u32,
    pub passed: bool,
    /// How the run failed, such as `Transient` or `Timeout`.
    pub failure_kind: Option<&'a str>,
    /// What failed it, such as `type_error` (a `roko_gate::FailureClass`).
    pub failure_class: Option<&'a str>,
    pub duration_ms: u64,
    /// The tests the run counted; `None` when it counted none.
    pub test_count: Option<TestCount>,
}

/// Map a settled gate run to the `GateVerdict` signal the gate-aware
/// watchers read: `test-failure-budget` compares `test_count.failed` across
/// a plan's runs, and skips a run whose `test_count` is null.
#[must_use]
pub fn gate_verdict_signal(run: &GateRun<'_>) -> Option<Signal> {
    let body = Body::from_json(&serde_json::json!({
        "plan_id": run.plan_id,
        "task": run.task_id,
        "gate": run.gate,
        "rung": run.rung,
        "passed": run.passed,
        "failure_kind": run.failure_kind,
        "failure_class": run.failure_class,
        "duration_ms": run.duration_ms,
        "test_count": run.test_count.map(|count| serde_json::json!({
            "passed": count.passed,
            "failed": count.failed,
        })),
    }))
    .ok()?;

    Some(
        Signal::builder(Kind::GateVerdict)
            .body(body)
            .tag(PLAN_ID_TAG, run.plan_id)
            .tag(TASK_TAG, run.task_id)
            .tag(SEVERITY_TAG, if run.passed { "info" } else { "error" })
            .build(),
    )
}

/// A compile failure at `plan_id/task_id`, named by `message`, in the form
/// `compile-fail-repeat` reads: it fires when the same message names several
/// compile failures in a row.
#[must_use]
pub fn compile_diagnostic_signal(plan_id: &str, task_id: &str, message: &str) -> Option<Signal> {
    let body = Body::from_json(&serde_json::json!({
        "plan_id": plan_id,
        "task": task_id,
        "message": message,
    }))
    .ok()?;

    Some(
        Signal::builder(Kind::CompileDiagnostic)
            .body(body)
            .tag(PLAN_ID_TAG, plan_id)
            .tag(TASK_TAG, task_id)
            .tag(SEVERITY_TAG, "error")
            .build(),
    )
}

// ─── Bounded conductor ring ─────────────────────────────────────────────

/// Default capacity for the conductor ring buffer.
const DEFAULT_RING_CAPACITY: usize = 512;

/// A bounded ring buffer of [`Signal`]s consumed by the conductor's
/// evaluation pipeline.
///
/// The ring uses drop-oldest (`pop_front`) semantics when the capacity is
/// reached. All operations are synchronous behind a [`Mutex`]; callers
/// must never hold the lock across `.await` points.
#[derive(Debug, Clone)]
pub struct ConductorRing {
    inner: Arc<Mutex<VecDeque<Signal>>>,
    capacity: usize,
}

impl ConductorRing {
    /// Create a ring with the default capacity (512).
    #[must_use]
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_RING_CAPACITY)
    }

    /// Create a ring with a custom capacity.
    ///
    /// # Panics
    ///
    /// Panics if `capacity` is zero.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        assert!(capacity > 0, "conductor ring capacity must be > 0");
        Self {
            inner: Arc::new(Mutex::new(VecDeque::with_capacity(capacity))),
            capacity,
        }
    }

    /// Push a signal into the ring, dropping the oldest entry if full.
    ///
    /// Returns `true` if the push succeeded (always, unless the lock is
    /// poisoned, in which case we silently drop the signal).
    pub fn push(&self, signal: Signal) -> bool {
        let Ok(mut ring) = self.inner.lock() else {
            // Poisoned lock — best-effort: silently drop.
            tracing::warn!("conductor ring lock poisoned; dropping signal");
            return false;
        };
        if ring.len() >= self.capacity {
            ring.pop_front();
        }
        ring.push_back(signal);
        true
    }

    /// Snapshot the current contents as a `Vec<Signal>` for conductor
    /// evaluation.
    ///
    /// Does **not** drain the ring — the same signals remain available
    /// for subsequent snapshots until overwritten by newer entries.
    #[must_use]
    pub fn snapshot(&self) -> Vec<Signal> {
        let Ok(ring) = self.inner.lock() else {
            tracing::warn!("conductor ring lock poisoned; returning empty snapshot");
            return Vec::new();
        };
        ring.iter().cloned().collect()
    }

    /// Keep only the signals `keep` accepts, e.g. to drop the evidence an
    /// intervention has acted on so the same signals do not trigger it again.
    pub fn retain(&self, keep: impl FnMut(&Signal) -> bool) {
        let Ok(mut ring) = self.inner.lock() else {
            tracing::warn!("conductor ring lock poisoned; nothing dropped");
            return;
        };
        ring.retain(keep);
    }

    /// Number of signals currently in the ring.
    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.lock().map(|r| r.len()).unwrap_or(0)
    }

    /// Whether the ring is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The configured capacity of this ring.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }
}

impl Default for ConductorRing {
    fn default() -> Self {
        Self::new()
    }
}

/// Compute a bounded [0.0, 1.0] conductor load from live runner pressure signals.
///
/// The load estimate combines three independent pressure axes:
/// - **agent pressure**: ratio of active agents to the typical max concurrency (6).
/// - **queue pressure**: ratio of ready-but-unstarted tasks to 6.
/// - **wait pressure**: ratio of maximum per-task queue wait hours to 8 h.
///
/// The returned value is the maximum of the three axes, clamped to `[0.0, 1.0]`.
/// When no conductor is configured, pass all-zeros to obtain a neutral `0.0` load.
pub fn compute_conductor_load(
    active_agents: u32,
    ready_queue_depth: u32,
    max_queue_wait_hours: f64,
) -> f64 {
    let agent_pressure = (f64::from(active_agents) / 6.0).clamp(0.0, 1.0);
    let queue_pressure = (f64::from(ready_queue_depth) / 6.0).clamp(0.0, 1.0);
    let wait_pressure = (max_queue_wait_hours / 8.0).clamp(0.0, 1.0);
    agent_pressure.max(queue_pressure).max(wait_pressure)
}

// ─── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use roko_core::Context;

    #[test]
    fn conductor_ring_basic_push_and_snapshot() {
        let ring = ConductorRing::with_capacity(4);
        assert!(ring.is_empty());
        assert_eq!(ring.len(), 0);

        let sig = Signal::builder(Kind::Metric)
            .body(Body::text("test"))
            .build();
        assert!(ring.push(sig));

        assert_eq!(ring.len(), 1);
        assert!(!ring.is_empty());

        let snap = ring.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].kind, Kind::Metric);
    }

    #[test]
    fn conductor_ring_enforces_bound_with_drop_oldest() {
        let ring = ConductorRing::with_capacity(3);

        // Push 5 signals into a ring of capacity 3.
        for i in 0..5 {
            let sig = Signal::builder(Kind::Metric)
                .body(Body::text(format!("item-{i}")))
                .tag("idx", format!("{i}"))
                .build();
            ring.push(sig);
        }

        // Ring should contain only the last 3.
        assert_eq!(ring.len(), 3);
        let snap = ring.snapshot();
        assert_eq!(snap.len(), 3);
        assert_eq!(snap[0].tag("idx"), Some("2"), "oldest surviving = idx 2");
        assert_eq!(snap[1].tag("idx"), Some("3"));
        assert_eq!(snap[2].tag("idx"), Some("4"), "newest = idx 4");
    }

    #[test]
    fn conductor_ring_snapshot_does_not_drain() {
        let ring = ConductorRing::with_capacity(8);
        let sig = Signal::builder(Kind::PlanPhase)
            .body(Body::text("started"))
            .build();
        ring.push(sig);

        // Snapshot twice — both should return the same content.
        let snap1 = ring.snapshot();
        let snap2 = ring.snapshot();
        assert_eq!(snap1.len(), 1);
        assert_eq!(snap2.len(), 1);
        assert_eq!(ring.len(), 1);
    }

    #[test]
    fn conductor_ring_default_capacity() {
        let ring = ConductorRing::new();
        assert_eq!(ring.capacity(), DEFAULT_RING_CAPACITY);
    }

    #[test]
    #[should_panic(expected = "capacity must be > 0")]
    fn conductor_ring_zero_capacity_panics() {
        let _ring = ConductorRing::with_capacity(0);
    }

    // ── GraphTaskEvent mapping tests ────────────────────────────────────

    fn graph_signal(event: GraphTaskEvent) -> Option<Signal> {
        graph_task_event_to_signal("plan-1", "task-1", &event)
    }

    fn graph_text(text: &str) -> Signal {
        graph_signal(GraphTaskEvent::Text { text: text.into() }).expect("text maps to a turn")
    }

    #[test]
    fn graph_attempt_started_maps_to_a_dispatch_phase_naming_the_plan() {
        let signal = graph_signal(GraphTaskEvent::AttemptStarted {
            attempt_id: "run-1/plan-1/task-1/1".into(),
        })
        .expect("should map");
        assert_eq!(signal.kind, Kind::PlanPhase);
        assert_eq!(signal.tag(PLAN_ID_TAG), Some("plan-1"));
        assert_eq!(signal.tag(TASK_TAG), Some("task-1"));
        assert_eq!(signal.tag(ATTEMPT_TAG), Some("run-1/plan-1/task-1/1"));
    }

    #[test]
    fn graph_text_maps_to_a_turn_that_is_meaningful_unless_empty() {
        let meaningful = |signal: Signal| {
            assert!(matches!(signal.kind, Kind::Custom(ref k) if k == GHOST_TURN_KIND));
            signal
                .body
                .as_json::<serde_json::Value>()
                .expect("json body")["output_meaningful"]
                .as_bool()
                .expect("output_meaningful")
        };
        assert!(meaningful(graph_text("editing src/lib.rs")));
        assert!(!meaningful(graph_text(" \n")));
        let tool_call = graph_signal(GraphTaskEvent::ToolCall {
            id: "toolu_1".into(),
            name: "Read".into(),
        })
        .expect("a tool call maps to a turn");
        assert!(meaningful(tool_call));
    }

    /// No conductor watcher reads spend (find-a2f66a): the plan budget is
    /// held before each model call, so usage maps to no signal.
    #[test]
    fn graph_usage_maps_to_no_signal() {
        let usage = |cost_usd| GraphTaskEvent::Usage {
            input_tokens: 10,
            output_tokens: 20,
            cost_usd,
        };
        assert!(graph_signal(usage(Some(0.42))).is_none());
        assert!(graph_signal(usage(None)).is_none());
    }

    #[test]
    fn graph_attempt_terminal_names_the_outcome() {
        let signal = graph_signal(GraphTaskEvent::AttemptTerminal {
            attempt_id: "run-1/plan-1/task-1/1".into(),
            outcome: TaskDispatchOutcomeKind::TimedOut,
        })
        .expect("should map");
        assert_eq!(signal.kind, Kind::PlanPhase);
        assert_eq!(signal.tag("outcome"), Some("timed_out"));
        assert_eq!(signal.tag(ATTEMPT_TAG), Some("run-1/plan-1/task-1/1"));
    }

    #[test]
    fn graph_tool_output_and_progress_map_to_nothing() {
        assert!(
            graph_signal(GraphTaskEvent::ToolOutput {
                id: "toolu_1".into(),
                output: "ok".into(),
            })
            .is_none()
        );
        assert!(
            graph_signal(GraphTaskEvent::Progress {
                message: "50%".into(),
                completed: Some(1),
                total: Some(2),
            })
            .is_none()
        );
    }

    #[test]
    fn graph_ghost_turns_drive_a_restart_until_the_agent_acts() {
        use roko_conductor::Conductor;
        use roko_core::ConductorDecision;

        let started = graph_signal(GraphTaskEvent::AttemptStarted {
            attempt_id: "run-1/plan-1/task-1/1".into(),
        })
        .expect("should map");
        let ghost_run = vec![
            started.clone(),
            graph_text(""),
            graph_text(""),
            graph_text(""),
        ];
        let eval = Conductor::default().evaluate_full(&ghost_run, &Context::now());
        assert!(
            matches!(eval.decision, ConductorDecision::Restart { ref watcher, .. } if watcher == "ghost-turn"),
            "{:?}",
            eval.decision
        );

        let tool_call = graph_signal(GraphTaskEvent::ToolCall {
            id: "toolu_1".into(),
            name: "Edit".into(),
        })
        .expect("should map");
        let broken_run = vec![
            started,
            graph_text(""),
            graph_text(""),
            tool_call,
            graph_text(""),
            graph_text(""),
        ];
        let eval = Conductor::default().evaluate_full(&broken_run, &Context::now());
        assert!(eval.decision.is_continue(), "{:?}", eval.decision);
    }

    /// find-a2f66a: each of the conductor's watchers fires on the signals a
    /// Graph run makes for it: an attempt's live output (`ghost-turn`) or a
    /// task's settled verify runs, through this module's mappers. A watcher
    /// with no Graph producer has no entry and fails the test, so one that
    /// cannot fire on a Graph run is wired or gone.
    #[test]
    fn every_conductor_watcher_can_fire_on_a_graph_run() {
        use roko_conductor::Conductor;
        use roko_core::React as _;

        let verify_run = |passed: bool, failed_tests: Option<u32>| {
            gate_verdict_signal(&GateRun {
                plan_id: "plan-1",
                task_id: "task-1",
                gate: "verify[0:test]",
                rung: 0,
                passed,
                failure_kind: None,
                failure_class: None,
                duration_ms: 10,
                test_count: failed_tests.map(|failed| TestCount::new(4, failed, 0)),
            })
            .expect("a verify run maps")
        };
        let graph_stream = |watcher: &str| -> Option<Vec<Signal>> {
            let started = graph_signal(GraphTaskEvent::AttemptStarted {
                attempt_id: "run-1/plan-1/task-1/1".into(),
            })
            .expect("a start maps");
            Some(match watcher {
                "ghost-turn" => vec![started, graph_text(""), graph_text(""), graph_text("")],
                "iteration-loop" => vec![
                    started,
                    verify_run(false, None),
                    verify_run(false, None),
                    verify_run(false, None),
                ],
                "test-failure-budget" => vec![
                    started,
                    verify_run(false, Some(1)),
                    verify_run(false, Some(3)),
                ],
                "compile-fail-repeat" => std::iter::once(started)
                    .chain((0..3).map(|_| {
                        compile_diagnostic_signal(
                            "plan-1",
                            "task-1",
                            "error[E0308]: mismatched types",
                        )
                        .expect("a diagnostic maps")
                    }))
                    .collect(),
                _ => return None,
            })
        };

        let conductor = Conductor::default();
        for watcher in conductor.watcher_names() {
            let stream = graph_stream(watcher)
                .unwrap_or_else(|| panic!("no Graph run signal feeds the {watcher} watcher"));
            let fired: Vec<String> = conductor
                .decide(&stream, &Context::now())
                .iter()
                .filter_map(|signal| signal.tag("watcher").map(str::to_owned))
                .collect();
            assert!(
                fired.iter().any(|name| name == watcher),
                "{watcher} did not fire on its Graph signals: {fired:?}"
            );
        }
    }

    #[test]
    fn conductor_ring_retain_drops_what_the_predicate_rejects() {
        let ring = ConductorRing::with_capacity(8);
        for attempt in ["a-1", "a-2", "a-1"] {
            ring.push(
                Signal::builder(Kind::PlanPhase)
                    .body(Body::text("dispatch"))
                    .tag(ATTEMPT_TAG, attempt)
                    .build(),
            );
        }
        ring.retain(|signal| signal.tag(ATTEMPT_TAG) != Some("a-1"));
        let kept = ring.snapshot();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].tag(ATTEMPT_TAG), Some("a-2"));
    }
}
