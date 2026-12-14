//! Execution services shared by the roko-cli surfaces that check a workspace
//! or run an authored graph.
//!
//! - [`diagnostics`]: the workspace health checks behind `roko doctor`, plan
//!   preflight, `roko config doctor` and chat's `/doctor`.
//! - [`authored_graph`]: the controller `roko graph run` drives a user-written
//!   graph through (preflight, capability intersection, budget, report).
//!
//! Each execution surface assembles its own long-lived services where it
//! starts: the plan runner in roko-cli's `graph_execution/plan_runner.rs`,
//! `roko serve` in roko-serve's `service_factory.rs`, and ACP in roko-acp's
//! `session.rs`. This crate holds no service bundle of its own.
//!
//! # Layer
//!
//! This crate is layer 3. It may depend on layer 0-3 crates but must never
//! depend on `roko-cli`, `roko-serve`, or `roko-acp` (all layer 4).

pub mod authored_graph;
pub mod diagnostics;

pub use authored_graph::{
    AuthoredGraphConfig, AuthoredGraphController, AuthoredGraphReport, ControllerError,
    ControllerLifecycle, PreflightCategory, PreflightError, drive_controller,
};
