//! Public dream runner facade.
//!
//! The runner wraps the existing dream-cycle implementation with a small API
//! that can be called from the CLI and from other workspace crates without
//! reimplementing the consolidation logic.
//!
//! A cycle's review calls are paid model calls nobody waits for, held to the
//! workspace's daily spend ceiling, `[budget] max_daily_usd`, and counted
//! toward it (gap-48fca4): a cycle the day admits no call of does not run
//! ([`DreamSkipped`]), so its episodes wait for the next one, and every
//! review dispatcher, whichever path builds it
//! ([`build_dream_review_dispatcher_with_model_caller`]), asks the day before
//! each call and writes each call's cost row, role [`DREAM_ROLE`], to
//! `.roko/learn/costs.jsonl`.

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use cron::Schedule;
use roko_agent::provider::{AgentOptions, create_agent_for_model, is_known_protocol_command};
use roko_agent::{Agent, AgentResult};
use roko_core::config::schema::RokoConfig;
use roko_core::foundation::{
    CachePolicy, ChatMessage, MessageRole, ModelCallRequest, ModelCaller, caller,
};
use roko_core::{Body, Context as RokoContext, Kind, Provenance, Signal};
use roko_learn::costs_db::CostRecord;
use roko_learn::costs_log::CostsLog;
use roko_learn::spend_ceilings::{DailyCeiling, SpendStop, Unlogged};
use roko_learn::{
    episode_logger::{EpisodeLogger, learnable_episodes},
    playbook::PlaybookStore,
};
use roko_neuro::{
    DEFAULT_GC_MIN_CONFIDENCE, Falsifier, KnowledgeEntry, KnowledgeKind, KnowledgeStore,
    KnowledgeTier,
    tier_progression::{InsightRecord, TierProgression as NeuroTierProgression},
};
use serde::{Deserialize, Serialize};

use crate::cycle::{AgentDispatcher, DreamCycle, DreamCycleReport};
use crate::imagination::ImaginationMode;
use crate::phase2::advanced::{DreamJournal, DreamJournalEntry};
use crate::replay::{DreamReplayBatch, DreamReplayPolicy, select_replay_episodes_with_affect};

/// Public alias for the replay input episodes.
pub type Episode = roko_learn::episode_logger::Episode;

/// Public alias for replay-generated insights.
pub type Insight = InsightRecord;

/// The role a dream review call's cost row names.
pub const DREAM_ROLE: &str = "dream";

/// Why a dream cycle did not run: the day's spend ceiling admits no call.
///
/// The workspace's `[budget] max_daily_usd` admits no review call today, or
/// today's spend is unknown (gap-48fca4). A cycle is paid work nobody waits
/// for, so it is skipped, as a distillation is, and its episodes wait for the
/// next cycle.
#[derive(Debug, Clone, PartialEq)]
pub struct DreamSkipped(pub SpendStop);

impl std::fmt::Display for DreamSkipped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the dream cycle was skipped: {}", self.0)
    }
}

impl std::error::Error for DreamSkipped {}

/// Public alias for the dream report written by consolidation.
pub type DreamReport = DreamCycleReport;

/// Metrics from the pure knowledge-compression phase of a dream cycle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsolidationReport {
    /// Number of overlapping groups materialized as merged entries.
    pub merge_count: usize,
    /// Number of merged entries promoted above at least one source tier.
    pub promoted: usize,
    /// Number of entries processed by confidence decay.
    pub decayed: usize,
    /// Number of already-frozen dead entries permanently removed.
    pub gc_removed: usize,
    /// Wall-clock time spent in pure consolidation and maintenance.
    pub elapsed: Duration,
}

/// Configuration for the external agent used during consolidation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DreamAgentConfig {
    /// CLI command to invoke.
    pub command: String,
    /// Extra arguments for the CLI command.
    pub args: Vec<String>,
    /// Preferred model slug when the CLI supports one.
    pub model: Option<String>,
    /// Whether Claude should run in bare mode.
    pub bare_mode: bool,
    /// Claude reasoning effort.
    pub effort: String,
    /// Optional fallback model for Claude.
    pub fallback_model: Option<String>,
    /// Subprocess timeout in milliseconds.
    pub timeout_ms: u64,
    /// Environment variables passed through to the CLI.
    pub env: Vec<(String, String)>,
}

impl DreamAgentConfig {
    /// Build a dream review agent from local configuration.
    ///
    /// This is the **standalone binary boundary** fallback: it reads routing
    /// config directly from disk and constructs a subprocess agent without
    /// going through the shared model gateway. Production callers should
    /// prefer [`Self::build_agent_via_gateway`] so that routing, caching,
    /// budget, and telemetry participate in the normal observation pipeline.
    fn build_agent(&self, workdir: &Path) -> Result<DreamReviewAgent> {
        // Standalone config path: reads routing from disk without the shared
        // gateway. Production callers should prefer build_agent_via_gateway().
        let routing_config = roko_core::config::loader::load_config_unified(workdir)
            .with_context(|| format!("load routing config from {}", workdir.display()))?;
        let has_routing = !routing_config.providers.is_empty() || !routing_config.models.is_empty();

        if has_routing {
            let model = self
                .model
                .clone()
                .or_else(|| {
                    (!routing_config.agent.default_model.trim().is_empty())
                        .then(|| routing_config.agent.default_model.clone())
                })
                .ok_or_else(|| anyhow::anyhow!("dream review routing needs a configured model"))?;
            let agent = create_agent_for_model(
                &routing_config,
                &model,
                self.agent_options(workdir, self.args.clone(), format!("dream-review:{model}")),
            )
            .with_context(|| format!("create dream review agent for model {model}"))?;
            Ok(DreamReviewAgent::Agent {
                inner: agent,
                model,
            })
        } else {
            let model = if self.command == "claude" {
                self.model
                    .clone()
                    .unwrap_or_else(|| roko_core::defaults::MODEL_DEEP.to_string())
            } else {
                self.model.clone().unwrap_or_else(|| self.command.clone())
            };
            let mut synthesized_config = RokoConfig::default();
            synthesized_config.agent.command = Some(self.command.clone());
            synthesized_config.agent.default_model = model.clone();
            if self.command == "claude" {
                synthesized_config.agent.default_backend = "claude".to_string();
            } else if is_known_protocol_command(&self.command) {
                synthesized_config.agent.default_backend = self.command.clone();
            }

            let mut extra_args = self.args.clone();
            if let Some(fallback_model) = &self.fallback_model {
                extra_args.push("--fallback-model".to_string());
                extra_args.push(fallback_model.clone());
            }

            let agent = create_agent_for_model(
                &synthesized_config,
                &model,
                self.agent_options(workdir, extra_args, format!("dream-review:{model}")),
            )
            .with_context(|| format!("create dream review subprocess agent for model {model}"))?;
            Ok(DreamReviewAgent::Agent {
                inner: agent,
                model,
            })
        }
    }

    fn build_agent_via_gateway(
        &self,
        workdir: &Path,
        model_caller: Arc<dyn ModelCaller>,
    ) -> Result<DreamReviewAgent> {
        let model = self.gateway_model(workdir)?;
        Ok(DreamReviewAgent::Gateway {
            name: format!("dream-review:{model}"),
            model,
            model_caller,
        })
    }

    fn gateway_model(&self, workdir: &Path) -> Result<String> {
        if let Some(model) = self.model.clone().filter(|model| !model.trim().is_empty()) {
            return Ok(model);
        }

        let routing_config = roko_core::config::loader::load_config_unified(workdir)
            .with_context(|| format!("load routing config from {}", workdir.display()))?;
        if !routing_config.agent.default_model.trim().is_empty() {
            return Ok(routing_config.agent.default_model);
        }

        if self.command == "claude" {
            Ok(roko_core::defaults::MODEL_DEEP.to_string())
        } else {
            Ok(self.command.clone())
        }
    }

    fn agent_options(&self, workdir: &Path, extra_args: Vec<String>, name: String) -> AgentOptions {
        AgentOptions {
            safety_layer: None,
            temperament: None,
            command: Some(self.command.clone()),
            timeout_ms: Some(self.timeout_ms),
            system_prompt: None,
            input_messages: Vec::new(),
            cached_content: None,
            tools: None,
            agent_contract: None,
            mcp_config: None,
            immune_root: Some(workdir.to_path_buf()),
            working_dir: Some(workdir.to_path_buf()),
            provider_semaphores: None,
            env: self.env.clone(),
            env_passthrough: Vec::new(),
            tool_timeout: None,
            tool_timeout_max: None,
            essential_tools: Vec::new(),
            extra_args,
            effort: Some(self.effort.clone()),
            bare_mode: self.bare_mode,
            dangerously_skip_permissions: false,
            name,
            pre_discovered_mcp_tools: None,
            pre_discovered_mcp_runtime: None,
            pre_discovered_local_tools: None,
            local_tool_mcp_servers: None,
            rate_limiter: None,
            gemini_safety_settings: Vec::new(),
            cancel_token: None,
            tool_audit: None,
            trace_sink: None,
            metrics_sink: None,
            tool_correlation: None,
            provenance_sink: None,
            max_turns: None,
            live_output: None,
            thinking: None,
            data_llm: None,
            turn_budget: None,
            hand_off_check: None,
            max_budget_usd: None,
            pricing: roko_core::pricing_snapshot::PricingConfig::default(),
        }
    }
}

/// Scheduler and agent settings used by the runner and daemon loop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DreamLoopConfig {
    /// Whether automatic dreaming is enabled.
    pub auto_dream: bool,
    /// Idle threshold in minutes before a dream may run.
    pub idle_threshold_mins: u64,
    /// Minimum number of new episodes required before dreaming.
    pub min_episodes_for_dream: usize,
    /// Automatic scheduling controls. The top-level `auto_dream` and
    /// `idle_threshold_mins` fields remain the compatibility authority for
    /// enablement and idle cadence.
    #[serde(default)]
    pub schedule: DreamSchedulePolicy,
    /// Agent backend used to review the dream batch.
    pub agent: DreamAgentConfig,
}

impl DreamLoopConfig {
    /// Resolve the effective scheduling policy while preserving the original
    /// top-level daemon configuration fields as the compatibility authority.
    #[must_use]
    pub fn effective_schedule(&self) -> DreamSchedulePolicy {
        let mut schedule = self.schedule.clone();
        schedule.enabled = self.auto_dream && schedule.enabled;
        schedule.idle_threshold_mins = self.idle_threshold_mins;
        schedule
    }
}

/// Backwards-compatible config alias for callers that want a shorter name.
pub type DreamConfig = DreamLoopConfig;

/// Budget consumed by dream replay and consolidation.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DreamBudget {
    /// Maximum replay tokens allowed.
    pub max_tokens: u64,
    /// Maximum dollar cost allowed.
    pub max_cost_usd: f64,
    /// Maximum wall-clock duration allowed, in seconds.
    pub max_duration_secs: u64,
    /// Tokens consumed so far.
    pub consumed_tokens: u64,
    /// Dollar cost consumed so far.
    pub consumed_cost_usd: f64,
    /// Wall-clock seconds consumed so far.
    pub consumed_duration_secs: u64,
}

impl Default for DreamBudget {
    fn default() -> Self {
        Self {
            max_tokens: u64::MAX,
            max_cost_usd: f64::MAX,
            max_duration_secs: u64::MAX,
            consumed_tokens: 0,
            consumed_cost_usd: 0.0,
            consumed_duration_secs: 0,
        }
    }
}

impl DreamBudget {
    /// Consume the accounting for a single episode.
    pub fn consume_episode(&mut self, episode: &Episode) {
        let usage_tokens = episode
            .usage
            .input_tokens
            .saturating_add(episode.usage.output_tokens);
        let tokens = episode.tokens_used.max(usage_tokens);
        self.consumed_tokens = self.consumed_tokens.saturating_add(tokens);
        self.consumed_cost_usd += episode.usage.cost_usd;
        self.consumed_duration_secs = self
            .consumed_duration_secs
            .saturating_add(episode.duration_secs.max(0.0).round() as u64);
    }

    /// Remaining budget fraction across all axes.
    #[must_use]
    pub fn remaining_fraction(self) -> f64 {
        let token_fraction = remaining_fraction(self.consumed_tokens, self.max_tokens);
        let cost_fraction = remaining_fraction_f64(self.consumed_cost_usd, self.max_cost_usd);
        let duration_fraction =
            remaining_fraction(self.consumed_duration_secs, self.max_duration_secs);
        token_fraction.min(cost_fraction).min(duration_fraction)
    }

    /// Whether the budget is exhausted on any axis.
    #[must_use]
    pub fn exhausted(self) -> bool {
        self.consumed_tokens >= self.max_tokens
            || self.consumed_cost_usd >= self.max_cost_usd
            || self.consumed_duration_secs >= self.max_duration_secs
    }
}

/// Dream scheduling trigger kinds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DreamTrigger {
    /// Idle gap between task dispatches.
    Idle,
    /// Cron-like schedule.
    Scheduled,
    /// Manual command invocation.
    Manual,
    /// Accumulated episode count since last dream.
    EpisodeCount,
    /// Bus-reactive trigger from a high-value signal (DREAM-09).
    BusPulse {
        /// Hash or ID of the signal that triggered the dream.
        #[serde(default, alias = "engram_hash")]
        signal_hash: String,
    },
    /// Coordination pattern trigger (INT-19): conductor compound patterns
    /// trigger dream consolidation so the system can process and learn from
    /// the detected coordination issues.
    CoordinationPattern {
        /// Name of the compound pattern that triggered the dream.
        #[serde(default)]
        pattern_name: String,
        /// Watchers that contributed to the pattern detection.
        #[serde(default)]
        contributing_watchers: Vec<String>,
    },
}

impl DreamTrigger {
    /// Stable lowercase label.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Scheduled => "scheduled",
            Self::Manual => "manual",
            Self::EpisodeCount => "episode_count",
            Self::BusPulse { .. } => "bus_pulse",
            Self::CoordinationPattern { .. } => "coordination_pattern",
        }
    }
}

/// Policy for checking dream eligibility after a plan completes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanCompletionTriggerPolicy {
    /// Minimum new episodes since the latest dream report.
    pub min_episodes: usize,
    /// Minimum elapsed time since the latest dream report, in seconds.
    pub min_elapsed_secs: u64,
    /// Whether callers should run consolidation synchronously.
    pub synchronous: bool,
}

impl Default for PlanCompletionTriggerPolicy {
    fn default() -> Self {
        Self {
            min_episodes: 5,
            min_elapsed_secs: 900,
            synchronous: false,
        }
    }
}

impl PlanCompletionTriggerPolicy {
    /// Return a dream trigger when the observed plan-completion state is
    /// eligible for consolidation.
    #[must_use]
    pub fn should_trigger(
        &self,
        episodes_since_last_dream: usize,
        seconds_since_last_dream: u64,
    ) -> Option<DreamTrigger> {
        if self.min_episodes > 0 && episodes_since_last_dream >= self.min_episodes {
            return Some(DreamTrigger::EpisodeCount);
        }
        if seconds_since_last_dream >= self.min_elapsed_secs && episodes_since_last_dream >= 2 {
            return Some(DreamTrigger::Idle);
        }
        None
    }
}

/// Criteria for determining whether a signal is "dream-worthy" (DREAM-09).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BusPulseTriggerConfig {
    /// Minimum signal score to trigger a dream (default 0.7).
    pub min_score: f64,
    /// Minimum interval between bus-triggered dreams (default 30 minutes).
    pub min_interval_secs: u64,
    /// Signal kinds that can trigger dreams.
    pub trigger_kinds: Vec<String>,
}

impl Default for BusPulseTriggerConfig {
    fn default() -> Self {
        Self {
            min_score: 0.7,
            min_interval_secs: 1800,
            trigger_kinds: vec![
                "gate_verdict".to_string(),
                "episode_complete".to_string(),
                "knowledge_ingested".to_string(),
            ],
        }
    }
}

impl BusPulseTriggerConfig {
    /// Check if a signal with the given score and kind qualifies as dream-worthy.
    #[must_use]
    pub fn is_dream_worthy(&self, score: f64, kind: &str) -> bool {
        score >= self.min_score
            && self
                .trigger_kinds
                .iter()
                .any(|k| k.eq_ignore_ascii_case(kind))
    }
}

/// Scheduling policy for when dream cycles may fire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DreamSchedulePolicy {
    /// Whether automatic dreaming is enabled.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Idle threshold in minutes.
    #[serde(default = "default_idle_threshold_mins")]
    pub idle_threshold_mins: u64,
    /// Optional cron expression for scheduled dreaming.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_cron: Option<String>,
    /// Whether manual triggering is permitted.
    #[serde(default = "default_true")]
    pub manual_enabled: bool,
    /// Factor applied when dream output quality is high.
    #[serde(default = "default_quality_gain")]
    pub quality_gain: f64,
    /// Factor applied when dream output quality is low.
    #[serde(default = "default_quality_penalty")]
    pub quality_penalty: f64,
    /// Episode count threshold: trigger after N new episodes since last dream.
    /// Zero disables this trigger.
    #[serde(default)]
    pub episode_count_trigger: usize,
}

impl Default for DreamSchedulePolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            idle_threshold_mins: 15,
            scheduled_cron: None,
            manual_enabled: true,
            quality_gain: 0.75,
            quality_penalty: 1.25,
            episode_count_trigger: 0,
        }
    }
}

impl DreamSchedulePolicy {
    /// Validate values that would otherwise turn a configured trigger into a
    /// silent no-op or produce an invalid adaptive delay.
    ///
    /// # Errors
    ///
    /// Returns an error for an empty/invalid cron expression or non-positive,
    /// non-finite quality multipliers.
    pub fn validate(&self) -> Result<()> {
        if !self.quality_gain.is_finite() || self.quality_gain <= 0.0 {
            bail!("dream schedule quality_gain must be finite and greater than zero");
        }
        if !self.quality_penalty.is_finite() || self.quality_penalty <= 0.0 {
            bail!("dream schedule quality_penalty must be finite and greater than zero");
        }
        if let Some(expression) = self.scheduled_cron.as_deref() {
            let expression = expression.trim();
            if expression.is_empty() {
                bail!("dream schedule scheduled_cron must not be empty");
            }
            Schedule::from_str(expression).with_context(|| {
                format!("invalid dream schedule cron expression {expression:?}")
            })?;
        }
        Ok(())
    }

    /// Return the next configured cron instant strictly after `now`.
    #[must_use]
    pub fn next_cron_at(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let expression = self.scheduled_cron.as_ref()?.trim();
        if expression.is_empty() {
            return None;
        }
        Schedule::from_str(expression).ok()?.after(&now).next()
    }

    /// Return the adapted idle delay for the current dream quality.
    #[must_use]
    pub fn idle_delay(
        &self,
        report: Option<&DreamReport>,
        budget: Option<&DreamBudget>,
    ) -> Duration {
        let mut multiplier = 1.0;
        if let Some(report) = report {
            let quality = dream_quality_score(report);
            if quality >= 1.5 {
                multiplier *= self.quality_gain;
            } else if quality <= 0.5 {
                multiplier *= self.quality_penalty;
            }
        }
        if let Some(budget) = budget
            && budget.remaining_fraction() < 0.20
        {
            multiplier *= self.quality_penalty;
        }
        let minutes = (self.idle_threshold_mins as f64 * multiplier)
            .max(1.0)
            .round() as u64;
        Duration::from_secs(minutes.saturating_mul(60))
    }

    /// Return the next cron fire delay, if a cron expression is configured.
    #[must_use]
    pub fn cron_delay(&self, now: DateTime<Utc>) -> Option<Duration> {
        let next = self.next_cron_at(now)?;
        (next - now).to_std().ok()
    }

    /// Determine whether a trigger kind is allowed under the current policy.
    #[must_use]
    pub fn allows(&self, trigger: &DreamTrigger) -> bool {
        match trigger {
            DreamTrigger::Idle | DreamTrigger::Scheduled => self.enabled,
            DreamTrigger::Manual => self.manual_enabled,
            DreamTrigger::EpisodeCount => self.enabled && self.episode_count_trigger > 0,
            DreamTrigger::BusPulse { .. } => self.enabled,
            // INT-19: coordination patterns always allowed when dreams are enabled.
            DreamTrigger::CoordinationPattern { .. } => self.enabled,
        }
    }

    /// Resolve the next delay for a specific trigger type.
    #[must_use]
    pub fn trigger_delay(
        &self,
        trigger: &DreamTrigger,
        report: Option<&DreamReport>,
        budget: Option<&DreamBudget>,
        now: DateTime<Utc>,
    ) -> Option<Duration> {
        if !self.allows(trigger) {
            return None;
        }
        match trigger {
            DreamTrigger::Idle => Some(self.idle_delay(report, budget)),
            DreamTrigger::Scheduled => self.cron_delay(now),
            DreamTrigger::Manual => Some(Duration::ZERO),
            DreamTrigger::EpisodeCount => Some(Duration::ZERO),
            DreamTrigger::BusPulse { .. } => Some(Duration::ZERO),
            // INT-19: coordination pattern triggers fire immediately.
            DreamTrigger::CoordinationPattern { .. } => Some(Duration::ZERO),
        }
    }
}

/// Heartbeat cadence and delta-loop policy for daemon-friendly polling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DreamHeartbeatPolicy {
    /// How often a daemon should poll for heartbeat updates, in seconds.
    #[serde(default = "default_heartbeat_tick_secs")]
    pub tick_interval_secs: u64,
    /// Minimum age of the last consolidated dream before a delta loop may fire.
    #[serde(default = "default_delta_interval_mins")]
    pub delta_interval_mins: u64,
    /// Minimum idle window before active plan work is considered quiescent.
    #[serde(default = "default_idle_grace_mins")]
    pub idle_grace_mins: u64,
}

impl Default for DreamHeartbeatPolicy {
    fn default() -> Self {
        Self {
            tick_interval_secs: default_heartbeat_tick_secs(),
            delta_interval_mins: default_delta_interval_mins(),
            idle_grace_mins: default_idle_grace_mins(),
        }
    }
}

/// Runtime snapshot describing whether the dreams-side heartbeat may fire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DreamHeartbeatReport {
    /// Cutoff used to decide which episodes are recent enough to matter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processed_through: Option<DateTime<Utc>>,
    /// Number of recent episodes seen after the cutoff.
    pub recent_episode_count: usize,
    /// Timestamp of the most recent episode in the active window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_episode_at: Option<DateTime<Utc>>,
    /// Timestamp of the most recent consolidated dream run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_dream_at: Option<DateTime<Utc>>,
    /// Heartbeat polling interval, in seconds.
    pub heartbeat_due_in_secs: u64,
    /// Delta-loop interval, in minutes.
    pub delta_interval_mins: u64,
    /// Idle grace period, in minutes.
    pub idle_grace_mins: u64,
    /// Whether enough fresh episodes exist to justify a delta pass.
    pub enough_recent_episodes: bool,
    /// Whether the plan still looks active enough to suppress delta.
    pub paused_for_active_plan: bool,
    /// Idle age of the most recent episode, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_for_secs: Option<u64>,
    /// Delay until the next delta loop is due, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_due_in_secs: Option<u64>,
    /// Whether the delta loop is immediately runnable.
    pub delta_ready: bool,
}

/// Settings for intensive dream mode: longer, more thorough cycles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IntensiveMode {
    /// Whether intensive mode is currently active.
    #[serde(default)]
    pub active: bool,
    /// Replay iteration multiplier (applied to default replay count).
    #[serde(default = "default_intensive_replay_multiplier")]
    pub replay_multiplier: u32,
    /// Maximum counterfactual exploration depth (deeper = more thorough).
    #[serde(default = "default_intensive_counterfactual_depth")]
    pub counterfactual_depth: usize,
    /// Threat rehearsal scenario limit (0 = use default).
    #[serde(default = "default_intensive_rehearsal_limit")]
    pub rehearsal_limit: usize,
    /// Episode backlog high-water mark: trigger intensive mode when
    /// unreplayed episodes exceed this count (default 50).
    #[serde(default = "default_backlog_high_water")]
    pub backlog_high_water: usize,
    /// Episode backlog low-water mark: exit intensive mode when
    /// unreplayed episodes drop below this count (default 20).
    #[serde(default = "default_backlog_low_water")]
    pub backlog_low_water: usize,
}

impl Default for IntensiveMode {
    fn default() -> Self {
        Self {
            active: false,
            replay_multiplier: default_intensive_replay_multiplier(),
            counterfactual_depth: default_intensive_counterfactual_depth(),
            rehearsal_limit: default_intensive_rehearsal_limit(),
            backlog_high_water: default_backlog_high_water(),
            backlog_low_water: default_backlog_low_water(),
        }
    }
}

impl IntensiveMode {
    /// Check if intensive mode should activate based on episode backlog.
    ///
    /// Returns the adjusted `max_episodes` if intensive, otherwise `None`.
    #[must_use]
    pub fn check_activation(&self, unreplayed_count: usize, default_max: usize) -> Option<usize> {
        if unreplayed_count >= self.backlog_high_water {
            Some(
                default_max
                    .saturating_mul(self.replay_multiplier as usize)
                    .max(default_max),
            )
        } else {
            None
        }
    }

    /// Check if intensive mode should deactivate.
    #[must_use]
    pub fn should_deactivate(&self, unreplayed_count: usize) -> bool {
        unreplayed_count < self.backlog_low_water
    }
}

/// Combined runtime controls for replay, budgeting, and scheduling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DreamRuntimeControls {
    /// Replay planner configuration.
    #[serde(default)]
    pub replay: DreamReplayPolicy,
    /// Optional offline consolidation budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<DreamBudget>,
    /// Scheduling policy.
    #[serde(default)]
    pub schedule: DreamSchedulePolicy,
    /// Heartbeat cadence and delta-loop policy.
    #[serde(default)]
    pub heartbeat: DreamHeartbeatPolicy,
    /// Creativity mode used for REM imagination.
    #[serde(default)]
    pub imagination_mode: ImaginationMode,
    /// Whether to emit threat warnings from repeated failures.
    #[serde(default = "default_true")]
    pub threat_simulation: bool,
    /// Minimum severity required before a threat becomes a warning entry.
    #[serde(default = "default_threat_floor")]
    pub threat_severity_floor: f64,
    /// Intensive mode settings for deeper dream cycles.
    #[serde(default)]
    pub intensive: IntensiveMode,
}

impl Default for DreamRuntimeControls {
    fn default() -> Self {
        Self {
            replay: DreamReplayPolicy::default(),
            budget: None,
            schedule: DreamSchedulePolicy::default(),
            heartbeat: DreamHeartbeatPolicy::default(),
            imagination_mode: ImaginationMode::default(),
            threat_simulation: true,
            threat_severity_floor: 0.20,
            intensive: IntensiveMode::default(),
        }
    }
}

impl DreamRuntimeControls {
    /// Summarize the current heartbeat and delta-loop readiness.
    #[must_use]
    pub fn heartbeat_report(
        &self,
        episodes: &[Episode],
        processed_through: Option<DateTime<Utc>>,
        last_dream_at: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
        min_recent_episodes: usize,
    ) -> DreamHeartbeatReport {
        let recent_episodes: Vec<&Episode> = episodes
            .iter()
            .filter(|episode| processed_through.is_none_or(|ts| episode.timestamp > ts))
            .collect();
        let recent_episode_count = recent_episodes.len();
        let latest_episode_at = recent_episodes
            .iter()
            .map(|episode| episode.timestamp.clone())
            .max();
        let idle_for_secs =
            latest_episode_at.map(|ts| now.signed_duration_since(ts).num_seconds().max(0) as u64);
        let enough_recent_episodes = recent_episode_count >= min_recent_episodes;
        let paused_for_active_plan = idle_for_secs
            .is_some_and(|secs| secs < self.heartbeat.idle_grace_mins.saturating_mul(60));
        let delta_due_in_secs = if enough_recent_episodes && !paused_for_active_plan {
            last_dream_at.map(|last_dream_at| {
                let delta_ready_at = last_dream_at
                    + chrono::Duration::minutes(self.heartbeat.delta_interval_mins as i64);
                if delta_ready_at <= now {
                    0
                } else {
                    delta_ready_at
                        .signed_duration_since(now)
                        .num_seconds()
                        .max(0) as u64
                }
            })
        } else {
            None
        };

        DreamHeartbeatReport {
            processed_through,
            recent_episode_count,
            latest_episode_at,
            last_dream_at,
            heartbeat_due_in_secs: self.heartbeat.tick_interval_secs.max(1),
            delta_interval_mins: self.heartbeat.delta_interval_mins.max(1),
            idle_grace_mins: self.heartbeat.idle_grace_mins.max(1),
            enough_recent_episodes,
            paused_for_active_plan,
            idle_for_secs,
            delta_due_in_secs,
            delta_ready: delta_due_in_secs == Some(0),
        }
    }
}

/// Public facade for dream replay, consolidation, and scheduling.
#[derive(Clone)]
pub struct DreamRunner {
    workdir: PathBuf,
    config: DreamLoopConfig,
    controls: DreamRuntimeControls,
    model_caller: Option<Arc<dyn ModelCaller>>,
    /// Optional current affect state for modulating replay selection (P1-33).
    affect_pad: Option<roko_core::affect::PadVector>,
}

impl std::fmt::Debug for DreamRunner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DreamRunner")
            .field("workdir", &self.workdir)
            .field("config", &self.config)
            .field("controls", &self.controls)
            .field("model_caller", &self.model_caller.is_some())
            .finish()
    }
}

impl DreamRunner {
    /// Construct a dream runner for a working directory.
    #[must_use]
    pub fn new(workdir: impl Into<PathBuf>, config: DreamLoopConfig) -> Self {
        let controls = DreamRuntimeControls {
            schedule: config.effective_schedule(),
            ..DreamRuntimeControls::default()
        };
        Self {
            workdir: workdir.into(),
            config,
            controls,
            model_caller: None,
            affect_pad: None,
        }
    }

    /// Construct a dream runner with explicit runtime controls.
    #[must_use]
    pub fn with_controls(
        workdir: impl Into<PathBuf>,
        config: DreamLoopConfig,
        controls: DreamRuntimeControls,
    ) -> Self {
        Self {
            workdir: workdir.into(),
            config,
            controls,
            model_caller: None,
            affect_pad: None,
        }
    }

    /// Construct a dream runner that dispatches review inference through the gateway.
    #[must_use]
    pub fn with_model_caller(mut self, model_caller: Arc<dyn ModelCaller>) -> Self {
        self.model_caller = Some(model_caller);
        self
    }

    /// Set the current affect state for affect-modulated replay (P1-33).
    ///
    /// When set, `plan_replay` will preferentially select high-affect episodes.
    #[must_use]
    pub fn with_affect(mut self, pad: roko_core::affect::PadVector) -> Self {
        self.affect_pad = Some(pad);
        self
    }

    /// Replay the supplied episodes into durable insights without mutating the
    /// workspace. Only attempts with a learning label (S01 §4.1) replay,
    /// each counted as its label says.
    ///
    /// # Errors
    ///
    /// This method is currently infallible and always returns `Ok`.
    #[allow(clippy::needless_pass_by_value)]
    #[must_use]
    pub fn replay_insights(&self, episodes: &[Episode]) -> Result<Vec<Insight>> {
        let episodes = learnable_episodes(episodes.iter().cloned());
        let replay = self.plan_replay(&episodes);
        let progression = NeuroTierProgression::default();
        let report = progression.analyze(&replay.episodes);
        Ok(report.insights)
    }

    /// Select a replay batch using the configured NREM mode.
    ///
    /// When an affect PAD vector has been set via [`with_affect`](Self::with_affect),
    /// high-affect episodes are preferentially replayed (P1-33).
    #[must_use]
    pub fn plan_replay(&self, episodes: &[Episode]) -> DreamReplayBatch {
        select_replay_episodes_with_affect(
            episodes,
            &self.controls.replay,
            Utc::now(),
            self.affect_pad.as_ref(),
        )
    }

    /// Select a replay batch with optional affect modulation (P1-33).
    ///
    /// When `emotional_context` is `Some`, high-affect episodes are
    /// preferentially replayed: negative pleasure biases toward failure
    /// episodes, and high arousal increases the replay batch size.
    #[must_use]
    pub fn plan_replay_with_affect(
        &self,
        episodes: &[Episode],
        emotional_context: Option<&roko_core::affect::PadVector>,
    ) -> DreamReplayBatch {
        select_replay_episodes_with_affect(
            episodes,
            &self.controls.replay,
            Utc::now(),
            emotional_context,
        )
    }

    /// Load the latest persisted dream report from `.roko/dreams/`.
    ///
    /// # Errors
    ///
    /// Returns an error if the report directory cannot be scanned, if the
    /// newest report cannot be read, or if the report contents are invalid
    /// JSON.
    pub fn latest_report(&self) -> Result<Option<DreamReport>> {
        load_latest_dream_report(&self.report_dir())
    }

    /// Summarize the current heartbeat and delta-loop status.
    ///
    /// # Errors
    ///
    /// Returns an error if the episode log cannot be read.
    pub fn heartbeat_report(&self) -> Result<DreamHeartbeatReport> {
        let episodes_path =
            roko_core::layout::RokoLayout::for_project(&self.workdir).episodes_path();
        let episodes = block_on(EpisodeLogger::read_all_lossy(&episodes_path))
            .with_context(|| format!("read episode log from {}", episodes_path.display()))?;
        let latest_report = self.latest_report()?;
        Ok(self.heartbeat_snapshot(&episodes, latest_report.as_ref(), Utc::now()))
    }

    /// Read-only preview of what a dream consolidation would process.
    ///
    /// Returns the heartbeat report without invoking any provider calls,
    /// writing knowledge, or modifying any state. Useful for `--dry-run`.
    pub fn dream_preview(&self) -> Result<DreamHeartbeatReport> {
        self.heartbeat_report()
    }

    /// Run a full dream consolidation cycle against the workspace, which
    /// `trigger` started: its journal entry records it.
    ///
    /// # Errors
    ///
    /// Returns an error if the underlying dream cycle fails while reading the
    /// episode log, synthesizing insights, writing knowledge, or producing the
    /// consolidated report, or if its journal entry cannot be written.
    pub fn consolidate_now(&mut self, trigger: DreamTrigger) -> Result<DreamReport> {
        block_on(self.consolidate_async(trigger))
    }

    /// Compress overlapping durable knowledge without invoking a model.
    pub fn consolidate(&self, store: &KnowledgeStore) -> Result<ConsolidationReport> {
        let started = std::time::Instant::now();
        let entries = store
            .read_all()?
            .into_iter()
            .filter(|entry| !entry.frozen)
            .collect::<Vec<_>>();
        let mut visited = HashSet::new();
        let mut merged_groups = Vec::new();

        for start in 0..entries.len() {
            if visited.contains(&start) {
                continue;
            }
            visited.insert(start);
            let mut queue = VecDeque::from([start]);
            let mut component = Vec::new();
            while let Some(index) = queue.pop_front() {
                component.push(index);
                for candidate in 0..entries.len() {
                    if visited.contains(&candidate)
                        || entries[candidate].kind != entries[index].kind
                        || shared_tag_count(&entries[index], &entries[candidate]) < 2
                    {
                        continue;
                    }
                    visited.insert(candidate);
                    queue.push_back(candidate);
                }
            }
            if component.len() >= 3 {
                merged_groups.push(component);
            }
        }

        let mut merge_count = 0;
        let mut promoted = 0;
        let mut sources_to_freeze = HashSet::new();
        for group in merged_groups {
            let members = group
                .iter()
                .map(|index| &entries[*index])
                .collect::<Vec<_>>();
            let merged = merge_knowledge_group(&members);
            let merged_id = merged.id.clone();
            let source_ids = members
                .iter()
                .map(|entry| entry.id.clone())
                .collect::<HashSet<_>>();
            let was_promoted = members
                .iter()
                .any(|entry| entry.tier.multiplier() < merged.tier.multiplier());
            if store.add_consolidated(merged)? {
                sources_to_freeze.extend(
                    source_ids
                        .into_iter()
                        .filter(|source_id| source_id != &merged_id),
                );
                merge_count += 1;
                promoted += usize::from(was_promoted);
            }
        }

        let decayed = store.decay()?;
        let _ = store.demurrage(0.005)?;
        let gc_removed = store.gc_with_freeze(DEFAULT_GC_MIN_CONFIDENCE)?;
        if !sources_to_freeze.is_empty() {
            store.update_entries(|entry| {
                if sources_to_freeze.contains(&entry.id) && !entry.frozen {
                    entry.freeze();
                    true
                } else {
                    false
                }
            })?;
        }
        Ok(ConsolidationReport {
            merge_count,
            promoted,
            decayed,
            gc_removed,
            elapsed: started.elapsed(),
        })
    }

    /// Return the next time a dream should fire, if auto-dreaming is enabled
    /// and enough new episodes have accumulated.
    pub fn schedule_next(&self) -> Option<Duration> {
        self.schedule()
    }

    /// Resolve the delay for a specific trigger kind.
    #[must_use]
    pub fn trigger_delay(&self, trigger: &DreamTrigger) -> Option<Duration> {
        if !self.config.auto_dream {
            return None;
        }
        let latest_report = self.latest_report().ok().flatten();
        self.controls.schedule.trigger_delay(
            trigger,
            latest_report.as_ref(),
            self.controls.budget.as_ref(),
            Utc::now(),
        )
    }

    fn report_dir(&self) -> PathBuf {
        roko_core::layout::RokoLayout::for_project(&self.workdir).dreams_dir()
    }

    /// P3-21: Rotate dream reports, keeping at most `max` files.
    ///
    /// Removes the oldest reports beyond the limit.
    pub fn rotate_dream_reports(&self, max: usize) -> std::io::Result<usize> {
        let dir = self.report_dir();
        if !dir.is_dir() {
            return Ok(0);
        }
        let mut files: Vec<(std::path::PathBuf, std::time::SystemTime)> = Vec::new();
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            if meta.is_file() {
                let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
                files.push((entry.path(), mtime));
            }
        }
        if files.len() <= max {
            return Ok(0);
        }
        files.sort_by_key(|(_, mtime)| *mtime);
        let to_remove = files.len() - max;
        let mut removed = 0;
        for (path, _) in files.into_iter().take(to_remove) {
            if std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    fn heartbeat_snapshot(
        &self,
        episodes: &[Episode],
        latest_report: Option<&DreamReport>,
        now: DateTime<Utc>,
    ) -> DreamHeartbeatReport {
        let processed_through = latest_report.and_then(|report| {
            report
                .processed_through
                .clone()
                .or(Some(report.started_at.clone()))
        });
        let last_dream_at = latest_report.map(|report| report.completed_at.clone());
        self.controls.heartbeat_report(
            episodes,
            processed_through,
            last_dream_at,
            now,
            self.config.min_episodes_for_dream,
        )
    }

    /// Run a full dream consolidation cycle asynchronously, which `trigger`
    /// started: its journal entry records it (bug-7257cb).
    ///
    /// This is the async entry point used by the CLI runner to avoid deadlocking
    /// when called from within a tokio runtime (i.e. via `tokio::spawn` rather than
    /// `spawn_blocking` + `block_on`).
    ///
    /// # Errors
    ///
    /// As [`Self::consolidate_now`], and [`DreamSkipped`] when the day's spend
    /// ceiling admits no review call: the cycle did not run.
    pub async fn consolidate_async(&mut self, trigger: DreamTrigger) -> Result<DreamReport> {
        let budget = roko_core::config::loader::load_config_unified(&self.workdir)
            .unwrap_or_default()
            .budget;
        if let Err(stop) = DailyCeiling::for_workspace(&self.workdir, &budget)
            .admit_async(Unlogged::default())
            .await
        {
            tracing::debug!(%stop, "the daily spend ceiling skips the dream cycle");
            return Err(DreamSkipped(stop).into());
        }
        let episodes_path =
            roko_core::layout::RokoLayout::for_project(&self.workdir).episodes_path();
        let episodes = Arc::new(EpisodeLogger::new(episodes_path.clone()));
        let knowledge = Arc::new(KnowledgeStore::for_workdir(&self.workdir));
        let playbooks_root =
            roko_core::layout::RokoLayout::for_project(&self.workdir).playbooks_dir();
        let playbooks = Arc::new(PlaybookStore::new(playbooks_root));
        let review_tokens = Arc::new(AtomicU64::new(0));
        let dispatcher: Arc<dyn AgentDispatcher> = Arc::new(TokenCountingDispatcher {
            inner: build_dream_review_dispatcher_with_model_caller(
                &self.workdir,
                &self.config.agent,
                self.model_caller.clone(),
            )?,
            tokens: Arc::clone(&review_tokens),
        });

        // ── DREAM-06: Check episode backlog for intensive mode ──────
        let all_episodes = EpisodeLogger::read_all_lossy(&episodes_path)
            .await
            .unwrap_or_default();
        let latest_report = self.latest_report().ok().flatten();
        let unreplayed_count = match &latest_report {
            Some(report) => all_episodes
                .iter()
                .filter(|ep| {
                    report
                        .processed_through
                        .is_none_or(|cutoff| ep.timestamp > cutoff)
                })
                .count(),
            None => all_episodes.len(),
        };

        let intensive_active = self
            .controls
            .intensive
            .check_activation(unreplayed_count, self.controls.replay.max_episodes)
            .is_some();

        if intensive_active {
            self.controls.intensive.active = true;
            // Double max_episodes during intensive mode
            self.controls.replay.max_episodes = self
                .controls
                .replay
                .max_episodes
                .saturating_mul(self.controls.intensive.replay_multiplier as usize);
        }

        let consolidation_store = Arc::clone(&knowledge);
        let mut cycle = DreamCycle::new(episodes, knowledge, playbooks, dispatcher);
        cycle.configure_threats(
            self.controls.threat_simulation,
            self.controls.threat_severity_floor,
        );
        let mut report = cycle.run_budgeted(&mut self.controls.budget).await?;
        let consolidation = Self::consolidate(self, &consolidation_store)?;
        report.knowledge_entries_written = report
            .knowledge_entries_written
            .saturating_add(consolidation.merge_count);
        report.performance_notes.push(format!(
            "Knowledge consolidation merged {}, promoted {}, decayed {}, and removed {} entries in {:?}.",
            consolidation.merge_count,
            consolidation.promoted,
            consolidation.decayed,
            consolidation.gc_removed,
            consolidation.elapsed
        ));

        // Mark intensive mode in the report.
        report.intensive_mode_active = intensive_active;

        // Check whether to deactivate intensive mode.
        if intensive_active
            && self
                .controls
                .intensive
                .should_deactivate(unreplayed_count.saturating_sub(report.processed_episodes))
        {
            self.controls.intensive.active = false;
        }

        // ── DREAM-14: Persist dream cycle report as journal entry ────
        let spent = review_tokens.load(Ordering::Relaxed);
        self.persist_journal_entry(&report, trigger, &consolidation, spent)
            .context("record the dream in its journal")?;

        Ok(report)
    }

    /// Append the journal entry of the dream cycle `report` (DREAM-14), which
    /// `trigger` started, whose review calls spent `review_tokens` tokens and
    /// whose knowledge compression `consolidation` reports.
    ///
    /// It records what the cycle measured (bug-7257cb). The cycle does not
    /// time its REM pass apart from its replay, whose review calls take its
    /// time (the REM templates run in well under a second), so
    /// `nrem_duration_secs` is the whole cycle's and `rem_duration_secs` 0;
    /// and a cycle refutes no hypothesis and detects no nightmare, so those
    /// counts are 0.
    ///
    /// # Errors
    ///
    /// Returns the error of the journal's append.
    fn persist_journal_entry(
        &self,
        report: &DreamReport,
        trigger: DreamTrigger,
        consolidation: &ConsolidationReport,
        review_tokens: u64,
    ) -> std::io::Result<()> {
        let mut journal = DreamJournal::standard(&self.workdir);
        let entry = DreamJournalEntry {
            cycle_id: format!("dream-{}", report.started_at.timestamp_millis()),
            agent_id: self.config.agent.command.clone(),
            cycle_start: report.started_at,
            cycle_end: report.completed_at,
            trigger,
            nrem_duration_secs: {
                let diff = report.completed_at - report.started_at;
                diff.num_seconds().max(0) as u64
            },
            rem_duration_secs: 0,
            consolidation_duration_secs: consolidation.elapsed.as_secs(),
            hypotheses_generated: report.strategy_hypotheses.len(),
            hypotheses_staged: report
                .staging_buffer_stats
                .as_ref()
                .map(|s| s.total_entries)
                .unwrap_or(0),
            hypotheses_promoted: report
                .staging_buffer_stats
                .as_ref()
                .map(|s| s.promoted_this_cycle)
                .unwrap_or(0),
            hypotheses_refuted: 0,
            nightmares_detected: 0,
            human_review_required: false,
            hypothesis_diversity: hypothesis_diversity(&report.strategy_hypotheses),
            total_tokens: review_tokens,
            early_termination: report
                .performance_notes
                .iter()
                .any(|n| n.contains("budget exhausted")),
            early_termination_reason: report
                .performance_notes
                .iter()
                .find(|n| n.contains("budget exhausted"))
                .cloned(),
        };
        journal.append(&entry)
    }
}

/// The review agent a dream's cycle asks, counting the tokens its calls
/// spend (input and output, as their providers report them), which the
/// dream's journal entry records (bug-7257cb).
struct TokenCountingDispatcher {
    inner: Arc<dyn AgentDispatcher>,
    tokens: Arc<AtomicU64>,
}

#[async_trait]
impl AgentDispatcher for TokenCountingDispatcher {
    async fn dispatch(&self, input: &Signal, ctx: &RokoContext) -> AgentResult {
        let result = self.inner.dispatch(input, ctx).await;
        let spent = u64::from(result.usage.input_tokens) + u64::from(result.usage.output_tokens);
        self.tokens.fetch_add(spent, Ordering::Relaxed);
        result
    }
}

/// The mean pairwise diversity of `hypotheses`: one less the similarity of
/// their texts' HDC fingerprints, over every pair; 0 for fewer than two.
fn hypothesis_diversity(hypotheses: &[KnowledgeEntry]) -> f64 {
    let fingerprints: Vec<_> = hypotheses
        .iter()
        .map(|hypothesis| roko_primitives::hdc::text_fingerprint(&hypothesis.content))
        .collect();
    let (mut total, mut pairs) = (0.0_f64, 0_u32);
    for (index, left) in fingerprints.iter().enumerate() {
        for right in &fingerprints[index + 1..] {
            total += 1.0 - f64::from(left.similarity(right));
            pairs += 1;
        }
    }
    if pairs == 0 {
        0.0
    } else {
        total / f64::from(pairs)
    }
}

impl Default for DreamRunner {
    fn default() -> Self {
        Self::new(
            PathBuf::from("."),
            DreamLoopConfig {
                auto_dream: true,
                idle_threshold_mins: 15,
                min_episodes_for_dream: 5,
                schedule: DreamSchedulePolicy::default(),
                agent: DreamAgentConfig {
                    command: "cat".to_string(),
                    args: Vec::new(),
                    model: None,
                    bare_mode: true,
                    effort: "medium".to_string(),
                    fallback_model: None,
                    timeout_ms: roko_core::config::timeouts::DEFAULT_AGENT_TIMEOUT_MS,
                    env: Vec::new(),
                },
            },
        )
    }
}

/// Trait for dream engines that can replay, consolidate, and schedule.
pub trait DreamEngine {
    /// Replay a batch of episodes into insights.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`DreamRunner::replay_insights`].
    fn replay(&mut self, episodes: &[Episode]) -> Result<Vec<Insight>>;
    /// Consolidate the workspace into a persisted dream report, for a dream
    /// `trigger` started.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`DreamRunner::consolidate_now`].
    fn consolidate(&mut self, trigger: DreamTrigger) -> Result<DreamReport>;
    /// Schedule the next dream fire time.
    fn schedule(&self) -> Option<Duration>;
}

impl DreamEngine for DreamRunner {
    fn replay(&mut self, episodes: &[Episode]) -> Result<Vec<Insight>> {
        self.replay_insights(episodes)
    }

    fn consolidate(&mut self, trigger: DreamTrigger) -> Result<DreamReport> {
        self.consolidate_now(trigger)
    }

    fn schedule(&self) -> Option<Duration> {
        if !self.config.auto_dream || !self.controls.schedule.enabled {
            return None;
        }
        if self
            .controls
            .budget
            .is_some_and(|budget| budget.exhausted())
        {
            return None;
        }

        let episodes_path =
            roko_core::layout::RokoLayout::for_project(&self.workdir).episodes_path();
        let episodes = block_on(EpisodeLogger::read_all_lossy(&episodes_path)).ok()?;
        let last_report = load_latest_dream_report(&self.report_dir()).ok().flatten();
        let now = Utc::now();
        let heartbeat = self.heartbeat_snapshot(&episodes, last_report.as_ref(), now);

        if !heartbeat.enough_recent_episodes {
            return None;
        }

        let latest_episode = heartbeat.latest_episode_at?;
        let idle_delay = self.controls.schedule.trigger_delay(
            &DreamTrigger::Idle,
            last_report.as_ref(),
            self.controls.budget.as_ref(),
            now,
        )?;
        let idle_fire_at = latest_episode + chrono::Duration::from_std(idle_delay).ok()?;
        let mut target = idle_fire_at;
        if let Some(cron_delay) = self.controls.schedule.trigger_delay(
            &DreamTrigger::Scheduled,
            last_report.as_ref(),
            self.controls.budget.as_ref(),
            now,
        ) {
            let cron_fire_at = now + chrono::Duration::from_std(cron_delay).ok()?;
            target = target.min(cron_fire_at);
        }
        if let Some(delta_delay) = heartbeat.delta_due_in_secs {
            let delta_fire_at = now + chrono::Duration::seconds(delta_delay as i64);
            target = target.min(delta_fire_at);
        }
        if target <= now {
            Some(Duration::ZERO)
        } else {
            (target - now).to_std().ok()
        }
    }
}

fn shared_tag_count(left: &KnowledgeEntry, right: &KnowledgeEntry) -> usize {
    let left = left
        .tags
        .iter()
        .map(|tag| tag.trim().to_ascii_lowercase())
        .filter(|tag| !tag.is_empty())
        .collect::<HashSet<_>>();
    right
        .tags
        .iter()
        .map(|tag| tag.trim().to_ascii_lowercase())
        .filter(|tag| !tag.is_empty() && left.contains(tag))
        .collect::<HashSet<_>>()
        .len()
}

fn merge_knowledge_group(entries: &[&KnowledgeEntry]) -> KnowledgeEntry {
    let kind = entries[0].kind;
    let contents = entries
        .iter()
        .map(|entry| entry.content.trim())
        .filter(|content| !content.is_empty())
        .map(ToOwned::to_owned)
        .collect::<BTreeSet<_>>();
    let content = contents.into_iter().collect::<Vec<_>>().join("\n\n");
    let tags = entries
        .iter()
        .flat_map(|entry| entry.tags.iter())
        .map(|tag| tag.trim().to_ascii_lowercase())
        .filter(|tag| !tag.is_empty())
        .chain(std::iter::once("dream:consolidated".to_string()))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let source_episodes = entries
        .iter()
        .flat_map(|entry| {
            entry
                .source_episodes
                .iter()
                .cloned()
                .chain(std::iter::once(entry.id.clone()))
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let confidence =
        entries.iter().map(|entry| entry.confidence).sum::<f64>() / entries.len() as f64;
    let highest_tier = entries
        .iter()
        .map(|entry| entry.tier)
        .max_by(|left, right| left.multiplier().total_cmp(&right.multiplier()))
        .unwrap_or(KnowledgeTier::Transient);
    let tier = match highest_tier {
        KnowledgeTier::Transient => KnowledgeTier::Working,
        KnowledgeTier::Working => KnowledgeTier::Consolidated,
        // An entry this binary makes never takes a tier it does not know.
        KnowledgeTier::Consolidated | KnowledgeTier::Unknown(_) => KnowledgeTier::Consolidated,
        KnowledgeTier::Persistent => KnowledgeTier::Persistent,
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    kind.as_str().hash(&mut hasher);
    content.hash(&mut hasher);
    tags.hash(&mut hasher);
    source_episodes.hash(&mut hasher);
    let created_at = Utc::now();
    let falsifier = matches!(
        kind,
        KnowledgeKind::Heuristic | KnowledgeKind::AntiKnowledge
    )
    .then(|| Falsifier {
        predicate: content.clone(),
        observations: 0,
        violations: 0,
        last_checked: created_at,
        active: true,
    });
    KnowledgeEntry {
        id: format!("dream_consolidated_{:016x}", hasher.finish()),
        kind,
        content,
        confidence,
        confidence_weight: if kind == KnowledgeKind::AntiKnowledge {
            -confidence
        } else {
            confidence
        },
        source_episodes,
        tags,
        created_at,
        half_life_days: kind.default_half_life_days(),
        tier,
        falsifier,
        ..KnowledgeEntry::default()
    }
}

fn dream_quality_score(report: &DreamReport) -> f64 {
    let cluster_count = report.clusters.len().max(1) as f64;
    let knowledge = report.knowledge_entries_written as f64;
    let playbooks = report.playbooks_created as f64 * 0.5;
    let hypotheses = report.strategy_hypotheses.len() as f64 * 0.25;
    let regressions = report.regressions_detected.len() as f64 * 0.35;
    ((knowledge + playbooks + hypotheses) / cluster_count - regressions).clamp(0.0, 5.0)
}

fn remaining_fraction(current: u64, maximum: u64) -> f64 {
    if maximum == 0 {
        return 0.0;
    }
    let used = current.min(maximum) as f64 / maximum as f64;
    (1.0 - used).clamp(0.0, 1.0)
}

fn remaining_fraction_f64(current: f64, maximum: f64) -> f64 {
    if maximum <= 0.0 {
        return 0.0;
    }
    let used = (current / maximum).clamp(0.0, 1.0);
    (1.0 - used).clamp(0.0, 1.0)
}

fn default_true() -> bool {
    true
}

fn default_idle_threshold_mins() -> u64 {
    15
}

fn default_quality_gain() -> f64 {
    0.75
}

fn default_quality_penalty() -> f64 {
    1.25
}

fn default_threat_floor() -> f64 {
    0.20
}

fn default_heartbeat_tick_secs() -> u64 {
    75
}

fn default_delta_interval_mins() -> u64 {
    60
}

fn default_idle_grace_mins() -> u64 {
    15
}

fn default_intensive_replay_multiplier() -> u32 {
    3
}

fn default_intensive_counterfactual_depth() -> usize {
    8
}

fn default_intensive_rehearsal_limit() -> usize {
    50
}

fn default_backlog_high_water() -> usize {
    50
}

fn default_backlog_low_water() -> usize {
    20
}

/// Load the latest persisted dream report from a report directory.
///
/// Returns `Ok(None)` when the directory has no report yet.
///
/// # Errors
///
/// Returns an error if the report directory cannot be scanned, if the newest
/// report cannot be read, or if the report contents are invalid JSON.
pub fn load_latest_dream_report(report_dir: &Path) -> Result<Option<DreamReport>> {
    let Some(path) = latest_dream_report_path(report_dir)? else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("read dream report {}", path.display()))?;
    let report: DreamReport = serde_json::from_str(&text)
        .with_context(|| format!("parse dream report {}", path.display()))?;
    Ok(Some(report))
}

fn latest_dream_report_path(report_dir: &Path) -> Result<Option<PathBuf>> {
    let Ok(entries) = std::fs::read_dir(report_dir) else {
        return Ok(None);
    };

    let mut latest: Option<(i64, PathBuf)> = None;
    for entry in entries {
        let entry = entry.with_context(|| format!("scan {}", report_dir.display()))?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let Some(ts) = stem.strip_prefix("dream-") else {
            continue;
        };
        let Ok(ts_ms) = ts.parse::<i64>() else {
            continue;
        };
        let should_replace = latest.as_ref().is_none_or(|(current, _)| ts_ms > *current);
        if should_replace {
            latest = Some((ts_ms, path));
        }
    }

    Ok(latest.map(|(_, path)| path))
}

fn block_on<F>(future: F) -> F::Output
where
    F: Future,
{
    // `tokio::task::block_in_place` parks the current async *worker* thread
    // while the closure runs, which is correct when called from a
    // `tokio::spawn` task on a multi-thread runtime.  However it **panics**
    // when called from a `tokio::task::spawn_blocking` task because
    // `spawn_blocking` threads are not async worker threads — they carry a
    // runtime handle but have no worker context to yield from.
    //
    // Call sites that run inside `spawn_blocking` must NOT call sync dream
    // APIs that ultimately invoke this helper with `block_in_place`.  Instead,
    // they should use `tokio::spawn` with `consolidate_async().await` — see
    // `roko-serve/src/routes/dream.rs` and `roko-acp/src/bridge_events/cost.rs`
    // for the corrected pattern.
    //
    // The remaining legitimate callers of `consolidate_now` are:
    //   - CLI `cmd_dream` (async, multi-thread runtime, worker thread) → block_in_place OK
    //   - no runtime context (e.g. integration tests)                  → build fresh runtime
    if tokio::runtime::Handle::try_current().is_ok() {
        tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(future))
    } else {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("create dream runtime");
        runtime.block_on(future)
    }
}

/// Build the dream review dispatcher from the configured agent backend.
///
/// # Errors
///
/// Returns an error if the routing config cannot be loaded, if a routed model
/// cannot be determined, or if the agent backend cannot be constructed.
pub fn build_dream_review_dispatcher(
    workdir: &Path,
    config: &DreamAgentConfig,
) -> Result<Arc<dyn AgentDispatcher>> {
    build_dream_review_dispatcher_with_model_caller(workdir, config, None)
}

/// Build the dream review dispatcher, preferring gateway-backed inference when supplied.
///
/// # Errors
///
/// Returns an error if the routing config cannot be loaded, if a routed model
/// cannot be determined, or if the agent backend cannot be constructed.
pub fn build_dream_review_dispatcher_with_model_caller(
    workdir: &Path,
    config: &DreamAgentConfig,
    model_caller: Option<Arc<dyn ModelCaller>>,
) -> Result<Arc<dyn AgentDispatcher>> {
    let agent = match model_caller {
        Some(model_caller) => config.build_agent_via_gateway(workdir, model_caller)?,
        None => config.build_agent(workdir)?,
    };
    Ok(Arc::new(DreamSpend::for_workspace(workdir, agent)))
}

/// The dream review agent held to the workspace's daily spend ceiling
/// (gap-48fca4): a review call the day admits no more of is not made, and
/// each call made writes its cost row, role [`DREAM_ROLE`].
struct DreamSpend {
    agent: DreamReviewAgent,
    provider: String,
    day: Arc<DailyCeiling>,
    costs: CostsLog,
}

impl DreamSpend {
    /// `agent` held to `workdir`'s `[budget] max_daily_usd`, its calls'
    /// rows in `workdir`'s costs log under its model's provider.
    fn for_workspace(workdir: &Path, agent: DreamReviewAgent) -> Self {
        let config = roko_core::config::loader::load_config_unified(workdir).unwrap_or_default();
        let provider = roko_core::agent::resolve_model(&config, agent.model())
            .profile
            .map(|profile| profile.provider)
            .filter(|provider| !provider.trim().is_empty())
            .unwrap_or_else(|| "unknown-provider".to_string());
        Self {
            agent,
            provider,
            day: DailyCeiling::for_workspace(workdir, &config.budget),
            costs: CostsLog::at(roko_core::layout::RokoLayout::for_project(workdir).costs_path()),
        }
    }
}

#[async_trait]
impl AgentDispatcher for DreamSpend {
    async fn dispatch(&self, input: &Signal, ctx: &RokoContext) -> AgentResult {
        if let Err(stop) = self.day.admit_async(Unlogged::default()).await {
            tracing::debug!(%stop, "the daily spend ceiling skips a dream review call");
            let output = input
                .derive(Kind::AgentOutput, Body::text(stop.to_string()))
                .provenance(Provenance::agent(self.agent.name()))
                .build();
            return AgentResult::fail(output);
        }
        let started = std::time::Instant::now();
        let result = self.agent.run(input, ctx).await;
        let usage = &result.usage;
        if usage.total_tokens() > 0 || usage.cache_read_tokens > 0 || usage.cost_usd > 0.0 {
            let record = CostRecord::of_call(
                DREAM_ROLE,
                self.agent.model(),
                &self.provider,
                usage,
                u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                result.success,
            );
            if let Err(error) = self.costs.append(&record).await {
                tracing::warn!(
                    path = %self.costs.path().display(),
                    %error,
                    "a dream review call's cost row was not written (best-effort)"
                );
            }
        }
        result
    }
}

/// Thin wrapper around the configured review agent used by dream consolidation.
enum DreamReviewAgent {
    Agent {
        inner: Box<dyn Agent>,
        model: String,
    },
    Gateway {
        model: String,
        model_caller: Arc<dyn ModelCaller>,
        name: String,
    },
}

impl DreamReviewAgent {
    /// The model the agent reviews with.
    fn model(&self) -> &str {
        match self {
            Self::Agent { model, .. } | Self::Gateway { model, .. } => model,
        }
    }
}

#[async_trait]
impl Agent for DreamReviewAgent {
    async fn run(&self, input: &Signal, ctx: &RokoContext) -> AgentResult {
        match self {
            Self::Agent { inner, .. } => inner.run(input, ctx).await,
            Self::Gateway {
                model,
                model_caller,
                name,
            } => {
                let prompt = match input.body.as_text() {
                    Ok(prompt) => prompt.to_string(),
                    Err(error) => {
                        let output = input
                            .derive(
                                Kind::AgentOutput,
                                Body::text(format!("dream review input was not text: {error}")),
                            )
                            .provenance(Provenance::agent(name))
                            .build();
                        return AgentResult::fail(output);
                    }
                };

                let request = ModelCallRequest {
                    model: model.clone(),
                    system: None,
                    messages: vec![ChatMessage {
                        role: MessageRole::User,
                        content: prompt,
                    }],
                    input_messages: Vec::new(),
                    max_tokens: None,
                    temperature: None,
                    role: Some("dream-review".to_string()),
                    caller: Some(caller::DREAMS.to_string()),
                    run_id: None,
                    prompt_section_ids: Vec::new(),
                    knowledge_ids: Vec::new(),
                    budget: None,
                    budget_remaining: None,
                    routing_hints: Vec::new(),
                    cache_policy: CachePolicy::Default,
                    tools: Vec::new(),
                    generation_settings: None,
                    mcp_config: None,
                    thinking: None,
                };

                match model_caller.call(request).await {
                    Ok(response) => {
                        let output = input
                            .derive(Kind::AgentOutput, Body::text(response.content))
                            .provenance(Provenance::agent(name))
                            .build();
                        let usage = roko_agent::Usage {
                            input_tokens: response.usage.input_tokens.min(u32::MAX as u64) as u32,
                            output_tokens: response.usage.output_tokens.min(u32::MAX as u64) as u32,
                            cache_read_tokens: 0,
                            cache_create_tokens: 0,
                            reasoning_tokens: 0,
                            cost_usd: response.usage.cost_usd as f32,
                            wall_ms: 0,
                        };
                        AgentResult::ok(output).with_usage(usage)
                    }
                    Err(error) => {
                        let output = input
                            .derive(Kind::AgentOutput, Body::text(error.to_string()))
                            .provenance(Provenance::agent(name))
                            .build();
                        AgentResult::fail(output)
                    }
                }
            }
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Agent { inner, .. } => inner.name(),
            Self::Gateway { name, .. } => name,
        }
    }

    fn supports_streaming(&self) -> bool {
        match self {
            Self::Agent { inner, .. } => inner.supports_streaming(),
            Self::Gateway { .. } => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roko_learn::episode_logger::Usage;
    use tempfile::TempDir;

    fn test_loop_config() -> DreamLoopConfig {
        DreamLoopConfig {
            auto_dream: true,
            idle_threshold_mins: 15,
            min_episodes_for_dream: 1,
            schedule: DreamSchedulePolicy::default(),
            agent: DreamAgentConfig {
                command: "cat".to_string(),
                args: Vec::new(),
                model: None,
                bare_mode: true,
                effort: "medium".to_string(),
                fallback_model: None,
                timeout_ms: 120_000,
                env: Vec::new(),
            },
        }
    }

    fn episode_at(agent: &str, task: &str, timestamp: DateTime<Utc>) -> Episode {
        let mut episode = Episode::new(agent, task);
        episode.timestamp = timestamp.clone();
        episode.completed_at = timestamp.clone();
        episode.started_at = timestamp;
        episode
    }

    // ─── The day's spend ceiling (gap-48fca4) ───────────────────────────

    /// A review model that answers with nothing to learn at $0.02 a call,
    /// and counts its calls.
    #[derive(Default)]
    struct CountingReviewer {
        calls: std::sync::atomic::AtomicUsize,
    }

    #[async_trait]
    impl ModelCaller for CountingReviewer {
        async fn call(
            &self,
            _req: ModelCallRequest,
        ) -> roko_core::Result<roko_core::foundation::ModelCallResponse> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(roko_core::foundation::ModelCallResponse {
                content: serde_json::json!({ "entries": [] }).to_string(),
                model: "claude-sonnet-4-6".to_string(),
                usage: roko_core::foundation::TokenUsage {
                    input_tokens: 1_000,
                    output_tokens: 100,
                    total_tokens: 1_100,
                    cost_usd: 0.02,
                },
                stop_reason: Some("end_turn".to_string()),
                request_id: None,
                priced_as: None,
            })
        }
    }

    impl CountingReviewer {
        fn calls(&self) -> usize {
            self.calls.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    /// A workspace held to `max_daily_usd = 1.0`, whose costs log holds
    /// `spent_usd` of priced spend for today and for tomorrow (the cycle
    /// reads the clock's day, which may be tomorrow by then), with a batch of
    /// passed episodes for a cycle to review.
    async fn dream_workspace(spent_usd: f64) -> TempDir {
        let dir = TempDir::new().expect("tempdir");
        let workdir = dir.path();
        std::fs::write(workdir.join("roko.toml"), "[budget]\nmax_daily_usd = 1.0\n")
            .expect("write roko.toml");
        let layout = roko_core::layout::RokoLayout::for_project(workdir);
        std::fs::create_dir_all(layout.learn_dir()).expect("create .roko/learn");
        if spent_usd > 0.0 {
            let now = Utc::now();
            let rows: String = [now, now + chrono::Duration::days(1)]
                .iter()
                .map(|at| {
                    serde_json::json!({
                        "timestamp": at.to_rfc3339(),
                        "model": "claude-sonnet-4-6", "provider": "claude_cli",
                        "role": "implementer", "plan_id": "earlier-plan", "task_id": "T1",
                        "complexity_band": "focused", "input_tokens": 1000,
                        "output_tokens": 200, "cached_tokens": 0, "cost_usd": spent_usd,
                        "duration_ms": 1000, "success": true, "session_id": "", "priced": true,
                    })
                    .to_string()
                        + "\n"
                })
                .collect();
            std::fs::write(layout.costs_path(), rows).expect("costs log");
        }
        let episodes_path = layout.episodes_path();
        std::fs::create_dir_all(episodes_path.parent().expect("episodes dir"))
            .expect("create episodes dir");
        let logger = EpisodeLogger::new(episodes_path);
        for index in 0..3 {
            let mut episode = episode_at("agent-a", &format!("task-{index}"), Utc::now());
            episode.success = true;
            episode
                .extra
                .insert("plan_id".to_string(), serde_json::json!("dream-plan"));
            episode.gate_verdicts = vec![roko_learn::episode_logger::EpisodeGateVerdict::new(
                "compile", true,
            )];
            logger.append(&episode).await.expect("append episode");
        }
        dir
    }

    /// The loop config whose review agent runs `claude-sonnet-4-6`.
    fn reviewing_config() -> DreamLoopConfig {
        let mut config = test_loop_config();
        config.agent.model = Some("claude-sonnet-4-6".to_string());
        config
    }

    /// gap-48fca4: once today's spend reached `[budget] max_daily_usd`, a
    /// dream cycle is skipped before it reviews anything: no model call, no
    /// report, so its episodes wait for the next cycle. The review dispatcher
    /// every path builds makes no call on that day either.
    #[tokio::test]
    async fn a_spent_day_skips_a_dream_cycle() {
        let dir = dream_workspace(1.0).await;
        let reviewer = Arc::new(CountingReviewer::default());
        let mut runner = DreamRunner::new(dir.path(), reviewing_config())
            .with_model_caller(Arc::clone(&reviewer) as Arc<dyn ModelCaller>);

        let error = runner
            .consolidate_async(DreamTrigger::Manual)
            .await
            .expect_err("a spent day skips the cycle");
        let skipped = error
            .downcast_ref::<DreamSkipped>()
            .unwrap_or_else(|| panic!("{error:#}"));
        assert!(skipped.0.is_spent(), "{skipped}");
        assert_eq!(reviewer.calls(), 0);
        assert!(runner.latest_report().expect("read reports").is_none());

        let dispatcher = build_dream_review_dispatcher_with_model_caller(
            dir.path(),
            &reviewing_config().agent,
            Some(Arc::clone(&reviewer) as Arc<dyn ModelCaller>),
        )
        .expect("the review dispatcher");
        let review = Signal::builder(Kind::Prompt)
            .body(Body::text("review this batch"))
            .build();
        let result = dispatcher.dispatch(&review, &RokoContext::now()).await;
        assert!(!result.success);
        assert_eq!(reviewer.calls(), 0);
    }

    /// gap-48fca4: a dream review call on an unspent day writes its cost
    /// row, role `dream`, to the workspace's costs log, where the day's
    /// ceiling reads it.
    #[tokio::test]
    async fn a_dream_review_call_writes_its_cost_row() {
        let dir = dream_workspace(0.0).await;
        let reviewer = Arc::new(CountingReviewer::default());
        let dispatcher = build_dream_review_dispatcher_with_model_caller(
            dir.path(),
            &reviewing_config().agent,
            Some(Arc::clone(&reviewer) as Arc<dyn ModelCaller>),
        )
        .expect("the review dispatcher");
        let review = Signal::builder(Kind::Prompt)
            .body(Body::text("review this batch"))
            .build();
        let result = dispatcher.dispatch(&review, &RokoContext::now()).await;
        assert!(result.success);
        assert_eq!(reviewer.calls(), 1);

        let costs = roko_core::layout::RokoLayout::for_project(dir.path()).costs_path();
        let rows: Vec<serde_json::Value> = std::fs::read_to_string(costs)
            .expect("the costs log")
            .lines()
            .map(|line| serde_json::from_str(line).expect("a cost row"))
            .collect();
        assert_eq!(rows.len(), 1, "{rows:?}");
        let row = &rows[0];
        assert_eq!(row["role"], DREAM_ROLE, "{row}");
        assert_eq!(row["model"], "claude-sonnet-4-6", "{row}");
        assert_eq!(row["input_tokens"], 1_000, "{row}");
        assert!(
            (row["cost_usd"].as_f64().expect("cost_usd") - 0.02).abs() < 1e-6,
            "{row}"
        );
        assert_eq!(row["priced"], true, "{row}");
    }

    #[test]
    fn budget_tracks_consumption() {
        let mut budget = DreamBudget {
            max_tokens: 100,
            max_cost_usd: 10.0,
            max_duration_secs: 100,
            consumed_tokens: 0,
            consumed_cost_usd: 0.0,
            consumed_duration_secs: 0,
        };
        let mut episode = Episode::new("agent", "task-1");
        episode.tokens_used = 40;
        episode.usage = Usage::tokens(20, 10);
        episode.usage.cost_usd = 1.5;
        episode.duration_secs = 2.0;

        budget.consume_episode(&episode);

        assert!(budget.remaining_fraction() < 1.0);
        assert!(!budget.exhausted());
    }

    #[test]
    fn schedule_manual_trigger_is_allowed() {
        let policy = DreamSchedulePolicy::default();
        let delay = policy.trigger_delay(&DreamTrigger::Manual, None, None, Utc::now());
        assert_eq!(delay, Some(Duration::ZERO));
    }

    // INT-19: Coordination pattern trigger tests.

    #[test]
    fn coordination_pattern_trigger_label() {
        let trigger = DreamTrigger::CoordinationPattern {
            pattern_name: "resource_exhaustion".to_string(),
            contributing_watchers: vec!["cost-overrun".to_string(), "time-overrun".to_string()],
        };
        assert_eq!(trigger.label(), "coordination_pattern");
    }

    #[test]
    fn coordination_pattern_trigger_is_allowed() {
        let policy = DreamSchedulePolicy::default();
        let trigger = DreamTrigger::CoordinationPattern {
            pattern_name: "quality_degradation".to_string(),
            contributing_watchers: vec!["compile-fail-repeat".to_string()],
        };
        assert!(policy.allows(&trigger));
    }

    #[test]
    fn coordination_pattern_trigger_immediate_delay() {
        let policy = DreamSchedulePolicy::default();
        let trigger = DreamTrigger::CoordinationPattern {
            pattern_name: "progress_stall".to_string(),
            contributing_watchers: vec![],
        };
        let delay = policy.trigger_delay(&trigger, None, None, Utc::now());
        assert_eq!(delay, Some(Duration::ZERO));
    }

    #[test]
    fn schedule_scheduled_trigger_uses_cron_expression() {
        let policy = DreamSchedulePolicy {
            scheduled_cron: Some("0 * * * * * *".to_string()),
            ..DreamSchedulePolicy::default()
        };
        let now = DateTime::parse_from_rfc3339("2026-04-18T12:34:15Z")
            .expect("timestamp")
            .with_timezone(&Utc);

        let delay = policy.trigger_delay(&DreamTrigger::Scheduled, None, None, now);

        assert_eq!(delay, Some(Duration::from_secs(45)));
    }

    #[test]
    fn schedule_validation_rejects_invalid_runtime_configuration() {
        let invalid_cron = DreamSchedulePolicy {
            scheduled_cron: Some("not a cron expression".to_string()),
            ..DreamSchedulePolicy::default()
        };
        assert!(invalid_cron.validate().is_err());

        let invalid_multiplier = DreamSchedulePolicy {
            quality_gain: 0.0,
            ..DreamSchedulePolicy::default()
        };
        assert!(invalid_multiplier.validate().is_err());

        let non_finite_multiplier = DreamSchedulePolicy {
            quality_penalty: f64::NAN,
            ..DreamSchedulePolicy::default()
        };
        assert!(non_finite_multiplier.validate().is_err());
    }

    #[test]
    fn loop_config_keeps_compatibility_fields_authoritative() {
        let mut config = test_loop_config();
        config.auto_dream = false;
        config.idle_threshold_mins = 42;
        config.schedule.enabled = true;
        config.schedule.idle_threshold_mins = 7;

        let effective = config.effective_schedule();

        assert!(!effective.enabled);
        assert_eq!(effective.idle_threshold_mins, 42);
    }

    #[test]
    fn loop_config_deserializes_legacy_shape_without_schedule() {
        let config: DreamLoopConfig = serde_json::from_value(serde_json::json!({
            "auto_dream": true,
            "idle_threshold_mins": 27,
            "min_episodes_for_dream": 4,
            "agent": {
                "command": "cat",
                "args": [],
                "model": null,
                "bare_mode": true,
                "effort": "medium",
                "fallback_model": null,
                "timeout_ms": 120000,
                "env": []
            }
        }))
        .expect("legacy loop config");

        assert_eq!(config.schedule, DreamSchedulePolicy::default());
        assert!(config.effective_schedule().enabled);
        assert_eq!(config.effective_schedule().idle_threshold_mins, 27);
    }

    #[test]
    fn runner_schedule_keeps_cron_ahead_of_quality_adjusted_idle_deadline() {
        let tmp = TempDir::new().unwrap_or_else(|err| panic!("tempdir: {err}"));
        let roko_dir = tmp.path().join(".roko");
        let report_dir = roko_dir.join("dreams");
        std::fs::create_dir_all(&report_dir).expect("create dream report directory");

        let now = Utc::now();
        let episode = episode_at("agent", "new-task", now - chrono::Duration::minutes(20));
        let episode_line = format!(
            "{}\n",
            serde_json::to_string(&episode).expect("serialize episode")
        );
        std::fs::write(roko_dir.join("episodes.jsonl"), episode_line).expect("write episode log");

        let report = DreamCycleReport {
            started_at: now - chrono::Duration::minutes(40),
            completed_at: now - chrono::Duration::minutes(30),
            total_episodes: 1,
            processed_episodes: 1,
            processed_through: Some(now - chrono::Duration::minutes(40)),
            analysis: roko_neuro::tier_progression::TierProgressionReport {
                insights: Vec::new(),
                heuristics: Vec::new(),
                playbook: roko_neuro::tier_progression::PlaybookCompilation {
                    markdown: String::new(),
                    rules: Vec::new(),
                },
                falsifiers: Vec::new(),
            },
            cfactor_regression: None,
            clusters: Vec::new(),
            cross_episode_report: None,
            routing_recommendations: 0,
            knowledge_entries_written: 2,
            playbooks_created: 0,
            regressions_detected: Vec::new(),
            strategy_hypotheses: Vec::new(),
            performance_notes: Vec::new(),
            hypnagogia_entries_count: 0,
            staging_buffer_stats: None,
            intensive_mode_active: false,
        };
        std::fs::write(
            report_dir.join("dream-1.json"),
            serde_json::to_vec(&report).expect("serialize report"),
        )
        .expect("write dream report");

        let mut config = test_loop_config();
        config.idle_threshold_mins = 60;
        config.schedule.idle_threshold_mins = 60;
        config.schedule.scheduled_cron = Some("0 * * * * * *".to_string());
        let runner = DreamRunner::new(tmp.path(), config);

        let delay = runner.schedule_next().expect("scheduled dream delay");

        assert!(
            delay <= Duration::from_secs(60),
            "cron should win over the roughly 25-minute adapted idle delay, got {delay:?}"
        );
    }

    #[test]
    fn heartbeat_report_pauses_delta_during_recent_activity() {
        let mut controls = DreamRuntimeControls::default();
        controls.heartbeat = DreamHeartbeatPolicy {
            tick_interval_secs: 30,
            delta_interval_mins: 60,
            idle_grace_mins: 15,
        };
        let now = Utc::now();
        let episodes = vec![
            episode_at("agent", "task-1", now - chrono::Duration::minutes(6)),
            episode_at("agent", "task-1", now - chrono::Duration::minutes(5)),
        ];

        let report = controls.heartbeat_report(
            &episodes,
            Some(now - chrono::Duration::hours(2)),
            Some(now - chrono::Duration::hours(3)),
            now,
            1,
        );

        assert_eq!(report.recent_episode_count, 2);
        assert!(report.paused_for_active_plan);
        assert_eq!(report.delta_due_in_secs, None);
        assert!(!report.delta_ready);
        assert_eq!(report.heartbeat_due_in_secs, 30);
    }

    #[test]
    fn heartbeat_report_becomes_ready_after_interval() {
        let mut controls = DreamRuntimeControls::default();
        controls.heartbeat = DreamHeartbeatPolicy {
            tick_interval_secs: 75,
            delta_interval_mins: 60,
            idle_grace_mins: 15,
        };
        let now = Utc::now();
        let episodes = vec![episode_at(
            "agent",
            "task-1",
            now - chrono::Duration::hours(3),
        )];

        let report = controls.heartbeat_report(
            &episodes,
            Some(now - chrono::Duration::hours(4)),
            Some(now - chrono::Duration::hours(2)),
            now,
            1,
        );

        assert_eq!(report.recent_episode_count, 1);
        assert!(!report.paused_for_active_plan);
        assert_eq!(report.delta_due_in_secs, Some(0));
        assert!(report.delta_ready);
    }

    #[test]
    fn runner_heartbeat_report_handles_empty_workspace() {
        let tmp = TempDir::new().unwrap_or_else(|err| panic!("tempdir: {err}"));
        let runner = DreamRunner::with_controls(
            tmp.path(),
            test_loop_config(),
            DreamRuntimeControls::default(),
        );

        let report = runner
            .heartbeat_report()
            .unwrap_or_else(|err| panic!("heartbeat report: {err}"));

        assert_eq!(report.recent_episode_count, 0);
        assert!(!report.enough_recent_episodes);
        assert_eq!(report.delta_due_in_secs, None);
    }

    // ── DREAM-06 intensive mode tests ───────────────────────────────────

    #[test]
    fn intensive_mode_activates_at_high_water() {
        let mode = IntensiveMode::default();
        assert_eq!(mode.backlog_high_water, 50);
        assert_eq!(mode.backlog_low_water, 20);

        // Below high water: no activation.
        assert!(mode.check_activation(30, 24).is_none());

        // At high water: activates with doubled max.
        let adjusted = mode.check_activation(50, 24);
        assert!(adjusted.is_some());
        assert_eq!(adjusted.unwrap(), 24 * 3); // default multiplier is 3
    }

    #[test]
    fn intensive_mode_deactivates_at_low_water() {
        let mode = IntensiveMode::default();
        assert!(mode.should_deactivate(15));
        assert!(!mode.should_deactivate(25));
    }

    #[test]
    fn intensive_mode_serialization_roundtrip() {
        let mode = IntensiveMode {
            active: true,
            replay_multiplier: 4,
            counterfactual_depth: 10,
            rehearsal_limit: 100,
            backlog_high_water: 60,
            backlog_low_water: 25,
        };
        let json = serde_json::to_string(&mode).unwrap();
        let deserialized: IntensiveMode = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.backlog_high_water, 60);
        assert_eq!(deserialized.backlog_low_water, 25);
        assert!(deserialized.active);
    }

    // ── DREAM-14 journal persistence tests ──────────────────────────────

    #[test]
    fn journal_entry_written_to_standard_path() {
        let tmp = TempDir::new().unwrap();
        let mut journal = DreamJournal::standard(tmp.path());
        let entry = DreamJournalEntry {
            cycle_id: "test-cycle".to_string(),
            agent_id: "cat".to_string(),
            cycle_start: Utc::now(),
            cycle_end: Utc::now(),
            trigger: DreamTrigger::Manual,
            nrem_duration_secs: 10,
            rem_duration_secs: 5,
            consolidation_duration_secs: 2,
            hypotheses_generated: 3,
            hypotheses_staged: 2,
            hypotheses_promoted: 1,
            hypotheses_refuted: 0,
            nightmares_detected: 0,
            human_review_required: false,
            hypothesis_diversity: 0.5,
            total_tokens: 500,
            early_termination: false,
            early_termination_reason: None,
        };
        journal.append(&entry).unwrap();
        let entries = journal.read_all().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].cycle_id, "test-cycle");
    }

    /// A review model that answers every call with `answer`, at 100 tokens a
    /// call, and counts its calls.
    struct ScriptedReview {
        answer: &'static str,
        calls: std::sync::atomic::AtomicU64,
    }

    impl ScriptedReview {
        fn new(answer: &'static str) -> Arc<Self> {
            Arc::new(Self {
                answer,
                calls: std::sync::atomic::AtomicU64::new(0),
            })
        }

        fn calls(&self) -> u64 {
            self.calls.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl ModelCaller for ScriptedReview {
        async fn call(
            &self,
            request: ModelCallRequest,
        ) -> roko_core::Result<roko_core::foundation::ModelCallResponse> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(roko_core::foundation::ModelCallResponse {
                content: self.answer.to_string(),
                model: request.model,
                usage: roko_core::foundation::TokenUsage {
                    input_tokens: 90,
                    output_tokens: 10,
                    total_tokens: 100,
                    cost_usd: 0.001,
                },
                stop_reason: None,
                request_id: None,
                priced_as: None,
            })
        }
    }

    /// Two passes and a failure of one plan, in two clusters, in `workdir`'s
    /// episode log.
    async fn write_dream_episodes(workdir: &Path) {
        let logger =
            EpisodeLogger::new(roko_core::layout::RokoLayout::for_project(workdir).episodes_path());
        for (id, success) in [("pass-1", true), ("pass-2", true), ("fail-1", false)] {
            let mut episode = Episode::new("implementer", id);
            episode.id = id.to_string();
            episode.episode_id = id.to_string();
            episode.model = "claude-haiku-4-5".to_string();
            episode.success = success;
            episode.failure_reason = (!success).then(|| "the check failed".to_string());
            episode
                .extra
                .insert("plan_id".to_string(), serde_json::json!("plan-a"));
            logger.append(&episode).await.expect("append episode");
        }
    }

    /// bug-7257cb: a dream's journal entry says what started the dream and
    /// what its review calls spent, and a journal that cannot be written
    /// fails the dream instead of passing unseen.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_dream_journal_entry_records_its_trigger_and_spend() {
        let tmp = TempDir::new().expect("tempdir");
        write_dream_episodes(tmp.path()).await;
        let review = ScriptedReview::new("OK.");
        let mut config = test_loop_config();
        config.agent.model = Some("dream-review-model".to_string());
        let mut runner = DreamRunner::new(tmp.path(), config).with_model_caller(review.clone());

        runner
            .consolidate_async(DreamTrigger::EpisodeCount)
            .await
            .expect("dream");

        let journal = DreamJournal::standard(tmp.path());
        let entry = journal
            .read_all()
            .expect("read the journal")
            .pop()
            .expect("a journal entry");
        assert!(review.calls() > 0, "the dream asked its review model");
        assert_eq!(entry.total_tokens, review.calls() * 100);
        assert_eq!(entry.trigger, DreamTrigger::EpisodeCount);

        // A journal that cannot be appended to fails the dream.
        std::fs::remove_file(&journal.journal_path).expect("remove the journal");
        std::fs::create_dir_all(&journal.journal_path).expect("a directory in its place");
        let error = runner
            .consolidate_async(DreamTrigger::Manual)
            .await
            .expect_err("an unwritable journal fails the dream");
        assert!(format!("{error:#}").contains("journal"), "{error:#}");
    }

    #[test]
    fn bus_pulse_trigger_config_dream_worthiness() {
        let config = BusPulseTriggerConfig::default();
        assert!(config.is_dream_worthy(0.8, "gate_verdict"));
        assert!(!config.is_dream_worthy(0.5, "gate_verdict")); // below min_score
        assert!(!config.is_dream_worthy(0.8, "unknown_kind"));
    }

    fn consolidation_entry(id: &str, kind: KnowledgeKind, unique: &str) -> KnowledgeEntry {
        KnowledgeEntry {
            id: id.to_string(),
            kind,
            content: format!("Shared retry lesson with unique evidence {unique}"),
            confidence: 0.75,
            confidence_weight: 0.75,
            source_episodes: vec![
                format!("{id}-episode-a"),
                format!("{id}-episode-b"),
                format!("{id}-episode-c"),
            ],
            tags: vec![
                "domain:runtime".to_string(),
                "retry".to_string(),
                unique.to_string(),
            ],
            tier: KnowledgeTier::Transient,
            ..KnowledgeEntry::default()
        }
    }

    #[test]
    fn e24_consolidation_merges_freezes_and_promotes() {
        let temp = TempDir::new().expect("tempdir");
        let store = KnowledgeStore::new(temp.path().join("knowledge.jsonl"));
        for (id, unique) in [("one", "alpha"), ("two", "beta"), ("three", "gamma")] {
            // Working members: the store keeps the tier an entry arrives
            // with (find-d03fcd), and the merge steps one tier above them.
            let mut member = consolidation_entry(id, KnowledgeKind::Insight, unique);
            member.tier = KnowledgeTier::Working;
            store.add_consolidated(member).expect("seed");
        }
        let runner = DreamRunner::new(temp.path(), test_loop_config());

        let report = DreamRunner::consolidate(&runner, &store).expect("consolidate");

        assert_eq!(report.merge_count, 1);
        assert_eq!(report.promoted, 1);
        let entries = store.read_all().expect("read");
        assert_eq!(entries.iter().filter(|entry| entry.frozen).count(), 3);
        let merged = entries
            .iter()
            .find(|entry| entry.id.starts_with("dream_consolidated_"))
            .expect("merged entry");
        assert_eq!(merged.tier, KnowledgeTier::Consolidated);
        assert!(merged.content.contains("alpha"));
        assert!(merged.content.contains("gamma"));
    }

    /// gap-88c547: replay learns only from attempts with a learning label.
    /// Five alike gate failures teach an insight; with a `null` label, as an
    /// unverified or provider-failed attempt carries, they teach none.
    #[test]
    fn replay_insights_skip_episodes_without_a_learning_label() {
        use roko_learn::episode_logger::{EpisodeGateVerdict, LEARNING_LABEL_KEY};

        let temp = TempDir::new().expect("tempdir");
        let runner = DreamRunner::new(temp.path(), test_loop_config());
        let failures = |label: serde_json::Value| -> Vec<Episode> {
            (1..=5)
                .map(|index| {
                    let mut episode = Episode::new("Implementer", format!("ep-{index}"));
                    episode.id = format!("ep-{index}");
                    episode.episode_id = episode.id.clone();
                    episode.kind = "agent_turn".into();
                    episode.trigger_kind = "gate_failure".into();
                    episode.agent_template = "Implementer".into();
                    episode.gate_verdicts = vec![EpisodeGateVerdict::new("compile", false)];
                    episode
                        .extra
                        .insert(LEARNING_LABEL_KEY.into(), label.clone());
                    episode
                })
                .collect()
        };

        let labelled = runner
            .replay_insights(&failures(serde_json::json!(0)))
            .expect("replay");
        assert!(!labelled.is_empty(), "labelled failures teach an insight");
        let unlabelled = runner
            .replay_insights(&failures(serde_json::Value::Null))
            .expect("replay");
        assert!(unlabelled.is_empty(), "{unlabelled:?}");
    }

    #[test]
    fn e24_consolidation_never_merges_different_kinds() {
        let temp = TempDir::new().expect("tempdir");
        let store = KnowledgeStore::new(temp.path().join("knowledge.jsonl"));
        for entry in [
            consolidation_entry("one", KnowledgeKind::Insight, "alpha"),
            consolidation_entry("two", KnowledgeKind::Insight, "beta"),
            consolidation_entry("three", KnowledgeKind::Heuristic, "gamma"),
        ] {
            store.add_consolidated(entry).expect("seed");
        }
        let runner = DreamRunner::new(temp.path(), test_loop_config());

        let report = DreamRunner::consolidate(&runner, &store).expect("consolidate");

        assert_eq!(report.merge_count, 0);
        assert!(
            store
                .read_all()
                .expect("read")
                .iter()
                .all(|entry| !entry.frozen)
        );
    }
}
