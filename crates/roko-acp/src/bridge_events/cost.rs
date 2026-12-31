//! Cost accounting, budget tracking, efficiency telemetry, and ACP role helpers.

use std::{
    collections::HashSet,
    path::Path,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};

use roko_agent::{CallPrice, CostTable, ModelCallService};
use roko_core::ContentHash;
use roko_core::DaimonPolicy;
use roko_core::agent::{ResolvedModel, resolve_model};
use roko_core::config::schema::RokoConfig;
use roko_core::defaults::DEFAULT_REQUEST_TIMEOUT_MS;
use roko_core::pricing_snapshot::PriceSnapshot;
use roko_core::task::{TaskCategory, TaskComplexityBand};
use roko_learn::{
    efficiency::AgentEfficiencyEvent,
    episode_logger::{Episode, EpisodeLogger, Usage as EpUsage},
    model_router::RoutingContext,
};
use roko_neuro::KnowledgeTier;
use tokio::task;
use tracing::{debug, error, info, warn};

use crate::background::BackgroundWork;
use crate::mode::AcpMode;
use crate::session::AcpSession;
use crate::types::{ClientCapabilities, PermissionAction, StopReason, UsageInfo};
use roko_core::tool::ToolPermission;

use super::StreamResult;
use super::routing::AcpCascadeSelection;

/// Maximum assistant response bytes stored in one history turn.
pub(crate) const MAX_HISTORY_ASSISTANT_BYTES: usize = 10_240;

/// When a dispatch started, on both clocks its learning records need: the
/// wall clock its episode starts at, and the monotonic one its duration is
/// measured on (bug-232a67). An episode built at its end with
/// `Episode::new` would start and complete at one instant.
#[derive(Debug, Clone, Copy)]
pub(crate) struct DispatchStart {
    /// The wall clock as the dispatch started.
    pub(crate) at: chrono::DateTime<chrono::Utc>,
    /// The monotonic clock as the dispatch started.
    pub(crate) clock: Instant,
}

impl DispatchStart {
    /// Both clocks, read now.
    pub(crate) fn now() -> Self {
        Self {
            at: chrono::Utc::now(),
            clock: Instant::now(),
        }
    }
}

/// How ACP prices a prompt's model calls, by the rule a plan run counts by
/// (bug-6e4288, gap-b8291a): what a call's usage reports it cost, else its
/// tokens priced by [`CostTable::price`], at the workspace's `[models.*]`
/// rates and the built-in ones, else the price snapshot's row for the model,
/// else, for a model with no rate anywhere, the snapshot's fallback rate: an
/// estimate whose model the prompt's cost row names (`priced_as`). So a
/// session or daily cap binds on a prompt to a model roko has no price for,
/// where its cost was unknown and the next prompt was refused. A prompt's
/// cost counts its input, output and cache reads.
#[derive(Debug, Clone)]
pub(crate) struct AcpPricing {
    table: CostTable,
    snapshot: Option<Arc<PriceSnapshot>>,
}

impl AcpPricing {
    /// The pricing of prompts in `workdir`: `roko_config`'s rates and the
    /// workspace's price snapshot (decision 2113).
    pub(crate) fn of(roko_config: &RokoConfig, workdir: &Path) -> Self {
        Self {
            table: CostTable::from_config_with_defaults(&roko_config.billed_models()),
            snapshot: PriceSnapshot::shared(&roko_config.pricing, workdir),
        }
    }

    /// The built-in rates and price snapshot alone, which a tool-loop turn
    /// whose usage reports no cost is counted at: a model the workspace
    /// prices reports the loop's own estimate at its rates.
    pub(crate) fn builtin() -> &'static Self {
        static BUILTIN: LazyLock<AcpPricing> = LazyLock::new(|| AcpPricing {
            table: CostTable::from_config_with_defaults(&Default::default()),
            snapshot: None,
        });
        &BUILTIN
    }

    /// What a call that used `usage` on `slug` cost; `None` when it is
    /// unknown.
    pub(crate) fn price(&self, slug: &str, usage: &roko_agent::Usage) -> Option<CallPrice> {
        if usage.cost_usd > 0.0 {
            return Some(CallPrice {
                cost_usd: f64::from(usage.cost_usd),
                priced_as: None,
            });
        }
        self.table.price(slug, usage, self.snapshot.as_deref())
    }

    /// What a prompt on `slug` whose stream reported `usage` cost; with
    /// `without_cache`, its cache reads count as input, what it would have
    /// cost uncached. `None` when it is unknown.
    pub(crate) fn price_prompt(
        &self,
        slug: &str,
        usage: &UsageInfo,
        without_cache: bool,
    ) -> Option<CallPrice> {
        let tokens = |count: u64| u32::try_from(count).unwrap_or(u32::MAX);
        let cached = usage.cached_read_tokens.unwrap_or(0);
        let (input, cache_read) = if without_cache {
            (usage.input_tokens.saturating_add(cached), 0)
        } else {
            (usage.input_tokens, cached)
        };
        let usage = roko_agent::Usage {
            input_tokens: tokens(input),
            output_tokens: tokens(usage.output_tokens),
            cache_read_tokens: tokens(cache_read),
            ..roko_agent::Usage::default()
        };
        self.price(slug, &usage)
    }
}

/// What a prompt on `resolved` that streamed `stream_result` cost by
/// `pricing`: `None` when it is unknown, and a free prompt for one that
/// reported no usage.
pub(crate) fn prompt_price(
    pricing: &AcpPricing,
    resolved: &ResolvedModel,
    stream_result: Option<&StreamResult>,
) -> Option<CallPrice> {
    match stream_result.and_then(|streamed| streamed.usage.as_ref()) {
        Some(usage) => pricing.price_prompt(&resolved.slug, usage, false),
        None => Some(CallPrice::default()),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn append_acp_episode(
    roko_config: &RokoConfig,
    workdir: &Path,
    session: &AcpSession,
    model_key: &str,
    prompt_text: &str,
    workflow_config: &str,
    is_pipeline_dispatch: bool,
    dispatch_started: DispatchStart,
    stream_result: Option<&StreamResult>,
    task_error: Option<&str>,
    stream_error: Option<&str>,
    // When provided, overrides the pricing-table cost calculation with the
    // actual cost reported by the provider (e.g. from `WorkflowRunReport.cost`).
    cost_override: Option<f64>,
    // When cascade routing was used, retain both the selected config key and
    // maturity stage so the decision is inspectable via `roko learn episodes`.
    cascade_selection: Option<&AcpCascadeSelection>,
) {
    let resolved = resolve_model(roko_config, model_key);
    let elapsed = dispatch_started.clock.elapsed();
    let elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
    let input_hash = ContentHash::of(prompt_text.as_bytes()).to_hex();
    let output_source = stream_result
        .map(|sr| sr.assistant_text.as_str())
        .filter(|text| !text.is_empty())
        .or(task_error)
        .or(stream_error)
        .unwrap_or("");
    let output_hash = ContentHash::of(output_source.as_bytes()).to_hex();
    let mode = session.config_state.agent_mode.id();
    let mut episode = Episode::new(mode, session.session_id.clone());

    episode.kind = if is_pipeline_dispatch {
        format!("acp-pipeline-{workflow_config}")
    } else {
        "acp-dispatch".to_string()
    };
    episode.agent_template = mode.to_string();
    episode.model = resolved.slug.clone();
    episode.backend = resolved.provider_kind.label().to_string();
    episode.trigger_kind = if is_pipeline_dispatch {
        "acp_pipeline".to_string()
    } else {
        "acp_dispatch".to_string()
    };
    episode.trigger_signal_hash = input_hash.clone();
    episode.input_signal_hash = input_hash;
    episode.output_signal_hash = output_hash;
    episode.episode_id = episode.id.clone();
    // The episode starts as the dispatch did and lasts what it lasted.
    episode.set_timing(dispatch_started.at, elapsed_ms);
    let stream_usage = stream_result.and_then(|sr| sr.usage.as_ref());
    let mut usage = EpUsage {
        wall_ms: elapsed_ms,
        ..EpUsage::default()
    };
    if let Some(provider_usage) = stream_usage {
        let pricing = AcpPricing::of(roko_config, workdir);
        usage.input_tokens = provider_usage.input_tokens;
        usage.output_tokens = provider_usage.output_tokens;
        usage.cache_read_tokens = provider_usage.cached_read_tokens.unwrap_or(0);
        usage.cache_write_tokens = provider_usage.cached_write_tokens.unwrap_or(0);
        usage.cost_usd = cost_override.unwrap_or_else(|| {
            pricing
                .price_prompt(&resolved.slug, provider_usage, false)
                .map_or(0.0, |price| price.cost_usd)
        });
        usage.cost_usd_without_cache = cost_override.unwrap_or_else(|| {
            pricing
                .price_prompt(&resolved.slug, provider_usage, true)
                .map_or(usage.cost_usd, |price| price.cost_usd)
        });
    }
    episode.usage = usage;
    episode.tokens_used = stream_usage.map(|usage| usage.total_tokens).unwrap_or(0);
    episode
        .extra
        .insert("entry_point".to_string(), serde_json::json!("acp"));
    episode
        .extra
        .insert("model".to_string(), serde_json::json!(resolved.slug));
    episode
        .extra
        .insert("mode".to_string(), serde_json::json!(mode));
    episode.extra.insert(
        "session_id".to_string(),
        serde_json::json!(session.session_id.clone()),
    );
    episode
        .extra
        .insert("workflow".to_string(), serde_json::json!(workflow_config));
    episode.extra.insert(
        "provider_kind".to_string(),
        serde_json::json!(resolved.provider_kind.label()),
    );
    if let Some(selection) = cascade_selection {
        episode.extra.insert(
            "cascade_selected_model".to_string(),
            serde_json::json!(selection.model_key),
        );
        episode.extra.insert(
            "cascade_stage".to_string(),
            serde_json::json!(selection.stage),
        );
    }

    let success = acp_dispatch_succeeded(stream_result, task_error, stream_error);
    episode.success = success;

    if !success {
        let failure_reason = task_error
            .or(stream_error)
            .map(str::to_string)
            .or_else(|| {
                stream_result.map(|sr| match sr.prompt_result.stop_reason {
                    StopReason::Cancelled => "cancelled".to_string(),
                    StopReason::MaxTokens => "max_tokens".to_string(),
                    StopReason::MaxTurnRequests => "max_turn_requests".to_string(),
                    StopReason::Refusal => "refusal".to_string(),
                    StopReason::EndTurn => "unknown failure".to_string(),
                })
            })
            .unwrap_or_else(|| "unknown failure".to_string());
        episode.failure_reason = Some(failure_reason);
    }

    let episodes_path = roko_core::layout::RokoLayout::for_project(workdir).episodes_path();
    if let Some(parent) = episodes_path.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    let logger = EpisodeLogger::new(&episodes_path);
    if let Err(err) = logger.append(&episode).await {
        error!(
            session_id = %session.session_id,
            error = %err,
            "failed to append ACP episode"
        );
    }

    // Distil the episode in the background so the knowledge store learns
    // from each ACP interaction; the session's background work holds the task.
    let distill_model = roko_config.agent.default_model.clone();
    let distill_caller: Arc<dyn roko_core::foundation::ModelCaller> = Arc::new(
        ModelCallService::new(distill_model)
            .with_config(roko_config.clone())
            .with_working_dir(workdir)
            .with_immune_root(workdir),
    );
    spawn_acp_distillation(workdir, episode, distill_caller, &session.background);

    // Auto-dream consolidation (opt-in): after enough episodes accumulate,
    // a background dream cycle extracts patterns into `.roko/dreams/`.
    maybe_spawn_dream_consolidation(workdir, roko_config, &session.background);
}

/// Return the number of episodes recorded since the last dream report when an
/// ACP turn should start a dream consolidation, or `None` when it should not.
///
/// ACP dreams are opt-in. With `learning.dreams.trigger_on_acp_episodes` off
/// (the default) this returns `None` without reading the episode log. With it
/// on, a dream is due once `learning.dreams.acp_episode_threshold` episodes
/// have accumulated since the last dream report.
pub(crate) fn acp_dream_due(workdir: &Path, config: &RokoConfig) -> Option<usize> {
    let dreams = &config.learning.dreams;
    if !dreams.trigger_on_acp_episodes {
        return None;
    }

    let episodes_path = roko_core::layout::RokoLayout::for_project(workdir).episodes_path();
    let dream_dir = roko_core::layout::RokoLayout::for_project(workdir).dreams_dir();

    // Count episodes since the last dream report.  Both helpers are
    // cheap (file I/O only, no LLM calls) so running them on the
    // current thread is acceptable.
    let last_dream_ts = roko_dreams::runner::load_latest_dream_report(&dream_dir)
        .ok()
        .flatten()
        .map(|r| r.completed_at);

    let text = match std::fs::read_to_string(&episodes_path) {
        Ok(t) => t,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            debug!(?err, "skipping dream check: could not read episode log");
            return None;
        }
    };

    let episodes_since_dream = match last_dream_ts {
        Some(ts) => text
            .lines()
            .filter_map(|line| serde_json::from_str::<Episode>(line).ok())
            .filter(|ep| ep.timestamp > ts)
            .count(),
        None => text.lines().filter(|line| !line.trim().is_empty()).count(),
    };

    (episodes_since_dream >= dreams.effective_acp_episode_threshold())
        .then_some(episodes_since_dream)
}

/// The dream consolidations ACP sessions run in this process.
static ACP_DREAM_SLOTS: DreamSlots = DreamSlots::new();

/// Counts running dream consolidations against
/// `learning.dreams.max_concurrent`.
///
/// A dream is due on every ACP turn until it writes its report, so without
/// this count each turn would start another one while the first runs.
#[derive(Debug, Default)]
pub(crate) struct DreamSlots {
    running: AtomicUsize,
}

impl DreamSlots {
    pub(crate) const fn new() -> Self {
        Self {
            running: AtomicUsize::new(0),
        }
    }

    /// Take a slot when fewer than `max_concurrent` dreams are running.
    pub(crate) fn try_acquire(&self, max_concurrent: usize) -> Option<DreamSlot<'_>> {
        self.running
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |running| {
                (running < max_concurrent).then_some(running + 1)
            })
            .ok()
            .map(|_| DreamSlot { slots: self })
    }
}

/// A running dream's place in [`DreamSlots`], given back when dropped.
#[derive(Debug)]
pub(crate) struct DreamSlot<'a> {
    slots: &'a DreamSlots,
}

impl Drop for DreamSlot<'_> {
    fn drop(&mut self) {
        self.slots.running.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Claim a dream for an ACP turn: [`acp_dream_due`] reports one is due and
/// `slots` has room under `learning.dreams.max_concurrent`. Returns the
/// episode count and the slot, which the dream holds until it ends.
pub(crate) fn claim_acp_dream<'a>(
    slots: &'a DreamSlots,
    workdir: &Path,
    config: &RokoConfig,
) -> Option<(usize, DreamSlot<'a>)> {
    let episodes_since_dream = acp_dream_due(workdir, config)?;
    let max_concurrent = config.learning.dreams.effective_max_concurrent();
    let Some(slot) = slots.try_acquire(max_concurrent) else {
        debug!(
            episodes_since_dream,
            max_concurrent, "skipping dream consolidation: the running dreams fill max_concurrent"
        );
        return None;
    };
    Some((episodes_since_dream, slot))
}

/// Spawn a background dream consolidation when [`claim_acp_dream`] gets one,
/// its task held by `background`. The caller does not wait for it; a failure
/// is logged.
pub(crate) fn maybe_spawn_dream_consolidation(
    workdir: &Path,
    config: &RokoConfig,
    background: &BackgroundWork,
) {
    let Some((episodes_since_dream, slot)) = claim_acp_dream(&ACP_DREAM_SLOTS, workdir, config)
    else {
        return;
    };
    let workdir = workdir.to_path_buf();

    info!(
        episodes_since_dream,
        threshold = config.learning.dreams.effective_acp_episode_threshold(),
        "triggering background dream consolidation"
    );

    let dream_config = roko_dreams::DreamLoopConfig {
        auto_dream: true,
        idle_threshold_mins: 0,
        min_episodes_for_dream: 1,
        schedule: roko_dreams::DreamSchedulePolicy::default(),
        agent: roko_dreams::DreamAgentConfig {
            command: config
                .agent
                .command
                .clone()
                .unwrap_or_else(|| "claude".into()),
            args: Vec::new(),
            model: Some(config.agent.default_model.clone()),
            bare_mode: true,
            effort: "medium".to_string(),
            fallback_model: None,
            timeout_ms: DEFAULT_REQUEST_TIMEOUT_MS,
            env: Vec::new(),
        },
    };

    // Use `consolidate_async` with `tokio::spawn` rather than
    // `consolidate_now` with `spawn_blocking`.  `consolidate_now` calls
    // `block_in_place` internally, which panics when invoked from a
    // `spawn_blocking` thread because blocking threads are not async workers
    // and carry no reactor context to yield from.
    let handle = tokio::spawn(async move {
        let mut runner = roko_dreams::DreamRunner::new(workdir, dream_config);
        // The session's episodes since the last dream started it.
        let trigger = roko_dreams::DreamTrigger::EpisodeCount;
        match runner.consolidate_async(trigger).await {
            Ok(_) => {}
            // The day's spend ceiling skipped it, quietly (gap-48fca4).
            Err(err) if err.is::<roko_dreams::DreamSkipped>() => {
                tracing::debug!(%err, "background dream consolidation skipped");
            }
            Err(err) => warn!(?err, "background dream consolidation failed"),
        }
        // The dream is over, failed or not: free its slot.
        drop(slot);
    });
    background.track("dream consolidation", handle);
}

/// Build the canonical efficiency event used for both learning telemetry and
/// persisted ACP session spend accounting, its cost by `pricing`.
pub(crate) fn acp_efficiency_event(
    session_id: &str,
    resolved: &ResolvedModel,
    dispatch_started: Instant,
    stream_result: Option<&StreamResult>,
    succeeded: bool,
    cost_override: Option<f64>,
    pricing: &AcpPricing,
) -> AgentEfficiencyEvent {
    let elapsed_ms = dispatch_started.elapsed().as_millis() as u64;
    let usage = stream_result.and_then(|sr| sr.usage.as_ref());

    let input_tokens = usage.map_or(0, |u| u.input_tokens);
    let output_tokens = usage.map_or(0, |u| u.output_tokens);
    let cached_read = usage.and_then(|u| u.cached_read_tokens).unwrap_or(0);
    let cached_write = usage.and_then(|u| u.cached_write_tokens).unwrap_or(0);

    let cost_usd = cost_override.unwrap_or_else(|| {
        prompt_price(pricing, resolved, stream_result).map_or(0.0, |price| price.cost_usd)
    });
    let cost_usd_without_cache = cost_override.unwrap_or_else(|| {
        usage
            .and_then(|usage| pricing.price_prompt(&resolved.slug, usage, true))
            .map_or(cost_usd, |price| price.cost_usd)
    });

    let outcome = if succeeded { "success" } else { "failure" }.to_string();

    AgentEfficiencyEvent {
        agent_id: session_id.to_string(),
        backend: resolved.provider_kind.label().to_string(),
        model: resolved.slug.clone(),
        model_used: resolved.slug.clone(),
        input_tokens,
        output_tokens,
        cache_read_tokens: cached_read,
        cache_write_tokens: cached_write,
        cost_usd,
        cost_usd_without_cache,
        wall_time_ms: elapsed_ms,
        duration_ms: elapsed_ms,
        outcome,
        timestamp: chrono::Utc::now().to_rfc3339(),
        ..AgentEfficiencyEvent::default()
    }
}

/// Append a prompt's cost row, from its efficiency event, to
/// `.roko/learn/costs.jsonl`, where the daily ceiling and `roko status`
/// read spend (bug-219ca7), and wait for the write. `priced_as` names the
/// model whose rates estimated its cost, for a model with no rate (SL-02). A
/// failure is logged and swallowed.
pub(crate) async fn append_acp_cost_row(
    workdir: &Path,
    session_id: &str,
    event: &AgentEfficiencyEvent,
    priced: bool,
    priced_as: Option<String>,
) {
    let record = roko_learn::costs_db::CostRecord {
        timestamp: event.timestamp.clone(),
        model: event.model.clone(),
        provider: event.backend.clone(),
        role: "acp".to_string(),
        plan_id: String::new(),
        task_id: String::new(),
        complexity_band: "standard".to_string(),
        input_tokens: event.input_tokens,
        output_tokens: event.output_tokens,
        cached_tokens: event.cache_read_tokens,
        cost_usd: event.cost_usd,
        duration_ms: event.duration_ms,
        success: event.outcome == "success",
        session_id: session_id.to_string(),
        cost_source: roko_learn::telemetry::CostSource::Unknown,
        priced: Some(priced),
        api_equiv_usd: None,
        price_snapshot_id: None,
        priced_as,
    };
    let costs = roko_learn::costs_log::CostsLog::at(
        roko_core::layout::RokoLayout::for_project(workdir).costs_path(),
    );
    if let Err(error) = costs.append(&record).await {
        tracing::warn!(
            path = %costs.path().display(),
            %error,
            "an ACP prompt's cost row was not written"
        );
    }
}

/// Append an [`AgentEfficiencyEvent`] to `.roko/learn/efficiency.jsonl` and
/// wait for the write.
///
/// It appends as every writer of the rotated log does
/// ([`roko_fs::log_rotation::append_jsonl_line_sync`], bug-551c64): under the
/// log's lock, so the row never lands in an archive a rotation renamed or in
/// a file a rewrite replaces, and on a line of its own after a row a crash
/// tore. The write runs on a blocking thread, off the async workers, and it
/// lands before this returns: a prompt's learning records settle before the
/// prompt does (bug-0e081d). A failure is logged and swallowed.
pub(crate) async fn emit_acp_efficiency_event(workdir: &Path, event: AgentEfficiencyEvent) {
    let path = roko_core::layout::RokoLayout::for_project(workdir).efficiency_path();

    let written = task::spawn_blocking(move || {
        let line = match serde_json::to_string(&event) {
            Ok(json) => json,
            Err(err) => {
                tracing::warn!(error = %err, "failed to serialize efficiency event");
                return;
            }
        };
        let max_mb = roko_fs::log_rotation::ROTATE_AT_MB;
        if let Err(err) =
            roko_fs::log_rotation::append_jsonl_line_sync(&path, line.as_bytes(), max_mb)
        {
            tracing::warn!(error = %err, "failed to write efficiency event");
        }
    })
    .await;
    if let Err(error) = written {
        tracing::warn!(error = %error, "efficiency event writer failed");
    }
}

/// Intersect the ACP client's session declarations with the selected role's
/// permission ceiling: what the mode's role may do
/// (`roko_agent::safety::role_permissions`, from its roko-std profile). The
/// editor's allow and always-allow decisions remain a separate per-call gate
/// in `AcpBuiltinToolHandler`.
pub(crate) fn derive_acp_tool_capabilities(
    mode: AcpMode,
    client: &ClientCapabilities,
    has_session_mcp: bool,
    trusted_actions: &HashSet<PermissionAction>,
) -> ToolPermission {
    let role = roko_agent::safety::role_permissions(mode.role());
    let fs = client.fs.as_ref();
    let mcp = client.mcp_servers == Some(true) && has_session_mcp;
    let write = fs.map_or_else(
        || {
            trusted_actions.contains(&PermissionAction::FileCreate)
                || trusted_actions.contains(&PermissionAction::FileEdit)
        },
        |caps| caps.write_text_file,
    );
    let exec = client
        .terminal
        .unwrap_or_else(|| trusted_actions.contains(&PermissionAction::TerminalCommand));
    ToolPermission {
        read: role.read && (fs.is_some_and(|caps| caps.read_text_file) || mcp),
        write: role.write && write,
        exec: role.exec && exec,
        git: role.git
            && client
                .terminal
                .unwrap_or_else(|| trusted_actions.contains(&PermissionAction::GitOperation)),
        network: role.network && mcp,
    }
}

pub(crate) fn acp_routing_context(
    mode: AcpMode,
    prompt: &str,
    effort: &str,
    workdir: &Path,
) -> RoutingContext {
    let _prompt_len = prompt.len();
    let task_category = if mode == AcpMode::Research {
        TaskCategory::Research
    } else {
        TaskCategory::Implementation
    };

    let role = mode.role();

    // T4: Load DaimonState from disk so affect-based routing actually works.
    // Canonical path is .roko/daimon/affect.json; fall back to legacy
    // .roko/state/daimon.json for old workspaces that haven't migrated yet.
    // We read-only — the orchestrator is the sole writer of DaimonState.
    let daimon_policy = {
        let layout = roko_core::layout::RokoLayout::for_project(workdir);
        let canonical = layout.daimon_affect_path();
        let daimon_path = if canonical.exists() {
            canonical
        } else {
            layout.legacy_daimon_state_path()
        };

        if daimon_path.exists() {
            std::fs::read_to_string(&daimon_path)
                .ok()
                .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
                .and_then(|v| {
                    let confidence = v.get("state")?.get("confidence")?.as_f64()?;
                    let behavioral_state_str = v.get("state")?.get("behavioral_state")?.as_str()?;
                    use roko_core::BehavioralState;
                    let behavioral_state = match behavioral_state_str {
                        "struggling" => BehavioralState::Struggling,
                        "coasting" => BehavioralState::Coasting,
                        "exploring" => BehavioralState::Exploring,
                        "focused" => BehavioralState::Focused,
                        "resting" => BehavioralState::Resting,
                        _ => BehavioralState::Engaged,
                    };
                    Some(DaimonPolicy::new(confidence, behavioral_state))
                })
                .unwrap_or_default()
        } else {
            DaimonPolicy::default()
        }
    };

    RoutingContext {
        task_category,
        complexity: TaskComplexityBand::Standard,
        iteration: 0,
        role,
        crate_familiarity: 0.5,
        has_prior_failure: false,
        conductor_load: 0.0,
        active_agents: 0,
        ready_queue_depth: 0,
        max_queue_wait_hours: 0.0,
        daimon_policy,
        thinking_level: Some(effort.to_owned()).filter(|value| !value.trim().is_empty()),
        temperament: None,
        previous_model: None,
        plan_context_tokens: None,
        tier_thresholds: None,
        cfactor: None,
    }
}

pub(crate) fn acp_dispatch_succeeded(
    stream_result: Option<&StreamResult>,
    task_error: Option<&str>,
    stream_error: Option<&str>,
) -> bool {
    task_error.is_none()
        && stream_error.is_none()
        && stream_result
            .map(|sr| matches!(sr.prompt_result.stop_reason, StopReason::EndTurn))
            .unwrap_or(false)
}

pub(crate) fn truncate_to_title(text: &str, max_len: usize) -> String {
    let trimmed = text.trim();
    // Take first line only.
    let first_line = trimmed.lines().next().unwrap_or(trimmed);
    if first_line.len() <= max_len {
        return first_line.to_owned();
    }
    let end = first_line.floor_char_boundary(max_len);
    // Try to find a space to break at a word boundary.
    if let Some(space_pos) = first_line[..end].rfind(' ') {
        format!("{}...", &first_line[..space_pos])
    } else {
        format!("{}...", &first_line[..end])
    }
}

pub(crate) fn truncate_assistant_history(text: &str) -> String {
    if text.len() <= MAX_HISTORY_ASSISTANT_BYTES {
        return text.to_owned();
    }

    let end = text.floor_char_boundary(MAX_HISTORY_ASSISTANT_BYTES);
    let mut truncated = String::with_capacity(end + "...[truncated]".len());
    truncated.push_str(&text[..end]);
    truncated.push_str("...[truncated]");
    truncated
}

/// Maps a knowledge tier to its human-readable label.
pub(crate) fn knowledge_tier_label(tier: KnowledgeTier) -> &'static str {
    tier.as_str()
}

pub(crate) fn score_to_confidence(score: f64) -> f64 {
    let score = score.max(0.0);
    score / (1.0 + score)
}

/// Distil a logged ACP `episode` into durable knowledge in the background,
/// recording what the distillation call costs (bug-aad63e): the bare
/// `ModelCallService` ACP distils through records nothing itself. The task
/// goes into `background`, which the server waits for at shutdown
/// (gap-5f3c21).
pub(crate) fn spawn_acp_distillation(
    workdir: &Path,
    episode: Episode,
    caller: Arc<dyn roko_core::foundation::ModelCaller>,
    background: &BackgroundWork,
) {
    let handle =
        roko_neuro::spawn_recorded_episode_distillation(workdir.to_path_buf(), episode, caller);
    background.track("episode distillation", handle);
}

#[cfg(test)]
mod distillation_tests {
    use async_trait::async_trait;
    use roko_core::foundation::{ModelCallRequest, ModelCallResponse, ModelCaller, TokenUsage};

    use super::*;

    /// A distillation model that reports a known cost and distils nothing.
    struct FakeDistiller;

    #[async_trait]
    impl ModelCaller for FakeDistiller {
        async fn call(&self, _req: ModelCallRequest) -> roko_core::Result<ModelCallResponse> {
            Ok(ModelCallResponse {
                content: r#"{"entries": []}"#.to_string(),
                model: "fake-distiller".to_string(),
                usage: TokenUsage {
                    input_tokens: 700,
                    output_tokens: 30,
                    total_tokens: 730,
                    cost_usd: 0.125,
                },
                stop_reason: Some("end_turn".to_string()),
                request_id: None,
                priced_as: None,
            })
        }
    }

    /// bug-aad63e: the distillation call that follows each ACP episode
    /// records its spend once, under the distiller's role and the episode's
    /// task.
    #[tokio::test]
    async fn acp_distillation_records_spend() {
        let tmp = tempfile::tempdir().expect("tempdir");
        // An ACP turn runs no gate, so only `distill_ungated` distils it
        // (bug-f8655e).
        std::fs::write(
            tmp.path().join("roko.toml"),
            "[learning]\ndistill_ungated = true\n",
        )
        .expect("write roko.toml");
        let mut episode = Episode::new("acp", "acp-session-1");
        episode.success = true;

        let background = BackgroundWork::new();
        spawn_acp_distillation(tmp.path(), episode, Arc::new(FakeDistiller), &background);

        // The distillation's task is the background work's: waiting for it
        // waits for the spend records.
        let finished = background.finish(std::time::Duration::from_secs(10)).await;
        assert_eq!(finished.completed, 1, "{finished:?}");
        let learn = tmp.path().join(".roko").join("learn");
        let costs = std::fs::read_to_string(learn.join("costs.jsonl")).expect("cost log");
        let rows: Vec<serde_json::Value> = costs
            .lines()
            .map(|line| serde_json::from_str(line).expect("JSONL row"))
            .collect();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["role"], roko_neuro::DISTILLATION_ROLE);
        assert_eq!(rows[0]["cost_usd"], 0.125);
        assert_eq!(rows[0]["task_id"], "acp-session-1");
    }

    /// bug-551c64: an ACP prompt's efficiency row is appended as every
    /// writer of the rotated log appends: it waits for the log's lock, which
    /// a rotation and the log's rewrite take, and after a row a crash tore
    /// it starts a line of its own, so it reads.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn acp_efficiency_rows_append_under_the_log_lock() {
        const TORN: &str = r#"{"agent_id":"acp-torn"#;
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = roko_core::layout::RokoLayout::for_project(tmp.path()).efficiency_path();
        std::fs::create_dir_all(path.parent().expect("the learn directory")).expect("mkdir");
        std::fs::write(&path, TORN).expect("a torn row");
        let lock = roko_fs::log_rotation::lock_jsonl(&path).expect("the log's lock");

        let workdir = tmp.path().to_path_buf();
        let event = AgentEfficiencyEvent {
            agent_id: "acp".to_string(),
            ..AgentEfficiencyEvent::default()
        };
        let emitted = tokio::spawn(async move { emit_acp_efficiency_event(&workdir, event).await });
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        assert!(
            !emitted.is_finished(),
            "the row was written under the log's lock"
        );
        let log = std::fs::read_to_string(&path).expect("the log");
        assert_eq!(log, TORN, "nothing reached the log while its lock was held");

        drop(lock);
        emitted.await.expect("the row's writer");
        let log = std::fs::read_to_string(&path).expect("the log");
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), 2, "{log}");
        assert_eq!(lines[0], TORN, "the torn row is a line of its own");
        let row: serde_json::Value = serde_json::from_str(lines[1]).expect("the row reads");
        assert_eq!(row["agent_id"], "acp");
    }
}
