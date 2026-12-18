//! Graph execution host adapters.
//!
//! This module bridges graph-layer resource ports (defined in `roko-graph`) to
//! CLI-layer implementations: `WorktreeManager` for workspaces, git plumbing
//! in `GitDeliveryBackend` for delivery merges, and `git push` for
//! publication.
//!
//! # Submodules
//!
//! | Module | Responsibility |
//! |---|---|
//! | [`acp_progress`] | Task progress on stdout for an editor that runs roko over ACP (`ROKO_ACP_PROGRESS=1`) |
//! | [`agent_slots`] | Run-wide cap on concurrently executing tasks (`max_agents`) |
//! | [`batch`] | The run's batch branch, and delivery of finished plans into it |
//! | [`control_adapter`] | CLI/TUI command transport to graph-layer control service |
//! | [`delivery`] | Post-execution merge, regression, and publication pipeline |
//! | [`disk_admission`] | Free-disk check at run start, and disk headroom per attempt |
//! | [`event_log`] | `--log-file` JSONL recorder and StateHub event taps |
//! | [`failure_issues`] | GitHub issues for the tasks a plan run leaves failed |
//! | [`fast_lane`] | FAST mode (`./dev.sh fast`), read from the environment once: deadline and attempt bounds |
//! | [`loop_audit`] | The loop auditor's tick at each run's close: ledger rows, StateHub events |
//! | [`plan_handback`] | Hands a failed whole-plan check back to the tasks whose files it names |
//! | [`plan_runner`] | Runs a selected plan set through the Graph engine: its entry points, its body's phases (setup, services, plan-set driver) and each plan's run |
//! | [`plan_set`] | Plan-set order, footprints, and which plans may run at once |
//! | [`plan_verify`] | The whole-plan gate: `[meta] verify` on a plan's integrated result, and the step runner its two places share |
//! | [`run_close`] | A run's close: its batch branch, saved learning, metrics row, rung report, `--json` and summary |
//! | [`run_params`] | What a host asks of a run ([`GraphPlanRunParams`]), with one set of defaults |
//! | [`run_manifest`] | Each checkpoint run's `manifest.json`: harness, config hash, invocations |
//! | [`run_view`] | What `roko run` and `roko plan run` show while a run goes, and its summary |
//! | [`workspaces`] | Worktree-backed execution workspace provider |

pub mod acp_progress;
pub mod agent_slots;
pub mod batch;
pub mod control_adapter;
pub mod delivery;
pub mod disk_admission;
pub mod event_log;
pub mod failure_issues;
pub mod fast_lane;
pub mod learning_commit;
pub mod loop_audit;
pub mod plan_check_events;
pub mod plan_handback;
pub mod plan_runner;
pub mod plan_set;
pub mod plan_verify;
pub mod run_close;
pub mod run_manifest;
pub mod run_params;
pub mod run_view;
pub mod time_limit;
pub mod workspaces;

// Re-export primary public types for convenient access.
pub use control_adapter::{GraphCommandEffect, GraphExecutionControlAdapter};
pub use delivery::{
    CliCompletionDeliveryService, DELIVERY_CHECKPOINT_KEY, DeliveryBackend, DeliveryEvents,
    DeliveryMergeOutcome, DeliveryMoveOutcome, DeliveryPublicationOutcome,
    DeliveryRegressionOutcome, GitDeliveryBackend,
};
pub use event_log::{EventTap, RunEventLog, Tapped};
pub use plan_runner::{compute_plan_run_order, outbound_floor, run_graph_plan};
pub use plan_set::{PlanSetOrder, plan_set_order};
pub use run_params::{
    BudgetMode, CheckpointMode, GraphPlanRunParams, RunOutput, RunSwitches, WorktreeMode,
};
pub use workspaces::WorktreeExecutionWorkspaceProvider;
