//! Built-in tool definitions (§36.b), GitHub MCP, and optionally chain-domain
//! tools.
//!
//! Each `builtin/<name>.rs` module exposes:
//!
//! - `pub const NAME: &str` — canonical `snake_case` name
//! - `pub const DESCRIPTION: &str` — LLM-facing help text
//! - `pub fn tool_def() -> ToolDef` — constructs the full definition
//!
//! [`ROKO_BUILTIN_TOOLS`] exposes the 16 std tools plus 19 GitHub MCP tool
//! catalog entries, and — when the `chain` cargo feature is enabled — 17
//! chain-domain tools as well. Materialized once via [`std::sync::LazyLock`]
//! on first access.
//!
//! Std tool order follows `roko_core::tool::aliases::ALIASES`:
//! `read_file` → `write_file` → `edit_file` → `multi_edit` → `glob` →
//! `grep` → `bash` → `ls` → `web_fetch` → `web_search` →
//! `notebook_edit` → `todo_write` → `task` (from `task_agent`) →
//! `exit_plan_mode` → `apply_patch` → `run_tests`.
//!
//! # Chain feature gate
//!
//! The 17 chain-domain tools are gated behind the `chain` cargo feature.
//! With the feature disabled (default), chain tools are absent from
//! [`ROKO_BUILTIN_TOOLS`] and [`BUILTIN_TOOL_NAMES`], and `handler_for`
//! returns `None` for all `chain.*` names.  Enable `chain` when a
//! blockchain backend (roko-chain with alloy) is available.

use std::sync::LazyLock;

use roko_core::tool::{ToolCategory, ToolDef, ToolPermission, ToolSource};

pub mod apply_patch;
pub mod bash;
pub mod checkout_state;
pub mod checkout_tree;
mod child_group;
pub mod edit_file;
pub mod exit_plan_mode;
pub mod github;
pub mod glob;
pub mod grep;
pub mod ls;
pub mod multi_edit;
pub mod notebook_edit;
pub mod read_file;
pub mod run_tests;
pub mod sandbox;
pub mod task_agent;
pub mod task_checks;
pub mod todo_write;
pub mod web_fetch;
pub mod web_search;
pub mod write_file;

/// Number of total built-in tools advertised in the default (no `chain`) build:
/// 16 std + 19 GitHub MCP = 35.
///
/// When the `chain` feature is enabled, 17 chain-domain tools are added,
/// making the total 52.  Use <code>[ROKO_BUILTIN_TOOLS].len()</code> at runtime for
/// the actual count — this constant matches only the default feature set.
#[cfg(not(feature = "chain"))]
pub const TOOL_COUNT: usize = 35;

/// Number of total built-in tools advertised with the `chain` feature enabled:
/// 16 std + 17 chain + 19 GitHub MCP = 52.
#[cfg(feature = "chain")]
pub const TOOL_COUNT: usize = 52;

/// All built-in tool definitions.
///
/// Without the `chain` feature: 16 std + 19 GitHub MCP = 35 tools.
/// With the `chain` feature: additionally includes 17 chain-domain tools = 52.
///
/// Materialized on first access via [`std::sync::LazyLock`]; every
/// subsequent read is lock-free.
pub static ROKO_BUILTIN_TOOLS: LazyLock<Vec<ToolDef>> = LazyLock::new(|| {
    let mut tools = vec![
        read_file::tool_def(),
        write_file::tool_def(),
        edit_file::tool_def(),
        multi_edit::tool_def(),
        glob::tool_def(),
        grep::tool_def(),
        bash::tool_def(),
        ls::tool_def(),
        web_fetch::tool_def(),
        web_search::tool_def(),
        notebook_edit::tool_def(),
        todo_write::tool_def(),
        task_agent::tool_def(),
        exit_plan_mode::tool_def(),
        apply_patch::tool_def(),
        run_tests::tool_def(),
    ];
    #[cfg(feature = "chain")]
    tools.extend(roko_chain::tools::CHAIN_DOMAIN_TOOLS.iter().cloned());
    tools.extend(github::all_tool_defs());
    tools
});

/// The definition of one of roko-std's own tools: [`ToolDef::new`], marked
/// as roko-std's ([`ToolSource::Std`]). The mark, not the name, is what
/// roko-agent's tool policy and roko-std's registry recognise these tools
/// by, so every way of getting one of these definitions (its `tool_def()`,
/// [`ROKO_BUILTIN_TOOLS`]) carries it.
fn std_tool_def(
    name: &str,
    description: &str,
    category: ToolCategory,
    permission: ToolPermission,
) -> ToolDef {
    let mut def = ToolDef::new(name, description, category, permission);
    def.source = ToolSource::Std;
    def
}

/// The names of roko-std's own sixteen tools, in [`ROKO_BUILTIN_TOOLS`] order.
///
/// These are the tools roko-std runs itself, whose definitions it marks as
/// its own ([`ToolSource::Std`]). The role profiles ([`crate::roles`]) are
/// written in these names; roko-agent's tool policy holds any other tool,
/// and any definition under one of these names that lacks the mark, to the
/// capabilities a role grants.
pub const STD_TOOL_NAMES: [&str; 16] = [
    read_file::NAME,
    write_file::NAME,
    edit_file::NAME,
    multi_edit::NAME,
    glob::NAME,
    grep::NAME,
    bash::NAME,
    ls::NAME,
    web_fetch::NAME,
    web_search::NAME,
    notebook_edit::NAME,
    todo_write::NAME,
    task_agent::NAME,
    exit_plan_mode::NAME,
    apply_patch::NAME,
    run_tests::NAME,
];

/// Canonical names of all built-in tools, in [`ROKO_BUILTIN_TOOLS`] order.
pub static BUILTIN_TOOL_NAMES: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut names = STD_TOOL_NAMES.to_vec();
    #[cfg(feature = "chain")]
    names.extend_from_slice(&roko_chain::tools::CHAIN_TOOL_NAMES);
    names.extend_from_slice(&github::GITHUB_TOOL_NAMES);
    names
});
