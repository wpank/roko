//! roko-neuro's context assembly primitives, re-exported for prompt
//! construction.
//!
//! Canonical context assembly lives in `roko-neuro`. Compose re-exports the
//! chunks and their sources that `SystemPromptBuilder` renders, and the task
//! input the forager ([`crate::foraging`]) scores context against.

pub use roko_neuro::{ContextAssembler, ContextChunk, ContextSource, PadState, TaskInput};
