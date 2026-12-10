//! Canonical context assembly lives in `roko-neuro`; `roko-compose` re-exports
//! the memory-facing assembly primitives for prompt construction: the chunks
//! and their sources that `SystemPromptBuilder` renders, and the task input
//! the forager ([`crate::foraging`]) scores context against.

pub use roko_neuro::{ContextAssembler, ContextChunk, ContextSource, PadState, TaskInput};
