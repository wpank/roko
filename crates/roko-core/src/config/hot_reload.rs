//! Configuration hot-reload support (LIFE-07).
//!
//! Provides selective hot-reload of `roko.toml` fields that can safely
//! be changed at runtime without requiring a full agent restart.
//!
//! # Hot-reloadable sections
//!
//! | Section | Hot-reload | Notes |
//! |---|---|---|
//! | `[budget]` | Yes | Thresholds and degradation mode |
//! | `[tools]` | Yes | Tool profile allow/deny lists |
//! | `[learning]` | Yes | Learning subsystem toggles |
//! | `[gates]` | Yes | Verify thresholds |
//! | `[conductor]` | Yes | Conductor settings |
//! | `[agent]` | **No** | Requires restart (model, provider) |
//! | `[providers]` | **No** | Requires restart |
//! | `[models]` | **No** | Requires restart |
//! | `[serve]` | **No** | Requires restart (bind address) |
//!
//! # Usage
//!
//! ```ignore
//! let old_config = current_config.clone();
//! let new_config = load_config(workdir)?;
//! let diff = config_diff(&old_config, &new_config);
//! if !diff.is_empty() {
//!     let applied = apply_hot_reload(&mut current_config, &new_config, &diff);
//!     // Log what was applied and what requires restart.
//! }
//! ```

use std::collections::HashMap;
use std::io;
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::provenance::ConfigDiagnostic;
use super::schema::RokoConfig;

/// Default review window used by config freshness diagnostics.
pub const DEFAULT_CONFIG_STALENESS_DAYS: u32 = 30;

/// Which config section changed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigSection {
    /// `[budget]` — spending limits, thresholds, degradation mode.
    Budget,
    /// `[tools]` — tool profiles and allow/deny lists.
    Tools,
    /// `[learning]` — learning subsystem toggles.
    Learning,
    /// `[gates]` — gate thresholds and pipeline settings.
    Gates,
    /// `[conductor]` — conductor meta-orchestrator settings.
    Conductor,
    /// `[agent]` — agent/model configuration (requires restart).
    Agent,
    /// `[providers]` — provider registry (requires restart).
    Providers,
    /// `[models]` — model registry (requires restart).
    Models,
    /// `[serve]` — HTTP server settings (requires restart).
    Serve,
    /// `[routing]` — model routing (partial hot-reload).
    Routing,
    /// `[scheduler]` — cron scheduling.
    Scheduler,
    /// `[watcher]` — filesystem watchers.
    Watcher,
    /// `[agent.data_llm]` — the data model, which a run reads when it
    /// starts and serve's `/mcp` on each request (hot-reloadable).
    DataLlm,
    /// `[serve.mcp]` — what serve's `/mcp` lets a chat host do, read on each
    /// request (hot-reloadable).
    ServeMcp,
    /// Other unrecognized section.
    Other(String),
}

impl ConfigSection {
    /// Whether this section supports hot-reload.
    pub const fn is_hot_reloadable(&self) -> bool {
        matches!(
            self,
            Self::Budget
                | Self::Tools
                | Self::Learning
                | Self::Gates
                | Self::Conductor
                | Self::Routing
                | Self::DataLlm
                | Self::ServeMcp
        )
    }

    /// Stable lower-case section key used by freshness persistence.
    #[must_use]
    pub fn as_key(&self) -> &str {
        match self {
            Self::Budget => "budget",
            Self::Tools => "tools",
            Self::Learning => "learning",
            Self::Gates => "gates",
            Self::Conductor => "conductor",
            Self::Agent => "agent",
            Self::Providers => "providers",
            Self::Models => "models",
            Self::Serve => "serve",
            Self::Routing => "routing",
            Self::Scheduler => "scheduler",
            Self::Watcher => "watcher",
            Self::DataLlm => "agent.data_llm",
            Self::ServeMcp => "serve.mcp",
            Self::Other(section) => section,
        }
    }
}

/// A detected difference between two configurations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigChange {
    /// Which section changed.
    pub section: ConfigSection,
    /// Human-readable summary of the change.
    pub summary: String,
}

/// Result of applying hot-reload changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HotReloadResult {
    /// Changes that were successfully applied.
    pub applied: Vec<ConfigChange>,
    /// Changes that require a restart to take effect.
    pub needs_restart: Vec<ConfigChange>,
}

/// Consumer notified by a CLI-owned filesystem watcher.
pub trait ConfigWatchCallback {
    fn on_config_changed(&self, result: HotReloadResult);
    fn on_config_error(&self, error: String);
}

/// Fully captured request used by watcher/control-plane integrations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigReloadRequest {
    pub old_config: RokoConfig,
    pub new_config: RokoConfig,
    pub changes: Vec<ConfigChange>,
    pub requested_at: DateTime<Utc>,
}

/// Policy knobs for CLI-owned config watchers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReloadPolicy {
    pub debounce_ms: u64,
    pub auto_reload: bool,
    pub reject_on_invariant_error: bool,
}

impl Default for ReloadPolicy {
    fn default() -> Self {
        Self {
            debounce_ms: 500,
            auto_reload: false,
            reject_on_invariant_error: true,
        }
    }
}

/// Per-section review timestamps persisted under `.roko/state` by callers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigFreshness {
    #[serde(default)]
    pub section_timestamps: HashMap<String, DateTime<Utc>>,
}

impl ConfigFreshness {
    /// Load freshness metadata from an exact JSON path, or from the canonical
    /// `.roko/state/config-freshness.json` beneath a workspace directory.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(Self::persistence_path(path))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Save freshness metadata without creating its parent directory.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        std::fs::write(Self::persistence_path(path), bytes)
    }

    pub fn touch(&mut self, section: &str) {
        self.section_timestamps
            .insert(section.to_string(), Utc::now());
    }

    pub fn touch_changed(&mut self, changes: &[ConfigChange]) {
        for change in changes {
            self.touch(change.section.as_key());
        }
    }

    fn persistence_path(path: &Path) -> std::path::PathBuf {
        if path.is_dir() {
            path.join(".roko")
                .join("state")
                .join("config-freshness.json")
        } else {
            path.to_path_buf()
        }
    }
}

/// Warn for tracked sections whose last explicit review exceeds the threshold.
#[must_use]
pub fn config_freshness_diagnostics(
    freshness: &ConfigFreshness,
    staleness_threshold_days: u32,
) -> Vec<ConfigDiagnostic> {
    let now = Utc::now();
    let mut sections = freshness.section_timestamps.iter().collect::<Vec<_>>();
    sections.sort_unstable_by_key(|(section, _)| *section);
    sections
        .into_iter()
        .filter_map(|(section, timestamp)| {
            let days = now.signed_duration_since(*timestamp).num_days().max(0);
            (days > i64::from(staleness_threshold_days)).then(|| ConfigDiagnostic {
                key: format!("config_freshness.{section}"),
                message: format!("config section '{section}' has not been reviewed in {days} days"),
            })
        })
        .collect()
}

impl HotReloadResult {
    /// True if there are changes that require a restart.
    pub fn has_restart_required(&self) -> bool {
        !self.needs_restart.is_empty()
    }

    /// True if no changes were detected.
    pub fn is_empty(&self) -> bool {
        self.applied.is_empty() && self.needs_restart.is_empty()
    }
}

/// Compare two configs and return a list of changed sections.
pub fn config_diff(old: &RokoConfig, new: &RokoConfig) -> Vec<ConfigChange> {
    let mut changes = Vec::new();

    if old.budget != new.budget {
        changes.push(ConfigChange {
            section: ConfigSection::Budget,
            summary: format!(
                "budget: plan ${:.2} -> ${:.2}, turn ${:.2} -> ${:.2}",
                old.budget.max_plan_usd,
                new.budget.max_plan_usd,
                old.budget.max_turn_usd,
                new.budget.max_turn_usd,
            ),
        });
    }

    if old.tools != new.tools {
        changes.push(ConfigChange {
            section: ConfigSection::Tools,
            summary: "tool profile configuration changed".into(),
        });
    }

    if old.learning != new.learning {
        changes.push(ConfigChange {
            section: ConfigSection::Learning,
            summary: "learning subsystem toggles changed".into(),
        });
    }

    if old.gates != new.gates || old.pipeline != new.pipeline {
        changes.push(ConfigChange {
            section: ConfigSection::Gates,
            summary: "gate thresholds or pipeline retries changed".into(),
        });
    }

    if old.conductor != new.conductor {
        changes.push(ConfigChange {
            section: ConfigSection::Conductor,
            summary: "conductor settings changed".into(),
        });
    }

    if old.routing != new.routing {
        changes.push(ConfigChange {
            section: ConfigSection::Routing,
            summary: "routing configuration changed".into(),
        });
    }

    // Whether a chat host's run may start is read from the stored config on
    // each request, and a run reads the data model when it starts, so these
    // two tables are live (gap-cf427e).
    if old.agent.data_llm != new.agent.data_llm {
        changes.push(ConfigChange {
            section: ConfigSection::DataLlm,
            summary: "agent.data_llm changed; runs that start from now on use it".into(),
        });
    }
    if old.serve.mcp != new.serve.mcp {
        changes.push(ConfigChange {
            section: ConfigSection::ServeMcp,
            summary: "serve.mcp changed; requests from chat hosts get it now".into(),
        });
    }

    // Non-hot-reloadable sections, apart from those two tables.
    let without_data_llm = |config: &RokoConfig| {
        let mut agent = config.agent.clone();
        agent.data_llm = None;
        agent
    };
    if without_data_llm(old) != without_data_llm(new) {
        changes.push(ConfigChange {
            section: ConfigSection::Agent,
            summary: "agent configuration changed (requires restart)".into(),
        });
    }

    if old.providers != new.providers {
        changes.push(ConfigChange {
            section: ConfigSection::Providers,
            summary: "provider registry changed (requires restart)".into(),
        });
    }

    if old.models != new.models {
        changes.push(ConfigChange {
            section: ConfigSection::Models,
            summary: "model registry changed (requires restart)".into(),
        });
    }

    let without_mcp = |config: &RokoConfig| {
        let mut serve = config.serve.clone();
        serve.mcp = Default::default();
        serve
    };
    if without_mcp(old) != without_mcp(new) {
        changes.push(ConfigChange {
            section: ConfigSection::Serve,
            summary: "serve configuration changed (requires restart)".into(),
        });
    }

    if old.scheduler != new.scheduler {
        changes.push(ConfigChange {
            section: ConfigSection::Scheduler,
            summary: "scheduler configuration changed (requires restart)".into(),
        });
    }

    if old.watcher != new.watcher {
        changes.push(ConfigChange {
            section: ConfigSection::Watcher,
            summary: "watcher configuration changed (requires restart)".into(),
        });
    }

    if old.profiles != new.profiles {
        changes.push(ConfigChange {
            section: ConfigSection::Other("profiles".into()),
            summary: "domain profiles changed (requires restart)".into(),
        });
    }

    if old.server != new.server {
        changes.push(ConfigChange {
            section: ConfigSection::Other("server".into()),
            summary: "server configuration changed (requires restart)".into(),
        });
    }

    changes
}

/// Apply hot-reloadable changes from `new_config` into `current_config`.
///
/// Returns a report of what was applied and what requires a restart.
/// Non-hot-reloadable changes are logged as warnings but not applied.
pub fn apply_hot_reload(
    current: &mut RokoConfig,
    new_config: &RokoConfig,
    changes: &[ConfigChange],
) -> HotReloadResult {
    let mut applied = Vec::new();
    let mut needs_restart = Vec::new();

    for change in changes {
        if change.section.is_hot_reloadable() {
            match &change.section {
                ConfigSection::Budget => current.budget = new_config.budget.clone(),
                ConfigSection::Tools => current.tools = new_config.tools.clone(),
                ConfigSection::Learning => current.learning = new_config.learning.clone(),
                ConfigSection::Gates => {
                    current.gates = new_config.gates.clone();
                    current.pipeline = new_config.pipeline.clone();
                }
                ConfigSection::Conductor => current.conductor = new_config.conductor.clone(),
                ConfigSection::Routing => current.routing = new_config.routing.clone(),
                ConfigSection::DataLlm => {
                    current.agent.data_llm = new_config.agent.data_llm.clone();
                }
                ConfigSection::ServeMcp => current.serve.mcp = new_config.serve.mcp.clone(),
                _ => {} // unreachable given is_hot_reloadable()
            }
            tracing::info!(
                section = %format!("{:?}", change.section),
                summary = %change.summary,
                "config hot-reloaded"
            );
            applied.push(change.clone());
        } else {
            tracing::warn!(
                section = %format!("{:?}", change.section),
                summary = %change.summary,
                "config change requires restart to take effect"
            );
            needs_restart.push(change.clone());
        }
    }

    HotReloadResult {
        applied,
        needs_restart,
    }
}

/// P3-25: Append a timestamped JSON entry to the config journal.
///
/// Call this after `apply_hot_reload` or `config set` to maintain an
/// audit trail of configuration changes.
pub fn append_config_journal(
    journal_path: &Path,
    changes: &[ConfigChange],
    source: &str,
) -> io::Result<()> {
    use std::io::Write;
    if changes.is_empty() {
        return Ok(());
    }
    let entry = serde_json::json!({
        "timestamp": Utc::now().to_rfc3339(),
        "source": source,
        "changes": changes
            .iter()
            .map(|c| serde_json::json!({
                "section": c.section,
                "summary": c.summary,
            }))
            .collect::<Vec<_>>(),
    });
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(journal_path)?;
    serde_json::to_writer(&mut file, &entry).map_err(io::Error::other)?;
    file.write_all(b"\n")?;
    Ok(())
}

/// Pull the latest workspace config, validate it, diff it, and atomically
/// apply only hot-reloadable sections to `current`.
pub fn try_reload(current: &mut RokoConfig, workdir: &Path) -> Result<HotReloadResult, String> {
    let new_config =
        super::loader::load_config_unified(workdir).map_err(|error| error.to_string())?;
    let changes = config_diff(current, &new_config);
    Ok(apply_hot_reload(current, &new_config, &changes))
}

/// Parse a STRATEGY.md file into structured strategy fields.
///
/// The strategy file uses a simple Markdown format:
/// ```markdown
/// # Goals
/// - Primary: achieve self-hosting
/// - Secondary: improve test coverage
///
/// # Tactics
/// - Prefer small, incremental changes
/// - Run tests before committing
///
/// # Risk Bounds
/// - max_cost_per_task: $5.00
/// - max_concurrent_agents: 3
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrategyDocument {
    /// Parsed goal lines from the `# Goals` section.
    pub goals: Vec<String>,
    /// Parsed tactic lines from the `# Tactics` section.
    pub tactics: Vec<String>,
    /// Parsed risk-bound lines from the `# Risk Bounds` section.
    pub risk_bounds: Vec<String>,
    /// Raw content of the strategy file.
    pub raw: String,
}

/// Parse a STRATEGY.md file into structured fields.
pub fn parse_strategy_md(content: &str) -> StrategyDocument {
    let mut doc = StrategyDocument {
        raw: content.to_string(),
        ..Default::default()
    };

    let mut current_section: Option<&str> = None;

    for line in content.lines() {
        let trimmed = line.trim();

        // Detect section headers.
        if let Some(header) = trimmed.strip_prefix("# ") {
            let header_lower = header.to_lowercase();
            current_section = if header_lower.contains("goal") {
                Some("goals")
            } else if header_lower.contains("tactic") || header_lower.contains("approach") {
                Some("tactics")
            } else if header_lower.contains("risk")
                || header_lower.contains("bound")
                || header_lower.contains("constraint")
            {
                Some("risk_bounds")
            } else {
                None
            };
            continue;
        }

        // Extract bullet items.
        if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            && !item.is_empty()
        {
            match current_section {
                Some("goals") => doc.goals.push(item.to_string()),
                Some("tactics") => doc.tactics.push(item.to_string()),
                Some("risk_bounds") => doc.risk_bounds.push(item.to_string()),
                _ => {}
            }
        }
    }

    doc
}

#[cfg(test)]
mod tests {
    use super::*;

    /// gap-115bae: adding `[agent.data_llm]` or `[serve.mcp]
    /// allow_without_data_llm`, as `roko config preset chat-host` does, is
    /// applied live; the rest of `[agent]` and `[serve]` still needs a
    /// restart.
    #[test]
    fn chat_host_tables_reload_live() {
        let old = RokoConfig::default();
        let mut new = old.clone();
        new.agent.data_llm = Some(crate::config::DataLlmConfig::default());
        new.serve.mcp.allow_without_data_llm = true;
        let changes = config_diff(&old, &new);
        let sections: Vec<&ConfigSection> = changes.iter().map(|change| &change.section).collect();
        assert_eq!(
            sections,
            [&ConfigSection::DataLlm, &ConfigSection::ServeMcp]
        );
        let mut current = old.clone();
        let result = apply_hot_reload(&mut current, &new, &changes);
        assert_eq!(result.applied.len(), 2);
        assert!(result.needs_restart.is_empty());
        assert_eq!(current.agent.data_llm, new.agent.data_llm);
        assert!(current.serve.mcp.allow_without_data_llm);

        new.agent.default_model = "another-model".to_string();
        new.serve.share_ttl_days += 1;
        let sections: Vec<ConfigSection> = config_diff(&old, &new)
            .into_iter()
            .map(|change| change.section)
            .collect();
        assert!(sections.contains(&ConfigSection::Agent), "{sections:?}");
        assert!(sections.contains(&ConfigSection::Serve), "{sections:?}");
    }

    #[test]
    fn config_section_hot_reload_classification() {
        assert!(ConfigSection::Budget.is_hot_reloadable());
        assert!(ConfigSection::Tools.is_hot_reloadable());
        assert!(ConfigSection::Learning.is_hot_reloadable());
        assert!(ConfigSection::Gates.is_hot_reloadable());
        assert!(ConfigSection::Conductor.is_hot_reloadable());
        assert!(ConfigSection::Routing.is_hot_reloadable());

        assert!(!ConfigSection::Agent.is_hot_reloadable());
        assert!(!ConfigSection::Providers.is_hot_reloadable());
        assert!(!ConfigSection::Models.is_hot_reloadable());
        assert!(!ConfigSection::Serve.is_hot_reloadable());
    }

    #[test]
    fn config_diff_detects_budget_change() {
        let old = RokoConfig::default();
        let mut new = old.clone();
        new.budget.max_plan_usd = 50.0;

        let changes = config_diff(&old, &new);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].section, ConfigSection::Budget);
    }

    #[test]
    fn config_diff_empty_for_identical() {
        let config = RokoConfig::default();
        let changes = config_diff(&config, &config);
        assert!(changes.is_empty());
    }

    #[test]
    fn apply_hot_reload_updates_reloadable_sections() {
        let mut current = RokoConfig::default();
        let mut new_config = current.clone();
        new_config.budget.max_plan_usd = 99.0;

        let changes = config_diff(&current, &new_config);
        let result = apply_hot_reload(&mut current, &new_config, &changes);

        assert_eq!(result.applied.len(), 1);
        assert!(result.needs_restart.is_empty());
        assert!((current.budget.max_plan_usd - 99.0).abs() < 1e-6);
    }

    #[test]
    fn apply_hot_reload_flags_restart_required() {
        let mut current = RokoConfig::default();
        let new_config = {
            let mut c = current.clone();
            c.agent.default_model = "claude-sonnet".into();
            c
        };
        let original_model = current.agent.default_model.clone();

        let changes = config_diff(&current, &new_config);
        let result = apply_hot_reload(&mut current, &new_config, &changes);

        assert!(result.applied.is_empty());
        assert_eq!(result.needs_restart.len(), 1);
        assert!(result.has_restart_required());
        // Agent config should NOT have been modified.
        assert_eq!(current.agent.default_model, original_model);
    }

    #[test]
    fn hot_reload_result_is_empty() {
        let result = HotReloadResult {
            applied: vec![],
            needs_restart: vec![],
        };
        assert!(result.is_empty());
    }

    #[test]
    fn try_reload_applies_valid_disk_change() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("roko.toml"),
            "schema_version = 2\nconfig_version = 2\n[budget]\nmax_plan_usd = 20.0\nmax_turn_usd = 1.0\n",
        )
        .expect("write config");
        let mut current = RokoConfig::default();

        let result = try_reload(&mut current, dir.path()).expect("reload");
        assert!(
            result
                .applied
                .iter()
                .any(|change| change.section == ConfigSection::Budget)
        );
        assert_eq!(current.budget.max_plan_usd, 20.0);
    }

    #[test]
    fn try_reload_rejects_invariant_error_without_mutating_current() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("roko.toml"),
            "schema_version = 2\nconfig_version = 2\n[budget]\nmax_plan_usd = 1.0\nmax_turn_usd = 2.0\n",
        )
        .expect("write config");
        let mut current = RokoConfig::default();
        let original = current.clone();

        let error = try_reload(&mut current, dir.path()).expect_err("invalid reload");
        assert!(error.contains("invariant 1"), "{error}");
        assert_eq!(current, original);
    }

    #[test]
    fn config_freshness_diagnostics_detect_stale_sections() {
        let mut freshness = ConfigFreshness::default();
        freshness.section_timestamps.insert(
            "budget".to_string(),
            Utc::now() - chrono::Duration::days(31),
        );

        let diagnostics = config_freshness_diagnostics(&freshness, 30);
        assert_eq!(diagnostics.len(), 1);
        assert!(diagnostics[0].message.contains("budget"));
    }

    #[test]
    fn config_freshness_diagnostics_accept_fresh_sections_and_roundtrips() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config-freshness.json");
        let mut freshness = ConfigFreshness::default();
        freshness.touch("gates");
        freshness.save(&path).expect("save freshness");
        let loaded = ConfigFreshness::load(&path);

        assert!(config_freshness_diagnostics(&loaded, 30).is_empty());
        assert!(loaded.section_timestamps.contains_key("gates"));
    }

    #[test]
    fn parse_strategy_md_extracts_sections() {
        let content = r#"# Goals
- Primary: achieve self-hosting
- Secondary: improve test coverage

# Tactics
- Prefer small, incremental changes
- Run tests before committing

# Risk Bounds
- max_cost_per_task: $5.00
- max_concurrent_agents: 3
"#;

        let doc = parse_strategy_md(content);
        assert_eq!(doc.goals.len(), 2);
        assert_eq!(doc.goals[0], "Primary: achieve self-hosting");
        assert_eq!(doc.tactics.len(), 2);
        assert_eq!(doc.tactics[0], "Prefer small, incremental changes");
        assert_eq!(doc.risk_bounds.len(), 2);
        assert_eq!(doc.risk_bounds[0], "max_cost_per_task: $5.00");
    }

    #[test]
    fn parse_strategy_md_handles_empty_content() {
        let doc = parse_strategy_md("");
        assert!(doc.goals.is_empty());
        assert!(doc.tactics.is_empty());
        assert!(doc.risk_bounds.is_empty());
    }

    #[test]
    fn parse_strategy_md_ignores_non_matching_sections() {
        let content = r#"# Notes
- This should not appear anywhere

# Goals
- This is a goal
"#;

        let doc = parse_strategy_md(content);
        assert_eq!(doc.goals.len(), 1);
        assert!(doc.tactics.is_empty());
        assert!(doc.risk_bounds.is_empty());
    }
}
