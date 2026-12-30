//! `[retention]` in `roko.toml`: how long `.roko/` keeps the event histories
//! of finished runs.
//!
//! roko-fs's retention table (`roko_fs::retention`) bounds `.roko/`; `roko
//! serve`'s retention tick and `roko cache prune` apply it. The table's other
//! windows are fixed by what their readers read (the cost log's archives keep
//! the 31 days `roko status` sums, for one). A run's event history is shown by
//! the portal, the run routes and `roko diagnose`, and how far back those
//! should reach is the workspace's choice, so it is set here:
//!
//! ```toml
//! [retention]
//! run_history_days = 30
//! run_history_keep = 128
//! ```
//!
//! Whatever these say, retention keeps the history of a run in progress, of a
//! run its plan's checkpoint names (the plan's last run, resumable or shown by
//! `roko plan status`, `roko status` and `roko diagnose`) and of a run a
//! set-aside checkpoint names, which `roko resume` can put back.

use serde::{Deserialize, Serialize};

/// The `[retention]` section (see the module docs).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetentionConfig {
    /// Days a finished run's event history (its indexes under
    /// `.roko/events-by-run/` and `.roko/runtime-events-by-run/`) is kept
    /// after its last write; 0 keeps every run's.
    #[serde(default = "RetentionConfig::default_run_history_days")]
    pub run_history_days: u32,
    /// How many runs, newest first, keep their event histories whatever
    /// their age. 128 is what `GET /api/dashboard/runs` lists at most.
    #[serde(default = "RetentionConfig::default_run_history_keep")]
    pub run_history_keep: u32,
}

impl RetentionConfig {
    const fn default_run_history_days() -> u32 {
        30
    }

    const fn default_run_history_keep() -> u32 {
        128
    }
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self {
            run_history_days: Self::default_run_history_days(),
            run_history_keep: Self::default_run_history_keep(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A workspace that sets nothing gets the defaults, one that sets a key
    /// keeps the other's default, and a misspelt key is refused.
    #[test]
    fn retention_reads_its_keys_with_defaults() {
        let config: crate::config::RokoConfig = toml::from_str("").expect("an empty config");
        assert_eq!(config.retention, RetentionConfig::default());
        assert_eq!(config.retention.run_history_days, 30);

        let config: crate::config::RokoConfig =
            toml::from_str("[retention]\nrun_history_days = 0\n").expect("a config");
        assert_eq!(config.retention.run_history_days, 0);
        assert_eq!(config.retention.run_history_keep, 128);

        assert!(
            toml::from_str::<crate::config::RokoConfig>("[retention]\nrun_history_dayz = 9\n")
                .is_err()
        );
    }
}
