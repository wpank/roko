//! Standard trait implementations for Roko.
//!
//! This crate provides:
//!
//! - [`MemorySubstrate`] — an in-memory `Store` for tests and ephemeral state
//! - **`NoOp` impls** of the kernel traits (useful as defaults and testing scaffolds)
//! - **Composite scorers** — `SumScorer`, `MulScorer`, `ConstScorer`
//!
//! These are the "kernel-adjacent" implementations that every Roko deployment
//! needs. Concrete domain impls (gates, agents, prompt composers) live in
//! their own crates.

pub mod math;
pub mod memory;
pub mod noop;
pub mod roles;
pub mod scorer;
pub mod tool;

pub use memory::MemorySubstrate;
pub use noop::{NoOpComposer, NoOpGate, NoOpPolicy, NoOpScorer};
pub use roles::{
    IMPLEMENTER_TOOL_PROFILE, RESEARCHER_TOOL_PROFILE, REVIEWER_TOOL_PROFILE, RoleToolProfile,
    RoleToolProfileKind, SCRIBE_TOOL_PROFILE, STRATEGIST_TOOL_PROFILE, denied_tools_for_role,
    role_reads_the_web, role_tool_profile,
};
pub use scorer::{ConstScorer, MulScorer, SumScorer};
pub use tool::{
    DynamicToolRegistry, MockToolDispatcher, ROKO_BUILTIN_TOOLS, SandboxConfig,
    SandboxValidationError, StaticToolRegistry, TOOL_COUNT,
};
