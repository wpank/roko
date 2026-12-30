//! The dream journal.
//!
//! The runner appends one [`DreamJournalEntry`] per completed cycle to
//! `.roko/dreams/journal.jsonl`; `roko knowledge dream journal` and the
//! dashboard's dream view read it.

use std::collections::HashMap;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::DreamTrigger;

/// Persistent dream journal configuration and state (DREAM-14).
///
/// Appends `DreamJournalEntry` records to `.roko/dreams/journal.jsonl`
/// after each dream cycle completes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DreamJournal {
    /// Path to the JSONL journal file.
    pub journal_path: PathBuf,
    /// In-memory cycle index for fast lookup.
    pub cycle_index: Vec<String>,
    /// Cached trend analysis.
    pub cached_trend: Option<DreamTrendAnalysis>,
    /// Number of cycles between trend recomputation.
    pub trend_recompute_interval: usize,
}

impl DreamJournal {
    /// Create a journal backed by the given path.
    #[must_use]
    pub fn new(journal_path: PathBuf) -> Self {
        Self {
            journal_path,
            cycle_index: Vec::new(),
            cached_trend: None,
            trend_recompute_interval: 10,
        }
    }

    /// Create a journal at the standard `.roko/dreams/journal.jsonl` path
    /// under the given workspace root.
    #[must_use]
    pub fn standard(workdir: &std::path::Path) -> Self {
        Self::new(roko_core::layout::RokoLayout::for_project(workdir).dream_journal_path())
    }

    /// Append a journal entry to disk.
    ///
    /// Creates parent directories if they do not exist.
    ///
    /// # Errors
    ///
    /// Returns an error if directory creation or file I/O fails.
    pub fn append(&mut self, entry: &DreamJournalEntry) -> Result<(), std::io::Error> {
        roko_core::io::append_jsonl(&self.journal_path, entry)?;
        self.cycle_index.push(entry.cycle_id.clone());
        Ok(())
    }

    /// Read all journal entries from disk.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read or parsed.
    pub fn read_all(&self) -> Result<Vec<DreamJournalEntry>, std::io::Error> {
        let content = std::fs::read_to_string(&self.journal_path)?;
        let mut entries = Vec::new();
        for line in content.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let entry: DreamJournalEntry = serde_json::from_str(line)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            entries.push(entry);
        }
        Ok(entries)
    }

    /// Read the most recent N entries.
    pub fn read_recent(&self, n: usize) -> Result<Vec<DreamJournalEntry>, std::io::Error> {
        let all = self.read_all()?;
        let start = all.len().saturating_sub(n);
        Ok(all[start..].to_vec())
    }

    /// Number of entries in the index (may be stale if not synced).
    #[must_use]
    pub fn entry_count(&self) -> usize {
        self.cycle_index.len()
    }
}

/// One persistent journal entry for a completed dream cycle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DreamJournalEntry {
    /// Dream cycle identifier.
    pub cycle_id: String,
    /// Agent that ran the cycle.
    pub agent_id: String,
    /// Start time of the cycle.
    pub cycle_start: DateTime<Utc>,
    /// End time of the cycle.
    pub cycle_end: DateTime<Utc>,
    /// Trigger that started the cycle.
    pub trigger: DreamTrigger,
    /// NREM duration in seconds.
    pub nrem_duration_secs: u64,
    /// REM duration in seconds.
    pub rem_duration_secs: u64,
    /// Integration duration in seconds.
    pub consolidation_duration_secs: u64,
    /// Total hypotheses generated.
    pub hypotheses_generated: usize,
    /// Total hypotheses staged.
    pub hypotheses_staged: usize,
    /// Total hypotheses promoted.
    pub hypotheses_promoted: usize,
    /// Total hypotheses later refuted.
    pub hypotheses_refuted: usize,
    /// Number of nightmares detected during the cycle.
    pub nightmares_detected: usize,
    /// Whether human review was required.
    pub human_review_required: bool,
    /// Mean pairwise HDC diversity across generated hypotheses.
    pub hypothesis_diversity: f64,
    /// Total token-equivalent compute consumed by the cycle.
    pub total_tokens: u64,
    /// Whether the cycle terminated early.
    pub early_termination: bool,
    /// Reason for early termination, if any.
    pub early_termination_reason: Option<String>,
}

/// Trend analysis over dream-journal history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DreamTrendAnalysis {
    /// Analysis timestamp.
    pub analyzed_at: DateTime<Utc>,
    /// Number of cycles included in the analysis.
    pub cycle_count: usize,
    /// Promotion rate per creativity mode.
    pub promotion_rate_by_mode: HashMap<String, f64>,
    /// Cycle duration that maximized promotion rate.
    pub optimal_duration_secs: u64,
    /// Mean diversity across analyzed cycles.
    pub mean_diversity: f64,
    /// Nightmares per cycle.
    pub nightmare_rate: f64,
    /// Whether nightmare rate is trending upward.
    pub nightmare_rate_increasing: bool,
    /// Promotion rate for failure-triggered cycles.
    pub failure_trigger_promotion_rate: f64,
    /// Promotion rate for scheduled cycles.
    pub scheduled_trigger_promotion_rate: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dream_journal_roundtrip() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut journal = DreamJournal::new(tmp.path().join("journal.jsonl"));

        let entry = DreamJournalEntry {
            cycle_id: "cycle-test-1".to_string(),
            agent_id: "agent-x".to_string(),
            cycle_start: Utc::now(),
            cycle_end: Utc::now(),
            trigger: DreamTrigger::Manual,
            nrem_duration_secs: 30,
            rem_duration_secs: 45,
            consolidation_duration_secs: 10,
            hypotheses_generated: 5,
            hypotheses_staged: 3,
            hypotheses_promoted: 1,
            hypotheses_refuted: 0,
            nightmares_detected: 0,
            human_review_required: false,
            hypothesis_diversity: 0.72,
            total_tokens: 1500,
            early_termination: false,
            early_termination_reason: None,
        };

        journal.append(&entry).unwrap();
        assert_eq!(journal.entry_count(), 1);

        let entries = journal.read_all().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].cycle_id, "cycle-test-1");
        assert_eq!(entries[0].hypotheses_generated, 5);
    }

    #[test]
    fn dream_journal_read_recent() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut journal = DreamJournal::new(tmp.path().join("journal.jsonl"));

        for i in 0..5 {
            let entry = DreamJournalEntry {
                cycle_id: format!("cycle-{i}"),
                agent_id: "agent-x".to_string(),
                cycle_start: Utc::now(),
                cycle_end: Utc::now(),
                trigger: DreamTrigger::Idle,
                nrem_duration_secs: 30,
                rem_duration_secs: 45,
                consolidation_duration_secs: 10,
                hypotheses_generated: i,
                hypotheses_staged: 0,
                hypotheses_promoted: 0,
                hypotheses_refuted: 0,
                nightmares_detected: 0,
                human_review_required: false,
                hypothesis_diversity: 0.5,
                total_tokens: 100,
                early_termination: false,
                early_termination_reason: None,
            };
            journal.append(&entry).unwrap();
        }

        let recent = journal.read_recent(2).unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].cycle_id, "cycle-3");
        assert_eq!(recent[1].cycle_id, "cycle-4");
    }

    #[test]
    fn dream_journal_standard_path() {
        let journal = DreamJournal::standard(std::path::Path::new("/workspace"));
        assert!(journal.journal_path.ends_with("dreams/journal.jsonl"));
    }
}
