//! One direct agent call, outside a plan run: what `roko research`, plan
//! writing (`roko plan generate`, `roko run --plan`, the serve runtime's
//! generate) and plan revision run their agents through ([`run_agent`]).
//!
//! The call's model is the one every command outside a plan run resolves
//! ([`exec_model`], `model_selection::resolve_effective_model`): the caller's
//! pick (a `--model` flag, or the planner model plan writing resolved), else
//! the role's `[agent.roles.<role>] model`, else `[agent] default_model`.
//! Graph tasks route by the ladder instead (`dispatch::model_routing`). The
//! agent is built under the role's safety layer (`agent_spawn`), its calls
//! are held to the caller's spend limit and to the day's ceiling (`[budget]
//! max_daily_usd`: no call starts once the day is spent), and its usage is
//! priced as a plan run's is. A call records only its spend, when the caller passes one: the
//! caller persists the call's episode (`persist_capture_episode`), and a
//! capture trains nothing (find-e6f156).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use crate::agent_episode::build_capture_episode;
use crate::agent_spawn::{SpawnAgentSpec, spawn_agent_scoped};
use crate::learning_helpers::{
    distillation_model_caller_on, install_capture_distillation, provider_id_for_model,
    record_persisted_provider_outcome, resolve_capture_model_slug,
};
use anyhow::{Context as _, Result};
use chrono::{DateTime, Utc};
use roko_core::agent::ProviderKind;
use roko_core::agent::resolve_model;
use roko_core::config::schema::{ModelProfile, RokoConfig};
use roko_core::pricing_snapshot::PriceSnapshot;
use roko_core::{Body, Context, Kind, Signal, Usage};
use roko_learn::runtime_feedback::{CompletedRunInput, LearningRuntime};
use roko_learn::spend_ceilings::{DailyCeiling, SpendGuard, Unlogged};

tokio::task_local! {
    /// Whether the agent calls of this task print their own progress lines,
    /// the "Agent working" ticker and the "Agent completed" summary: not
    /// while a view shows the work itself (gap-3436e7).
    static QUIET_PROGRESS: bool;
}

/// Run `work` with its agent calls printing no progress lines of their own,
/// for a caller that shows the work itself (gap-3436e7).
pub async fn without_progress_lines<F: std::future::Future>(work: F) -> F::Output {
    QUIET_PROGRESS.scope(true, work).await
}

/// Whether this task's agent calls print their progress lines.
fn prints_progress() -> bool {
    !QUIET_PROGRESS.try_with(|quiet| *quiet).unwrap_or(false)
}

/// Options for agent execution.
#[derive(Clone, Copy)]
pub struct AgentExecOpts<'a> {
    /// The prompt to send to the agent.
    pub prompt: &'a str,
    /// Working directory for the agent.
    pub workdir: &'a Path,
    /// Model to use (e.g. "claude-sonnet-4-6"). If None, the workspace's
    /// `[agent] default_model` ([`exec_model`]).
    pub model: Option<&'a str>,
    /// Reasoning effort label to pass to Claude.
    pub effort: Option<&'a str>,
    /// Additional system prompt to append.
    pub system_prompt: Option<&'a str>,
    /// Claude session id to resume, if any.
    pub resume_session: Option<&'a str>,
    /// Extra env vars for the child process (gateway config, etc).
    pub env_vars: &'a [(String, String)],
    /// Logical role used to scope safety policies and model routing.
    ///
    /// When set, the safety layer applies role-specific policies and the
    /// CascadeRouter can make role-aware model selection decisions.
    pub role: Option<&'a str>,
    /// Tool restriction. `Some("none")` disables all tools. `None` uses provider defaults.
    pub allowed_tools: Option<&'a str>,
    /// Turn cap for the run. `None` keeps the provider's own default: for
    /// the Claude CLI that is `OperatingFrequency::Theta`, 10 turns.
    pub max_turns: Option<u32>,
    /// What the run's model calls may spend (bug-187c5c): roko's tool loop
    /// asks it before each model call, and an agent that runs its own loop
    /// gets what is left of it as its own limit (the Claude CLI's
    /// `--max-budget-usd`). `None` leaves the run unbounded.
    pub spend_limit: Option<&'a Arc<SpendLimit>>,
}

/// What a run's model calls may spend: what is left of its operation's cap
/// as it starts (bug-187c5c). A model call is not made when what the run's
/// calls spent and what the costliest model call of the operation so far
/// cost would pass it, the rule plan runs keep for each model call, "as much
/// as its last" (bug-4fabd0), taken from the costliest.
#[derive(Debug)]
pub struct SpendLimit {
    left_micro_usd: u64,
    spent_micro_usd: AtomicU64,
    /// The operation's costliest model call so far, shared by its runs.
    costliest_micro_usd: Arc<AtomicU64>,
}

impl SpendLimit {
    /// A run that may spend `left_usd`, of an operation whose runs share
    /// `costliest`, the cost of its costliest model call so far in
    /// micro-USD.
    #[must_use]
    pub fn new(left_usd: f64, costliest: Arc<AtomicU64>) -> Self {
        Self {
            left_micro_usd: usd_to_micro_usd(left_usd),
            spent_micro_usd: AtomicU64::new(0),
            costliest_micro_usd: costliest,
        }
    }

    /// What the run may spend, in USD.
    #[must_use]
    pub fn left_usd(&self) -> f64 {
        micro_usd_to_usd(self.left_micro_usd)
    }

    /// Why the run's next model call must not be made, when it must not.
    fn refusal(&self) -> Option<String> {
        let spent = self.spent_micro_usd.load(Ordering::Relaxed);
        let costliest = self.costliest_micro_usd.load(Ordering::Relaxed);
        (spent.saturating_add(costliest) > self.left_micro_usd).then(|| {
            format!(
                "spend cap: this run's model calls cost ${:.4} of the ${:.4} left, and the next \
                 would cost about ${:.4}, as much as the costliest so far",
                micro_usd_to_usd(spent),
                micro_usd_to_usd(self.left_micro_usd),
                micro_usd_to_usd(costliest)
            )
        })
    }

    /// A model call of the run that cost `cost_usd` finished.
    fn record(&self, cost_usd: f64) {
        let cost = usd_to_micro_usd(cost_usd);
        self.spent_micro_usd.fetch_add(cost, Ordering::Relaxed);
        self.costliest_micro_usd.fetch_max(cost, Ordering::Relaxed);
    }
}

/// What a run's model calls are held to, as the tool loop of its model asks
/// before each one: its [`SpendLimit`], and the day's ceiling (`[budget]
/// max_daily_usd`, bug-219ca7). Each call is priced as the run's spend is
/// ([`crate::dispatch::pricing::fill_usage_cost_from_pricing`]).
#[derive(Debug)]
struct PricedLimit {
    limit: Option<Arc<SpendLimit>>,
    day: Option<SpendGuard>,
    snapshot: Option<Arc<PriceSnapshot>>,
    profile: Option<ModelProfile>,
    slug: String,
}

impl roko_agent::tool_loop::TurnBudget for PricedLimit {
    fn refuse_turn(&self) -> Option<String> {
        self.limit
            .as_ref()
            .and_then(|limit| limit.refusal())
            .or_else(|| self.day.as_ref()?.refuse_turn())
    }

    fn record_turn(&self, usage: &Usage) {
        let mut usage = *usage;
        crate::dispatch::pricing::fill_usage_cost_from_pricing(
            &mut usage,
            self.snapshot.as_deref(),
            self.profile.as_ref(),
            &self.slug,
        );
        if let Some(limit) = &self.limit {
            limit.record(f64::from(usage.cost_usd));
        }
        if let Some(day) = &self.day {
            day.record_call(f64::from(usage.cost_usd), usage.has_known_cost());
        }
    }
}

fn usd_to_micro_usd(usd: f64) -> u64 {
    (usd.max(0.0) * 1e6).round() as u64
}

fn micro_usd_to_usd(micro_usd: u64) -> f64 {
    micro_usd as f64 / 1e6
}

/// What one direct agent run returned, with the usage the provider reported.
#[derive(Debug, Clone)]
pub struct AgentCapture {
    /// `0` when the agent succeeded, `1` otherwise.
    pub exit_code: i32,
    /// The agent's rendered output text.
    pub output: String,
    /// Tokens and cost of the run. The cost is back-filled from model pricing
    /// when the provider reported tokens but no dollar amount, at the
    /// fallback rate when the model has no price (SL-02).
    pub usage: Usage,
    /// Whether the run's cost is known ([`crate::dispatch::pricing::CallCost`]):
    /// `false` for a run that ran and reported no usage (bug-c67afc).
    pub priced: bool,
    /// The model whose rates estimated the run's cost because its own model
    /// has none (SL-02), which its cost row names.
    pub priced_as: Option<String>,
    /// The run's tokens at API rates, at the price snapshot
    /// `price_snapshot_id` names (`dispatch::pricing::api_equiv`, gap-d10a97): what
    /// the call is worth even when a subscription paid for it. `None` when
    /// the snapshot does not price the model.
    pub api_equiv_usd: Option<f64>,
    /// The price snapshot behind `api_equiv_usd`.
    pub price_snapshot_id: Option<String>,
    /// API slug of the model that ran.
    pub model: String,
    /// Configured provider id of the model, or its provider kind's label when
    /// no configured provider names it.
    pub provider: String,
    /// Wall-clock milliseconds the run took.
    pub duration_ms: u64,
}

/// Run one direct agent call for `opts` and return what it produced and cost.
/// With `spend`, the call's cost is recorded there as it returns: the
/// capture episode a caller persists carries no usage, so a caller that
/// accounts for the call's spend later passes `None` (bug-86ff56).
pub async fn run_agent(
    opts: AgentExecOpts<'_>,
    spend: Option<&crate::plan_authoring::AuthoringSpend>,
) -> Result<AgentCapture> {
    let call = run_agent_capture(opts).await?;
    if let Some(spend) = spend {
        spend.record(&call).await;
    }
    Ok(call)
}

/// The model a direct agent run of `role` uses, by the precedence every
/// command outside a plan run shares
/// ([`crate::model_selection::resolve_effective_model`]): `requested`, else
/// `role`'s `[agent.roles.<role>] model`, else `[agent] default_model` when
/// its provider can run it, in the loaded `config` (user, project and
/// `ROKO_CONFIG` layers merged). It is never read off roko.toml's lines, where
/// the first `model = ` can belong to any table, such as `[agent.data_llm]`'s
/// data-screen model (RUN-04). `Err` when the pick has no configured provider.
fn exec_model(
    requested: Option<&str>,
    role: Option<&str>,
    config: &RokoConfig,
) -> Result<String, crate::model_selection::Error> {
    crate::model_selection::resolve_effective_model(
        requested.map(str::to_string),
        None,
        role.map(str::to_string),
        config,
        None,
    )
    .map(|selection| selection.effective_model_key)
}

async fn run_agent_capture(opts: AgentExecOpts<'_>) -> Result<AgentCapture> {
    let started = Instant::now();
    let routing_config = roko_core::config::loader::load_config_unified(opts.workdir)
        .with_context(|| format!("load routing config from {}", opts.workdir.display()))?;
    let model = exec_model(opts.model, opts.role, &routing_config).with_context(|| {
        format!(
            "choose the model of a direct agent run as {}",
            opts.role.unwrap_or("an agent")
        )
    })?;
    let resolved = resolve_model(&routing_config, &model);
    let snapshot =
        crate::dispatch::pricing::pricing_snapshot(&routing_config.pricing, opts.workdir);
    // bug-219ca7: no call starts once the day's spend reaches `[budget]
    // max_daily_usd`; the run's own calls count toward it as they return.
    let day = DailyCeiling::for_workspace(opts.workdir, &routing_config.budget);
    let day_left = day
        .admit_async(Unlogged::default())
        .await
        .map_err(|stop| anyhow::anyhow!("the agent run was refused: {stop}"))?;
    let day = (!day.is_off()).then(|| SpendGuard::new(day));
    // bug-187c5c: the run's model calls keep to what its operation may still
    // spend, priced as its spend is below.
    let turn_budget = (opts.spend_limit.is_some() || day.is_some()).then(|| {
        Arc::new(PricedLimit {
            limit: opts.spend_limit.cloned(),
            day,
            snapshot: snapshot.clone(),
            profile: resolved.profile.clone(),
            slug: resolved.slug.clone(),
        }) as Arc<dyn roko_agent::tool_loop::TurnBudget>
    });
    // An agent that runs its own loop stops itself at the tighter of what
    // the operation and the day have left.
    let max_budget_usd = [opts.spend_limit.map(|limit| limit.left_usd()), day_left]
        .into_iter()
        .flatten()
        .reduce(f64::min);
    let mut extra_args = Vec::new();
    if resolved.provider_kind == ProviderKind::ClaudeCli
        && let Some(session_id) = opts.resume_session
    {
        extra_args.push("--resume".to_string());
        extra_args.push(session_id.to_string());
    }
    let agent = spawn_agent_scoped(
        &routing_config,
        SpawnAgentSpec {
            model: model.clone(),
            command: routing_config.agent.command.clone(),
            timeout_ms: Some(300_000), // 5 min for CLI flows (plan generation / research tasks)
            max_turns: opts.max_turns,
            system_prompt: opts.system_prompt.map(str::to_string),
            cached_content: None,
            tools: opts.allowed_tools.map(str::to_string),
            mcp_config: None,
            working_dir: Some(opts.workdir.to_path_buf()),
            env: opts.env_vars.to_vec(),
            extra_args,
            effort: Some(opts.effort.unwrap_or("medium").to_string()),
            bare_mode: true,
            // Provider permission checks stay on unless the workspace opts
            // out with `runner.dangerously_skip_permissions`.
            dangerously_skip_permissions: routing_config.runner.dangerously_skip_permissions,
            name: format!("{}:{model}", resolved.provider_kind.label()),
            role: opts.role.map(str::to_string),
            turn_budget,
            max_budget_usd,
        },
        format!("create agent for model {model}"),
    )?;

    let prompt = Signal::builder(Kind::Prompt)
        .body(Body::text(opts.prompt))
        .build();
    tracing::info!(
        model = %model,
        role = ?opts.role,
        provider = %resolved.provider_kind.label(),
        prompt_len = opts.prompt.len(),
        max_turns = ?opts.max_turns,
        "agent_exec: dispatching prompt"
    );

    // Run agent with a concurrent progress ticker so the user sees activity
    // during long-running LLM calls (especially non-Claude backends that
    // don't emit streaming stderr).
    let tick_model = model.clone();
    let tick_provider = resolved.provider_kind.label().to_string();
    let tick_start = Instant::now();
    let progress_lines = prints_progress();
    let ticker = progress_lines.then(|| {
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(15));
            interval.tick().await; // skip immediate first tick
            loop {
                interval.tick().await;
                let elapsed = tick_start.elapsed().as_secs();
                let mins = elapsed / 60;
                let secs = elapsed % 60;
                if mins > 0 {
                    eprintln!(
                        "  ⏳ Agent working... ({mins}m {secs}s) [{tick_model} via {tick_provider}]"
                    );
                } else {
                    eprintln!("  ⏳ Agent working... ({secs}s) [{tick_model} via {tick_provider}]");
                }
            }
        })
    });
    let result = agent.run(&prompt, &Context::now()).await;
    if let Some(ticker) = ticker {
        ticker.abort();
    }

    let rendered = result.output.body.as_text().unwrap_or("").to_string();
    let elapsed_ms = started.elapsed().as_millis();
    tracing::info!(
        model = %model,
        success = result.success,
        output_len = rendered.len(),
        output_empty = rendered.trim().is_empty(),
        elapsed_ms = elapsed_ms,
        "agent_exec: agent returned"
    );
    // Print completion summary to stderr
    if progress_lines {
        let secs = elapsed_ms / 1000;
        let mins = secs / 60;
        let s = secs % 60;
        let len = rendered.len();
        if result.success {
            if mins > 0 {
                eprintln!("  ✓ Agent completed ({mins}m {s}s, {len} bytes) [{model}]");
            } else {
                eprintln!("  ✓ Agent completed ({s}s, {len} bytes) [{model}]");
            }
        } else {
            if mins > 0 {
                eprintln!("  ✗ Agent failed ({mins}m {s}s, {len} bytes) [{model}]");
            } else {
                eprintln!("  ✗ Agent failed ({s}s, {len} bytes) [{model}]");
            }
        }
    }
    if rendered.trim().is_empty() {
        tracing::warn!(
            model = %model,
            role = ?opts.role,
            "agent_exec: agent returned empty output text"
        );
    }

    let exit_code = i32::from(!result.success);
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    let mut usage = result.usage;
    crate::dispatch::pricing::fill_usage_cost_from_pricing(
        &mut usage,
        snapshot.as_deref(),
        resolved.profile.as_ref(),
        &resolved.slug,
    );
    // What the agent reported before roko priced the run, which stands.
    let cost = crate::dispatch::pricing::CallCost::of(
        &result,
        &usage,
        Some(f64::from(result.usage.cost_usd)),
        snapshot.as_deref(),
        resolved.profile.as_ref(),
        &resolved.slug,
    );
    let (api_equiv_usd, price_snapshot_id) =
        crate::dispatch::pricing::api_equiv(&result, snapshot.as_deref(), &resolved.slug).unzip();
    Ok(AgentCapture {
        exit_code,
        output: rendered,
        usage,
        priced: cost.priced,
        priced_as: cost.priced_as,
        api_equiv_usd,
        price_snapshot_id,
        provider: provider_id_for_model(&routing_config, &model)
            .unwrap_or_else(|| resolved.provider_kind.label().to_string()),
        model: resolved.slug,
        duration_ms,
    })
}

/// Persist a lightweight learning episode for a direct CLI call: agent exec,
/// plan writing and `roko research` record their calls here.
///
/// A capture records what it can know, its episode, its cost and its
/// provider's health, and trains nothing: no check settled it, so the
/// cascade router, the prompt experiments and the other learned stores are
/// left to Graph runs (find-e6f156).
///
/// The episode starts at `started_at`, the clock read as the call's work
/// began, and lasts `wall_time_ms` (bug-41e2de). `model` is the configured
/// model key or slug the call ran on; a call that ran no model, such as a
/// search API request, passes `None`, and then no model or provider is
/// credited with it.
pub async fn persist_capture_episode(
    workdir: &Path,
    agent_command: &str,
    model: Option<&str>,
    task_kind: &str,
    task_id: &str,
    prompt: &str,
    output: &str,
    success: bool,
    started_at: DateTime<Utc>,
    wall_time_ms: u64,
    resume_session: Option<&str>,
) -> Result<()> {
    persist_capture_episode_distilled_by(
        workdir,
        agent_command,
        model,
        task_kind,
        task_id,
        prompt,
        output,
        success,
        started_at,
        wall_time_ms,
        resume_session,
        None,
    )
    .await
}

/// [`persist_capture_episode`] whose episode is distilled by `distiller`, a
/// model, instead of `[agent] default_model` (bug-a0432b). A chat host's plan
/// writing keeps its distillation on the model that wrote the plan, which
/// roko's own tool loop runs.
pub async fn persist_capture_episode_distilled_by(
    workdir: &Path,
    agent_command: &str,
    model: Option<&str>,
    task_kind: &str,
    task_id: &str,
    prompt: &str,
    output: &str,
    success: bool,
    started_at: DateTime<Utc>,
    wall_time_ms: u64,
    resume_session: Option<&str>,
    distiller: Option<&str>,
) -> Result<()> {
    let config = roko_core::config::loader::load_config_unified(workdir).unwrap_or_default();
    let capture_model = resolve_capture_model_slug(&config, model);
    let provider_from_config = capture_model
        .as_deref()
        .and_then(|model_slug| provider_id_for_model(&config, model_slug))
        .or_else(|| model.and_then(|model_key| provider_id_for_model(&config, model_key)));

    let episode_model = capture_model.as_deref().or(model);
    let (mut episode, fallback_provider) = build_capture_episode(
        agent_command,
        episode_model,
        task_kind,
        task_id,
        prompt,
        output,
        success,
        started_at,
        wall_time_ms,
        resume_session,
    );
    let provider = provider_from_config.unwrap_or(fallback_provider);
    if !provider.trim().is_empty() {
        episode
            .extra
            .insert("provider".to_string(), serde_json::json!(provider.clone()));
    }

    let mut runtime = LearningRuntime::open_for_project(workdir)
        .await
        .map_err(|e| anyhow::anyhow!("open learning runtime: {e}"))?;
    install_capture_distillation(
        &mut runtime,
        workdir,
        distillation_model_caller_on(workdir, distiller),
    );

    let mut completed = CompletedRunInput::from_episode(episode);
    completed.provider = (!provider.trim().is_empty()).then_some(provider.clone());
    runtime
        .record_completed_run(completed)
        .await
        .map_err(|e| anyhow::anyhow!("record learning feedback: {e}"))?;
    // Provider health counts model calls; a capture that ran no model made
    // none. A failed run's output says why it failed (bug-9ca6d7).
    if capture_model.is_some() {
        record_persisted_provider_outcome(workdir, &provider, (!success).then_some(output))?;
    }
    Ok(())
}

/// Classification of agent crash from stderr output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentCrashClass {
    AuthenticationError,
    RateLimited,
    ContextOverflow,
    ModelNotFound,
    NetworkError,
    /// The agent ran into roko's time limit for one call and was stopped
    /// (gap-11d870): the adapters' `"timed out after <N> ms"`.
    Timeout,
    /// The agent used every turn its turn cap allows before it finished
    /// (bug-09cc5f): the Claude CLI's `error_max_turns`, or a tool loop
    /// stopped at its cap. Not retriable: the same prompt under the same cap
    /// would most likely stop there again.
    TurnCapReached,
    /// The agent's run stopped at its spend limit (bug-187c5c): roko's tool
    /// loop refused a model call its [`SpendLimit`] could not pay for, or the
    /// Claude CLI stopped at its `--max-budget-usd`. Not retriable: the same
    /// prompt under what is left would stop there again.
    BudgetExhausted,
    Unknown,
}

impl AgentCrashClass {
    /// Whether this crash class is worth retrying automatically.
    ///
    /// `Unknown` is treated as retriable because the agent process can crash
    /// for transient reasons (OOM kill, signal, subprocess race) that a fresh
    /// invocation will not reproduce. Callers should cap Unknown retries lower
    /// than the cap used for `RateLimited`/`NetworkError`.
    pub fn is_retriable(&self) -> bool {
        matches!(
            self,
            Self::RateLimited | Self::NetworkError | Self::Timeout | Self::Unknown
        )
    }

    /// Human-readable hint for recovering from this crash class.
    pub fn recovery_hint(&self) -> &str {
        match self {
            Self::AuthenticationError => {
                "Check your API key: ensure the correct key is set in the environment or roko.toml"
            }
            Self::RateLimited => {
                "Rate limited by the provider; wait a moment and retry, or switch models"
            }
            Self::ContextOverflow => {
                "Prompt exceeds the model's context window; reduce input size or switch to a larger-context model"
            }
            Self::ModelNotFound => {
                "The requested model was not found; check the model name in roko.toml or provider docs"
            }
            Self::NetworkError => {
                "Network error reaching the provider; check your connection and try again"
            }
            Self::Timeout => {
                "The agent ran into roko's time limit for one call and was stopped; a faster \
                 model, or a smaller request, finishes in time"
            }
            Self::TurnCapReached => {
                "The agent used every turn its turn cap allows before it finished; a narrower \
                 request, or one that names the files involved, needs fewer turns"
            }
            Self::BudgetExhausted => {
                "The agent stopped at its spend limit; a higher cap, or a smaller request, lets \
                 it finish"
            }
            Self::Unknown => "Agent crashed for an unknown reason; inspect the full stderr output",
        }
    }
}

/// Classify an agent crash from its stderr output.
///
/// Uses simple `contains()` checks — no regex needed.
pub fn classify_agent_crash(stderr: &str) -> AgentCrashClass {
    // An adapter that stopped the agent at its time limit says so in its own
    // words, which name no provider error (gap-11d870).
    if timed_out_after_secs(stderr).is_some() {
        return AgentCrashClass::Timeout;
    }
    // So does a run stopped at its turn cap, whose turn count could read as a
    // status code ("turns=429") below (bug-09cc5f).
    if roko_agent::provider::error_classify::detect_turn_cap(stderr).is_some() {
        return AgentCrashClass::TurnCapReached;
    }
    // A run stopped at its spend limit says so first (bug-187c5c), whatever
    // numbers follow.
    if stderr.trim_start().starts_with("Budget exhausted:") {
        return AgentCrashClass::BudgetExhausted;
    }
    // Check most-specific patterns first.
    if stderr.contains("401")
        || stderr.contains("invalid_api_key")
        || stderr.contains("Missing API key")
    {
        return AgentCrashClass::AuthenticationError;
    }
    if stderr.contains("429") || stderr.contains("rate_limit") {
        return AgentCrashClass::RateLimited;
    }
    if stderr.contains("context_length_exceeded") || stderr.contains("too many tokens") {
        return AgentCrashClass::ContextOverflow;
    }
    if stderr.contains("model_not_found") || stderr.contains("does not exist") {
        return AgentCrashClass::ModelNotFound;
    }
    if stderr.contains("connection")
        || stderr.contains("timeout")
        || stderr.contains("ECONNREFUSED")
    {
        return AgentCrashClass::NetworkError;
    }
    AgentCrashClass::Unknown
}

/// The time limit, in whole seconds, that an agent call whose output is
/// `output` ran into, when an adapter stopped it there: its
/// `"timed out after <N> ms"`, the form `detect_attempt_timeout` reads
/// (gap-11d870).
pub fn timed_out_after_secs(output: &str) -> Option<u64> {
    use roko_agent::provider::error_classify::ATTEMPT_TIMEOUT_MARKER;

    output
        .match_indices(ATTEMPT_TIMEOUT_MARKER)
        .find_map(|(at, marker)| {
            let rest = output[at + marker.len()..].trim_start();
            let digits = rest.chars().take_while(char::is_ascii_digit).count();
            let millis: u64 = rest[..digits].parse().ok()?;
            rest[digits..]
                .trim_start()
                .starts_with("ms")
                .then_some(millis / 1000)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan_authoring::AuthoringSpend;
    use roko_learn::episode_logger::EpisodeLogger;
    use tempfile::TempDir;

    /// A workspace whose roko.toml names `[agent] default_model = "model-a"`
    /// and, in a later table, the data-screen model `model-b`; with
    /// `providers`, a provider that can run `model-a` and the researcher
    /// role's `model-r`, whose override `[agent.roles.researcher]` names it.
    fn workspace_with_data_screen_model(providers: bool) -> TempDir {
        let tmp = TempDir::new().expect("tempdir");
        // A provider command that exists, so the provider can run.
        let command = std::env::current_exe().expect("test binary path");
        let routing = if providers {
            format!(
                "[providers.local]\nkind = \"claude_cli\"\ncommand = {command:?}\n\n\
                 [models.model-a]\nprovider = \"local\"\nslug = \"model-a\"\n\n\
                 [models.model-r]\nprovider = \"local\"\nslug = \"model-r\"\n\n\
                 [agent.roles.researcher]\nmodel = \"model-r\"\n\n",
                command = command.display().to_string()
            )
        } else {
            String::new()
        };
        std::fs::write(
            tmp.path().join("roko.toml"),
            format!(
                "[agent]\ndefault_model = \"model-a\"\ncommand = \"claude\"\n\n{routing}\
                 [agent.data_llm]\nmodel = \"model-b\"\n"
            ),
        )
        .expect("write roko.toml");
        tmp
    }

    /// RUN-04: a direct agent run that names no model runs on the loaded
    /// config's `[agent] default_model`, never on whichever `model = ` line
    /// comes first in roko.toml (here the data-screen model).
    #[test]
    fn exec_model_without_a_request_is_the_agent_default_model() {
        for providers in [false, true] {
            let tmp = workspace_with_data_screen_model(providers);
            let config =
                roko_core::config::loader::load_config_unified(tmp.path()).expect("load roko.toml");
            assert_ne!(
                exec_model(None, None, &config).ok().as_deref(),
                Some("model-b"),
                "providers configured: {providers}"
            );
        }
        let tmp = workspace_with_data_screen_model(true);
        let config =
            roko_core::config::loader::load_config_unified(tmp.path()).expect("load roko.toml");
        assert_eq!(exec_model(None, None, &config).as_deref(), Ok("model-a"));
    }

    /// find-afeb1b: a direct agent run picks its model as every command
    /// outside a plan run does: the request, else the role's
    /// `[agent.roles.<role>] model`, else `[agent] default_model`. A
    /// researcher's override wins over the default; a `--model` wins over both.
    #[test]
    fn exec_model_follows_flag_then_role_then_default() {
        let tmp = workspace_with_data_screen_model(true);
        let config =
            roko_core::config::loader::load_config_unified(tmp.path()).expect("load roko.toml");

        assert_eq!(
            exec_model(None, Some("researcher"), &config).as_deref(),
            Ok("model-r")
        );
        assert_eq!(
            exec_model(Some("model-a"), Some("researcher"), &config).as_deref(),
            Ok("model-a")
        );
        assert_eq!(
            exec_model(None, Some("strategist"), &config).as_deref(),
            Ok("model-a"),
            "a role with no override runs on the default"
        );
    }

    #[tokio::test]
    async fn persist_capture_episode_records_learning_episode() {
        let tmp = TempDir::new().expect("tempdir");
        let started_at = Utc::now() - chrono::TimeDelta::minutes(1);

        persist_capture_episode(
            tmp.path(),
            "claude",
            Some("claude-sonnet-4-6"),
            "plan-generate",
            "plan:generate:demo",
            "prompt body",
            "output body",
            true,
            started_at,
            42,
            Some("sess-1"),
        )
        .await
        .expect("persist capture episode");

        let episodes_path = tmp.path().join(".roko").join("episodes.jsonl");
        let episodes = EpisodeLogger::read_all_lossy(&episodes_path).await.unwrap();
        assert_eq!(episodes.len(), 1);
        let episode = &episodes[0];
        assert_eq!(episode.agent_id, "claude");
        assert_eq!(episode.task_id, "plan:generate:demo");
        assert_eq!(episode.kind, "agent_turn");
        assert_eq!(episode.model, "claude-sonnet-4-6");
        assert!(episode.success);
        // The logged episode keeps the call's start and lasts its 42 ms
        // (bug-41e2de).
        assert_eq!(episode.started_at, started_at);
        assert_eq!(
            (episode.completed_at - episode.started_at).num_milliseconds(),
            42
        );
        assert_eq!(
            episode.extra.get("task_kind"),
            Some(&serde_json::json!("plan-generate"))
        );
        assert_eq!(
            episode.extra.get("task_category"),
            Some(&serde_json::json!("scaffolding"))
        );
        assert_eq!(
            episode.extra.get("plan_id"),
            Some(&serde_json::json!("demo"))
        );
        assert_eq!(
            episode.extra.get("provider"),
            Some(&serde_json::json!("anthropic"))
        );
        assert_eq!(
            episode.extra.get("role"),
            Some(&serde_json::json!("Strategist"))
        );
        assert_eq!(
            episode.extra.get("complexity_band"),
            Some(&serde_json::json!("standard"))
        );
        assert_eq!(
            episode.extra.get("session_id"),
            Some(&serde_json::json!("sess-1"))
        );
        assert!(
            !tmp.path()
                .join(".roko")
                .join("learn")
                .join("episodes.jsonl")
                .exists()
        );
        assert!(
            !tmp.path()
                .join(".roko")
                .join("memory")
                .join("episodes.jsonl")
                .exists()
        );
    }

    /// A workspace config whose model key `glm-mini` is `glm-5.1` on the
    /// OpenAI-compatible provider `zai`.
    const GLM_MINI_CONFIG: &str = r#"
[agent]
default_model = "glm-mini"
command = "claude"

[providers.zai]
kind = "openai_compat"
base_url = "https://api.z.ai/api/paas/v4"
api_key_env = ""

[models.glm-mini]
provider = "zai"
slug = "glm-5.1"
context_window = 131072
tool_format = "openai_json"
"#;

    #[tokio::test]
    async fn persist_capture_episode_resolves_model_key_to_slug_and_provider() {
        let tmp = TempDir::new().expect("tempdir");
        std::fs::write(tmp.path().join("roko.toml"), GLM_MINI_CONFIG).expect("write roko.toml");

        persist_capture_episode(
            tmp.path(),
            "claude",
            Some("glm-mini"),
            "plan-generate",
            "plan:generate:glm",
            "prompt body",
            "output body",
            true,
            Utc::now(),
            42,
            None,
        )
        .await
        .expect("persist capture episode");

        let episodes_path = tmp.path().join(".roko").join("episodes.jsonl");
        let episodes = EpisodeLogger::read_all_lossy(&episodes_path).await.unwrap();
        assert_eq!(episodes.len(), 1);
        assert!(!tmp.path().join(".roko/learn/episodes.jsonl").exists());
        assert!(!tmp.path().join(".roko/memory/episodes.jsonl").exists());
        assert_eq!(episodes[0].model, "glm-5.1");
        assert_eq!(
            episodes[0].extra.get("provider"),
            Some(&serde_json::json!("zai"))
        );

        // A capture trains no router (find-e6f156).
        assert!(!tmp.path().join(".roko/learn/cascade-router.json").exists());

        let health_path = tmp
            .path()
            .join(".roko")
            .join("learn")
            .join("provider-health.json");
        let health: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(health_path).unwrap()).unwrap();
        assert_eq!(
            health
                .pointer("/providers/zai/total_requests")
                .and_then(serde_json::Value::as_u64),
            Some(1)
        );
    }

    /// find-e6f156: `roko research` records its calls as captures, and a
    /// capture, passed or failed, leaves the cascade router and the prompt
    /// experiments as they were: no check settled it. Graph runs train them
    /// (`runtime_feedback::routing`'s sink, saved at the run's end by
    /// `graph_execution::learning_commit`). The capture is still recorded,
    /// with its provider's health.
    #[tokio::test]
    async fn a_research_capture_leaves_the_router_as_it_was() {
        let tmp = TempDir::new().expect("tempdir");
        std::fs::write(tmp.path().join("roko.toml"), GLM_MINI_CONFIG).expect("write roko.toml");
        let learn = tmp.path().join(".roko/learn");
        std::fs::create_dir_all(&learn).expect("create .roko/learn");
        let router = r#"{"model_slugs":["glm-5.1"],"confidence_stats":{}}"#;
        let experiments = r#"{"experiments":{}}"#;
        std::fs::write(learn.join("cascade-router.json"), router).expect("seed the router");
        std::fs::write(learn.join("experiments.json"), experiments).expect("seed experiments");

        for (task, success) in [("rust-editions", true), ("tokio-runtime", false)] {
            persist_capture_episode(
                tmp.path(),
                "claude",
                Some("glm-mini"),
                "research-topic",
                &format!("research:topic:{task}"),
                "what changed",
                "a summary",
                success,
                Utc::now(),
                1_200,
                None,
            )
            .await
            .expect("persist capture episode");
        }

        assert_eq!(
            std::fs::read_to_string(learn.join("cascade-router.json")).expect("router"),
            router
        );
        assert_eq!(
            std::fs::read_to_string(learn.join("experiments.json")).expect("experiments"),
            experiments
        );
        assert!(
            !learn.join("wal").exists(),
            "nothing journaled for the router"
        );
        let episodes = EpisodeLogger::read_all_lossy(&tmp.path().join(".roko/episodes.jsonl"))
            .await
            .expect("read episodes");
        assert_eq!(episodes.len(), 2);
        let health = roko_learn::provider_health::ProviderHealthRegistry::load_or_new(
            &learn.join("provider-health.json"),
        )
        .get("zai");
        assert_eq!(health.total_requests, 2);
    }

    /// LEARN-04: a capture that names no model, such as `roko research
    /// search`'s search API request, made no model call: its episode names no
    /// model, and neither the workspace's default model nor that model's
    /// provider is credited with it.
    #[tokio::test]
    async fn capture_without_a_model_credits_no_model() {
        let tmp = TempDir::new().expect("tempdir");
        std::fs::write(tmp.path().join("roko.toml"), GLM_MINI_CONFIG).expect("write roko.toml");

        persist_capture_episode(
            tmp.path(),
            "perplexity",
            None,
            "research-search",
            "research:search:rust-editions",
            "rust editions",
            "0 results",
            false,
            Utc::now(),
            42,
            None,
        )
        .await
        .expect("persist capture episode");

        let episodes_path = tmp.path().join(".roko").join("episodes.jsonl");
        let episodes = EpisodeLogger::read_all_lossy(&episodes_path).await.unwrap();
        assert_eq!(episodes.len(), 1);
        assert_eq!(episodes[0].model, "", "no model ran");
        assert_eq!(
            episodes[0].extra.get("provider"),
            Some(&serde_json::json!("perplexity"))
        );
        assert!(
            !tmp.path().join(".roko/learn/provider-health.json").exists(),
            "no model call, so no provider outcome"
        );
    }

    /// bug-9ca6d7: a failed agent run records its provider's health under
    /// the class the shared failure classifier reads from its output, the
    /// one Graph dispatch's provider health uses, not `Unknown`. An
    /// OpenAI-compatible 401 reaches it as "provider error: authentication
    /// failed", an auth failure (bug-0b7695); text no rule names stays
    /// unknown.
    #[tokio::test]
    async fn classified_failure_through_agent_exec_is_not_recorded_as_unknown() {
        use roko_learn::provider_health::{ErrorClass, ProviderHealthRegistry};

        for (output, class) in [
            (
                "agent error (zai): provider error: authentication failed",
                ErrorClass::AuthFailure,
            ),
            ("HTTP 429 Too Many Requests", ErrorClass::RateLimit),
            ("request timed out after 30s", ErrorClass::Timeout),
            ("the agent stopped", ErrorClass::Unknown),
        ] {
            let tmp = TempDir::new().expect("tempdir");
            std::fs::write(tmp.path().join("roko.toml"), GLM_MINI_CONFIG).expect("write roko.toml");

            persist_capture_episode(
                tmp.path(),
                "claude",
                Some("glm-mini"),
                "plan-generate",
                "plan:generate:glm",
                "prompt body",
                output,
                false,
                Utc::now(),
                42,
                None,
            )
            .await
            .expect("persist capture episode");

            let health_path = tmp.path().join(".roko/learn/provider-health.json");
            let health = ProviderHealthRegistry::load_or_new(&health_path).get("zai");
            let classes: Vec<ErrorClass> = health
                .failure_window
                .iter()
                .map(|failure| failure.error_class)
                .collect();
            assert_eq!(classes, [class], "{output}");
        }
    }

    #[test]
    fn dispatch_surfaces_provide_episodes() {
        // generate_plan names the episode (pipeline.rs) and records it
        // through its planner calls' phase (planner_call.rs).
        let generator = ["pipeline.rs", "planner_call.rs"]
            .map(|file| {
                std::fs::read_to_string(
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("src/plan_generate")
                        .join(file),
                )
                .unwrap()
            })
            .concat();
        assert!(
            generator.contains("\"plan-generate\"")
                && generator.contains("persist_capture_episode"),
            "generate_plan must persist a plan-generate episode"
        );
    }

    #[test]
    fn classify_agent_crash_auth() {
        assert_eq!(
            classify_agent_crash("error: 401 Unauthorized"),
            AgentCrashClass::AuthenticationError
        );
        assert_eq!(
            classify_agent_crash("invalid_api_key: check your key"),
            AgentCrashClass::AuthenticationError
        );
        assert_eq!(
            classify_agent_crash("Missing API key"),
            AgentCrashClass::AuthenticationError
        );
    }

    #[test]
    fn classify_agent_crash_rate_limit() {
        assert_eq!(
            classify_agent_crash("HTTP 429 Too Many Requests"),
            AgentCrashClass::RateLimited
        );
        assert_eq!(
            classify_agent_crash("rate_limit exceeded"),
            AgentCrashClass::RateLimited
        );
    }

    #[test]
    fn classify_agent_crash_context() {
        assert_eq!(
            classify_agent_crash("context_length_exceeded"),
            AgentCrashClass::ContextOverflow
        );
        assert_eq!(
            classify_agent_crash("too many tokens for this model"),
            AgentCrashClass::ContextOverflow
        );
    }

    #[test]
    fn classify_agent_crash_model() {
        assert_eq!(
            classify_agent_crash("model_not_found: gpt-99"),
            AgentCrashClass::ModelNotFound
        );
        assert_eq!(
            classify_agent_crash("The model does not exist"),
            AgentCrashClass::ModelNotFound
        );
    }

    #[test]
    fn classify_agent_crash_network() {
        assert_eq!(
            classify_agent_crash("connection refused"),
            AgentCrashClass::NetworkError
        );
        assert_eq!(
            classify_agent_crash("request timeout after 30s"),
            AgentCrashClass::NetworkError
        );
        assert_eq!(
            classify_agent_crash("ECONNREFUSED 127.0.0.1:443"),
            AgentCrashClass::NetworkError
        );
    }

    #[test]
    fn classify_agent_crash_unknown() {
        assert_eq!(
            classify_agent_crash("segfault at 0xdeadbeef"),
            AgentCrashClass::Unknown
        );
    }

    /// bug-187c5c: a run that may spend $0.10 makes a model call while what
    /// it spent and the costliest model call of its operation so far stay
    /// within that, so the call that would pass it is refused before it is
    /// made. The runs of one operation share the costliest call, and a run
    /// stopped there is not retried.
    #[test]
    fn the_generation_budget_refuses_the_call_that_would_pass_the_cap() {
        use roko_agent::tool_loop::TurnBudget as _;

        let costliest = Arc::new(AtomicU64::new(0));
        let priced = |cost_usd: f32| Usage {
            input_tokens: 1_000,
            output_tokens: 100,
            cost_usd,
            ..Usage::default()
        };
        let run = |left: f64| PricedLimit {
            limit: Some(Arc::new(SpendLimit::new(left, Arc::clone(&costliest)))),
            day: None,
            snapshot: None,
            profile: None,
            slug: "gpt-test".to_string(),
        };
        let first = run(0.10);
        assert_eq!(
            first.refuse_turn(),
            None,
            "nothing spent, nothing to expect"
        );
        first.record_turn(&priced(0.04));
        assert_eq!(first.refuse_turn(), None, "0.04 and 0.04 are within 0.10");
        first.record_turn(&priced(0.02));
        assert_eq!(first.refuse_turn(), None, "0.06 and 0.04 reach it, no more");
        first.record_turn(&priced(0.01));
        let refused = first.refuse_turn().expect("0.07 and 0.04 pass it");
        assert_eq!(
            refused,
            "spend cap: this run's model calls cost $0.0700 of the $0.1000 left, and the next \
             would cost about $0.0400, as much as the costliest so far"
        );
        // The operation's next run expects its costliest call too.
        assert!(
            run(0.03).refuse_turn().is_some(),
            "0.04 is over the 0.03 left"
        );
        let roomy = run(0.05);
        assert_eq!(roomy.refuse_turn(), None);
        let left = roomy.limit.as_ref().map(|limit| limit.left_usd());
        assert!(
            left.is_some_and(|left| (left - 0.05).abs() < 1e-9),
            "{left:?}"
        );

        // The tool loop's stop and the Claude CLI's own say so first.
        for output in [
            format!("Budget exhausted: {refused}"),
            "Budget exhausted: the Claude CLI stopped at its spend limit (--max-budget-usd \
             $0.1000) after $0.1032"
                .to_string(),
        ] {
            assert_eq!(
                classify_agent_crash(&output),
                AgentCrashClass::BudgetExhausted
            );
        }
        assert!(!AgentCrashClass::BudgetExhausted.is_retriable());
    }

    /// gap-11d870: an agent an adapter stopped at its time limit is a
    /// timeout, with the limit in seconds; a provider's own request timeout
    /// is not.
    #[test]
    fn classify_agent_crash_timeout() {
        for output in [
            "timed out after 300000 ms",
            "exit 1: timed out after 300000ms",
        ] {
            assert_eq!(classify_agent_crash(output), AgentCrashClass::Timeout);
            assert_eq!(timed_out_after_secs(output), Some(300), "{output}");
        }
        assert_eq!(timed_out_after_secs("request timed out after 90s"), None);
        assert_ne!(
            classify_agent_crash("request timed out after 90s"),
            AgentCrashClass::Timeout
        );
        assert!(AgentCrashClass::Timeout.is_retriable());
    }

    /// bug-09cc5f: an agent stopped at its turn cap is its own class, never
    /// `Unknown`, whichever adapter stopped it, and a turn count that reads
    /// like a status code does not make it an auth or rate-limit failure.
    #[test]
    fn classify_agent_crash_turn_cap() {
        use roko_agent::provider::error_classify::{GEMINI_TURN_LIMIT, TurnCapHit};

        let claude_cli = TurnCapHit {
            num_turns: Some(31),
            cap: Some(30),
        }
        .to_string();
        for output in [
            claude_cli.as_str(),
            "agent turn cap reached (turns=429, cap=401)",
            GEMINI_TURN_LIMIT,
        ] {
            assert_eq!(
                classify_agent_crash(output),
                AgentCrashClass::TurnCapReached,
                "{output}"
            );
        }
        assert!(!AgentCrashClass::TurnCapReached.is_retriable());
    }

    #[test]
    fn retriable_variants() {
        assert!(!AgentCrashClass::AuthenticationError.is_retriable());
        assert!(AgentCrashClass::RateLimited.is_retriable());
        assert!(!AgentCrashClass::ContextOverflow.is_retriable());
        assert!(!AgentCrashClass::ModelNotFound.is_retriable());
        assert!(AgentCrashClass::NetworkError.is_retriable());
        // Unknown is retriable: agent can crash for transient reasons (OOM,
        // signal) that a fresh invocation will not reproduce.
        assert!(AgentCrashClass::Unknown.is_retriable());
    }

    #[test]
    fn recovery_hints_non_empty() {
        let variants = [
            AgentCrashClass::AuthenticationError,
            AgentCrashClass::RateLimited,
            AgentCrashClass::ContextOverflow,
            AgentCrashClass::ModelNotFound,
            AgentCrashClass::NetworkError,
            AgentCrashClass::TurnCapReached,
            AgentCrashClass::Unknown,
        ];
        for v in variants {
            assert!(
                !v.recovery_hint().is_empty(),
                "{v:?} hint must not be empty"
            );
        }
    }

    /// What the fake planner charges per call. A power of two, so it survives
    /// the provider usage's `f32` exactly.
    const CALL_COST_USD: f64 = 0.0625;

    const DEMO_PLAN: &str = r#"[meta]
plan = "demo"
total = 1
done = 0
status = "ready"
max_parallel = 1

[[task]]
id = "T01"
title = "Write the hello world program"
description = "Create hello/main.rs, a Rust program that prints hello world."
status = "ready"
role = "implementer"
tier = "focused"
files = ["hello/main.rs"]
depends_on = []

[[task.verify]]
phase = "structural"
command = "test -f hello/main.rs"
fail_msg = "hello/main.rs was not written"
"#;

    /// A workspace whose only model runs a fake Claude CLI: it answers every
    /// prompt with [`DEMO_PLAN`] in a fenced toml block and reports
    /// [`CALL_COST_USD`].
    fn fake_planner_workspace() -> TempDir {
        fake_planner_serving("claude-sonnet-4-6")
    }

    /// [`fake_planner_workspace`], with its model and fake CLI on `slug`.
    fn fake_planner_serving(slug: &str) -> TempDir {
        use std::os::unix::fs::PermissionsExt;

        let workspace = TempDir::new().expect("workspace");
        let text = format!("```toml\n{DEMO_PLAN}```\n");
        let assistant = serde_json::json!({
            "type": "assistant",
            "message": {"content": [{"type": "text", "text": text}]},
        });
        let result = serde_json::json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "result": text,
            "model": slug,
            "total_cost_usd": CALL_COST_USD,
            "usage": {"input_tokens": 1200, "output_tokens": 340},
        });
        let script = workspace.path().join("fake-claude");
        std::fs::write(
            &script,
            format!("#!/bin/sh\ncat >/dev/null\ncat <<'JSON'\n{assistant}\n{result}\nJSON\n"),
        )
        .expect("write fake provider");
        let mut permissions = std::fs::metadata(&script)
            .expect("fake provider metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&script, permissions).expect("make fake provider executable");
        std::fs::write(
            workspace.path().join("roko.toml"),
            format!(
                r#"[agent]
default_model = "fake-model"

[providers.fake-cli]
kind = "claude_cli"
command = {script:?}

[models.fake-model]
provider = "fake-cli"
slug = {slug:?}
context_window = 200000

# One planner call per generation: these tests count cost rows, and the
# spec-quality gate would ask again for this minimal plan (3218).
[spec_quality]
mode = "off"
"#,
                script = script.display().to_string()
            ),
        )
        .expect("write roko.toml");
        workspace
    }

    /// The rows of `.roko/learn/costs.jsonl`, leaving out the background
    /// distillation call's, which is recorded under its own role.
    fn agent_cost_rows(workdir: &Path) -> Vec<serde_json::Value> {
        std::fs::read_to_string(workdir.join(".roko").join("learn").join("costs.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("JSONL row"))
            .filter(|row| row["role"] != crate::learning_helpers::DISTILLATION_ROLE)
            .collect()
    }

    /// bug-ac5432: a plan generation leaves one cost record for its one agent
    /// call, carrying the reported cost. The generation episode adds no $0
    /// row beside it.
    #[tokio::test]
    async fn plan_generation_writes_one_cost_record() {
        let workspace = fake_planner_workspace();

        let request = crate::plan_generate::PlanRequest::new(
            crate::plan_generate::PlanSource::Text {
                text: "# Demo\n\nPrint hello world.\n",
                kind: "prompt",
            },
            "demo",
            workspace.path(),
        );
        let (_, outcome) = crate::plan_generate::generate_plan(request)
            .await
            .expect("generate plan");
        // bug-a0432b: the outcome says what the generation cost.
        assert!(
            (outcome.cost_usd - CALL_COST_USD).abs() < 1e-6,
            "{outcome:?}"
        );

        let rows = agent_cost_rows(workspace.path());
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["cost_usd"], CALL_COST_USD);
        assert_eq!(rows[0]["plan_id"], "demo");
        assert_eq!(
            rows[0]["task_id"],
            crate::plan_authoring::GENERATION_SPEND_TASK_ID
        );
    }

    /// bug-ac5432: an agent call given the plan's spend records the reported
    /// cost against the plan, where it used to leave only a $0 row.
    #[tokio::test]
    async fn plan_generate_records_the_agent_spend() {
        let workspace = fake_planner_workspace();
        let spend =
            crate::plan_authoring::AuthoringSpend::generation(workspace.path(), "demo", None);

        let call = run_agent(
            AgentExecOpts {
                prompt: "Plan the demo.",
                workdir: workspace.path(),
                model: Some("fake-model"),
                effort: Some("high"),
                system_prompt: None,
                resume_session: None,
                env_vars: &[],
                role: Some("strategist"),
                allowed_tools: None,
                max_turns: None,
                spend_limit: None,
            },
            Some(&spend),
        )
        .await
        .expect("run agent");

        assert_eq!(call.exit_code, 0);
        let rows = agent_cost_rows(workspace.path());
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["cost_usd"], CALL_COST_USD);
        assert_eq!(rows[0]["input_tokens"], 1200);
        assert_eq!(rows[0]["plan_id"], "demo");
    }

    /// gap-d10a97: a plan-authoring call's cost row and efficiency event carry
    /// the call's cost at API rates and the price snapshot that priced it, as
    /// a Graph helper call's rows do.
    #[tokio::test]
    async fn plan_authoring_cost_row_carries_api_equiv_usd() {
        use crate::plan_authoring::GENERATION_SPEND_TASK_ID;
        use roko_core::pricing_snapshot::{PriceSnapshot, TokenCounts};

        // A model the built-in price snapshot lists.
        let workspace = fake_planner_serving("claude-sonnet-5");
        let spend = AuthoringSpend::generation(workspace.path(), "demo", None);

        let call = run_agent(
            AgentExecOpts {
                prompt: "Plan the demo.",
                workdir: workspace.path(),
                model: Some("fake-model"),
                effort: Some("high"),
                system_prompt: None,
                resume_session: None,
                env_vars: &[],
                role: Some("strategist"),
                allowed_tools: None,
                max_turns: None,
                spend_limit: None,
            },
            Some(&spend),
        )
        .await
        .expect("run agent");

        assert_eq!(call.exit_code, 0);
        let snapshot = PriceSnapshot::builtin().expect("built-in price snapshot");
        let tokens = TokenCounts {
            input: 1200,
            output: 340,
            ..TokenCounts::default()
        };
        let expected = snapshot
            .price("claude-sonnet-5", &tokens)
            .expect("a price")
            .api_equiv_usd;
        let efficiency_log = workspace.path().join(".roko/learn/efficiency.jsonl");
        let efficiency = std::fs::read_to_string(efficiency_log).expect("efficiency log");
        let events = efficiency
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("JSONL row"))
            .filter(|row| row["task_id"] == GENERATION_SPEND_TASK_ID)
            .collect::<Vec<_>>();
        let rows = agent_cost_rows(workspace.path());
        assert_eq!((rows.len(), events.len()), (1, 1), "{rows:?} {events:?}");
        for row in rows.iter().chain(&events) {
            let api_equiv_usd = row["api_equiv_usd"].as_f64().expect("api_equiv_usd");
            assert!((api_equiv_usd - expected).abs() < 1e-12, "{row}");
            assert_eq!(row["price_snapshot_id"], snapshot.id(), "{row}");
        }
    }

    /// bug-86ff56: a one-off call, as `roko research` makes them, records the
    /// reported cost under the operation's task and role, with no plan id.
    #[tokio::test]
    async fn research_calls_record_spend() {
        let workspace = fake_planner_workspace();
        let task_id = "research:topic:graph-engines";
        let spend = AuthoringSpend::operation(workspace.path(), task_id, "researcher");

        let call = run_agent(
            AgentExecOpts {
                prompt: "Research graph engines.",
                workdir: workspace.path(),
                model: Some("fake-model"),
                effort: None,
                system_prompt: None,
                resume_session: None,
                env_vars: &[],
                role: Some("researcher"),
                allowed_tools: Some("Read,Write,Edit"),
                max_turns: None,
                spend_limit: None,
            },
            Some(&spend),
        )
        .await
        .expect("run agent");

        assert_eq!(call.exit_code, 0);
        let rows = agent_cost_rows(workspace.path());
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["cost_usd"], CALL_COST_USD);
        assert_eq!(rows[0]["role"], "researcher");
        assert_eq!(rows[0]["plan_id"], "");
        assert_eq!(rows[0]["task_id"], task_id);
        let efficiency_log = workspace.path().join(".roko/learn/efficiency.jsonl");
        let efficiency = std::fs::read_to_string(efficiency_log).expect("efficiency log");
        assert!(
            efficiency.contains(&format!("\"attempt_id\":\"{task_id}/a1\"")),
            "{efficiency}"
        );
    }
}
