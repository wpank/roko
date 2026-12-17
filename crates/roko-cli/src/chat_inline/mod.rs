//! The chat: roko's one chat front end.
//!
//! Bare `roko` chats in process with the workspace's model; `roko agent
//! chat` chats with one agent, over HTTP or, with `--provider`, in process.
//! Both run one [`types::ChatSession`] over a [`types::ChatBackend`] (the
//! in-process `ChatAgentSession`, or `serve_client::HttpChatBackend`), with
//! one set of slash commands, in the inline view on a terminal or the line
//! view when piped. `roko "<prompt>"` sends one turn through the same
//! `ChatAgentSession` without the front end (`unified::cmd_oneshot_inline`).
//!
//! Split into focused sub-modules:
//! - `types` -- core types (`Phase`, `ChatSession`, `ChatBackend`, etc.)
//! - `input` -- input buffer, completion dropdown, history search, command palette
//! - `session` -- session construction, persistence, model helpers
//! - `commands` -- the slash commands: one table that `/help`, completion
//!   and the palette read, and one function per command
//! - `dispatch` -- sending a turn to the backend
//! - `decompose` -- splitting a multi-task message into sub-tasks
//! - `render` -- viewport rendering
//! - `output` -- scrollback output helpers (agent responses, tool outputs, errors)
//! - `scrollback` -- where finished lines go: the inline terminal or stdout
//! - `event_loop` -- entry points, the line view and the inline view's loop

mod commands;
mod decompose;
mod dispatch;
mod event_loop;
mod input;
mod output;
mod render;
mod scrollback;
mod session;
mod types;

pub use event_loop::{ChatView, run_agent_chat, run_unified_inline};

// Re-exports consumed only by the #[cfg(test)] module below.
#[cfg(test)]
pub(crate) use input::{CommandPalette, CompletionState, HistorySearch, InputState, fuzzy_match};
#[cfg(test)]
pub(crate) use output::{error_suggestions, reading_time};
#[cfg(test)]
pub(crate) use session::{
    active_model_name, apply_model_switch, session_banner_label, thinking_label, truncate_str,
    turn_result_to_dispatch_result,
};
#[cfg(test)]
pub(crate) use commands::SLASH_COMMANDS;
#[cfg(test)]
pub(crate) use types::{ChatBackend, ChatInlineDispatchError, ChatSession, Phase};

#[cfg(test)]
mod tests;
