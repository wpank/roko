//! Inline terminal rendering engine.
//!
//! Provides a Claude Code-like CLI experience using ratatui's
//! `Viewport::Inline`. Completed blocks scroll into terminal history,
//! live content stays in a fixed viewport at the bottom.
//!
//! # Modules
//!
//! - [`primitives`] — the reusable data+rendering blocks of the chat and a one-task run
//! - [`styled`] — Low-level styled line builders
//! - [`symbols`] — Clack-style glyphs
//! - [`terminal`] — InlineTerminal wrapper
//! - [`markdown`] — Markdown → styled ratatui Lines
//! - [`plaintext`] — Non-TTY fallback renderer

pub mod markdown;
pub mod plaintext;
pub mod primitives;
pub mod styled;
pub mod symbols;
pub mod terminal;

pub use plaintext::{lines_to_plain, print_plain};
pub use primitives::{
    CostMeter, GateBlockData, GateRung, GateStatus, KnowledgeInfo, RunBlockData, StreamingState,
    ToolCallInfo,
};
pub use terminal::{InlineTerminal, RawModeGuard, should_use_inline};
