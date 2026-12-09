//! Orchestration types the Graph plan runner and roko's tools share.
//!
//! Plan discovery, worktree management and the scratch-directory workspace.
//! Plans reach their branches through
//! `graph_execution::delivery`, not a merge queue.

pub mod plan_discovery;
pub mod scratch;
pub mod worktree;

pub use plan_discovery::{
    DiscoveryError, PlanFrontmatter, PlanInfo, ValidationError, discover_plans, parse_frontmatter,
    rank_plans, validate_frontmatter,
};
pub use worktree::{
    WorktreeConfig, WorktreeError, WorktreeHandle, WorktreeHealth, WorktreeIsolationStatus,
    WorktreeManager, format_branch_name,
};
