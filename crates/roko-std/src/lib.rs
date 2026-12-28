//! Standard trait implementations for Roko.
//!
//! This crate provides:
//!
//! - the built-in agent tools ([`tool`]), their registry and handlers, and the
//!   path sandbox that guards them;
//! - the per-role tool profiles ([`roles`]);
//! - [`MemorySubstrate`] — an in-memory `Store` for tests and ephemeral state;
//! - [`NoOpScorer`] and [`NoOpGate`], do-nothing test doubles ([`noop`]).
//!
//! Concrete domain impls (gates, agents, prompt composers) live in their own
//! crates.

pub mod memory;
pub mod noop;
pub mod roles;
pub mod tool;

pub use memory::MemorySubstrate;
pub use noop::{NoOpGate, NoOpScorer};
pub use roles::{
    IMPLEMENTER_TOOL_PROFILE, RESEARCHER_TOOL_PROFILE, REVIEWER_TOOL_PROFILE, RoleToolProfile,
    RoleToolProfileKind, SCRIBE_TOOL_PROFILE, STRATEGIST_TOOL_PROFILE, denied_tools_for_role,
    role_reads_the_web, role_tool_profile,
};
pub use tool::{
    DynamicToolRegistry, ROKO_BUILTIN_TOOLS, SandboxConfig, SandboxValidationError,
    StaticToolRegistry, TOOL_COUNT,
};
