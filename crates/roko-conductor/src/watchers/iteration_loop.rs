//! Iteration-loop watcher: a task whose verify runs keep failing.
//!
//! It reads the `GateVerdict` signals of a task's settled verify runs, as
//! roko-cli's `gate_verdict_signal` writes them (`plan_id`, `task` and
//! `passed` in the body), and fires once the latest task's last runs failed
//! [`MAX_IMPLEMENTER_ATTEMPTS`] times in a row, or the configured count; a
//! pass starts the count again.
//!
//! It fires at `warning`, not `critical`: the task's retry budget and the
//! model ladder already bound its retries, so the watcher only says that the
//! task is looping. The conductor lists it before the watchers that name a
//! failure's cause (`test-failure-budget`, `compile-fail-repeat`), and the
//! worst-severity policy gives a tie to the later watcher, so their advice
//! wins when they fire on the same runs (find-06bbc6).

use roko_core::{Body, Context, Kind, React, Signal};

/// Failed verify runs in a row before the watcher fires.
pub const MAX_IMPLEMENTER_ATTEMPTS: usize = 3;
/// Docs-compatible alias for [`MAX_IMPLEMENTER_ATTEMPTS`].
pub const MAX_ITERATION_LOOP: usize = MAX_IMPLEMENTER_ATTEMPTS;

/// Tag key marking signals from this watcher.
pub const WATCHER_NAME: &str = "iteration-loop";
/// JSON field naming a verdict's plan.
const PLAN_ID_FIELD: &str = "plan_id";
/// JSON field naming a verdict's task.
const TASK_FIELD: &str = "task";
/// JSON field saying whether the verify run passed.
const PASSED_FIELD: &str = "passed";

/// Detects a task whose verify runs fail again and again.
#[derive(Debug, Clone)]
pub struct IterationLoopWatcher {
    /// Failed runs in a row before firing.
    max_attempts: usize,
}

impl Default for IterationLoopWatcher {
    fn default() -> Self {
        Self {
            max_attempts: MAX_IMPLEMENTER_ATTEMPTS,
        }
    }
}

impl IterationLoopWatcher {
    /// Create with a custom threshold.
    #[must_use]
    pub const fn new(max_attempts: usize) -> Self {
        Self { max_attempts }
    }
}

/// A verify run's task (`plan_id`, `task`) and whether it passed, when
/// `signal` is a gate verdict that says so.
fn verify_run(signal: &Signal) -> Option<((String, String), bool)> {
    if signal.kind != Kind::GateVerdict {
        return None;
    }
    let body = signal.body.as_json::<serde_json::Value>().ok()?;
    let field = |name: &str| body.get(name).and_then(serde_json::Value::as_str);
    let task = (
        field(PLAN_ID_FIELD)?.to_owned(),
        field(TASK_FIELD).unwrap_or_default().to_owned(),
    );
    let passed = body.get(PASSED_FIELD)?.as_bool()?;
    Some((task, passed))
}

impl roko_core::Cell for IterationLoopWatcher {
    fn cell_id(&self) -> &str {
        WATCHER_NAME
    }
    fn cell_name(&self) -> &str {
        "IterationLoopWatcher"
    }
    fn protocols(&self) -> Vec<roko_core::ProtocolId> {
        vec![roko_core::ProtocolId::React]
    }
}

impl React for IterationLoopWatcher {
    fn decide(&self, stream: &[Signal], _ctx: &Context) -> Vec<Signal> {
        let runs: Vec<((String, String), bool)> = stream.iter().filter_map(verify_run).collect();
        let Some((latest, _)) = runs.last() else {
            return Vec::new();
        };
        let failed_in_a_row = runs
            .iter()
            .rev()
            .filter(|(task, _)| task == latest)
            .take_while(|(_, passed)| !passed)
            .count();
        if failed_in_a_row < self.max_attempts {
            return Vec::new();
        }
        let (plan_id, task) = latest;
        vec![
            Signal::builder(Kind::Custom("conductor.intervention".into()))
                .body(Body::text(format!(
                    "task {plan_id}/{task} failed its checks {failed_in_a_row} times in a row"
                )))
                .tag("watcher", WATCHER_NAME)
                .tag("severity", "warning")
                .tag("plan_id", plan_id.as_str())
                .tag("task", task.as_str())
                .tag("attempts", failed_in_a_row.to_string())
                .build(),
        ]
    }

    fn name(&self) -> &str {
        WATCHER_NAME
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A settled verify run of `task` in plan `plan-1`, as roko-cli's
    /// `gate_verdict_signal` reports it.
    fn verdict(task: &str, passed: bool) -> Signal {
        Signal::builder(Kind::GateVerdict)
            .body(Body::Json(serde_json::json!({
                "plan_id": "plan-1",
                "task": task,
                "gate": "verify[0:test]",
                "rung": 2,
                "passed": passed,
                "failure_kind": null,
                "failure_class": null,
                "duration_ms": 10,
                "test_count": null,
            })))
            .tag("plan_id", "plan-1")
            .tag("task", task)
            .build()
    }

    #[test]
    fn empty_stream_no_fire() {
        let w = IterationLoopWatcher::default();
        assert!(w.decide(&[], &Context::at(0)).is_empty());
    }

    #[test]
    fn below_threshold_no_fire() {
        let w = IterationLoopWatcher::default();
        let stream = vec![verdict("T1", false), verdict("T1", false)];
        assert!(w.decide(&stream, &Context::at(0)).is_empty());
    }

    #[test]
    fn at_threshold_fires_a_warning() {
        let w = IterationLoopWatcher::default();
        let stream = vec![
            verdict("T1", false),
            verdict("T1", false),
            verdict("T1", false),
        ];
        let out = w.decide(&stream, &Context::at(0));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].tag("watcher"), Some(WATCHER_NAME));
        assert_eq!(out[0].tag("severity"), Some("warning"));
        assert_eq!(out[0].tag("task"), Some("T1"));
        assert_eq!(
            out[0].body.as_text().expect("a text body"),
            "task plan-1/T1 failed its checks 3 times in a row"
        );
    }

    #[test]
    fn a_pass_starts_the_count_again() {
        let w = IterationLoopWatcher::new(2);
        let stream = vec![
            verdict("T1", false),
            verdict("T1", false),
            verdict("T1", true),
            verdict("T1", false),
        ];
        assert!(w.decide(&stream, &Context::at(0)).is_empty());
    }

    #[test]
    fn counts_only_the_latest_task() {
        let w = IterationLoopWatcher::new(2);
        let stream = vec![
            verdict("T1", false),
            verdict("T2", false),
            verdict("T1", false),
        ];
        let out = w.decide(&stream, &Context::at(0));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].tag("task"), Some("T1"));
        let stream = vec![
            verdict("T1", false),
            verdict("T1", false),
            verdict("T2", false),
        ];
        assert!(w.decide(&stream, &Context::at(0)).is_empty());
    }

    #[test]
    fn other_signals_are_ignored() {
        let w = IterationLoopWatcher::new(1);
        let phase = Signal::builder(Kind::PlanPhase)
            .body(Body::Json(serde_json::json!({
                "plan_id": "plan-1",
                "event": "GateFailed",
            })))
            .tag("plan_id", "plan-1")
            .build();
        assert!(w.decide(&[phase], &Context::at(0)).is_empty());
    }

    #[test]
    fn custom_threshold() {
        let w = IterationLoopWatcher::new(5);
        let stream: Vec<Signal> = (0..4).map(|_| verdict("T1", false)).collect();
        assert!(w.decide(&stream, &Context::at(0)).is_empty());
        let mut stream5 = stream;
        stream5.push(verdict("T1", false));
        assert_eq!(w.decide(&stream5, &Context::at(0)).len(), 1);
    }
}
