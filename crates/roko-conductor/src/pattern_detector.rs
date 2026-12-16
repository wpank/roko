//! Complex pattern detection with temporal hysteresis (COND-07).
//!
//! CEP-inspired multi-watcher correlation: [`WatcherFamily`] grouping
//! (Quality, Progress) escalates severity when 2+ watchers of one family fire
//! in the same evaluation, and per-watcher consecutive fire counts give a
//! hysteresis gate.
//!
//! The two families are the ones whose watchers a Graph run can feed
//! together: `compile-fail-repeat` and `test-failure-budget` read a task's
//! settled verify runs, `ghost-turn` and `iteration-loop` an attempt's
//! output and the task's verify runs. The resource family and the patterns
//! over time-overrun, context-window-pressure and stuck-pattern went with
//! those watchers (find-06bbc6): with `cost-overrun` alone no resource
//! pattern could fire.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::interventions::{Severity, WatcherOutput};

/// Watcher family classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatcherFamily {
    /// Compile and test watchers.
    Quality,
    /// Ghost turn and iteration loop.
    Progress,
}

/// A compound pattern detected across multiple watchers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompoundPattern {
    /// Name of the detected pattern (e.g., "resource_exhaustion").
    pub pattern_name: String,
    /// Watchers that contributed to the pattern.
    pub contributing_watchers: Vec<String>,
    /// Escalated severity based on the pattern.
    pub escalated_severity: Severity,
}

/// Detects compound patterns from watcher output streams.
///
/// Keeps per-watcher consecutive fire counts for temporal hysteresis.
#[derive(Debug, Clone)]
pub struct PatternDetector {
    /// Default hysteresis window (consecutive fires needed before propagation).
    hysteresis_window: usize,
    /// Per-watcher consecutive fire count.
    consecutive_fires: HashMap<String, usize>,
    /// Watcher-to-family mapping.
    family_map: HashMap<String, WatcherFamily>,
}

impl Default for PatternDetector {
    fn default() -> Self {
        let mut family_map = HashMap::new();
        // Quality family.
        family_map.insert("compile-fail-repeat".to_string(), WatcherFamily::Quality);
        family_map.insert("test-failure-budget".to_string(), WatcherFamily::Quality);
        // Progress family.
        family_map.insert("ghost-turn".to_string(), WatcherFamily::Progress);
        family_map.insert("iteration-loop".to_string(), WatcherFamily::Progress);

        Self {
            hysteresis_window: 2,
            consecutive_fires: HashMap::new(),
            family_map,
        }
    }
}

impl PatternDetector {
    /// Create a detector with custom hysteresis window.
    #[must_use]
    pub fn with_hysteresis(mut self, window: usize) -> Self {
        self.hysteresis_window = window.max(1);
        self
    }

    /// Record outputs from one evaluate() cycle and detect compound patterns.
    pub fn record(&mut self, outputs: &[WatcherOutput]) -> Vec<CompoundPattern> {
        // Update consecutive fire counts.
        let fired_watchers: HashMap<&str, &WatcherOutput> = outputs
            .iter()
            .filter(|o| o.severity >= Severity::Warning)
            .map(|o| (o.watcher.as_str(), o))
            .collect();

        // Increment or reset consecutive counts.
        let all_watchers: Vec<String> = self.family_map.keys().cloned().collect();
        for watcher in &all_watchers {
            if fired_watchers.contains_key(watcher.as_str()) {
                *self.consecutive_fires.entry(watcher.clone()).or_default() += 1;
            } else {
                self.consecutive_fires.insert(watcher.clone(), 0);
            }
        }

        // Detect patterns.
        let mut patterns = Vec::new();

        // Family-level aggregation: 2+ watchers in the same family fire.
        let mut family_fires: HashMap<WatcherFamily, Vec<String>> = HashMap::new();
        for (watcher, _output) in &fired_watchers {
            if let Some(&family) = self.family_map.get(*watcher) {
                family_fires
                    .entry(family)
                    .or_default()
                    .push((*watcher).to_string());
            }
        }

        for (family, watchers) in &family_fires {
            if watchers.len() >= 2 {
                let name = match family {
                    WatcherFamily::Quality => "quality_degradation",
                    WatcherFamily::Progress => "progress_stall",
                };
                patterns.push(CompoundPattern {
                    pattern_name: name.to_string(),
                    contributing_watchers: watchers.clone(),
                    escalated_severity: Severity::Critical,
                });
            }
        }

        patterns
    }

    /// Check if a watcher has fired N consecutive times (hysteresis gate).
    #[must_use]
    pub fn passes_hysteresis(&self, watcher: &str, n: usize) -> bool {
        self.consecutive_fires.get(watcher).copied().unwrap_or(0) >= n
    }

    /// Check if a watcher passes the default hysteresis window.
    #[must_use]
    pub fn passes_default_hysteresis(&self, watcher: &str) -> bool {
        self.passes_hysteresis(watcher, self.hysteresis_window)
    }

    /// Get the consecutive fire count for a watcher.
    #[must_use]
    pub fn consecutive_count(&self, watcher: &str) -> usize {
        self.consecutive_fires.get(watcher).copied().unwrap_or(0)
    }

    /// Clear all state.
    pub fn reset(&mut self) {
        self.consecutive_fires.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn warning(watcher: &str) -> WatcherOutput {
        WatcherOutput::new(watcher, Severity::Warning, "test")
    }

    fn info(watcher: &str) -> WatcherOutput {
        WatcherOutput::new(watcher, Severity::Info, "ok")
    }

    #[test]
    fn no_outputs_no_patterns() {
        let mut pd = PatternDetector::default();
        let patterns = pd.record(&[]);
        assert!(patterns.is_empty());
    }

    #[test]
    fn single_watcher_no_pattern() {
        let mut pd = PatternDetector::default();
        let patterns = pd.record(&[warning("cost-overrun"), warning("worktree-count")]);
        assert!(patterns.is_empty());
        let patterns = pd.record(&[warning("ghost-turn")]);
        assert!(patterns.is_empty());
    }

    #[test]
    fn progress_family_pattern() {
        let mut pd = PatternDetector::default();
        let patterns = pd.record(&[warning("ghost-turn"), warning("iteration-loop")]);
        assert_eq!(
            patterns
                .iter()
                .map(|p| p.pattern_name.as_str())
                .collect::<Vec<_>>(),
            ["progress_stall"]
        );
    }

    #[test]
    fn hysteresis_tracking() {
        let mut pd = PatternDetector::default();

        pd.record(&[warning("ghost-turn")]);
        assert!(!pd.passes_default_hysteresis("ghost-turn"));

        pd.record(&[warning("ghost-turn")]);
        assert!(pd.passes_default_hysteresis("ghost-turn"));
        assert_eq!(pd.consecutive_count("ghost-turn"), 2);
    }

    #[test]
    fn hysteresis_resets_on_miss() {
        let mut pd = PatternDetector::default();

        pd.record(&[warning("ghost-turn")]);
        pd.record(&[warning("ghost-turn")]);
        assert!(pd.passes_default_hysteresis("ghost-turn"));

        // Miss resets the count.
        pd.record(&[info("ghost-turn")]);
        assert!(!pd.passes_default_hysteresis("ghost-turn"));
        assert_eq!(pd.consecutive_count("ghost-turn"), 0);
    }

    #[test]
    fn quality_family_pattern() {
        let mut pd = PatternDetector::default();
        let patterns = pd.record(&[
            warning("compile-fail-repeat"),
            warning("test-failure-budget"),
        ]);
        assert!(
            patterns
                .iter()
                .any(|p| p.pattern_name == "quality_degradation")
        );
    }

    #[test]
    fn reset_clears_state() {
        let mut pd = PatternDetector::default();
        pd.record(&[warning("ghost-turn")]);
        pd.record(&[warning("ghost-turn")]);
        assert!(pd.passes_default_hysteresis("ghost-turn"));

        pd.reset();
        assert!(!pd.passes_default_hysteresis("ghost-turn"));
    }
}
