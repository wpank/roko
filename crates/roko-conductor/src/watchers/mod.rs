//! Conductor watchers — each implements [`React`] and scans the signal
//! stream for a specific anomaly pattern.
//!
//! Watchers are **pure functions**: they examine `&[Signal]` and emit
//! intervention signals. They have no side effects and hold no mutable
//! state beyond their configuration thresholds.
//!
//! On a Graph run (roko-cli's `graph_task_dispatch/supervision.rs`),
//! `ghost-turn` reads an attempt's live output, and `iteration-loop`,
//! `test-failure-budget` and `compile-fail-repeat` read a task's settled
//! verify runs. `cost-overrun` (`plan_cost` and `plan_budget` metrics) and
//! `worktree-count` (the `worktree_count` metric) read signals that no Graph
//! run brings to an evaluation (find-a2f66a). Seven watchers whose signal no
//! Graph run produces (review-loop, disk-pressure, retrieval-precision,
//! spec-drift, time-overrun, context-window-pressure, stuck-pattern) were
//! removed (find-06bbc6); their `[conductor.watchers.*]` keys still parse and
//! do nothing.
//!
//! [`React`]: roko_core::React

pub mod compile_fail_repeat;
pub mod cost_overrun;
pub mod ghost_turn;
pub mod iteration_loop;
pub mod test_failure_budget;
pub mod worktree_count;

pub use compile_fail_repeat::CompileFailRepeatWatcher;
pub use cost_overrun::CostOverrunWatcher;
pub use ghost_turn::GhostTurnWatcher;
pub use iteration_loop::IterationLoopWatcher;
pub use test_failure_budget::TestFailureBudgetWatcher;
pub use worktree_count::WorktreeCountWatcher;
