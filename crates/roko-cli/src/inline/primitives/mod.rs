//! Reusable output primitives for the inline CLI experience.
//!
//! Each primitive is a self-contained data + renderer producing styled
//! ratatui `Line`s, or drawing into a frame:
//!
//! - `roko chat`: `StreamingState` (the live reply) and `CostMeter` (the
//!   session's spend)
//! - a one-task run's inline output (`crate::run_inline`): `RunBlockData`
//!   and `GateBlockData`, the run's summary and its gate pipeline

pub mod cost_meter;
pub mod gate_block;
pub mod run_block;
pub mod streaming;

pub use cost_meter::CostMeter;
pub use gate_block::{GateBlockData, GateRung, GateStatus};
pub use run_block::{KnowledgeInfo, RunBlockData, ToolCallInfo};
pub use streaming::StreamingState;
