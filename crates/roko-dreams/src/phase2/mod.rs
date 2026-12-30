//! The parts of the phase-2 dream designs that the shipped dream cycle uses.
//!
//! - [`advanced`]: the dream journal (`.roko/dreams/journal.jsonl`), which
//!   the runner appends a cycle to and `roko knowledge dream journal` reads.
//! - [`evolution`]: the fitness classes the cycle sorts heuristics into
//!   after distillation.
//!
//! The rest of the phase-2 designs (dream sharing, nightmare screening,
//! oneirography, MAP-Elites evolution, sleep-time precomputation, the dream
//! archive, the per-phase compute budget and the others in
//! `docs/v3/depth/10-dreams/`) have no code: their type shells had no caller
//! and were deleted. The archive had a reader and no writer, and the budget
//! tracked made-up costs that no cycle was ever given (gap-fadf83).

pub mod advanced;
pub mod evolution;

pub use advanced::{DreamJournal, DreamJournalEntry, DreamTrendAnalysis};
