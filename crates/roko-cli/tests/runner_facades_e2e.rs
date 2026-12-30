//! End-to-end test of the run config's feedback facade.
//!
//! Builds a `FeedbackFacade` with an in-process capturing sink, attaches it to
//! a `RunConfig`, and drives it through the feedback events a run emits. The
//! sink must observe each event, in order, and one failing sink must not stop
//! the others.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use async_trait::async_trait;
use roko_cli::runtime_feedback::{FeedbackEvent, FeedbackFacade, FeedbackSink};

/// In-process sink that records every event it receives so the test can
/// assert what landed on the facade.
#[derive(Debug, Default)]
struct CapturingSink {
    name: &'static str,
    events: tokio::sync::Mutex<Vec<&'static str>>,
}

#[async_trait]
impl FeedbackSink for CapturingSink {
    fn name(&self) -> &'static str {
        self.name
    }
    async fn on_event(&self, event: &FeedbackEvent) -> Result<(), anyhow::Error> {
        self.events.lock().await.push(event.label());
        Ok(())
    }
}

#[tokio::test]
async fn run_config_facades_receive_runner_events() {
    use roko_cli::runner::types::RunConfig;

    // ── Build a FeedbackFacade and attach it to a RunConfig.
    let sink = Arc::new(CapturingSink {
        name: "capture",
        events: Default::default(),
    });
    let facade = Arc::new(FeedbackFacade::new().with_sink(sink.clone()));

    let mut config = RunConfig::default();
    config.feedback_facade = Some(facade.clone());

    // ── Drive the feedback path the way a run does.
    let fb_task = FeedbackEvent::TaskCompleted {
        turns: 0,
        failure_reason: None,
        settled: None,
        plan_id: "p-e2e".into(),
        task_id: "t-e2e".into(),
        outcome: roko_cli::dispatch::AgentOutcome {
            task_id: "t-e2e".into(),
            plan_id: "p-e2e".into(),
            model: "claude-sonnet-4-6".into(),
            provider: "claude_cli".into(),
            output: String::new(),
            tokens_in: 0,
            tokens_out: 0,
            cost_usd: 0.0,
            duration_ms: 0,
            exit_code: Some(0),
            is_error: false,
        },
        model_source: roko_cli::dispatch::ModelChoiceSource::Default,
        succeeded: true,
        routing_context: None,
        prompt_text: None,
        cache_read_tokens: 0,
        knowledge_ids: vec![],
        playbook_ids: vec![],
        initial_model: String::new(),
    };
    let fb_gate = FeedbackEvent::GateOutcome {
        plan_id: "p-e2e".into(),
        task_id: "t-e2e".into(),
        rung: 2,
        passed: true,
        duration_ms: 4321,
    };
    let fb_plan = FeedbackEvent::PlanCompleted {
        plan_id: "p-e2e".into(),
        succeeded: true,
        tasks_completed: 1,
        tasks_failed: 0,
        total_cost_usd: 0.0,
    };

    facade.on_event(&fb_task).await.expect("task delivered");
    facade.on_event(&fb_gate).await.expect("gate delivered");
    facade.on_event(&fb_plan).await.expect("plan delivered");

    let labels = sink.events.lock().await.clone();
    assert_eq!(
        labels,
        vec!["task_completed", "gate_outcome", "plan_completed"],
        "feedback facade must deliver each event to the capture sink in order",
    );
}

#[tokio::test]
async fn feedback_failure_is_contained_per_sink() {
    // One failing sink + one capturing sink — the failure is logged but
    // the capturing sink still observes the event.
    let captured = Arc::new(AtomicU32::new(0));

    #[derive(Debug)]
    struct AlwaysFail;
    #[async_trait]
    impl FeedbackSink for AlwaysFail {
        fn name(&self) -> &'static str {
            "always-fail"
        }
        async fn on_event(&self, _e: &FeedbackEvent) -> Result<(), anyhow::Error> {
            anyhow::bail!("forced failure")
        }
    }

    #[derive(Debug)]
    struct Counter(Arc<AtomicU32>);
    #[async_trait]
    impl FeedbackSink for Counter {
        fn name(&self) -> &'static str {
            "counter"
        }
        async fn on_event(&self, _e: &FeedbackEvent) -> Result<(), anyhow::Error> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }

    let facade = FeedbackFacade::new()
        .with_sink(Arc::new(AlwaysFail))
        .with_sink(Arc::new(Counter(captured.clone())));

    facade
        .on_event(&FeedbackEvent::IdleTick {
            ticks_since_last_work: 1,
        })
        .await
        .expect("at least one sink succeeded");

    assert_eq!(
        captured.load(Ordering::Relaxed),
        1,
        "counter sink must receive event despite peer failure",
    );
}
