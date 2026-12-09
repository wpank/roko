//! Orchestration types the Graph plan runner and roko's tools share.
//!
//! Plan discovery, worktree management and replan strategies. Plans reach
//! their branches through `graph_execution::delivery`, not a merge queue.

pub mod event_log;
pub mod plan_discovery;
pub mod replan;
pub mod scratch;
pub mod worktree;

pub use event_log::{EventEntry, EventKind, EventLog, EventLogSnapshot, IntegrityError};
pub use plan_discovery::{
    DiscoveryError, PlanFrontmatter, PlanInfo, ValidationError, discover_plans, parse_frontmatter,
    rank_plans, validate_frontmatter,
};
pub use replan::{
    FailureDisposition, PlanRevisionEvidence, PlanRevisionRequest, ReplanResult, ReplanStrategy,
};
pub use worktree::{
    WorktreeConfig, WorktreeError, WorktreeHandle, WorktreeHealth, WorktreeIsolationStatus,
    WorktreeManager, WorktreeOperationError, WorktreeSnapshot, format_branch_name,
    format_task_branch_name,
};
