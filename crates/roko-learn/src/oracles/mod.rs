//! Domain-specific Oracle implementations.
//!
//! Each oracle implements the [`roko_core::Oracle`] trait for a specific
//! prediction domain, providing `predict()` and `evaluate()` methods that
//! produce calibrated, falsifiable predictions.
//!
//! [`coding::CodingOracle`] is the one a Graph run uses: the plan runner
//! builds one per run (`graph_execution/plan_runner.rs`), Graph task
//! dispatch feeds it each verify step's build and test verdict, and a test
//! rung's EMA tightens by how far its pass-rate forecast missed
//! (`graph_task_dispatch/verification.rs`, `gate_learning.rs`).

pub mod coding;
pub mod witness;
