//! Helper model calls an attempt makes outside its agent run (bug-62e3f4).
//!
//! After a failed gate, verification asks the cheap helper model
//! ([`select_cheap_model_key`]) for an error diagnosis and, in the
//! background, a gate reflection. Each goes through a [`HelperAgent`],
//! which counts its call toward the attempt whose verify steps are settling
//! ([`HelperCalls::scope`]). The attempt then waits for
//! them and accounts every call like a dispatch
//! ([`GraphTaskDispatcher::settle_helper_calls`]): its spend on the task and
//! plan budgets, a cost row and an efficiency row keyed by the attempt, and
//! their totals on the attempt's verdict and episode. A try the plan's budget
//! stopped is checked with no helper call at all ([`HelperCalls::local_only`],
//! bug-3e04a6): nothing is left to pay for one. The model checks that leaves
//! out are noted ([`HelperCalls::skip_model_check`]), and a try that passed
//! without them is not fully checked (bug-b364d9).
//!
//! An audit worker's model calls write the same two rows, keyed by the
//! attempt they audit ([`GraphTaskDispatcher::audit_call_log`],
//! gap-dd9c2e), and charge no budget: their spend is on the run's audit
//! line.
//!
//! Each side call's cost also reaches the hub, as a `side_call_usd.<role>`
//! efficiency event ([`roko_core::dashboard_snapshot::side_call_usd_metric`])
//! that names the try that made the call (gap-1430ea), so the run's summary
//! and dashboard count what its cost rows bill (bug-11e54b).

use roko_core::pricing_snapshot::PriceSnapshot;
use roko_learn::efficiency::ExecutedRow;
use roko_learn::telemetry::{CostSource, HelperCallsUsage};

use super::served_model::{is_cli_backend, same_model};
use super::tui_forward::append_jsonl_line_async;
use super::*;
use crate::audit::worker::{AuditUnit, CallLog, CheckCall};
use crate::dispatch::pricing::api_equiv;

/// `role` of a helper call's cost and efficiency rows.
const HELPER_ROLE: &str = "helper";

/// `role` of an audit check's cost and efficiency rows: an inline check's
/// (gap-73c98e) and an audit worker's (gap-dd9c2e).
pub(super) const AUDIT_ROLE: &str = "audit";

/// How much longer than one helper call's own timeout an attempt waits for
/// its helper calls to finish.
const HELPER_SETTLE_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

tokio::task_local! {
    /// The helper calls of the attempt whose verify steps are settling.
    static HELPER_CALLS: HelperCalls;
}

/// One provider call an attempt made beside its agent run's result: a
/// helper call after a failed gate, or a call provider failover refused
/// (bug-220385). Each gets its own cost and efficiency rows
/// ([`GraphTaskDispatcher::write_side_call_rows`]).
#[derive(Debug, Clone)]
pub(super) struct SideCall {
    provider_id: String,
    /// Slug the bridge launched.
    model_slug: String,
    /// Model the provider reported serving, when it named one.
    model_reported: Option<String>,
    usage: roko_core::Usage,
    /// Where `usage` came from (S01 §4.4): `estimated` for a call that
    /// streamed it and was cut off (gap-288e38).
    cost_source: CostSource,
    /// Model calls the agent reported, when it reported a count.
    turns: Option<u32>,
    duration_ms: u64,
    success: bool,
    /// Whether roko could price the call (backlog 2109, bug-c67afc).
    priced: bool,
    /// The model whose rates estimated the call's cost, when its own has
    /// none (SL-02).
    priced_as: Option<String>,
    /// The call's tokens at API rates ([`api_equiv`], gap-546e8a).
    api_equiv_usd: Option<f64>,
    /// The price snapshot behind `api_equiv_usd`.
    price_snapshot_id: Option<String>,
}

impl SideCall {
    /// The call behind `dispatch`, which took `duration_ms`, in a run that
    /// prices from `snapshot`, counted as `cost` says: the dispatcher's
    /// judgement of the model that served it, which the run's ceilings count
    /// it by too (bug-a56ba1).
    pub(super) fn of(
        dispatch: &crate::dispatch::AgentResultDispatch,
        duration_ms: u64,
        snapshot: Option<&PriceSnapshot>,
        cost: crate::dispatch::pricing::CallCost,
    ) -> Self {
        Self {
            priced: cost.priced,
            priced_as: cost.priced_as,
            ..Self::from_result(
                &dispatch.target.provider_id,
                &dispatch.target.model_slug,
                dispatch.target.model_profile.as_ref(),
                is_cli_backend(dispatch.target.provider_kind),
                &dispatch.result,
                duration_ms,
                snapshot,
            )
        }
    }

    /// The call of `result` to `model_slug` with `profile`, on a CLI agent
    /// backend when `cli_backend`, in a run that prices from `snapshot`.
    fn from_result(
        provider_id: &str,
        model_slug: &str,
        profile: Option<&roko_core::config::schema::ModelProfile>,
        cli_backend: bool,
        result: &roko_agent::AgentResult,
        duration_ms: u64,
        snapshot: Option<&PriceSnapshot>,
    ) -> Self {
        let (api_equiv_usd, price_snapshot_id) = api_equiv(result, snapshot, model_slug).unzip();
        // A CLI agent reports what its call cost, which stands.
        let agent_cost = cli_backend
            .then(|| result.usage_obs.as_ref()?.cost_usd)
            .flatten();
        let cost = crate::dispatch::pricing::CallCost::of(
            result,
            &result.usage,
            agent_cost,
            snapshot,
            profile,
            model_slug,
        );
        Self {
            provider_id: provider_id.to_string(),
            model_slug: model_slug.to_string(),
            model_reported: result
                .usage_obs
                .as_ref()
                .and_then(|usage| usage.model.clone()),
            usage: result.usage,
            cost_source: result
                .usage_obs
                .as_ref()
                .map_or(CostSource::Unknown, |usage| {
                    CostSource::from_usage_source(&usage.source, cli_backend)
                }),
            turns: result
                .output
                .tag("num_turns")
                .and_then(|turns| turns.parse().ok()),
            duration_ms,
            success: result.success,
            priced: cost.priced,
            priced_as: cost.priced_as,
            api_equiv_usd,
            price_snapshot_id,
        }
    }

    /// The model call `call` of an audit check (gap-73c98e), to the model of
    /// `models` whose slug it names, on that model's provider, in a run that
    /// prices from `snapshot`. It is counted as [`Self::from_result`] counts
    /// a helper call (bug-b8d3cf): its usage's source as the call reported
    /// it, unknown and unpriced for a call that ran and reported no usage,
    /// and a CLI agent's own figure standing as its cost.
    pub(super) fn of_check(
        models: &indexmap::IndexMap<String, roko_core::config::schema::ModelProfile>,
        call: &CheckCall,
        snapshot: Option<&PriceSnapshot>,
    ) -> Self {
        let profile = models.values().find(|profile| profile.slug == call.model);
        let provider_id = profile.map_or("unknown", |profile| profile.provider.as_str());
        // The check's tokens at the snapshot's row for its model (gap-546e8a).
        let priced_at = snapshot.and_then(|snapshot| {
            let tokens = roko_core::pricing_snapshot::TokenCounts::of_usage(&call.usage);
            let priced = snapshot.price(&call.model, &tokens)?;
            Some((priced.api_equiv_usd, snapshot.id().to_string()))
        });
        let (api_equiv_usd, price_snapshot_id) = priced_at.unzip();
        Self {
            provider_id: provider_id.to_string(),
            model_slug: call.model.clone(),
            model_reported: None,
            usage: call.usage,
            cost_source: call.cost_source,
            turns: call.turns,
            duration_ms: call.usage.wall_ms,
            success: call.success,
            priced: crate::dispatch::pricing::call_is_priced(
                &call.usage,
                call.cost_source != CostSource::Unknown,
                call.ran(),
                snapshot,
                profile,
                &call.model,
            ),
            priced_as: crate::dispatch::pricing::fallback_priced_as(
                &call.usage,
                call.agent_cost,
                snapshot,
                profile,
                &call.model,
            ),
            api_equiv_usd,
            price_snapshot_id,
        }
    }

    /// `row` with the model this call's provider reported serving.
    fn served_row<T>(&self, row: T) -> ExecutedRow<T> {
        ExecutedRow {
            row,
            model_reported: self.model_reported.clone(),
            model_mismatch: self
                .model_reported
                .as_deref()
                .is_some_and(|reported| !same_model(&self.model_slug, reported)),
            models_reported: Vec::new(),
            substituted_from: None,
            substitution_reason: None,
            turns_unknown: self.turns.is_none(),
        }
    }
}

/// The helper calls of one attempt: the helper agents still out, and the
/// calls they completed.
#[derive(Clone, Default)]
pub(super) struct HelperCalls(Arc<HelperCallsState>);

#[derive(Default)]
struct HelperCallsState {
    ledger: parking_lot::Mutex<HelperLedger>,
    /// Signalled when the last helper agent out is dropped.
    idle: tokio::sync::Notify,
    /// Whether the verify steps may call no model: those of a try the plan's
    /// budget stopped (bug-3e04a6).
    local_only: bool,
}

#[derive(Default)]
struct HelperLedger {
    agents_out: usize,
    completed: Vec<SideCall>,
    /// The checks that call a model which a local-only scope's verify steps
    /// skipped, each once (bug-b364d9).
    skipped_checks: Vec<String>,
}

impl HelperCalls {
    /// Run `future`, an attempt's verify steps, with the helper agents it
    /// creates counting their calls here.
    pub(super) async fn scope<F: std::future::Future>(&self, future: F) -> F::Output {
        HELPER_CALLS.scope(self.clone(), future).await
    }

    /// The helper calls of a try the plan's budget stopped, whose verify
    /// steps call no model (bug-3e04a6): no helper agent is made for them
    /// ([`Self::model_calls_allowed`]).
    pub(super) fn local_only() -> Self {
        Self(Arc::new(HelperCallsState {
            local_only: true,
            ..HelperCallsState::default()
        }))
    }

    /// Whether the verify steps settling now may call a model: not those of
    /// a try the plan's budget stopped (bug-3e04a6).
    pub(super) fn model_calls_allowed() -> bool {
        Self::current().is_none_or(|calls| !calls.0.local_only)
    }

    /// Note that the verify steps settling now skipped `check`, which calls a
    /// model, because they may call none (bug-b364d9). Nothing outside a
    /// local-only scope.
    pub(super) fn skip_model_check(check: &str) {
        let Some(calls) = Self::current().filter(|calls| calls.0.local_only) else {
            return;
        };
        let mut ledger = calls.0.ledger.lock();
        if !ledger.skipped_checks.iter().any(|skipped| skipped == check) {
            ledger.skipped_checks.push(check.to_string());
        }
    }

    /// The checks that call a model which the verify steps settling now
    /// skipped (bug-b364d9).
    pub(super) fn skipped_model_checks() -> Vec<String> {
        Self::current()
            .map(|calls| calls.0.ledger.lock().skipped_checks.clone())
            .unwrap_or_default()
    }

    /// The helper calls of the attempt being verified, when there is one.
    fn current() -> Option<Self> {
        HELPER_CALLS.try_with(Self::clone).ok()
    }

    fn agent_out(&self) {
        self.0.ledger.lock().agents_out += 1;
    }

    fn agent_back(&self) {
        let mut ledger = self.0.ledger.lock();
        ledger.agents_out = ledger.agents_out.saturating_sub(1);
        if ledger.agents_out == 0 {
            self.0.idle.notify_one();
        }
    }

    fn record(&self, call: SideCall) {
        self.0.ledger.lock().completed.push(call);
    }

    /// Wait up to `limit` for the helper agents still out, then take the
    /// calls completed so far. A call still running at `limit` is not
    /// counted: roko never saw its usage.
    async fn settle(&self, limit: std::time::Duration) -> Vec<SideCall> {
        let idle = async {
            loop {
                let agents_out = self.0.ledger.lock().agents_out;
                if agents_out == 0 {
                    return;
                }
                self.0.idle.notified().await;
            }
        };
        if tokio::time::timeout(limit, idle).await.is_err() {
            tracing::warn!(
                limit_ms = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX),
                "a helper model call outlived its attempt; its usage is not recorded"
            );
        }
        std::mem::take(&mut self.0.ledger.lock().completed)
    }
}

/// The cheap helper agent ([`CheapFactoryAgent`], which it derefs to),
/// counting each call that reaches a provider toward the attempt whose
/// verify steps are settling, when there is one.
pub(super) struct HelperAgent {
    agent: CheapFactoryAgent,
    provider_id: String,
    model_slug: String,
    /// The helper model's profile, which prices its calls.
    model_profile: Option<roko_core::config::schema::ModelProfile>,
    /// The run's price snapshot, which prices them first (backlog 2114).
    pricing_snapshot: Option<Arc<PriceSnapshot>>,
    /// The helper model runs on a CLI agent backend.
    cli_backend: bool,
    /// The attempt's helper calls; the agent is out until it is dropped.
    calls: Option<HelperCalls>,
}

impl HelperAgent {
    pub(super) fn new(
        agent: CheapFactoryAgent,
        target: crate::dispatch::ProviderDispatchSpec,
        pricing_snapshot: Option<Arc<PriceSnapshot>>,
    ) -> Self {
        let calls = HelperCalls::current();
        if let Some(calls) = &calls {
            calls.agent_out();
        }
        Self {
            agent,
            cli_backend: is_cli_backend(target.provider_kind),
            provider_id: target.provider_id,
            model_slug: target.model_slug,
            model_profile: target.model_profile,
            pricing_snapshot,
            calls,
        }
    }

    /// The slug of the model the helper calls.
    pub(super) fn model_slug(&self) -> &str {
        &self.model_slug
    }
}

impl std::ops::Deref for HelperAgent {
    type Target = CheapFactoryAgent;

    fn deref(&self) -> &CheapFactoryAgent {
        &self.agent
    }
}

impl Drop for HelperAgent {
    fn drop(&mut self) {
        if let Some(calls) = &self.calls {
            calls.agent_back();
        }
    }
}

#[async_trait::async_trait]
impl roko_agent::Agent for HelperAgent {
    async fn run(&self, input: &Signal, ctx: &Context) -> roko_agent::AgentResult {
        let started = Instant::now();
        let result = roko_agent::Agent::run(&self.agent, input, ctx).await;
        // A result without a usage observation never reached a provider.
        if let Some(calls) = &self.calls
            && result.usage_obs.is_some()
        {
            calls.record(SideCall::from_result(
                &self.provider_id,
                &self.model_slug,
                self.model_profile.as_ref(),
                self.cli_backend,
                &result,
                u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                self.pricing_snapshot.as_deref(),
            ));
        }
        result
    }

    fn name(&self) -> &str {
        roko_agent::Agent::name(&self.agent)
    }
}

impl GraphTaskDispatcher {
    /// Settle the helper calls of the attempt `attempt_key`: wait for the
    /// helper agents still out (bounded by `timeouts.llm_call_secs`), then
    /// account each completed call like a dispatch. Its spend goes on the
    /// task's and the plan's budgets, and a cost row and an efficiency row
    /// (`role = "helper"`) keyed by the attempt record it. Returns their
    /// totals for the attempt's verdict and episode.
    pub(super) async fn settle_helper_calls(
        &self,
        spec: &TaskExecutionSpec,
        task: &TaskDef,
        attempt_key: &str,
        helpers: &HelperCalls,
    ) -> HelperCallsUsage {
        let limit = self
            .config
            .timeouts
            .llm_call()
            .saturating_add(HELPER_SETTLE_GRACE);
        let calls = helpers.settle(limit).await;
        let mut totals = HelperCallsUsage::default();
        for (index, call) in calls.iter().enumerate() {
            let cost_usd = f64::from(call.usage.cost_usd);
            totals.calls = totals.calls.saturating_add(1);
            totals.tokens_in += u64::from(call.usage.input_tokens);
            totals.tokens_out += u64::from(call.usage.output_tokens);
            totals.tokens_cache_read += u64::from(call.usage.cache_read_tokens);
            totals.cost_usd += cost_usd;
            if !call.priced {
                totals.unpriced_calls = totals.unpriced_calls.saturating_add(1);
            }

            self.record_side_call_spend(&spec.plan_id, &task.id, call);
            if let Err(error) = self.budget_ledger.settle(&spec.plan_id, None, cost_usd) {
                tracing::warn!(
                    plan_id = %spec.plan_id,
                    task_id = %task.id,
                    %error,
                    "helper call spend not recorded on the plan's cost ledger"
                );
            }
            self.write_side_call_rows(
                spec,
                &task.id,
                attempt_key,
                &format!("{attempt_key}/helper-{}", index + 1),
                HELPER_ROLE,
                call,
            )
            .await;
        }
        totals
    }

    /// [`Self::record_task_spend`] for `call`, a side call of
    /// `plan_id/task_id`, priced as its cost row says (its `priced`).
    pub(super) fn record_side_call_spend(&self, plan_id: &str, task_id: &str, call: &SideCall) {
        self.record_task_spend(plan_id, task_id, &call.usage, call.priced);
    }

    /// The cost row and efficiency row of one side call of task `task_id`'s
    /// attempt `attempt_key`, with `role`. `attempt_id` names the efficiency
    /// row uniquely and joins it to the attempt's dispatch row.
    pub(super) async fn write_side_call_rows(
        &self,
        spec: &TaskExecutionSpec,
        task_id: &str,
        attempt_key: &str,
        attempt_id: &str,
        role: &str,
        call: &SideCall,
    ) {
        let rows = SideCallRows {
            costs_path: self.feedback.costs_path.as_deref(),
            efficiency_path: self.feedback.efficiency_path.as_deref(),
            plan_id: &spec.plan_id,
            tier: &spec.tier,
            task_id,
            attempt_key,
            attempt_id,
            role,
            tui: self.tui_bridge.as_ref(),
        };
        // The task ledger recorded the call; once its row lands, the daily
        // ceiling reads that spend from the log (bug-219ca7).
        if rows.write(call).await {
            self.task_spend
                .record_logged(f64::from(call.usage.cost_usd), call.priced);
        }
    }

    /// The audit workers' [`CallLog`] ([`AuditCallRows`], gap-dd9c2e): the
    /// run's cost and efficiency logs, `[models]` and its price snapshot.
    pub(super) fn audit_call_log(&self) -> Arc<dyn CallLog> {
        Arc::new(AuditCallRows {
            costs_path: self.feedback.costs_path.clone(),
            efficiency_path: self.feedback.efficiency_path.clone(),
            models: self.config.models.clone(),
            snapshot: self.pricing_snapshot(),
            plan_budget: self
                .stages_outbound()
                .then(|| (Arc::clone(&self.budget_ledger), self.budget_policy)),
            tui: self.tui_bridge.clone(),
        })
    }
}

/// Where one side call's cost row and efficiency row go, and the attempt
/// they name.
struct SideCallRows<'a> {
    /// `learn/costs.jsonl`, when the run writes it.
    costs_path: Option<&'a Path>,
    /// `learn/efficiency.jsonl`, when the run writes it.
    efficiency_path: Option<&'a Path>,
    plan_id: &'a str,
    /// The task's tier, the cost row's complexity band.
    tier: &'a str,
    task_id: &'a str,
    /// The attempt both rows are keyed by.
    attempt_key: &'a str,
    /// Names the efficiency row uniquely and joins it to the attempt's
    /// dispatch row.
    attempt_id: &'a str,
    /// Both rows' `role`.
    role: &'a str,
    /// The hub, which hears the call's cost, when the run publishes to one.
    tui: Option<&'a TuiBridge>,
}

impl SideCallRows<'_> {
    /// Append `call`'s cost row and efficiency row, best-effort: a row that
    /// is not written is logged. The hub hears its cost as a
    /// `side_call_usd.<role>` efficiency event (bug-11e54b). Returns whether
    /// the cost row reached the costs log.
    async fn write(&self, call: &SideCall) -> bool {
        let Self {
            costs_path,
            efficiency_path,
            plan_id,
            tier,
            task_id,
            attempt_key,
            attempt_id,
            role,
            tui,
        } = *self;
        let timestamp = chrono::Utc::now().to_rfc3339();
        let (input_tokens, output_tokens) = (
            u64::from(call.usage.input_tokens),
            u64::from(call.usage.output_tokens),
        );
        let cost_usd = f64::from(call.usage.cost_usd);
        let mut cost_logged = false;
        if let Some(path) = costs_path {
            let record = CostRecord {
                timestamp: timestamp.clone(),
                model: call.model_slug.clone(),
                provider: call.provider_id.clone(),
                role: role.to_string(),
                plan_id: plan_id.to_string(),
                task_id: task_id.to_string(),
                complexity_band: tier.to_string(),
                input_tokens,
                output_tokens,
                cached_tokens: u64::from(call.usage.cache_read_tokens),
                cost_usd,
                duration_ms: call.duration_ms,
                success: call.success,
                session_id: String::new(),
                cost_source: call.cost_source,
                priced: Some(call.priced),
                api_equiv_usd: call.api_equiv_usd,
                price_snapshot_id: call.price_snapshot_id.clone(),
                priced_as: call.priced_as.clone(),
            };
            let row = AttemptKeyed {
                attempt_key: attempt_key.to_string(),
                row: call.served_row(&record),
            };
            match roko_learn::costs_log::CostsLog::at(path)
                .append_row(&row)
                .await
            {
                Ok(()) => cost_logged = true,
                Err(error) => tracing::warn!(
                    plan_id,
                    task_id,
                    role,
                    path = %path.display(),
                    %error,
                    "side call row not written (best-effort)"
                ),
            }
        }
        if let Some(path) = efficiency_path {
            let event = roko_learn::efficiency::AgentEfficiencyEvent {
                agent_id: format!("{plan_id}/{task_id}"),
                role: role.to_string(),
                backend: call.provider_id.clone(),
                model: call.model_slug.clone(),
                plan_id: plan_id.to_string(),
                task_id: task_id.to_string(),
                attempt_id: attempt_id.to_string(),
                input_tokens,
                output_tokens,
                cache_read_tokens: u64::from(call.usage.cache_read_tokens),
                cache_write_tokens: u64::from(call.usage.cache_create_tokens),
                cost_usd,
                cost_usd_without_cache: cost_usd,
                api_equiv_usd: call.api_equiv_usd,
                price_snapshot_id: call.price_snapshot_id.clone(),
                total_prompt_tokens: input_tokens,
                wall_time_ms: call.duration_ms,
                duration_ms: call.duration_ms,
                iteration: call.turns.unwrap_or(0),
                turn_number: call.turns.unwrap_or(0),
                outcome: if call.success { "success" } else { "failure" }.to_string(),
                model_used: call.model_slug.clone(),
                frequency: roko_core::OperatingFrequency::Gamma,
                timestamp,
                ..Default::default()
            };
            let row = AttemptKeyed {
                attempt_key: attempt_key.to_string(),
                row: call.served_row(&event),
            };
            let written = match serde_json::to_string(&row) {
                Ok(line) => append_jsonl_line_async(path.to_path_buf(), line)
                    .await
                    .map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            if let Err(error) = written {
                tracing::warn!(
                    plan_id,
                    task_id,
                    role,
                    path = %path.display(),
                    %error,
                    "side call row not written (best-effort)"
                );
            }
        }
        if let Some(tui) = tui {
            let metric = roko_core::dashboard_snapshot::side_call_usd_metric(role);
            // The try that made the call (gap-1430ea).
            let attempt = roko_learn::telemetry::records::AttemptKey::parse(attempt_key)
                .map(|key| key.attempt);
            tui.try_efficiency_event(plan_id, task_id, attempt, &metric, cost_usd);
        }
        cost_logged
    }
}

/// The audit workers' [`CallLog`] (gap-dd9c2e): each model call of a
/// sampled audit writes a cost row and an efficiency row, role `audit`,
/// keyed by the audited attempt, as an inline check's do
/// ([`GraphTaskDispatcher::settle_check_calls`]). The worker spends on the
/// run's audit line, `[audit] budget_frac` of the run's model spend, and
/// charges no budget, except in a run held to its cap, as a chat host's is:
/// there each call is settled on its plan's budget, and an audit gets no more
/// than the plan has left (bug-082810).
struct AuditCallRows {
    /// `learn/costs.jsonl`, when the run writes it.
    costs_path: Option<PathBuf>,
    /// `learn/efficiency.jsonl`, when the run writes it.
    efficiency_path: Option<PathBuf>,
    /// `[models]`, whose profiles name each call's provider and price it.
    models: indexmap::IndexMap<String, roko_core::config::schema::ModelProfile>,
    /// The run's price snapshot, which prices each call at API rates.
    snapshot: Option<Arc<PriceSnapshot>>,
    /// The plans' cost ledger and budget policy of a run whose audits count
    /// against its cap; `None` for one whose audits keep to their own line.
    plan_budget: Option<(Arc<GraphPlanBudgetLedger>, GraphPlanBudgetPolicy)>,
    /// The run's hub, which hears each call's cost.
    tui: Option<TuiBridge>,
}

#[async_trait::async_trait]
impl CallLog for AuditCallRows {
    async fn record(&self, unit: &AuditUnit, check: &str, calls: &[CheckCall]) {
        // The audit's selection names its calls' efficiency rows.
        let prefix = format!("{}/{}-{check}", unit.attempt_key, unit.sel_id);
        for (index, call) in calls.iter().enumerate() {
            let side = SideCall::of_check(&self.models, call, self.snapshot.as_deref());
            let attempt_id = format!("{prefix}-{}", index + 1);
            let rows = SideCallRows {
                costs_path: self.costs_path.as_deref(),
                efficiency_path: self.efficiency_path.as_deref(),
                plan_id: &unit.plan_id,
                tier: &unit.task.tier,
                task_id: &unit.task_id,
                attempt_key: &unit.attempt_key,
                attempt_id: &attempt_id,
                role: AUDIT_ROLE,
                tui: self.tui.as_ref(),
            };
            rows.write(&side).await;
            if let Some((ledger, _)) = &self.plan_budget
                && let Err(error) = ledger.settle(&unit.plan_id, None, call.cost_usd())
            {
                tracing::warn!(
                    plan_id = %unit.plan_id,
                    task_id = %unit.task_id,
                    %error,
                    "audit spend not recorded on the plan's cost ledger"
                );
            }
        }
    }

    fn headroom_usd(&self, unit: &AuditUnit) -> Option<f64> {
        let (ledger, policy) = self.plan_budget.as_ref()?;
        let snapshot = ledger.snapshot(&unit.plan_id, *policy);
        let ceiling = snapshot.ceiling_usd?;
        Some((ceiling - snapshot.spent_usd - snapshot.reserved_usd).max(0.0))
    }
}

#[cfg(test)]
mod tests {
    use roko_core::agent::ProviderKind;
    use roko_core::config::schema::{ModelProfile, ProviderConfig};
    use tempfile::tempdir;

    use super::*;
    use crate::graph_task_dispatch::tests::{
        FIXTURE_PROVIDER_TIMEOUT_MS, VERIFY_PROVIDER, final_turn, jsonl_rows_where, make_spec,
        make_test_dispatcher_with, no_auto_fix, recording_feedback, spawn_openai_mock, verify_step,
    };

    const RUN: &str = "graph-helper-run";

    /// A dispatcher whose helper model, `helper-1` on an OpenAI-compatible
    /// mock ($1 in and $2 out per 1M tokens), answers up to two calls, one
    /// more than the error diagnosis makes, so a stray call is seen; its
    /// task's verify step fails on its first run and passes on its second.
    /// Returns the requests the helper model saw.
    async fn helper_fixture(
        temp: &tempfile::TempDir,
        feedback: GraphFeedbackContext,
    ) -> (
        Arc<GraphTaskDispatcher>,
        TaskDef,
        Arc<parking_lot::Mutex<Vec<serde_json::Value>>>,
    ) {
        helper_fixture_with(temp, feedback, |dispatcher| dispatcher).await
    }

    /// Like [`helper_fixture`], finishing the dispatcher with `finish`.
    async fn helper_fixture_with(
        temp: &tempfile::TempDir,
        feedback: GraphFeedbackContext,
        finish: impl FnOnce(GraphTaskDispatcher) -> GraphTaskDispatcher,
    ) -> (
        Arc<GraphTaskDispatcher>,
        TaskDef,
        Arc<parking_lot::Mutex<Vec<serde_json::Value>>>,
    ) {
        let mut answer = final_turn("0.5");
        answer["usage"] = serde_json::json!({ "prompt_tokens": 100, "completion_tokens": 20, "total_tokens": 120 });
        helper_fixture_answering(temp, feedback, answer, finish).await
    }

    /// Like [`helper_fixture_with`], the helper model answering `answer`, as
    /// served by `helper-1`.
    async fn helper_fixture_answering(
        temp: &tempfile::TempDir,
        feedback: GraphFeedbackContext,
        mut answer: serde_json::Value,
        finish: impl FnOnce(GraphTaskDispatcher) -> GraphTaskDispatcher,
    ) -> (
        Arc<GraphTaskDispatcher>,
        TaskDef,
        Arc<parking_lot::Mutex<Vec<serde_json::Value>>>,
    ) {
        answer["model"] = serde_json::json!("helper-1");
        let (base_url, requests) = spawn_openai_mock(vec![answer; 2]);
        let (dispatcher, mut task) = make_test_dispatcher_with(
            temp,
            VERIFY_PROVIDER,
            |config| {
                no_auto_fix(config);
                // The helper model: $1 in and $2 out per 1M tokens.
                config.providers.insert(
                    "helper_api".to_string(),
                    ProviderConfig {
                        kind: ProviderKind::OpenAiCompat,
                        base_url: Some(base_url),
                        api_key_env: Some("PATH".to_string()),
                        command: None,
                        args: None,
                        timeout_ms: Some(FIXTURE_PROVIDER_TIMEOUT_MS),
                        ttft_timeout_ms: Some(FIXTURE_PROVIDER_TIMEOUT_MS),
                        connect_timeout_ms: Some(FIXTURE_PROVIDER_TIMEOUT_MS),
                        extra_headers: None,
                        max_concurrent: None,
                        limits: None,
                        require_confirmation: false,
                        stream_usage: None,
                        billing: None,
                    },
                );
                config.models.insert(
                    "helper-model".to_string(),
                    ModelProfile {
                        provider: "helper_api".to_string(),
                        slug: "helper-1".to_string(),
                        context_window: 128_000,
                        max_output: Some(1_024),
                        max_tools: Some(32),
                        supports_tools: true,
                        tool_format: "openai_json".to_string(),
                        cost_input_per_m: Some(1.0),
                        cost_output_per_m: Some(2.0),
                        ..ModelProfile::default()
                    },
                );
                config.routing.fast_task_model = "helper-model".to_string();
            },
            feedback,
            finish,
        )
        .await;
        // Fails on its first run, passes on its second.
        task.verify = vec![verify_step(
            "check",
            "test -f passed-once || { touch passed-once; exit 1; }",
        )];
        (dispatcher, task, requests)
    }

    /// A task fails its gate once, then passes. After the failure the error
    /// diagnosis calls the helper model once; the call is on the first
    /// attempt's cost and efficiency rows, verdict and episode, and on the
    /// plan's spend.
    #[tokio::test]
    async fn helper_calls_after_a_failed_gate_are_costed() {
        let temp = tempdir().expect("tempdir");
        let (dispatcher, task, requests) =
            helper_fixture(&temp, recording_feedback(temp.path())).await;
        let spec = make_spec(&task);
        let ctx = CellContext::new().with_run_id(RUN.to_string());
        dispatcher
            .dispatch(&spec, Vec::new(), &ctx)
            .await
            .expect_err("the first attempt fails its gate");
        dispatcher
            .dispatch(&spec, Vec::new(), &ctx)
            .await
            .expect("the second attempt passes");
        assert_eq!(requests.lock().len(), 1, "the helper model saw one call");
        // Two agent calls at $0.01, one helper call at $0.00014.
        let spent = dispatcher.plan_budget_snapshot(&spec.plan_id).spent_usd;
        assert!((spent - 0.020_14).abs() < 1e-5, "{spent}");
        drop(dispatcher);

        let failed_key = format!("{RUN}:{}:{}:1", spec.plan_id, task.id);
        let is_helper = |row: &serde_json::Value| row["role"] == HELPER_ROLE;
        let costs =
            jsonl_rows_where(&temp.path().join(".roko/learn/costs.jsonl"), 1, is_helper).await;
        assert_eq!(costs.len(), 1);
        for row in &costs {
            assert_eq!(row["attempt_key"], failed_key.as_str());
            assert_eq!(row["model"], "helper-1");
            assert_eq!(row["provider"], "helper_api");
            assert_eq!(row["model_reported"], "helper-1");
            assert_eq!(row["input_tokens"], 100);
            let cost = row["cost_usd"].as_f64().expect("cost");
            assert!((cost - 0.000_14).abs() < 1e-7, "{row}");
        }
        let efficiency = jsonl_rows_where(
            &temp.path().join(".roko/learn/efficiency.jsonl"),
            1,
            |row| {
                row["schema"] == roko_learn::efficiency::AGENT_EFFICIENCY_EVENT_SCHEMA
                    && is_helper(row)
            },
        )
        .await;
        let ids: Vec<&str> = efficiency
            .iter()
            .map(|row| row["attempt_id"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(ids, [format!("{failed_key}/helper-1")]);

        let verdicts = jsonl_rows_where(
            &temp
                .path()
                .join(".roko/runs")
                .join(RUN)
                .join("attempts.jsonl"),
            2,
            |row| row["schema_version"] == "roko.verdict/1",
        )
        .await;
        assert_eq!(verdicts[0]["helpers"]["calls"], 1);
        assert_eq!(verdicts[0]["helpers"]["tokens_in"], 100);
        assert!(
            verdicts[1].get("helpers").is_none(),
            "the pass made no helper call"
        );

        let episodes = roko_learn::episode_logger::EpisodeLogger::read_all(
            &temp.path().join(".roko/episodes.jsonl"),
        )
        .await
        .expect("episodes");
        let failed = episodes
            .iter()
            .find(|episode| !episode.success)
            .expect("failed attempt");
        assert_eq!(failed.extra["helper_calls"], 1);
        assert_eq!(failed.extra["helper_tokens_in"], 100);
        let helper_cost = failed.extra["helper_cost_usd"]
            .as_f64()
            .expect("helper cost");
        assert!((helper_cost - 0.000_14).abs() < 1e-7, "{helper_cost}");
        let passed = episodes
            .iter()
            .find(|episode| episode.success)
            .expect("passed attempt");
        assert!(!passed.extra.contains_key("helper_calls"));
    }

    /// bug-11e54b: a side call's cost reaches the hub as a
    /// `side_call_usd.<role>` efficiency event, here a helper call's after a
    /// failed gate, so the hub's spend agrees with the plan's ledger. The
    /// event names the try that made the call (gap-1430ea).
    #[tokio::test]
    async fn a_side_calls_cost_reaches_the_hub() {
        use roko_core::DashboardEvent;

        use crate::state_hub::StateHub;

        let temp = tempdir().expect("tempdir");
        let hub = StateHub::default_capacity();
        let bridge = TuiBridge::new(hub.sender());
        let (dispatcher, task, requests) =
            helper_fixture_with(&temp, recording_feedback(temp.path()), |dispatcher| {
                dispatcher.with_tui_bridge(bridge)
            })
            .await;
        let spec = make_spec(&task);
        let ctx = CellContext::new().with_run_id(RUN.to_string());
        dispatcher
            .dispatch(&spec, Vec::new(), &ctx)
            .await
            .expect_err("the first attempt fails its gate");
        dispatcher
            .dispatch(&spec, Vec::new(), &ctx)
            .await
            .expect("the second attempt passes");
        assert_eq!(requests.lock().len(), 1, "the helper model saw one call");

        let side_calls: Vec<(String, Option<u32>, f64)> = hub
            .replay_from(0)
            .into_iter()
            .filter_map(|envelope| match envelope.payload {
                DashboardEvent::EfficiencyEvent {
                    metric,
                    attempt,
                    value,
                    ..
                } if roko_core::dashboard_snapshot::side_call_role(&metric).is_some() => {
                    Some((metric, attempt, value))
                }
                _ => None,
            })
            .collect();
        assert_eq!(side_calls.len(), 1, "{side_calls:?}");
        assert_eq!(side_calls[0].0, "side_call_usd.helper");
        assert_eq!(side_calls[0].1, Some(1), "the first try made the call");
        assert!((side_calls[0].2 - 0.000_14).abs() < 1e-7, "{side_calls:?}");
        // Two agent calls at $0.01 and the helper call, on both.
        let spent = dispatcher.plan_budget_snapshot(&spec.plan_id).spent_usd;
        let heard = hub.current_snapshot().stats.cost_usd_total;
        assert!((heard - spent).abs() < 1e-9, "hub {heard}, plan {spent}");
        assert!((spent - 0.020_14).abs() < 1e-5, "{spent}");
    }

    /// Helper calls give the cascade router no credit (bug-b8af02). The
    /// router learns from each attempt's settled verdict alone
    /// (`RoutingObservationSink`), and the provider bridge keeps no router
    /// of its own, so after a failed gate and its helper call it holds the
    /// attempt's failure and nothing for the helper model. The attempt runs
    /// under a `--model` pin, which the router learns from (decision 4111).
    #[tokio::test]
    async fn helper_calls_give_the_cascade_router_no_credit() {
        let temp = tempdir().expect("tempdir");
        let router = Arc::new(roko_learn::cascade_router::CascadeRouter::new(vec![
            "claude-sonnet-4-6".into(),
            "helper-1".into(),
        ]));
        let facade = crate::runtime_feedback::FeedbackFacade::new().with_sink(Arc::new(
            crate::runtime_feedback::RoutingObservationSink::new(Arc::clone(&router)),
        ));
        let feedback = GraphFeedbackContext {
            feedback_facade: Some(Arc::new(facade)),
            ..recording_feedback(temp.path())
        };
        let pin = |dispatcher: GraphTaskDispatcher| {
            dispatcher.with_cli_model_override(Some("stream-model".to_string()))
        };
        let (dispatcher, task, requests) = helper_fixture_with(&temp, feedback, pin).await;
        dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &CellContext::new())
            .await
            .expect_err("the first attempt fails its gate");
        assert_eq!(requests.lock().len(), 1, "the helper model saw one call");

        let snapshot = router.confidence_snapshot();
        assert_eq!(
            snapshot.get("helper-1").copied().unwrap_or_default(),
            (0, 0),
            "a helper call is not a routing trial"
        );
        assert_eq!(
            snapshot.get("claude-sonnet-4-6").copied(),
            Some((1, 0)),
            "the attempt's settled failure is"
        );
        assert!(
            !temp.path().join(".roko/learn/cascade-router.json").exists(),
            "the provider bridge trained a router of its own"
        );
        let helper_costs =
            jsonl_rows_where(&temp.path().join(".roko/learn/costs.jsonl"), 1, |row| {
                row["role"] == HELPER_ROLE
            })
            .await;
        assert_eq!(helper_costs.len(), 1, "the helper call stays a helper row");
    }

    /// Nothing an attempt's verify settles feeds the gate-gaming detector
    /// (S05 F1). A task fails its gate once, then passes, with a helper
    /// model set: the helper model sees the error diagnosis, no quality
    /// judge asks it to rate the attempt, and no alerts file appears.
    #[tokio::test]
    async fn verify_feeds_the_gaming_detector_nothing() {
        let temp = tempdir().expect("tempdir");
        let (dispatcher, task, requests) =
            helper_fixture(&temp, recording_feedback(temp.path())).await;
        let spec = make_spec(&task);
        let ctx = CellContext::new().with_run_id(RUN.to_string());
        dispatcher
            .dispatch(&spec, Vec::new(), &ctx)
            .await
            .expect_err("the first attempt fails its gate");
        dispatcher
            .dispatch(&spec, Vec::new(), &ctx)
            .await
            .expect("the second attempt passes");
        drop(dispatcher);

        let seen = requests.lock();
        assert_eq!(seen.len(), 1, "the diagnosis alone");
        for request in seen.iter() {
            let body = request.to_string();
            assert!(
                !body.contains("Rate the quality of this response"),
                "{body}"
            );
        }
        let alerts = temp.path().join(".roko/learn/gate-gaming-alerts.jsonl");
        assert!(!alerts.exists(), "{} was written", alerts.display());
    }

    /// backlog 2109, bug-c67afc: a cost row says whether roko could price the
    /// call. A helper call that answered and reported no usage at all has an
    /// unknown cost, its $0 not free, though its model has a rate: its row
    /// says `priced: false`, and its attempt's verdict counts it unpriced.
    /// One that reported its usage is priced.
    #[tokio::test]
    async fn cost_rows_mark_unpriced_calls() {
        for priced in [false, true] {
            let temp = tempdir().expect("tempdir");
            let mut answer = final_turn("0.5");
            if !priced {
                answer
                    .as_object_mut()
                    .expect("a response object")
                    .remove("usage");
            }
            let (dispatcher, task, requests) = helper_fixture_answering(
                &temp,
                recording_feedback(temp.path()),
                answer,
                |dispatcher| dispatcher,
            )
            .await;
            let spec = make_spec(&task);
            let ctx = CellContext::new().with_run_id(RUN.to_string());
            dispatcher
                .dispatch(&spec, Vec::new(), &ctx)
                .await
                .expect_err("the first attempt fails its gate");
            assert_eq!(requests.lock().len(), 1, "the error diagnosis");
            drop(dispatcher);

            let is_helper = |row: &serde_json::Value| row["role"] == HELPER_ROLE;
            let costs =
                jsonl_rows_where(&temp.path().join(".roko/learn/costs.jsonl"), 1, is_helper).await;
            assert_eq!(costs[0]["priced"], priced, "{}", costs[0]);
            let verdicts = jsonl_rows_where(
                &temp
                    .path()
                    .join(".roko/runs")
                    .join(RUN)
                    .join("attempts.jsonl"),
                1,
                |row| row["schema_version"] == "roko.verdict/1",
            )
            .await;
            assert_eq!(
                verdicts[0]["helpers"]["unpriced_calls"],
                u32::from(!priced),
                "{}",
                verdicts[0]
            );
        }
    }

    /// bug-c67afc: a helper call that answered and reported no usage has an
    /// unknown cost, though roko has a rate for its model: its row is
    /// unpriced, so every reader counts it unknown, not free. One that failed
    /// before it reported any is counted as nothing spent, and a reported
    /// zero is free.
    #[test]
    fn call_without_reported_usage_is_not_priced() {
        let profile = ModelProfile {
            provider: "helper_api".to_string(),
            slug: "helper-1".to_string(),
            cost_input_per_m: Some(1.0),
            cost_output_per_m: Some(2.0),
            ..ModelProfile::default()
        };
        let output = || {
            roko_core::Signal::builder(roko_core::Kind::AgentOutput)
                .body(roko_core::Body::text("0.5"))
                .build()
        };
        let side = |result: &roko_agent::AgentResult| {
            SideCall::from_result(
                "helper_api",
                "helper-1",
                Some(&profile),
                false,
                result,
                10,
                None,
            )
        };
        // As roko's tool loop reports a run none of whose turns reported usage.
        let unreported = roko_core::UsageObservation {
            source: roko_core::UsageSource::Unknown,
            ..roko_core::UsageObservation::default()
        };
        let answered = roko_agent::AgentResult::ok(output()).with_usage_obs(unreported.clone());
        assert!(
            !side(&answered).priced,
            "it answered at a cost nobody reported"
        );
        let failed = roko_agent::AgentResult::fail(output()).with_usage_obs(unreported);
        assert!(
            side(&failed).priced,
            "it failed before it reported any usage"
        );
        let zero = roko_core::UsageObservation {
            input_tokens: Some(0),
            output_tokens: Some(0),
            source: roko_core::UsageSource::ProviderReported,
            ..roko_core::UsageObservation::default()
        };
        let free = roko_agent::AgentResult::ok(output()).with_usage_obs(zero);
        assert!(side(&free).priced, "a reported zero is free");
    }

    /// bug-b8d3cf: an audit check's call says where its usage came from, as
    /// a helper call's does: a provider's report is `provider_usage`, a CLI's
    /// own `cli_usage`, and either is priced. A call that answered and
    /// reported no usage at all has an unknown cost: its row is unpriced, not
    /// a free call.
    #[test]
    fn an_audit_check_call_says_where_its_usage_came_from() {
        let mut models = indexmap::IndexMap::new();
        models.insert(
            "reviewer".to_string(),
            ModelProfile {
                provider: "review_api".to_string(),
                slug: "glm-4.7".to_string(),
                cost_input_per_m: Some(1.0),
                cost_output_per_m: Some(2.0),
                ..ModelProfile::default()
            },
        );
        let answered = |source: roko_core::UsageSource, tokens: Option<u64>| {
            let output = roko_core::Signal::builder(roko_core::Kind::AgentOutput)
                .body(roko_core::Body::text("0.9"))
                .build();
            roko_agent::AgentResult::ok(output).with_usage_obs(roko_core::UsageObservation {
                input_tokens: tokens,
                output_tokens: tokens,
                source,
                ..roko_core::UsageObservation::default()
            })
        };
        let check = |result: &roko_agent::AgentResult, cli_backend: bool| {
            let call = CheckCall::of("glm-4.7", result, cli_backend);
            SideCall::of_check(&models, &call, None)
        };

        let reported = answered(roko_core::UsageSource::ProviderReported, Some(1_000));
        let api = check(&reported, false);
        assert_eq!(api.cost_source, CostSource::ProviderUsage, "{api:?}");
        assert!(api.priced, "{api:?}");
        let cli = check(&reported, true);
        assert_eq!(cli.cost_source, CostSource::CliUsage, "{cli:?}");
        assert!(cli.priced, "{cli:?}");

        let silent = check(&answered(roko_core::UsageSource::Unknown, None), false);
        assert_eq!(silent.cost_source, CostSource::Unknown, "{silent:?}");
        assert!(!silent.priced, "it answered at a cost nobody reported");
    }

    /// Decision 4108 (b): a failed verify asks the helper model for the error
    /// diagnosis alone. No post-gate reflection is generated, so no
    /// reflection store appears.
    #[tokio::test]
    async fn verify_failure_makes_no_reflection_call() {
        let temp = tempdir().expect("tempdir");
        let (dispatcher, task, requests) =
            helper_fixture(&temp, recording_feedback(temp.path())).await;
        dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &CellContext::new())
            .await
            .expect_err("the first attempt fails its gate");
        drop(dispatcher);

        assert_eq!(requests.lock().len(), 1, "the error diagnosis alone");
        let reflections = temp.path().join(".roko/learn/post-gate-reflections.json");
        assert!(
            !reflections.exists(),
            "{} was written",
            reflections.display()
        );
    }
}
