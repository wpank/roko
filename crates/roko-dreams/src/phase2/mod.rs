//! The parts of the phase-2 dream designs that the shipped dream cycle uses.
//!
//! - [`advanced`]: the dream journal (`.roko/dreams/journal.jsonl`), which
//!   the runner appends a cycle to and `roko knowledge dream journal` reads,
//!   and the dream archive (`.roko/dreams/archive.jsonl`), which
//!   `roko knowledge dream archive` reads and nothing writes (gap-fadf83).
//! - [`sleep_time`]: the per-phase compute budget a [`crate::DreamCycle`]
//!   tracks its spend against once it is given one (nothing outside the
//!   tests gives it one: gap-fadf83).
//! - [`evolution`]: the fitness classes the cycle sorts heuristics into
//!   after distillation.
//!
//! The rest of the phase-2 designs (dream sharing, nightmare screening,
//! oneirography, MAP-Elites evolution, sleep-time precomputation and the
//! others in `docs/v3/depth/10-dreams/`) have no code: their type shells had
//! no caller and were deleted.

pub mod advanced;
pub mod evolution;
pub mod sleep_time;

pub use advanced::{
    DreamArchive, DreamArchiveEntry, DreamArchiveKind, DreamJournal, DreamJournalEntry,
    DreamTrendAnalysis,
};
