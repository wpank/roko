//! Conductor watchers — each implements [`React`] and scans the signal
//! stream for a specific anomaly pattern.
//!
//! Watchers are **pure functions**: they examine `&[Signal]` and emit
//! intervention signals. They have no side effects and hold no mutable
//! state beyond their configuration thresholds.
//!
//! Each watcher reads a signal a Graph run brings to an evaluation (roko-cli's
//! `graph_task_dispatch/supervision.rs`): `ghost-turn` reads an attempt's
//! live output, and `iteration-loop`, `test-failure-budget` and
//! `compile-fail-repeat` read a task's settled verify runs. A watcher whose
//! signal no Graph run produces cannot fire, so the conductor has none
//! (find-06bbc6, find-a2f66a): review-loop, disk-pressure,
//! retrieval-precision, spec-drift, time-overrun, context-window-pressure,
//! stuck-pattern, cost-overrun and worktree-count are gone, and their
//! `[conductor.watchers.*]` keys still parse and do nothing. A plan's spend is
//! held to its budget before each model call (`graph_task_dispatch/budget.rs`)
//! and disk admission serialises attempts under disk pressure.
//!
//! [`React`]: roko_core::React

pub mod compile_fail_repeat;
pub mod ghost_turn;
pub mod iteration_loop;
pub mod test_failure_budget;

pub use compile_fail_repeat::CompileFailRepeatWatcher;
pub use ghost_turn::GhostTurnWatcher;
pub use iteration_loop::IterationLoopWatcher;
pub use test_failure_budget::TestFailureBudgetWatcher;
