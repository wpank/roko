//! Integration tests for the runner's projection facade, its event
//! categories and stderr classifier, and the bundled agent contracts.

use std::sync::Arc;
use std::time::Duration;

use roko_agent::safety::contract::{AgentContract, ContractLoadMode};
use roko_cli::runner::projection::{Projection, RawRuntimeEvent};
use roko_cli::runner::types::{AgentEvent, EventCategory, RunnerEvent, StderrSeverity};
use roko_core::tool::ToolCall;

#[tokio::test]
async fn projection_classifier_and_contract_pipeline() {
    // ────────────────────────────────────────────────────────────────────
    // 1. Projection facade — runner event → ProjectionEvent on broadcast.
    // ────────────────────────────────────────────────────────────────────
    let projection = Projection::new("test-run");
    let mut subscriber = projection.subscribe();
    let raw = RawRuntimeEvent::Runner(RunnerEvent::PlanStarted {
        timestamp: "2026-04-26T00:00:00Z".into(),
        timestamp_ms: 1_700_000_000_000,
        run_id: "test-run".into(),
        plan_id: "p1".into(),
    });
    projection.publish(raw).expect("publish");
    let event = tokio::time::timeout(Duration::from_secs(2), subscriber.recv())
        .await
        .expect("subscriber receives event")
        .expect("channel open");
    assert_eq!(event.run_id, "test-run");
    assert_eq!(event.category, EventCategory::Plan);
    assert_eq!(event.event_type, "plan.started");
    assert_eq!(event.plan_id.as_deref(), Some("p1"));

    // Bounded dashboard — pump 250 events, only last 200 retained.
    for i in 0..250 {
        let _ = projection.publish(RawRuntimeEvent::Runner(RunnerEvent::PlanStarted {
            timestamp: "2026-04-26T00:00:00Z".into(),
            timestamp_ms: 1_700_000_000_000 + i as u64,
            run_id: "test-run".into(),
            plan_id: format!("p{i}"),
        }));
    }
    let snapshot = projection.dashboard_snapshot();
    assert!(
        snapshot.events.len() <= 200,
        "dashboard must be bounded to 200 (got {})",
        snapshot.events.len()
    );

    // Stderr severity classifier.
    assert_eq!(
        StderrSeverity::from_message("WARN deprecated flag"),
        StderrSeverity::Warning
    );
    assert_eq!(
        StderrSeverity::from_message("error: panic in foo"),
        StderrSeverity::Error
    );
    assert_eq!(
        StderrSeverity::from_message("INFO loading config"),
        StderrSeverity::Infra
    );

    // ────────────────────────────────────────────────────────────────────
    // 2. Safety contract — bundled architect contract enforces capability
    //    intersection; restricted fallback denies every tool.
    // ────────────────────────────────────────────────────────────────────
    let architect = AgentContract::load_for_role_with_mode("architect", ContractLoadMode::Strict)
        .expect("architect.yaml bundled");
    assert_eq!(architect.role, "architect");
    assert!(!architect.permits_tool("write_file"));
    assert!(!architect.permits_tool("edit_file"));

    let restricted =
        AgentContract::load_for_role_with_mode("nonexistent", ContractLoadMode::RestrictedFallback)
            .expect("fallback always succeeds");
    assert_eq!(restricted.role, "nonexistent");
    for tool in ["read_file", "write_file", "bash"] {
        assert!(
            !restricted.permits_tool(tool),
            "restricted must reject `{tool}`",
        );
    }

    // Capability intersection enforcement at check_pre_execution.
    let role = AgentContract {
        role: "auditor".into(),
        invariants: Vec::new(),
        governance: Vec::new(),
        recovery: Vec::new(),
        allowed_tools: Some(vec!["read_file".into()]),
        allowed_tools_from_task: false,
        max_taint_level: roko_core::extension::CamelTaintLevel::External,
    };
    assert!(role.permits_tool("read_file"));
    assert!(!role.permits_tool("write_file"));
}

#[test]
fn projection_event_categories_round_trip_serialization() {
    let categories = [
        EventCategory::Run,
        EventCategory::Plan,
        EventCategory::Task,
        EventCategory::AgentLifecycle,
        EventCategory::AgentMessage,
        EventCategory::AgentTool,
        EventCategory::Token,
        EventCategory::Cost,
        EventCategory::Gate,
        EventCategory::Retry,
        EventCategory::Dream,
        EventCategory::Other,
    ];
    for cat in categories {
        let s = serde_json::to_string(&cat).expect("serialize");
        let back: EventCategory = serde_json::from_str(&s).expect("deserialize");
        assert_eq!(back, cat, "round-trip for {cat:?}");
        assert!(!cat.as_str().is_empty());
    }
}

#[test]
fn agent_event_to_event_category_is_provider_neutral() {
    use AgentEvent::*;
    assert_eq!(
        EventCategory::from_agent_event(&Started {
            agent_id: "x".into(),
            provider: "claude_cli".into(),
            model: "claude-sonnet-4-6".into(),
            pid: Some(1234),
        }),
        EventCategory::AgentLifecycle
    );
    assert_eq!(
        EventCategory::from_agent_event(&ToolCall {
            id: "t1".into(),
            name: "read_file".into(),
        }),
        EventCategory::AgentTool
    );
    assert_eq!(
        EventCategory::from_agent_event(&MessageDelta { text: "hi".into() }),
        EventCategory::AgentMessage
    );
    assert_eq!(
        EventCategory::from_agent_event(&TokenUsage {
            input_tokens: 1,
            output_tokens: 1,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
        }),
        EventCategory::Token
    );
    assert_eq!(
        EventCategory::from_agent_event(&TurnCompleted {
            session_id: None,
            total_cost_usd: Some(0.001),
            num_turns: Some(1),
            is_error: false,
        }),
        EventCategory::Cost
    );
}

#[test]
fn allowed_tools_intersects_with_forbidden_tools_correctly() {
    use roko_agent::safety::contract::GovernanceRule;
    // Even with a permissive allowlist, ForbiddenTools wins.
    let contract = AgentContract {
        role: "test".into(),
        invariants: Vec::new(),
        governance: vec![GovernanceRule::ForbiddenTools(vec!["bash".into()])],
        recovery: Vec::new(),
        allowed_tools: Some(vec!["bash".into(), "read_file".into()]),
        allowed_tools_from_task: false,
        max_taint_level: roko_core::extension::CamelTaintLevel::External,
    };
    assert!(
        !contract.permits_tool("bash"),
        "ForbiddenTools must override allowlist"
    );
    assert!(contract.permits_tool("read_file"));
}

/// A contract's `allowed_tools` is the tool policy's to enforce
/// (`EffectiveToolPolicy`, which `SafetyLayer::check_pre_execution` asks
/// first); `AgentContract::check_pre_execution` checks invariants and
/// governance only (gap-5a09e2).
#[test]
fn a_contract_allowlist_refuses_a_tool_it_does_not_name() {
    use roko_core::tool::handler::NoopAuditSink;
    use roko_core::tool::metrics::NoopMetricsSink;
    use roko_core::tool::trace::NoopTraceSink;
    use roko_core::tool::{ToolContext, ToolPermission};

    let contract = AgentContract {
        role: "auditor".into(),
        invariants: Vec::new(),
        governance: Vec::new(),
        recovery: Vec::new(),
        allowed_tools: Some(vec!["read_file".into()]),
        allowed_tools_from_task: false,
        max_taint_level: roko_core::extension::CamelTaintLevel::External,
    };
    let ctx = ToolContext::new(
        "/tmp/integration-tests",
        Duration::from_secs(5),
        ToolPermission {
            read: true,
            write: true,
            exec: true,
            git: true,
            network: true,
        },
        Arc::new(NoopAuditSink),
        Arc::new(NoopTraceSink),
        Arc::new(NoopMetricsSink),
        Arc::new(roko_core::tool::NeverCancel),
    );

    let layer = roko_agent::safety::SafetyLayer::with_defaults()
        .with_role("auditor")
        .with_contract(contract);

    let call = ToolCall::new("c1", "write_file", serde_json::json!({}));
    let err = layer
        .check_pre_execution(&call, &ctx)
        .expect_err("write_file is not on the contract's allowlist");
    assert!(err.to_string().contains("write_file"), "{err}");

    let call = ToolCall::new(
        "c2",
        "read_file",
        serde_json::json!({"path": "/tmp/integration-tests/notes.txt"}),
    );
    layer.check_pre_execution(&call, &ctx).unwrap();
}
