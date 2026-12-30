//! Integration tests for the bundled agent contracts and the contract checks
//! a safety layer runs.

use std::sync::Arc;
use std::time::Duration;

use roko_agent::safety::contract::{AgentContract, ContractLoadMode};
use roko_core::tool::ToolCall;

#[test]
fn bundled_contracts_enforce_capability_intersection() {
    // The bundled architect contract enforces capability intersection; the
    // restricted fallback denies every tool.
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
