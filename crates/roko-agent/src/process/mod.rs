//! Process supervision primitives for agent subprocesses.
//!
//! This module provides cross-platform (with Unix-optimized) utilities for
//! managing the lifecycle of agent child processes:
//!
//! - **Process groups** ([`group`]): place agents in dedicated groups so their
//!   entire tree can be signaled atomically.
//! - **Kill escalation** ([`kill`]): stdin-close → SIGTERM → SIGKILL with
//!   configurable grace periods.
//! - **PID registry** ([`registry`]): per-process, workspace-keyed,
//!   disk-persisted records of spawned PIDs for orphan cleanup across restarts.
//! - **Process identity** ([`identity`]): kernel start fingerprints that tell a
//!   live process apart from a recycled PID.
//! - **MCP discovery** ([`mcp`]): walk-up config search for MCP server launch
//!   specifications.
//! - **Agent environment** ([`env`]): structured env-var configuration for
//!   child processes, and the provider-credential scrub for provider CLIs.
//! - **Stderr suppression** ([`stderr`]): classify and deduplicate benign
//!   agent stderr noise.
//! - **Prompt delivery** ([`stdin`]): write a prompt to an agent's stdin, where
//!   an agent that stopped reading it is no failure in itself.
//!
//! # Platform support
//!
//! All Unix-specific code (`setpgid`, `libc::kill`, `pgrep -P`) is gated
//! behind `#[cfg(unix)]`. Non-Unix targets get no-op stubs that compile
//! cleanly but perform no process-management.

pub mod env;
pub mod group;
pub mod identity;
pub mod kill;
pub mod limits;
pub mod mcp;
pub mod registry;
pub mod stderr;
pub mod stdin;

// Re-export the primary public API surface for convenience.
pub use env::{
    AgentEnv, apply_agent_env, apply_credential_scrub, config_file_env_names, referenced_env_names,
};
pub use group::{
    collect_descendants, configure_no_descendant_process, detach_into_new_session,
    kill_process_group, set_process_group, validate_no_descendant_context,
};
pub use identity::{ProcessIdentity, process_identity};
pub use kill::{GRACE_SIGTERM_MS, GRACE_STDIN_CLOSE_MS, KillTreeOnDrop, kill_tree};
pub use limits::{ResourceLimits, apply_resource_limits, confined_command};
pub use mcp::{McpLaunch, find_mcp_launch, normalize_mcp_launch};
pub use registry::{
    SpawnScopeGuard, cleanup_orphaned_agents, current_spawn_scope, enter_spawn_scope,
    new_spawn_scope, reap_orphaned_children, register_spawned_pid, registered_pids,
    registered_pids_in_scope, set_registry_root, unregister_pid,
};
pub use stderr::{BenignStderr, benign_stderr_warn_once, classify_benign_stderr};
pub use stdin::{write_prompt, write_prompt_blocking};
