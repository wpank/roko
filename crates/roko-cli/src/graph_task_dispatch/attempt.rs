//! Attempt identity and settlement of Graph task dispatch (S01 §4.2, §4.3).
//!
//! Each dispatch that reaches prompt assembly opens one attempt
//! ([`GraphTaskDispatcher::open_attempt`]): it mints the attempt's durable
//! [`AttemptKey`] and writes the `roko.attempt_open/1` line before the prompt
//! is assembled. A dispatch that a T0 reflex rule serves in place of the
//! provider opens one as well. The attempt then settles once
//! ([`AttemptContext::settle`] consumes it): its `roko.verdict/1` record goes
//! to the run's `attempts.jsonl`, and dispatch publishes it through the
//! feedback facade as [`FeedbackEvent::AttemptSettled`]. The attempt's
//! efficiency, cost and episode rows carry the same key.
//!
//! Ordinals are 1-based and durable. A run's attempts of a task continue from
//! the highest ordinal its `attempts.jsonl` holds, so a resumed run never
//! reuses a key; an attempt whose process died after its open line has no
//! verdict, counts as abandoned, and keeps its ordinal. An attempt the
//! harness fails after its open line, in prompt assembly or in its
//! cost-ledger write, settles as `harness_error`
//! ([`Settlement::harness_failure`], through
//! [`GraphTaskDispatcher::finish`]).
//!
//! Learners read only the verdict's learning label
//! ([`SettledAttempt::learning_success`]): an attempt without one updates no
//! learner. That includes the T0 reflex rule that served an attempt
//! (`reflex_credit`).

use roko_core::config::learning::LearningAuditConfig;
use roko_core::config::schema::ProviderBilling;
use roko_core::pricing_snapshot::{PriceSnapshot, PricedUsage, TokenCounts};
use roko_learn::loop_audit::arm_set::{ArmMode, ArmSet};
use roko_learn::loop_audit::{LoopAuditor, Registry};
use roko_learn::telemetry::records::b3_digest;
use roko_learn::telemetry::records::{
    AttemptCost, AttemptUsage, CacheWriteClass, PlaceboDecisionRecord, VerifyDepthRecord,
    VerifyStepVerdict,
};
use roko_learn::telemetry::{
    AttemptFailureClass, AttemptIdentity, AttemptKey, AttemptLadder, AttemptOpenRecord,
    AttemptOrdinals, AttemptTiming, AttemptVerdictRecord, Blame, ContentDecisionRecord, CostSource,
    ExecutedModel, ExposureCounts, ExposureRecord, GateVerdictTag, HelperCallsUsage, LadderReason,
    TelemetryEvent, TelemetryWriter, TelemetryWriterConfig, TelemetryWriterStats,
};
use sha2::Digest;

use super::audit_select::AuditSelector;
use super::call_failure::{CallFailure, FailedCall};
use super::failover::FailoverChain;
use super::live_tool_calls::ToolTiming;
use super::served_model::{ServedModel, is_cli_backend};
use super::*;
use crate::audit::labels::{VsLearner, VsLearners};

/// `run_seed` of the arm-set draws (`telemetry::assign`): 0 until runs
/// record an experiment seed (S01 `experiment.seed`), as the route's
/// exploration draws do. The chain key names the run.
const ARM_SEED: u64 = 0;

/// The run's file of chain arm sets, beside `attempts.jsonl`: one line per
/// chain, as its first attempt drew it, so a run resumed in another process
/// keeps its chains' arms (bug-2410e1).
const ARM_SETS_FILE: &str = "arm-sets.jsonl";

/// One line of [`ARM_SETS_FILE`]: a chain's arm set and the epoch the run
/// draws for.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct KeptArmSet {
    epoch: String,
    arm_set: ArmSet,
}

/// Attempt state of one run: its durable ordinals, its telemetry writer and
/// its chains' arm sets.
struct RunAttempts {
    ordinals: AttemptOrdinals,
    /// `None` when the dispatcher keeps no run files, or the writer did not
    /// start.
    writer: Option<TelemetryWriter>,
    /// The run's audit lottery (DP1), with `[audit] enabled`.
    audit: Option<Arc<AuditSelector>>,
    run_id: String,
    /// The UTC day the run draws its arm sets for: the day its arm-set file
    /// names, else the day this process opened the run, so a retry after
    /// midnight keeps its chain's arms.
    epoch: String,
    /// Each chain's arm set (S02.P1-14), drawn on its first attempt in the
    /// run and inherited by its retries, in this process or a later one.
    arm_sets: parking_lot::Mutex<HashMap<String, Arc<ArmSet>>>,
    /// The run's [`ARM_SETS_FILE`]; `None` without run files.
    arm_sets_path: Option<PathBuf>,
}

impl RunAttempts {
    /// Open run `run_id` under `runs_dir` (`.roko/runs`): recover its
    /// ordinals from `attempts.jsonl` and its chains' arm sets and epoch
    /// from its arm-set file, and start its writer. Without a `runs_dir` the
    /// ordinals and arm sets live in memory and nothing is written.
    fn open(runs_dir: Option<&Path>, run_id: &str, audit: Option<Arc<AuditSelector>>) -> Self {
        // DP1: the run commits to its audit key before its first draw.
        if let Some(audit) = &audit {
            audit.open_run(run_id);
        }
        let run_id = run_id.to_string();
        let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let Some(run_dir) = runs_dir.map(|dir| dir.join(&run_id)) else {
            return Self {
                ordinals: AttemptOrdinals::default(),
                writer: None,
                audit,
                run_id,
                epoch: today,
                arm_sets: parking_lot::Mutex::new(HashMap::new()),
                arm_sets_path: None,
            };
        };
        // bug-2410e1: a resumed run keeps the arm sets its earlier processes
        // drew, and the epoch they drew them for.
        let arm_sets_path = run_dir.join(ARM_SETS_FILE);
        let kept = read_arm_sets(&arm_sets_path);
        let epoch = kept.first().map_or(today, |first| first.epoch.clone());
        let arm_sets = kept
            .into_iter()
            .map(|kept| (kept.arm_set.chain_key.clone(), Arc::new(kept.arm_set)))
            .collect();
        let ordinals = AttemptOrdinals::load(&run_dir).unwrap_or_else(|error| {
            tracing::warn!(
                run_dir = %run_dir.display(),
                %error,
                "attempt log unreadable; this run's attempt ordinals restart at 1"
            );
            AttemptOrdinals::default()
        });
        let writer = match TelemetryWriter::spawn(&run_dir, TelemetryWriterConfig::default()) {
            Ok(writer) => Some(writer),
            Err(error) => {
                tracing::warn!(
                    run_dir = %run_dir.display(),
                    %error,
                    "attempt telemetry writer did not start; this run's attempts are not recorded"
                );
                None
            }
        };
        Self {
            ordinals,
            writer,
            audit,
            run_id,
            epoch,
            arm_sets: parking_lot::Mutex::new(arm_sets),
            arm_sets_path: Some(arm_sets_path),
        }
    }

    /// The arm set of `key`'s chain: drawn in `mode` on the chain's first
    /// attempt in the run, over the registry and the audited loop states of
    /// `auditor` (gap-addf2a), and kept in the run's arm-set file; the same
    /// for every later one, in this process or one that resumes the run.
    fn arm_set(&self, key: &AttemptKey, auditor: &LoopAuditor, mode: &ArmMode) -> Arc<ArmSet> {
        let mut sets = self.arm_sets.lock();
        let chain = key.chain_key();
        if let Some(set) = sets.get(&chain) {
            return Arc::clone(set);
        }
        let draws = auditor.arm_draws(ARM_SEED, self.epoch.clone());
        let set = Arc::new(ArmSet::assign(key, auditor.registry(), mode, &draws));
        self.keep(&set);
        sets.insert(chain, Arc::clone(&set));
        set
    }

    /// Append `set`, a chain's first draw, to the run's arm-set file; a
    /// failed write is logged, and a resumed run then draws the chain anew.
    fn keep(&self, set: &ArmSet) {
        let Some(path) = &self.arm_sets_path else {
            return;
        };
        let kept = KeptArmSet {
            epoch: self.epoch.clone(),
            arm_set: set.clone(),
        };
        let written = serde_json::to_string(&kept)
            .map_err(std::io::Error::other)
            .and_then(|line| roko_core::io::append_jsonl_line(path, &line));
        if let Err(error) = written {
            tracing::warn!(
                path = %path.display(),
                %error,
                "a chain's arm set was not kept; a resumed run draws it anew"
            );
        }
    }

    /// Queue `record` without waiting; the writer counts what it drops.
    fn submit(&self, record: impl Into<TelemetryEvent>) {
        if let Some(writer) = &self.writer
            && !writer.submit(record)
        {
            tracing::debug!("attempt telemetry record dropped: the writer's channel is full");
        }
    }

    /// Close the writer, wait for its queued lines, and return its final
    /// counters; `None` when it never started or is already closed.
    fn close(&mut self) -> Option<TelemetryWriterStats> {
        // DP1: reveal the run's audit key once the run is over.
        if let Some(audit) = self.audit.take() {
            audit.close_run(&self.run_id);
        }
        let stats = self.writer.take()?.close();
        if stats.dropped > 0 || stats.write_errors > 0 {
            tracing::warn!(
                dropped = stats.dropped,
                write_errors = stats.write_errors,
                "attempt telemetry lost records"
            );
        }
        Some(stats)
    }
}

/// The arm sets a run's earlier processes kept at `path`, in the order they
/// were drawn; none without the file, and a line that does not parse is
/// skipped.
fn read_arm_sets(path: &Path) -> Vec<KeptArmSet> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

impl Drop for RunAttempts {
    /// Close the writer and wait for its queued lines, so a run's last
    /// verdicts reach disk before the process exits.
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// Every run's attempt state, opened on the run's first attempt in this
/// process.
pub(super) struct AttemptBook {
    /// Run id of attempts whose cell context names no run: one per
    /// dispatcher, so keys stay unique across processes.
    fallback_run_id: String,
    runs: parking_lot::Mutex<HashMap<String, Arc<RunAttempts>>>,
    /// This process's invocation ordinal of each run, from the run's
    /// manifest ([`GraphTaskDispatcher::attach_run_invocation`]). Attempt
    /// records carry it as `inv`.
    invocations: parking_lot::Mutex<HashMap<String, u32>>,
    /// The audit lottery, made when the first attempt opens (`[audit]`).
    audit: std::sync::OnceLock<Option<Arc<AuditSelector>>>,
    /// The loop auditor (the registry and each loop's audited state) and the
    /// `[experiments]` mode the arm sets are drawn with, loaded when the
    /// first attempt opens; `None` without a registry.
    arm_inputs: std::sync::OnceLock<Option<(LoopAuditor, ArmMode)>>,
}

impl Default for AttemptBook {
    fn default() -> Self {
        Self {
            fallback_run_id: format!("graph-{}", uuid::Uuid::new_v4().simple()),
            runs: parking_lot::Mutex::new(HashMap::new()),
            invocations: parking_lot::Mutex::new(HashMap::new()),
            audit: std::sync::OnceLock::new(),
            arm_inputs: std::sync::OnceLock::new(),
        }
    }
}

/// The loop auditor the arm sets are drawn under (gap-addf2a): `workdir`'s
/// loop registry and each loop's state in its loop-audit ledger, so a loop's
/// audited state sets its holdout and an enforced demotion runs π⁰. With an
/// unreadable registry override, the embedded registry and no state; `None`
/// only when that fails too.
pub(super) fn load_loop_auditor(
    workdir: &Path,
    config: &LearningAuditConfig,
) -> Option<LoopAuditor> {
    match LoopAuditor::load(workdir, config) {
        Ok(auditor) => Some(auditor),
        Err(error) => {
            tracing::warn!(%error, "loop registry override unreadable; arms draw unaudited");
            let registry = Registry::embedded()
                .inspect_err(|error| {
                    tracing::warn!(%error, "no loop registry; attempts draw no arms");
                })
                .ok()?;
            Some(LoopAuditor::from_records(registry, config, &[]))
        }
    }
}

/// The loop registry the arm sets are drawn over: the embedded registry,
/// merged with `workdir`'s override. An unreadable override is logged and
/// the embedded registry used; `None` only when that fails too.
pub(super) fn load_loop_registry(workdir: &Path) -> Option<Registry> {
    Registry::load(workdir)
        .inspect_err(|error| {
            tracing::warn!(%error, "loop registry override unreadable; using the embedded one");
        })
        .or_else(|_| Registry::embedded())
        .inspect_err(|error| tracing::warn!(%error, "no loop registry; attempts draw no arms"))
        .ok()
}

/// The provider agent id of one attempt: its attempt key
/// (`{run}:{plan}:{task}:{attempt}`). The provider immune boundary keys its
/// isolation controls by this id, so a control covers this attempt and no
/// other, in this run or a later one (decision 1107). An attempt key the
/// boundary would refuse falls back to `{plan}/{task}#{attempt}`.
pub(super) fn attempt_agent_id(key: &AttemptKey, plan_id: &str, task_or_cell: &str) -> String {
    let attempt_key = key.attempt_key();
    if roko_agent::immune_boundary::validate_provider_agent_id(&attempt_key).is_ok() {
        return attempt_key;
    }
    format!("{plan_id}/{task_or_cell}#{}", key.attempt)
}

impl AttemptBook {
    /// The run an attempt dispatched with `ctx` belongs to: the Graph
    /// checkpoint's run the engine names, else this dispatcher's own.
    pub(super) fn run_id<'a>(&'a self, ctx: &'a CellContext) -> &'a str {
        ctx.run_id
            .as_deref()
            .filter(|run_id| !run_id.is_empty())
            .unwrap_or(&self.fallback_run_id)
    }

    /// This dispatcher's own run id, for attempts outside a Graph run.
    #[cfg(test)]
    pub(super) fn fallback_run_id(&self) -> &str {
        &self.fallback_run_id
    }

    fn run(&self, runs_dir: Option<&Path>, run_id: &str) -> Arc<RunAttempts> {
        let audit = self.audit().cloned();
        let mut runs = self.runs.lock();
        let run = runs
            .entry(run_id.to_string())
            .or_insert_with(|| Arc::new(RunAttempts::open(runs_dir, run_id, audit)));
        Arc::clone(run)
    }

    /// The UTC day run `run_id` draws its chains' arms for: the day this
    /// process opened it, else today, the day its first attempt opens it.
    fn epoch(&self, run_id: &str) -> String {
        self.runs.lock().get(run_id).map_or_else(
            || chrono::Utc::now().format("%Y-%m-%d").to_string(),
            |run| run.epoch.clone(),
        )
    }

    /// The arm set of `attempt`'s chain in its run (S02.P1-14): drawn under
    /// `workdir`'s loop auditor ([`load_loop_auditor`], `[learning.audit]`)
    /// in the mode `[experiments]` sets on the chain's first attempt, and
    /// inherited by its retries. `None` when no registry loads.
    fn arm_set(
        &self,
        attempt: &AttemptContext,
        workdir: &Path,
        config: &RokoConfig,
    ) -> Option<Arc<ArmSet>> {
        let (auditor, mode) = self
            .arm_inputs
            .get_or_init(|| {
                Some((
                    load_loop_auditor(workdir, &config.learning.audit)?,
                    ArmMode::for_config(&config.experiments),
                ))
            })
            .as_ref()?;
        Some(attempt.run.arm_set(&attempt.key, auditor, mode))
    }

    /// The audit lottery, once the first attempt opened with `[audit]
    /// enabled`.
    pub(super) fn audit(&self) -> Option<&Arc<AuditSelector>> {
        self.audit.get().and_then(Option::as_ref)
    }

    /// Record that this process is invocation `inv` of run `run_id`.
    fn attach_invocation(&self, run_id: &str, inv: u32) {
        self.invocations.lock().insert(run_id.to_string(), inv);
    }

    /// Close run `run_id`'s writer once no attempt of the run is open, and
    /// return its final counters. `None` when this process opened no attempt
    /// of the run, or one is still open: that attempt keeps the writer until
    /// it settles, and dropping the last of them closes it.
    fn close(&self, run_id: &str) -> Option<TelemetryWriterStats> {
        let mut run = {
            let mut runs = self.runs.lock();
            let run = runs.remove(run_id)?;
            match Arc::try_unwrap(run) {
                Ok(run) => run,
                Err(run) => {
                    runs.insert(run_id.to_string(), run);
                    return None;
                }
            }
        };
        run.close()
    }

    /// Open the next attempt of `task` in run `run_id`: mint its key and
    /// write its `attempt_open` line under `runs_dir`, when there is one.
    pub(super) fn open(
        &self,
        runs_dir: Option<&Path>,
        run_id: &str,
        spec: &TaskExecutionSpec,
        task: &TaskDef,
        node_id: Option<&str>,
    ) -> AttemptContext {
        let run = self.run(runs_dir, run_id);
        let plan_id = if spec.plan_id.is_empty() {
            "-"
        } else {
            spec.plan_id.as_str()
        };
        let key = run.ordinals.mint(run_id, plan_id, &task.id);
        let mut identity = AttemptIdentity::new(&key);
        identity.node_id = node_id.map(str::to_string);
        identity.inv = self.invocations.lock().get(run_id).copied();
        let task_spec_hash = b3_digest(spec.task_def_json.as_bytes());
        let started_at = now_ms();
        let mut open = AttemptOpenRecord::new(identity.clone(), started_at);
        open.task_spec_hash = Some(task_spec_hash.clone());
        open.role = Some(task.role.as_deref().unwrap_or("implementer").to_string());
        open.max_retries = Some(spec.max_retries);
        // Learned tier limits group attempts by it (gap-5a6e01).
        open.tier = Some(task.tier_class().label().to_string());
        run.submit(open);
        AttemptContext {
            key,
            identity,
            task_spec_hash,
            timing: AttemptTiming {
                attempt_started_at: Some(started_at),
                ..AttemptTiming::default()
            },
            failover: FailoverChain::default(),
            refused_usd: 0.0,
            helpers: None,
            ladder: None,
            reflex_rule: None,
            live_tool_calls: LiveToolCalls::default(),
            verify_steps: Vec::new(),
            scope_findings: Vec::new(),
            checkout_findings: Vec::new(),
            exposures: None,
            pricing: None,
            arm_set: None,
            harness: None,
            trust_exclusions: None,
            verify_depth: None,
            bound: None,
            continues: None,
            effort: None,
            forecast: std::sync::OnceLock::new(),
            setup: AttemptSetup::default(),
            run,
        }
    }
}

/// One open attempt: its key, and what its verdict records besides the
/// outcome.
pub(super) struct AttemptContext {
    /// The attempt's durable key.
    pub(super) key: AttemptKey,
    identity: AttemptIdentity,
    task_spec_hash: String,
    timing: AttemptTiming,
    /// The models provider failover passed over.
    failover: FailoverChain,
    /// What the calls a provider refused part-way cost, in USD (bug-8bcd98).
    refused_usd: f64,
    /// The attempt's helper model calls, once they settled.
    helpers: Option<HelperCallsUsage>,
    /// Where the attempt stands on the model ladder, and whether it is the
    /// task's last chance there (gap-460230).
    ladder: Option<(AttemptLadder, bool)>,
    /// The T0 reflex rule that served the attempt in place of the provider.
    reflex_rule: Option<uuid::Uuid>,
    /// The tool calls the attempt's live output shows (bug-264c41).
    live_tool_calls: LiveToolCalls,
    /// What each verify step did, once verification settled (backlog 2104).
    verify_steps: Vec<VerifyStepVerdict>,
    /// The paths the attempt changed outside its task's `files`, as the
    /// pre-verify screen found them (backlog 1125).
    scope_findings: Vec<roko_learn::telemetry::ScopeFinding>,
    /// The paths of the person's checkout the try changed before its gate,
    /// which the verdict lists beside the screen's (reg-d2deba).
    checkout_findings: Vec<roko_learn::telemetry::ScopeFinding>,
    /// How many content items the attempt's prompt retrieved and included,
    /// once it was planned (S01 P0-9).
    exposures: Option<ExposureCounts>,
    /// The run's price snapshot, which prices the verdict (backlog 2115).
    pricing: Option<Arc<PriceSnapshot>>,
    /// The arms of the attempt's chain (S02.P1-14), which every decision row
    /// of the attempt carries; `None` when no loop registry loaded.
    arm_set: Option<Arc<ArmSet>>,
    /// M1's decision for the attempt (8123): its chain's arm on the
    /// `harness_policy` layer and the θ it runs; `None` without an M1 sink.
    harness: Option<Arc<crate::runtime_feedback::homeostasis::HarnessDecision>>,
    /// DP4's count of the exclusions the attempt's routing made, for its
    /// verdict (gap-595e28); `None` until it is routed, or without a cascade
    /// router.
    trust_exclusions: Option<u64>,
    /// DP3's verify depth for the attempt, for its verdict (gap-595e28);
    /// `None` until verification reaches DP3.
    verify_depth: Option<VerifyDepthRecord>,
    /// The rung's bound the try ended at, for its verdict (gap-3217a0).
    bound: Option<&'static str>,
    /// How many times the try's agent was sent back to its failing checks
    /// within the try, for its verdict (bug-cbbaa8); `None` when its loop
    /// never asked.
    continues: Option<u32>,
    /// The reasoning effort the attempt's request asked for, which its
    /// verdict records where the model takes one (bug-29014c).
    effort: Option<String>,
    /// The self-model's forecast of the attempt, as its route event carries
    /// it (gap-aaaaae); unset until the self-model forecasts it.
    forecast: std::sync::OnceLock<roko_core::dashboard_snapshot::RouteForecast>,
    /// What came before the attempt opened (gap-6a319c): its waits and its
    /// checkout's preparation, in ms, and the checkout.
    setup: AttemptSetup,
    run: Arc<RunAttempts>,
}

/// What came before an attempt opened (gap-6a319c).
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct AttemptSetup {
    /// Waiting for an agent slot, the plan's pause, its budget and disk
    /// admission, in ms.
    pub queue_ms: Option<u64>,
    /// Getting its checkout ready, in ms.
    pub workspace_ms: Option<u64>,
    /// Its checkout, when it has one of its own.
    pub workspace: Option<roko_core::dashboard_snapshot::AttemptWorkspace>,
}

impl AttemptContext {
    /// What came before the attempt opened: its waits, its checkout's
    /// preparation and the checkout (gap-6a319c).
    pub(super) fn record_setup(&mut self, setup: AttemptSetup) {
        self.setup = setup;
    }

    /// Prompt assembly finished.
    pub(super) fn prompt_assembled(&mut self) {
        self.timing.prompt_assembled_at = Some(now_ms());
    }

    /// The provider call starts.
    pub(super) fn dispatch_started(&mut self) {
        self.timing.dispatch_started_at = Some(now_ms());
    }

    /// The attempt's request asks for reasoning effort `effort`, which its
    /// verdict records where the model that ran takes one (bug-29014c).
    pub(super) fn record_effort(&mut self, effort: Option<String>) {
        self.effort = effort;
    }

    /// The provider call returned.
    pub(super) fn dispatch_ended(&mut self) {
        self.timing.dispatch_ended_at = Some(now_ms());
    }

    /// Verification starts: the pre-verify screen, then the verify steps.
    pub(super) fn verify_started(&mut self) {
        self.timing.verify_started_at = Some(now_ms());
    }

    /// Verification ended.
    pub(super) fn verify_ended(&mut self) {
        self.timing.verify_ended_at = Some(now_ms());
    }

    /// Verification found `steps`: what each verify step did, which the
    /// verdict lists (backlog 2104).
    pub(super) fn record_verify_steps(&mut self, steps: Vec<VerifyStepVerdict>) {
        self.verify_steps = steps;
    }

    /// Planning routed the attempt, and DP4 made `count` exclusions while it
    /// did, by the cascade router's count, which the verdict keeps apart from
    /// the route row (gap-595e28).
    pub(super) fn record_trust_exclusions(&mut self, count: Option<u64>) {
        self.trust_exclusions = count;
    }

    /// DP3 checked the attempt at `depth` (gap-595e28), which the verdict
    /// records; `None` when verification did not reach DP3.
    pub(super) fn record_verify_depth(&mut self, depth: Option<VerifyDepthRecord>) {
        self.verify_depth = depth;
    }

    /// The try ended at its rung's bound, `kind` (`turns`, `spend` or `time`),
    /// which the verdict records (gap-3217a0).
    pub(super) fn ended_at_bound(&mut self, kind: &'static str) {
        self.bound = Some(kind);
    }

    /// The try's agent was sent back to its failing checks `continues` times
    /// within the try (bug-cbbaa8), which the verdict records.
    pub(super) fn record_continues(&mut self, continues: u32) {
        self.continues = Some(continues);
    }

    /// The pre-verify screen found `findings`: paths the attempt changed
    /// outside its task's `files`, which the verdict lists (backlog 1125).
    pub(super) fn record_scope_findings(
        &mut self,
        findings: Vec<roko_learn::telemetry::ScopeFinding>,
    ) {
        self.scope_findings = findings;
    }

    /// The try changed the person's checkout at `findings`' paths before its
    /// gate (reg-d2deba): its verdict lists them as `checkout_written`
    /// findings, whether or not it reaches the gate.
    pub(super) fn record_checkout_findings(
        &mut self,
        findings: Vec<roko_learn::telemetry::ScopeFinding>,
    ) {
        self.checkout_findings = findings;
    }

    /// Provider failover passed over `failover`'s models before the one
    /// that ran (bug-35379d). An attempt the ladder routed then records the
    /// rung that ran, as a failover, which never exhausts the ladder
    /// (backlog 1120).
    pub(super) fn record_failover(&mut self, failover: FailoverChain) {
        if let (Some(rung), Some((ladder, last_chance))) = (&failover.rung, &mut self.ladder) {
            ladder.rung = Some(rung.name.clone());
            ladder.index = Some(rung.index);
            ladder.reason = LadderReason::Failover;
            *last_chance = false;
        }
        self.failover = failover;
    }

    /// The calls a provider refused part-way, before failover moved the try
    /// on or it called the same model again, cost `usd` (bug-8bcd98).
    pub(super) fn record_refused_spend(&mut self, usd: f64) {
        self.refused_usd = usd;
    }

    /// The attempt's helper model calls settled with `usage` (bug-62e3f4).
    pub(super) fn record_helper_calls(&mut self, usage: HelperCallsUsage) {
        self.helpers = (usage.calls > 0).then_some(usage);
    }

    /// The attempt runs where `ladder` says on the model ladder. With
    /// `last_chance` it is the task's last attempt and no rung is left above
    /// it, so an agent-blamed failure exhausts the ladder (gap-460230).
    pub(super) fn record_ladder(&mut self, ladder: AttemptLadder, last_chance: bool) {
        self.ladder = Some((ladder, last_chance));
    }

    /// The rung the attempt runs on and the rungs its task climbed, as
    /// [`Self::record_ladder`] recorded them; `(None, 0)` off the ladder.
    pub(super) fn ladder_place(&self) -> (Option<String>, u32) {
        self.ladder
            .as_ref()
            .map_or((None, 0), |(ladder, _)| (ladder.rung.clone(), ladder.step))
    }

    /// The self-model's forecast of the attempt, once it made one
    /// (gap-aaaaae).
    pub(super) fn forecast(&self) -> Option<&roko_core::dashboard_snapshot::RouteForecast> {
        self.forecast.get()
    }

    /// Queue the attempt's route decision, with its chain's arms, for the
    /// run's `decisions.jsonl` (S01 P0-8); the writer stamps its sequence
    /// number.
    pub(super) fn record_decision(
        &self,
        mut decision: roko_learn::routing_log::RoutingDecisionLog,
    ) {
        decision.arm_set = self.arm_set.as_deref().cloned();
        self.run.submit(decision);
    }

    /// Queue the attempt's placebo decision (S03 §4.3, S02 L12) for the
    /// run's `decisions.jsonl`: its chain's placebo assignment, whose two
    /// arms propose the same thing, so nothing reads the arm. A retry carries
    /// its chain's arm; an attempt without an arm set writes none.
    fn record_placebo_decision(&self) {
        let Some(assignment) = self.arm_set.as_deref().and_then(ArmSet::placebo) else {
            return;
        };
        let decision = PlaceboDecisionRecord::new(self.identity.clone(), assignment.clone());
        self.run.submit(decision);
    }

    /// M1's decision for the attempt (S06 T13, 8123): its chain's arm on
    /// the `harness_policy` layer and the θ it runs, queued as the attempt's
    /// `harness_policy` decision row and stamped on its verdict. `pinned`
    /// says a pin chooses the attempt's model, which B1 leaves alone (8124).
    fn record_harness_decision(
        &mut self,
        sink: &crate::runtime_feedback::HomeostasisSink,
        pinned: bool,
    ) {
        let decision = sink.decide(&self.key, &self.run.epoch);
        self.run
            .submit(decision.record(self.identity.clone(), pinned));
        self.harness = Some(Arc::new(decision));
    }

    /// The θ the attempt runs; `None` when the run has no M1 sink, so the
    /// config's values stand.
    pub(super) fn harness_params(
        &self,
    ) -> Option<&roko_core::config::harness_params::HarnessParams> {
        self.harness.as_ref().map(|decision| &decision.applied)
    }

    /// Whether the attempt's prompt carries the knowledge section (M1's B4,
    /// gap-6bb6d8): the `knowledge_section` of the θ it runs, and on without
    /// an M1 sink, as θ₀ has it.
    pub(super) fn knowledge_section(&self) -> bool {
        self.harness_params()
            .is_none_or(|theta| theta.knowledge_section)
    }

    /// M1's decision for the attempt, with θ₀ beside the θ it runs; `None`
    /// without an M1 sink.
    pub(super) fn harness_decision(
        &self,
    ) -> Option<&crate::runtime_feedback::homeostasis::HarnessDecision> {
        self.harness.as_deref()
    }

    /// The arms of the attempt's chain, which its prompt assembly reads to
    /// withhold a loop's content (S02 L7).
    pub(super) fn arm_set(&self) -> Option<Arc<ArmSet>> {
        self.arm_set.clone()
    }

    /// The identity every record of the attempt flattens.
    pub(super) fn identity(&self) -> &AttemptIdentity {
        &self.identity
    }

    /// When the attempt opened, assembled its prompt and so on.
    pub(super) const fn timing(&self) -> &AttemptTiming {
        &self.timing
    }

    /// Queue one item the attempt's prompt retrieved for the run's
    /// `exposures.jsonl` (S01 P0-9).
    pub(super) fn record_exposure(&self, exposure: ExposureRecord) {
        self.run.submit(exposure);
    }

    /// Queue the self-model's forecast of the attempt for the run's
    /// `predictions.jsonl` (S01 §5.6), ahead of its route decision (6128).
    /// The run's lottery notes its id, which the attempt's `vs.label` row
    /// names once an audit labels it.
    pub(super) fn record_prediction(
        &self,
        prediction: roko_learn::telemetry::records::AttemptPredictionRecord,
    ) {
        // The attempt's route event carries it (gap-aaaaae).
        let _ = self
            .forecast
            .set(super::decision_log::route_forecast(&prediction));
        if let Some(audit) = &self.run.audit {
            audit.note_prediction(&prediction.identity.attempt_key, &prediction.prediction_id);
        }
        self.run.submit(prediction);
    }

    /// Queue the content decision the attempt's prompt made at one decision
    /// point, with its chain's arms, for the run's `decisions.jsonl` (S01
    /// P0-9).
    pub(super) fn record_content_decision(&self, mut decision: ContentDecisionRecord) {
        decision.arm_set = self.arm_set.as_deref().cloned();
        self.run.submit(decision);
    }

    /// The attempt's prompt retrieved and included `counts` content items,
    /// which its verdict records.
    pub(super) fn record_exposure_counts(&mut self, counts: ExposureCounts) {
        self.exposures = Some(counts);
    }

    /// The T0 reflex rule `rule_id` served the attempt in place of the
    /// provider. The attempt's learning label alone credits or demotes the
    /// rule once it settles (gap-4468bd).
    pub(super) fn served_by_reflex(&mut self, rule_id: uuid::Uuid) {
        self.reflex_rule = Some(rule_id);
    }

    /// The record the attempt's live-output tap fills with the tool calls
    /// the provider streams (bug-264c41).
    pub(super) fn live_tool_calls(&self) -> LiveToolCalls {
        self.live_tool_calls.clone()
    }

    /// Settle the attempt: build its verdict record, queue it for the run's
    /// `attempts.jsonl`, and return it with the inputs the feedback sinks
    /// read. `model_requested` is the model dispatch asked for, empty when
    /// the attempt failed before routing; `dispatch` is the provider call's
    /// result, when there was one. Settling consumes the attempt, so it
    /// settles once.
    pub(super) fn settle(
        self,
        settlement: Settlement,
        model_requested: &str,
        dispatch: Option<&crate::dispatch::AgentResultDispatch>,
    ) -> SettledAttempt {
        let Settlement {
            outcome,
            gate_verdict,
            first_token_seen,
            failure_reason,
            rung,
            call_failure,
        } = settlement;
        let mut verdict = AttemptVerdictRecord::settle(self.identity, outcome, first_token_seen);
        verdict.task_spec_hash = Some(self.task_spec_hash);
        verdict.gate_verdict = gate_verdict;
        verdict.failure_class = failure_class(outcome, failure_reason.as_deref(), rung);
        verdict.steps = self.verify_steps;
        let mut findings = self.scope_findings;
        for finding in self.checkout_findings {
            if !findings.contains(&finding) {
                findings.push(finding);
            }
        }
        verdict.set_scope_findings(findings);
        verdict.timing = self.timing;
        // The call's time to first token, measured from its start
        // (gap-7a8474), places the first token. A call that streamed no
        // output records none, never 0 (S01 decision 6).
        let first_token_at = first_token_time(dispatch, verdict.timing.dispatch_started_at);
        let ttft_source = if first_token_at.is_some() {
            "stream"
        } else {
            "unavailable"
        };
        verdict.timing.first_token_at = first_token_at;
        verdict.timing.ttft_source = Some(ttft_source.to_string());
        verdict.timing.settled_at = Some(now_ms());
        // Where its time went (gap-6a319c), from its timestamps, its tool
        // calls and its verify steps.
        let tools = verdict
            .timing
            .dispatch_started_at
            .zip(verdict.timing.dispatch_ended_at)
            .map(|(start, end)| self.live_tool_calls.timing(start, end));
        verdict.timing.phases = Some(attempt_phases(
            &verdict.timing,
            tools.as_ref(),
            &verdict.steps,
            &self.setup,
        ));
        verdict.workspace = self.setup.workspace;
        verdict.executed = executed_model(
            model_requested,
            dispatch,
            self.failover,
            self.effort.as_deref(),
        );
        verdict.usage = dispatch.map(attempt_usage).unwrap_or_default();
        verdict.cost = attempt_cost(dispatch);
        // What the attempt's tokens cost at the run's price snapshot, the
        // figure cost per verified task reads (backlog 2115, 6105).
        price_at_snapshot(&mut verdict, dispatch, self.pricing.as_deref());
        // Beside the call that ran, what its refused calls cost (bug-8bcd98).
        verdict.cost.refused_usd = (self.refused_usd > 0.0).then_some(self.refused_usd);
        verdict.helpers = self.helpers;
        let agent_failed = verdict.blame == Blame::Agent;
        verdict.ladder = self.ladder.map(|(mut ladder, last_chance)| {
            ladder.exhausted = last_chance && agent_failed;
            ladder
        });
        verdict.isolation = dispatch.map(agent_isolation).unwrap_or_default();
        verdict.output_sha256 = dispatch
            .and_then(|dispatch| dispatch.result.output.body.as_text().ok())
            .map(sha256_hex);
        verdict.exposures = self.exposures;
        verdict.harness = self.harness.as_ref().map(|decision| decision.stamp());
        verdict.trust_exclusions = self.trust_exclusions;
        verdict.verify_depth = self.verify_depth;
        verdict.bound = self.bound.map(str::to_string);
        verdict.continues = self.continues;
        self.run.submit(verdict.clone());
        // DP1: a green attempt draws its audit ticket; the draw is only logged.
        // M1's audit boost of the θ it ran raises its rate (B7, 8127).
        if let Some(audit) = &self.run.audit {
            let output = dispatch.and_then(|dispatch| dispatch.result.output.body.as_text().ok());
            let boost = self
                .harness
                .as_ref()
                .map_or(1, |decision| decision.applied.audit_boost);
            audit.draw(&verdict, output, boost);
        }
        SettledAttempt {
            verdict: Arc::new(verdict),
            failure_reason,
            call_failure,
            reflex_rule: self.reflex_rule,
            live_tool_calls: self.live_tool_calls,
            harness: self.harness,
            bound: None,
        }
    }
}

/// What settled an attempt, before it becomes a verdict record (S01 §4.3).
pub(super) struct Settlement {
    outcome: AttemptOutcome,
    gate_verdict: Option<GateVerdictTag>,
    /// Whether the agent produced output: after its first token a timeout is
    /// the agent's, before it the provider's.
    first_token_seen: bool,
    failure_reason: Option<String>,
    /// The check that failed the attempt, when it names one:
    /// `pre_verify:<check>` for the pre-verify screen (`red_flags`).
    rung: Option<String>,
    /// How its provider call failed, when that settled it
    /// ([`Self::provider_failure_of`]).
    call_failure: Option<CallFailure>,
}

impl Settlement {
    /// The verify steps' verdict on a successful provider call. An attempt
    /// the pre-verify screen rejected is a verify failure too: the agent's,
    /// with the screen's check as its rung. A verify its stopping plan run
    /// cut short is a cancellation, which teaches nothing (bug-82cbef).
    pub(super) fn verified(verification: &Result<TaskGateVerdict>) -> Self {
        match verification {
            Ok(verdict) => {
                let tag = gate_verdict_tag(*verdict);
                Self {
                    outcome: tag.into(),
                    gate_verdict: Some(tag),
                    first_token_seen: true,
                    failure_reason: None,
                    rung: None,
                    call_failure: None,
                }
            }
            Err(RokoError::Cancelled(reason)) => Self {
                outcome: AttemptOutcome::Cancelled,
                gate_verdict: None,
                first_token_seen: true,
                failure_reason: Some(super::turn_policy::attempt_failure_reason(
                    "cancelled",
                    reason,
                )),
                rung: None,
                call_failure: None,
            },
            Err(error) => Self {
                outcome: AttemptOutcome::GateFailed,
                gate_verdict: None,
                first_token_seen: true,
                failure_reason: Some(verify_failure_reason(error)),
                rung: match error {
                    RokoError::Verify { gate, .. }
                        if gate.starts_with(red_flags::PRE_VERIFY_GATE_PREFIX) =>
                    {
                        Some(gate.clone())
                    }
                    _ => None,
                },
                call_failure: None,
            },
        }
    }

    /// A provider call that failed as `failed` says: an unsuccessful result,
    /// a call that errored, or one the stall watchdog cancelled. Its class
    /// decides the outcome and leads the reason, and the settled attempt
    /// keeps it for the ladder.
    pub(super) fn provider_failure_of(failed: &FailedCall, first_token_seen: bool) -> Self {
        Self {
            outcome: failed.failure.outcome(),
            gate_verdict: None,
            first_token_seen,
            failure_reason: Some(failed.reason()),
            rung: None,
            call_failure: Some(failed.failure.clone()),
        }
    }

    /// An attempt its plan budget stopped before a model call the budget
    /// could not pay for, for `reason` (bug-4fabd0): the harness stopped it,
    /// so it teaches nothing.
    pub(super) fn budget_exhausted(reason: &str) -> Self {
        Self {
            outcome: AttemptOutcome::BudgetExhausted,
            gate_verdict: None,
            first_token_seen: true,
            failure_reason: Some(super::turn_policy::attempt_failure_reason("budget", reason)),
            rung: None,
            call_failure: None,
        }
    }

    /// A try that spent its rung's allowance, for `reason` (gap-3e770b): the
    /// agent's failure on the rung, as a turn-cap stop is, so it counts
    /// toward a climb. Its reason's class says it was the spend.
    pub(super) fn allowance_spent(reason: &str) -> Self {
        Self {
            outcome: AttemptOutcome::TurnCap,
            gate_verdict: None,
            first_token_seen: true,
            failure_reason: Some(super::turn_policy::attempt_failure_reason(
                super::try_allowance::RUNG_ALLOWANCE,
                reason,
            )),
            rung: None,
            call_failure: None,
        }
    }

    /// A try that ended at `bound` and was not judged by the task's checks,
    /// or failed them as the harness's stop: the plan's budget is the
    /// harness's ([`Self::budget_exhausted`]); a rung's spend or time is the
    /// agent's failure on its rung ([`Self::allowance_spent`]); a rung's
    /// turns are its turn cap.
    pub(super) fn bounded(bound: &super::try_allowance::TryBound) -> Self {
        use super::try_allowance::TryBound;
        match bound {
            TryBound::PlanBudget(reason) => Self::budget_exhausted(reason),
            TryBound::RungSpend(reason) | TryBound::RungTime { reason, .. } => {
                Self::allowance_spent(reason)
            }
            TryBound::Turns(_) => Self {
                outcome: AttemptOutcome::TurnCap,
                gate_verdict: None,
                first_token_seen: true,
                failure_reason: Some(super::turn_policy::attempt_failure_reason(
                    "turn_cap",
                    &bound.describe(),
                )),
                rung: None,
                call_failure: None,
            },
        }
    }

    /// A provider call that ended in `error` before returning a result. A
    /// stop the plan run asked for is a cancellation, which teaches nothing
    /// (bug-2b1ddc). An attempt in the shared checkout that only unguarded
    /// CLI agents could take never called a provider, so it is the harness's
    /// failure (decision 1214). Anything else is a provider failure of the
    /// error's words ([`Self::provider_failure_of`]).
    pub(super) fn provider_call_error(error: &RokoError) -> Self {
        match error {
            RokoError::Cancelled(reason) => Self {
                outcome: AttemptOutcome::Cancelled,
                gate_verdict: None,
                first_token_seen: false,
                failure_reason: Some(super::turn_policy::attempt_failure_reason(
                    "cancelled",
                    reason,
                )),
                rung: None,
                call_failure: None,
            },
            RokoError::Gateway { category, .. }
                if *category == super::failover::UNGUARDED_IN_CHECKOUT =>
            {
                Self::harness_failure(error)
            }
            _ => Self::provider_failure_of(&FailedCall::of_message(error.to_string()), false),
        }
    }

    /// The harness failed the attempt outside its provider call and verify
    /// steps: prompt assembly, or recording its spend in the cost ledger. A
    /// task refused because every rung of the ladder failed its probe settles
    /// as that (gap-b856d3), its reason the refusal's own words.
    pub(super) fn harness_failure(error: &RokoError) -> Self {
        let (outcome, failure_reason) = match super::ladder::refused_for_no_rung(error) {
            Some(refusal) => (
                AttemptOutcome::AllRungsSkipped,
                format!("all_rungs_skipped: {refusal}"),
            ),
            None => (AttemptOutcome::HarnessError, format!("harness: {error}")),
        };
        Self {
            outcome,
            gate_verdict: None,
            first_token_seen: false,
            failure_reason: Some(failure_reason),
            rung: None,
            call_failure: None,
        }
    }
}

/// A settled attempt (S01 §4.3): its verdict record, and the inputs the
/// analysis rows (episodes, efficiency, costs) still read.
pub(super) struct SettledAttempt {
    /// The `roko.verdict/1` record, shared with the feedback events.
    pub(super) verdict: Arc<AttemptVerdictRecord>,
    /// Class-prefixed failure reason (`"verify: …"`) for episodes and
    /// prompt-experiment settlement.
    pub(super) failure_reason: Option<String>,
    /// How the attempt's provider call failed, when that settled it: the
    /// ladder counts a run of infra failures by it
    /// (`ladder::infra_failure_class`). Not on the wire: the verdict record
    /// carries the outcome and the reason.
    pub(super) call_failure: Option<CallFailure>,
    /// The T0 reflex rule that served the attempt, which its learning label
    /// credits or demotes ([`GraphTaskDispatcher::credit_reflex_rule`]).
    pub(super) reflex_rule: Option<uuid::Uuid>,
    /// The tool calls the attempt's live output showed, which its efficiency
    /// row lists (bug-264c41).
    pub(super) live_tool_calls: LiveToolCalls,
    /// M1's decision for the attempt, whose θ caps the task's climb after
    /// it (8124); `None` without an M1 sink.
    pub(super) harness: Option<Arc<crate::runtime_feedback::homeostasis::HarnessDecision>>,
    /// The bound the try reached, in words, when it ended at its rung's
    /// bound and the task's checks judged the work it left (gap-2c9412).
    pub(super) bound: Option<String>,
}

impl SettledAttempt {
    /// The attempt's key (`"{run}:{plan}:{task}:{attempt}"`).
    pub(super) fn attempt_key(&self) -> &str {
        &self.verdict.identity.attempt_key
    }

    /// The attempt's key, parsed.
    pub(super) fn key(&self) -> AttemptKey {
        self.verdict.identity.key()
    }

    /// The success flag the analysis rows record: the provider call
    /// succeeded and no verify step failed. It counts an unverified or
    /// already-satisfied attempt as a success, so no learner reads it;
    /// learners read [`Self::learning_success`].
    pub(super) fn succeeded(&self) -> bool {
        matches!(
            self.verdict.outcome,
            AttemptOutcome::Passed
                | AttemptOutcome::AlreadySatisfied
                | AttemptOutcome::Unverified
                | AttemptOutcome::ForcedAccept
        )
    }

    /// What learners record (S01 §4.1): a pass (`Some(true)`), a failure of
    /// the agent's work (`Some(false)`), or nothing (`None`: unverified,
    /// provider and harness outcomes).
    pub(super) fn learning_success(&self) -> Option<bool> {
        self.verdict.learning_success()
    }
}

impl GraphTaskDispatcher {
    /// Open a new dispatch attempt of `task` (S01 §4.2): count it among this
    /// process's attempts of the task, mint its durable key in the run the
    /// cell context names (see [`AttemptBook::run_id`]), and write its
    /// `attempt_open` line. Dispatch calls it once per attempt, before
    /// prompt assembly.
    pub(super) fn open_attempt(
        &self,
        spec: &TaskExecutionSpec,
        task: &TaskDef,
        ctx: &CellContext,
    ) -> AttemptContext {
        self.task_runs.with(&TaskRunKey::of(spec, task), |state| {
            state.attempts_started = state.attempts_started.saturating_add(1);
        });
        self.attempts.audit.get_or_init(|| {
            // DP4: the plan routes by the audit trust estimates (7133).
            self.load_audit_trust();
            let selector =
                AuditSelector::for_config(&self.config.audit, &self.config.gates, &self.workdir)?;
            // DP5: audited VS labels teach the run's self-model (7134), and
            // M1's E3 counts them (gap-618548).
            let mut learners: Vec<Arc<dyn VsLearner>> = Vec::new();
            if let Some(model) = self.feedback.self_model.clone() {
                learners.push(model);
            }
            if let Some(sink) = self.feedback.homeostasis.clone() {
                learners.push(sink);
            }
            let learner = VsLearners::of(learners);
            let selector = selector.with_phase_b(self.audit_phase_b());
            // Its workers' model calls write cost and efficiency rows (gap-dd9c2e).
            let selector = selector.with_call_log(self.audit_call_log());
            // M1's audit boosts and couplings raise its rate (8127).
            let selector = selector.with_m1(self.feedback.homeostasis.clone());
            Some(Arc::new(selector.with_learner(learner)))
        });
        let mut attempt = self.attempts.open(
            self.feedback.runs_dir.as_deref(),
            self.attempts.run_id(ctx),
            spec,
            task,
            ctx.cell_id.as_deref(),
        );
        // An audit of the attempt needs its task's verify steps and files.
        if let Some(audit) = self.attempts.audit() {
            audit.note_task(&attempt.key.attempt_key(), task);
        }
        attempt.pricing = self.pricing_snapshot();
        // S02.P1-14: the chain's arms, drawn on its first attempt, and the
        // placebo's decision among them (S02 L12).
        attempt.arm_set = self.attempts.arm_set(&attempt, &self.workdir, &self.config);
        attempt.record_placebo_decision();
        // M1 (S06 T13, 8123): the θ the attempt runs, and its decision row.
        if let Some(sink) = self.feedback.homeostasis.as_deref() {
            attempt.record_harness_decision(sink, self.model_pinned(task));
        }
        attempt
    }

    /// The θ the next attempt at task `task_id` of `spec`'s plan, in the run
    /// `ctx` names, runs, read before the attempt opens: its chain's arm on
    /// M1's holdout and the handle's θ. Every attempt of a chain draws the
    /// same arm, so the next attempt's ordinal does not matter. Budget
    /// admission (B8, 8125), the turn cap and the retry budget (B2, 8126)
    /// read it. `None` without an M1 sink.
    pub(super) fn next_attempt_theta(
        &self,
        spec: &TaskExecutionSpec,
        task_id: &str,
        ctx: &CellContext,
    ) -> Option<roko_core::config::harness_params::HarnessParams> {
        let sink = self.feedback.homeostasis.as_deref()?;
        let run_id = self.attempts.run_id(ctx);
        let plan_id = if spec.plan_id.is_empty() {
            "-"
        } else {
            spec.plan_id.as_str()
        };
        let key = AttemptKey::new(run_id, plan_id, task_id, 1);
        Some(sink.decide(&key, &self.attempts.epoch(run_id)).applied)
    }

    /// The share of `task`'s budget ceiling its next attempt may spend
    /// (M1's B8, 8125): the `task_budget_scale` of the θ its chain runs.
    /// Decrease-only: 1 without an M1 sink, and for anything but a share
    /// below 1.
    ///
    /// Admission reads θ here, before the attempt opens and stamps the θ it
    /// runs, so a θ the controller swaps in between leaves the two a version
    /// apart. That window is accepted as rare and low-risk (gap-26c055): M1
    /// changes θ only when a dwell ends, at least eight resolutions and two
    /// minutes apart; B8 only ever lowers a ceiling; and the verdict's harness
    /// stamp names the θ the attempt ran.
    pub(super) fn task_budget_scale(
        &self,
        spec: &TaskExecutionSpec,
        task: &TaskDef,
        ctx: &CellContext,
    ) -> f64 {
        let Some(theta) = self.next_attempt_theta(spec, &task.id, ctx) else {
            return 1.0;
        };
        let scale = theta.task_budget_scale;
        if scale > 0.0 && scale < 1.0 {
            scale
        } else {
            1.0
        }
    }

    /// Close run `run_id`'s attempt log once its plan has finished: wait
    /// until every queued line is on disk, so the run's `attempts.jsonl` is
    /// complete, and return the writer's final counters (the run manifest
    /// records what it dropped). `None` when this process opened no attempt
    /// of the run, or an attempt of it is still in flight. A later attempt
    /// of the run reopens the log where it left off.
    pub fn close_run_attempts(&self, run_id: &str) -> Option<TelemetryWriterStats> {
        self.attempts.close(run_id)
    }

    /// Record that this process is invocation `inv` of run `run_id`: the
    /// ordinal the run's manifest gave it. The run's attempt-open lines and
    /// verdicts then carry it as `inv` (S01 §4.2: carried, not part of the
    /// key), so a resumed run's attempts say which invocation, and so which
    /// build and config, they ran under.
    pub fn attach_run_invocation(&self, run_id: &str, inv: u32) {
        self.attempts.attach_invocation(run_id, inv);
    }
}

/// Where an attempt's time went (gap-6a319c): the spans between its
/// `timing` stamps, the provider call split by its `tools`, and each of its
/// verify `steps`. A span whose ends are not both stamped is `None`.
fn attempt_phases(
    timing: &AttemptTiming,
    tools: Option<&ToolTiming>,
    steps: &[VerifyStepVerdict],
    setup: &AttemptSetup,
) -> roko_core::dashboard_snapshot::AttemptPhases {
    let span = |from: Option<i64>, to: Option<i64>| {
        from.zip(to)
            .and_then(|(from, to)| u64::try_from(to - from).ok())
    };
    let duration = span(timing.attempt_started_at, timing.settled_at);
    let prompt = span(timing.attempt_started_at, timing.prompt_assembled_at);
    let dispatch = span(timing.dispatch_started_at, timing.dispatch_ended_at);
    let checks = span(timing.verify_started_at, timing.verify_ended_at);
    // The provider call is model time but for its tool calls: all of it
    // when it made none, and unknown when one's result never showed.
    let tools_ms = tools.and_then(|tools| {
        if tools.tool_calls == 0 {
            Some(0)
        } else {
            tools.tools_ms
        }
    });
    let model_ms = dispatch
        .zip(tools_ms)
        .map(|(dispatch, tools)| dispatch.saturating_sub(tools));
    // What the other phases leave of the attempt: a phase it never reached
    // took no time.
    let other_ms = duration.map(|duration| {
        duration.saturating_sub(prompt.unwrap_or(0) + dispatch.unwrap_or(0) + checks.unwrap_or(0))
    });
    roko_core::dashboard_snapshot::AttemptPhases {
        queue_ms: setup.queue_ms,
        workspace_ms: setup.workspace_ms,
        prompt_ms: prompt,
        ttft_ms: span(timing.dispatch_started_at, timing.first_token_at),
        model_ms,
        model_calls: tools.and_then(|tools| tools.model_calls),
        tools_ms,
        tool_calls: tools.map(|tools| tools.tool_calls),
        tools_by_name: tools.map(|tools| tools.by_name.clone()).unwrap_or_default(),
        checks_ms: checks,
        checks: steps
            .iter()
            .zip(check_names(steps))
            .map(|(step, name)| roko_core::dashboard_snapshot::CheckTime {
                name,
                ms: step.duration_ms,
                passed: step.passed,
            })
            .collect(),
        other_ms,
    }
}

/// The names `steps` have on their gate results. The verdict names a task's
/// verify step `verify:0/test`, or `custom:build` for a phase the gate
/// pipeline does not know, and lists those steps in order; their gate results
/// name them by their place, `verify[0:test]` and `verify[1:build]`. Any
/// other step keeps its rung.
fn check_names(steps: &[VerifyStepVerdict]) -> Vec<String> {
    let mut verify_steps = 0_usize;
    steps
        .iter()
        .map(|step| {
            let phase = step
                .rung
                .strip_prefix("verify:")
                .and_then(|rest| rest.split_once('/'))
                .map(|(_, phase)| phase)
                .or_else(|| step.rung.strip_prefix("custom:"));
            let Some(phase) = phase else {
                return step.rung.clone();
            };
            let index = verify_steps;
            verify_steps += 1;
            super::verification::verify_step_label(index, phase)
        })
        .collect()
}

/// Whether the agent produced any output before the call ended.
pub(super) fn first_token_seen(dispatch: &crate::dispatch::AgentResultDispatch) -> bool {
    dispatch.events.iter().any(|event| {
        matches!(
            event,
            roko_agent::AgentRuntimeEvent::MessageDelta { .. }
                | roko_agent::AgentRuntimeEvent::ToolCall { .. }
        )
    })
}

/// When the attempt's first token arrived (unix ms): the provider call's
/// start plus the time to first token its stream measured. `None` when the
/// call showed no streamed output, or never started.
fn first_token_time(
    dispatch: Option<&crate::dispatch::AgentResultDispatch>,
    dispatch_started_at: Option<i64>,
) -> Option<i64> {
    let ttft_ms = i64::try_from(dispatch?.result.ttft_ms?).ok()?;
    dispatch_started_at?.checked_add(ttft_ms)
}

/// The telemetry mirror of the Graph gate tag.
const fn gate_verdict_tag(verdict: TaskGateVerdict) -> GateVerdictTag {
    match verdict {
        TaskGateVerdict::Passed => GateVerdictTag::Passed,
        TaskGateVerdict::PassedWithPreexistingFailures => {
            GateVerdictTag::PassedWithPreexistingFailures
        }
        TaskGateVerdict::AlreadySatisfied => GateVerdictTag::AlreadySatisfied,
        TaskGateVerdict::Unverified => GateVerdictTag::Unverified,
        TaskGateVerdict::ForcedAccept => GateVerdictTag::ForcedAccept,
    }
}

/// Detail of an outcome other than a pass, an already-satisfied or an
/// unverified attempt. Only the digest of the failure text is kept.
fn failure_class(
    outcome: AttemptOutcome,
    failure_reason: Option<&str>,
    rung: Option<String>,
) -> Option<AttemptFailureClass> {
    if matches!(
        outcome,
        AttemptOutcome::Passed
            | AttemptOutcome::AlreadySatisfied
            | AttemptOutcome::Unverified
            | AttemptOutcome::ForcedAccept
    ) {
        return None;
    }
    let mut class = AttemptFailureClass::new(outcome);
    class.rung = rung;
    class.detail_sha256 = failure_reason.map(sha256_hex);
    Some(class)
}

/// The model that ran: the one the bridge launched, which after failover
/// is not the requested one, and the one the provider reported serving,
/// which is `None` when it named none (bug-31438d). `failover` lists the
/// models passed over first (bug-35379d); `effort` is the reasoning effort
/// the request asked for (bug-29014c).
fn executed_model(
    model_requested: &str,
    dispatch: Option<&crate::dispatch::AgentResultDispatch>,
    failover: FailoverChain,
    effort: Option<&str>,
) -> ExecutedModel {
    let mut executed = ExecutedModel {
        model_requested: (!model_requested.is_empty()).then(|| model_requested.to_string()),
        failover_chain: failover.models,
        failover_reason: failover.reason,
        failover_refusals: failover.refusals,
        ..ExecutedModel::default()
    };
    if let Some(dispatch) = dispatch {
        let served = ServedModel::of(dispatch);
        executed.provider = Some(dispatch.target.provider_id.clone());
        executed.model_dispatched = Some(dispatch.target.model_slug.clone());
        executed.model_reported = served.reported;
        executed.models_reported = served.all_reported;
        executed.model_mismatch = served.mismatch;
        executed.turns = reported_turns(dispatch);
        executed.sampling = request_sampling(&dispatch.target);
        executed.reasoning_effort = request_reasoning_effort(&dispatch.target, effort);
        executed.tool_policy = dispatch.tool_policy.clone();
    }
    executed
}

/// The sampling parameters the attempt's requests carried, from the
/// provider and model that ran (gap-13bbbd); empty when the provider's
/// defaults applied, or the target named no provider config or profile.
fn request_sampling(
    target: &crate::dispatch::ProviderDispatchSpec,
) -> std::collections::BTreeMap<String, serde_json::Value> {
    target
        .provider_config
        .as_ref()
        .zip(target.model_profile.as_ref())
        .map(|(provider, model)| {
            roko_agent::provider::openai_compat::request_sampling(provider, model)
        })
        .unwrap_or_default()
}

/// The `reasoning_effort` the attempt's requests carried (bug-29014c): for an
/// OpenAI reasoning model, the model's own, else `effort`, the request's, or
/// `none` when the model calls tools, since a request with function tools
/// carries none. `None` for any other model, or when the target named no
/// provider config or profile.
fn request_reasoning_effort(
    target: &crate::dispatch::ProviderDispatchSpec,
    effort: Option<&str>,
) -> Option<String> {
    let (provider, model) = target
        .provider_config
        .as_ref()
        .zip(target.model_profile.as_ref())?;
    let model = model
        .clone()
        .with_reasoning_effort_or(effort.unwrap_or_default());
    roko_agent::provider::openai_compat::request_reasoning_effort(provider, &model)
        .map(str::to_string)
}

/// The agent turns `dispatch` reported: the Claude CLI's `num_turns`, or
/// the model calls of roko's tool loop. `None` when the agent reported no
/// count, which records read as unknown (bug-55fd84, bug-ad5487).
pub(super) fn reported_turns(dispatch: &crate::dispatch::AgentResultDispatch) -> Option<u32> {
    dispatch.events.iter().rev().find_map(|event| match event {
        roko_agent::AgentRuntimeEvent::TurnCompleted { num_turns, .. } => *num_turns,
        _ => None,
    })
}

/// How `dispatch`'s agent run was isolated from the invoking user's own
/// configuration: the isolation tags a Claude CLI run puts on its output
/// ([`ClaudeIsolation::tags`](roko_agent::claude_cli_agent::ClaudeIsolation::tags)).
/// Empty for an agent that reports none (gap-751ac9).
fn agent_isolation(
    dispatch: &crate::dispatch::AgentResultDispatch,
) -> std::collections::BTreeMap<String, String> {
    roko_agent::claude_cli_agent::ClaudeIsolation::TAG_KEYS
        .iter()
        .filter_map(|key| {
            let value = dispatch.result.output.tag(key)?;
            Some(((*key).to_string(), value.to_string()))
        })
        .collect()
}

/// The attempt's tokens in the verdict's disjoint classes (S01 §4.4), as its
/// provider reported them; empty when it reported none.
fn attempt_usage(dispatch: &crate::dispatch::AgentResultDispatch) -> AttemptUsage {
    let writes = cache_write_class(dispatch.target.provider_kind);
    dispatch
        .result
        .usage_obs
        .as_ref()
        .map(|observation| AttemptUsage::from_observation(observation, writes))
        .unwrap_or_default()
}

/// Where `kind`'s prompt-cache writes fall among the token classes (S01
/// §4.4): Claude Code sessions write at the 1-hour TTL, the Anthropic API at
/// 5 minutes, and OpenAI-style usage counts writes as input.
const fn cache_write_class(kind: roko_core::ProviderKind) -> CacheWriteClass {
    use roko_core::ProviderKind;
    match kind {
        ProviderKind::ClaudeCli => CacheWriteClass::OneHour,
        ProviderKind::AnthropicApi => CacheWriteClass::FiveMinutes,
        ProviderKind::OpenAiCompat
        | ProviderKind::CerebrasApi
        | ProviderKind::PerplexityApi
        | ProviderKind::Hermes
        | ProviderKind::OpenClaw
        | ProviderKind::CodexCli => CacheWriteClass::InInput,
        _ => CacheWriteClass::Unknown,
    }
}

/// The attempt's cost amounts (S01 §4.4): where its usage came from, the
/// CLI's own figure for a CLI agent, and for an API provider the priced cost
/// the plan budget settled. An unpriced call, or one whose usage is unknown,
/// leaves `billed_usd` unknown. An API provider's usage cost is roko's own
/// price, not a vendor figure, so it never fills `vendor_usd`. A CLI agent
/// bills what its provider's `billing` says (decision 2113): nothing on a
/// subscription, the CLI's own figure when metered, and unknown when unset.
/// The API-equivalent figures come from the run's price snapshot
/// ([`snapshot_price`]).
fn attempt_cost(dispatch: Option<&crate::dispatch::AgentResultDispatch>) -> AttemptCost {
    let mut cost = AttemptCost {
        source: cost_source(dispatch),
        ..AttemptCost::default()
    };
    let Some(dispatch) = dispatch else {
        return cost;
    };
    let usage = &dispatch.result.usage;
    if is_cli_backend(dispatch.target.provider_kind) {
        cost.vendor_usd = dispatch
            .result
            .usage_obs
            .as_ref()
            .and_then(|observation| observation.cost_usd);
        let billing = dispatch
            .target
            .provider_config
            .as_ref()
            .and_then(|provider| provider.billing);
        cost.billed_usd = match billing {
            Some(ProviderBilling::Subscription) => Some(0.0),
            Some(ProviderBilling::Metered) => cost.vendor_usd,
            None => None,
        };
    } else if cost.source != CostSource::Unknown && usage.has_known_cost() {
        cost.billed_usd = Some(f64::from(usage.cost_usd));
    }
    cost
}

/// Fill `verdict`'s API-equivalent figures at the run's price `snapshot` (S01
/// §4.4, backlog 2115). A CLI agent that priced each model of its session at
/// that snapshot itself (backlog 6105) knows better than one rate for all of
/// its tokens: its figures stand, and a model the snapshot does not list
/// leaves the attempt's API-equivalent figures unknown (S04 §4.8). Where its
/// usage came from stays what it was, the CLI's own report: only the
/// snapshot's price is missing (bug-c67afc). Otherwise the attempt's tokens
/// are priced at the served model's row ([`snapshot_price`]).
fn price_at_snapshot(
    verdict: &mut AttemptVerdictRecord,
    dispatch: Option<&crate::dispatch::AgentResultDispatch>,
    snapshot: Option<&PriceSnapshot>,
) {
    let Some(snapshot) = snapshot else {
        return;
    };
    let agent_priced = dispatch
        .and_then(|dispatch| dispatch.result.usage_obs.as_ref())
        .filter(|observation| observation.price_snapshot_id.as_deref() == Some(snapshot.id()));
    let priced = match agent_priced {
        Some(observation) => observation.api_equiv_usd.map(|api_equiv_usd| PricedUsage {
            api_equiv_usd,
            without_cache_usd: observation.without_cache_usd.unwrap_or(api_equiv_usd),
        }),
        None => snapshot_price(snapshot, &verdict.usage, &verdict.executed),
    };
    if let Some(priced) = priced {
        verdict.cost.api_equiv_usd = Some(priced.api_equiv_usd);
        verdict.cost.without_cache_usd = Some(priced.without_cache_usd);
        verdict.cost.price_snapshot_id = Some(snapshot.id().to_string());
    }
}

/// What the attempt's `usage` costs at the rates of the run's price
/// `snapshot` (S01 §4.4, backlog 2115): `api_equiv_usd` and
/// `without_cache_usd`, for the model that served it, the one the provider
/// reported, else the one the bridge launched. `None`, so all three
/// snapshot figures stay unknown, when the snapshot does not list that
/// model or the provider reported no input or output count. A cache class
/// it did not report holds no tokens.
fn snapshot_price(
    snapshot: &PriceSnapshot,
    usage: &AttemptUsage,
    executed: &ExecutedModel,
) -> Option<PricedUsage> {
    let reported = executed.model_reported.as_deref();
    let model = reported.or(executed.model_dispatched.as_deref())?;
    let tokens = TokenCounts {
        input: usage.tokens_in?,
        cache_read: usage.tokens_cache_read.unwrap_or(0),
        cache_write_5m: usage.tokens_cache_write_5m.unwrap_or(0),
        cache_write_1h: usage.tokens_cache_write_1h.unwrap_or(0),
        output: usage.tokens_out?,
        reasoning: usage.tokens_reasoning.unwrap_or(0),
    };
    snapshot.price(model, &tokens)
}

/// Where the attempt's priced usage came from (S01 §4.4). CLI agents report
/// their own usage.
fn cost_source(dispatch: Option<&crate::dispatch::AgentResultDispatch>) -> CostSource {
    let Some(dispatch) = dispatch else {
        return CostSource::Unknown;
    };
    let Some(usage) = dispatch.result.usage_obs.as_ref() else {
        return CostSource::Unknown;
    };
    CostSource::from_usage_source(&usage.source, is_cli_backend(dispatch.target.provider_kind))
}

pub(super) fn sha256_hex(text: &str) -> String {
    format!("{:x}", sha2::Sha256::digest(text.as_bytes()))
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use roko_core::agent::ProviderKind;
    use roko_core::config::schema::{ModelProfile, ProviderConfig};
    use roko_learn::telemetry::Blame;
    use tempfile::tempdir;

    use super::*;
    use crate::graph_task_dispatch::tests::{
        FIXTURE_HANG_GUARD_SECS, FIXTURE_PROVIDER_TIMEOUT_MS, VERIFY_PROVIDER, final_turn,
        make_bare_dispatcher, make_spec, make_task_def, make_test_dispatcher, no_auto_fix,
        spawn_openai_mock, tool_call_turn, verify_step,
    };
    use crate::runtime_feedback::EpisodeSink;

    const RUN: &str = "graph-stream-plan-run";

    /// The rows of the JSONL file at `path` that `keep` accepts, once at least
    /// `expected` of them have landed from the background writers.
    async fn jsonl_rows_where(
        path: &Path,
        expected: usize,
        keep: impl Fn(&serde_json::Value) -> bool,
    ) -> Vec<serde_json::Value> {
        crate::background_writes::settled(path.parent().unwrap_or(path)).await;
        for _ in 0..600 {
            let rows: Vec<serde_json::Value> = std::fs::read_to_string(path)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .filter(|row| keep(row))
                .collect();
            if rows.len() >= expected {
                return rows;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("{expected} rows were not written to {}", path.display());
    }

    /// Every row of the JSONL file at `path`, once at least `expected` have
    /// landed.
    async fn jsonl_rows(path: &Path, expected: usize) -> Vec<serde_json::Value> {
        jsonl_rows_where(path, expected, |_| true).await
    }

    fn field<'a>(rows: &'a [serde_json::Value], name: &str) -> Vec<&'a str> {
        rows.iter()
            .map(|row| row[name].as_str().unwrap_or_default())
            .collect()
    }

    /// One attempt's verdict, efficiency, cost and episode rows all name it
    /// by the same key, minted in the run the Graph engine names.
    #[tokio::test]
    async fn graph_feedback_records_share_attempt_key() {
        let temp = tempdir().expect("tempdir");
        let roko = temp.path().join(".roko");
        let episodes_path = roko.join("episodes.jsonl");
        let facade = FeedbackFacade::new().with_sink(Arc::new(EpisodeSink::at(&episodes_path)));
        let feedback = GraphFeedbackContext {
            feedback_facade: Some(Arc::new(facade)),
            efficiency_path: Some(roko.join("learn/efficiency.jsonl")),
            costs_path: Some(roko.join("learn/costs.jsonl")),
            runs_dir: Some(roko.join("runs")),
            ..GraphFeedbackContext::default()
        };
        let (dispatcher, mut task) =
            make_test_dispatcher(&temp, VERIFY_PROVIDER, no_auto_fix, feedback).await;
        task.verify = vec![verify_step("structural", "true")];
        let spec = make_spec(&task);
        let ctx = CellContext::new().with_run_id(RUN.to_string());
        dispatcher
            .dispatch(&spec, Vec::new(), &ctx)
            .await
            .expect("the verified attempt passes");
        // Closing the run's writer flushes its lines.
        drop(dispatcher);

        let key = format!("{RUN}:{}:{}:1", spec.plan_id, task.id);
        let attempts = jsonl_rows(&roko.join("runs").join(RUN).join("attempts.jsonl"), 2).await;
        assert_eq!(
            field(&attempts, "schema_version"),
            ["roko.attempt_open/1", "roko.verdict/1"]
        );
        assert_eq!(
            field(&attempts, "attempt_key"),
            [key.as_str(), key.as_str()]
        );
        let verdict = &attempts[1];
        assert_eq!(verdict["settlement_id"], format!("{key}#settle"));
        assert_eq!(verdict["outcome"], "passed");
        assert_eq!(verdict["gate_verdict"], "passed");
        assert_eq!(verdict["learning_label"], 1);
        assert_eq!(verdict["executed"]["provider"], "stream-cli");
        assert!(verdict["cost"]["source"].is_string(), "{verdict}");

        // The attempt's one settled row's id is the key (backlog 2107). The
        // provider bridge logs its own `model_call` rows to the same file,
        // under the feedback schema.
        let efficiency = jsonl_rows_where(&roko.join("learn/efficiency.jsonl"), 1, |row| {
            row["schema"] == roko_learn::efficiency::AGENT_EFFICIENCY_EVENT_SCHEMA
        })
        .await;
        assert_eq!(field(&efficiency, "attempt_id"), [key.as_str()]);
        assert_eq!(field(&efficiency, "attempt_key"), [key.as_str()]);
        assert_eq!(efficiency[0]["gate_passed"], true);
        // The bridge's own `model_call` row names the attempt and the model
        // the provider reported (bug-92f655).
        let model_calls = jsonl_rows_where(&roko.join("learn/efficiency.jsonl"), 1, |row| {
            row["kind"] == "model_call"
        })
        .await;
        assert_eq!(field(&model_calls, "attempt_key"), [key.as_str()]);
        assert_eq!(model_calls[0]["model_reported"], "claude-sonnet-4-6");
        let costs = jsonl_rows(&roko.join("learn/costs.jsonl"), 1).await;
        assert_eq!(field(&costs, "attempt_key"), [key.as_str()]);
        let episodes = roko_learn::episode_logger::EpisodeLogger::read_all(&episodes_path)
            .await
            .expect("episodes");
        assert_eq!(episodes.len(), 1);
        assert_eq!(episodes[0].extra["attempt_key"], key.as_str());
    }

    /// A Claude CLI attempt's verdict states how its run was kept apart from
    /// the invoking user's configuration (gap-751ac9): the isolation tags
    /// this machine gives every Claude run.
    #[tokio::test]
    async fn attempt_records_carry_the_claude_isolation_settings() {
        let temp = tempdir().expect("tempdir");
        let roko = temp.path().join(".roko");
        let feedback = GraphFeedbackContext {
            runs_dir: Some(roko.join("runs")),
            ..GraphFeedbackContext::default()
        };
        let (dispatcher, task) =
            make_test_dispatcher(&temp, VERIFY_PROVIDER, no_auto_fix, feedback).await;
        let ctx = CellContext::new().with_run_id(RUN.to_string());
        dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &ctx)
            .await
            .expect("the attempt completes");
        drop(dispatcher);

        let attempts = jsonl_rows(&roko.join("runs").join(RUN).join("attempts.jsonl"), 2).await;
        let verdict = &attempts[1];
        let expected: serde_json::Map<String, serde_json::Value> =
            roko_agent::claude_cli_agent::ClaudeIsolation::new(temp.path())
                .tags()
                .into_iter()
                .map(|(key, value)| (key.to_string(), serde_json::Value::String(value)))
                .collect();
        assert_eq!(
            verdict["isolation"],
            serde_json::Value::Object(expected),
            "{verdict}"
        );
        assert_eq!(verdict["isolation"]["setting_sources"], "none");
        assert_eq!(verdict["isolation"]["auto_memory"], "off");
        assert_eq!(verdict["isolation"]["config_dir"], "user");
    }

    /// The attempt's settled efficiency row carries its turns (bug-ad5487):
    /// the reported count when the agent gave one, and 0 marked
    /// `turns_unknown` when it gave none.
    #[tokio::test]
    async fn efficiency_row_carries_the_attempts_turns_or_unknown() {
        const FOUR_TURNS_PROVIDER: &str = r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"verify-output"}}'
printf '%s\n' '{"type":"result","session_id":"sess-v4","model":"claude-sonnet-4-6","num_turns":4,"total_cost_usd":0.01,"usage":{"input_tokens":5,"output_tokens":10}}'
"#;
        for (provider, turns) in [(VERIFY_PROVIDER, None), (FOUR_TURNS_PROVIDER, Some(4))] {
            let temp = tempdir().expect("tempdir");
            let efficiency_path = temp.path().join(".roko/learn/efficiency.jsonl");
            let feedback = GraphFeedbackContext {
                efficiency_path: Some(efficiency_path.clone()),
                ..GraphFeedbackContext::default()
            };
            let (dispatcher, mut task) =
                make_test_dispatcher(&temp, provider, no_auto_fix, feedback).await;
            task.verify = vec![verify_step("structural", "true")];
            dispatcher
                .dispatch(&make_spec(&task), Vec::new(), &CellContext::new())
                .await
                .expect("the verify step passes");

            let rows = jsonl_rows_where(&efficiency_path, 1, |row| {
                row["schema"] == roko_learn::efficiency::AGENT_EFFICIENCY_EVENT_SCHEMA
            })
            .await;
            assert_eq!(rows.len(), 1, "one settled row per attempt");
            for row in &rows {
                let id = row["attempt_id"].as_str().unwrap_or_default();
                assert_eq!(row["turn_number"], turns.unwrap_or(0), "{id}");
                assert_eq!(row["iteration"], turns.unwrap_or(0), "{id}");
                assert_eq!(
                    row.get("turns_unknown")
                        .and_then(serde_json::Value::as_bool),
                    turns.is_none().then_some(true),
                    "{id}: {row}"
                );
            }
        }
    }

    /// gap-2e69b2: an efficiency row's attempt id is the attempt's durable
    /// key, so the same task's first attempt in two runs has two ids.
    #[tokio::test]
    async fn attempt_id_is_unique_across_runs() {
        let temp = tempdir().expect("tempdir");
        let efficiency_path = temp.path().join(".roko/learn/efficiency.jsonl");
        let feedback = GraphFeedbackContext {
            efficiency_path: Some(efficiency_path.clone()),
            runs_dir: Some(temp.path().join(".roko/runs")),
            ..GraphFeedbackContext::default()
        };
        let (dispatcher, task) =
            make_test_dispatcher(&temp, VERIFY_PROVIDER, no_auto_fix, feedback).await;
        let spec = make_spec(&task);
        for run in ["run-a", "run-b"] {
            let ctx = CellContext::new().with_run_id(run.to_string());
            dispatcher
                .dispatch(&spec, Vec::new(), &ctx)
                .await
                .expect("the attempt completes");
        }

        let rows = jsonl_rows_where(&efficiency_path, 2, |row| {
            row["schema"] == roko_learn::efficiency::AGENT_EFFICIENCY_EVENT_SCHEMA
        })
        .await;
        let mut ids = field(&rows, "attempt_id");
        ids.sort_unstable();
        let key = |run: &str| format!("{run}:{}:{}:1", spec.plan_id, task.id);
        assert_eq!(ids, [key("run-a"), key("run-b")]);
    }

    /// Provider whose first call hangs until the attempt is killed; later
    /// calls answer at once.
    const HANGS_ONCE_PROVIDER: &str = r#"#!/bin/sh
set -eu
cat >/dev/null
dir=$(dirname -- "$0")
if [ ! -f "$dir/hung-once" ]; then
  : > "$dir/hung-once"
  sleep 30
fi
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"resumed-output"}}'
printf '%s\n' '{"type":"result","session_id":"sess-r","model":"claude-sonnet-4-6","total_cost_usd":0.01,"usage":{"input_tokens":5,"output_tokens":10}}'
"#;

    /// A run killed after an attempt's open line resumes with a new, higher
    /// ordinal; the killed attempt has no verdict, so it counts as abandoned.
    #[tokio::test]
    async fn graph_attempt_ordinal_survives_resume() {
        let temp = tempdir().expect("tempdir");
        let runs_dir = temp.path().join(".roko/runs");
        let attempts_path = runs_dir.join(RUN).join("attempts.jsonl");
        let feedback = || GraphFeedbackContext {
            runs_dir: Some(runs_dir.clone()),
            ..GraphFeedbackContext::default()
        };
        let ctx = CellContext::new().with_run_id(RUN.to_string());

        // The first process opens attempt 1 and dies while its provider runs.
        let (first, task) =
            make_test_dispatcher(&temp, HANGS_ONCE_PROVIDER, no_auto_fix, feedback()).await;
        let spec = make_spec(&task);
        let provider_hung = temp.path().join("hung-once");
        tokio::select! {
            result = first.dispatch(&spec, Vec::new(), &ctx) => {
                panic!("the hung attempt must not settle: {result:?}");
            }
            rows = async {
                while !provider_hung.exists() {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                jsonl_rows(&attempts_path, 1).await
            } => {
                assert_eq!(field(&rows, "schema_version"), ["roko.attempt_open/1"]);
            }
        }
        drop(first);

        // The resumed process continues the run from the attempts log.
        let (resumed, _) =
            make_test_dispatcher(&temp, HANGS_ONCE_PROVIDER, no_auto_fix, feedback()).await;
        resumed
            .dispatch(&spec, Vec::new(), &ctx)
            .await
            .expect("the resumed attempt completes");
        drop(resumed);

        let chain = format!("{RUN}:{}:{}", spec.plan_id, task.id);
        let rows = jsonl_rows(&attempts_path, 3).await;
        let lines: Vec<(&str, &str)> = rows
            .iter()
            .map(|row| {
                let schema = row["schema_version"].as_str().unwrap_or_default();
                (schema, row["attempt_key"].as_str().unwrap_or_default())
            })
            .collect();
        let (killed, resumed_key) = (format!("{chain}:1"), format!("{chain}:2"));
        assert_eq!(
            lines,
            [
                ("roko.attempt_open/1", killed.as_str()),
                ("roko.attempt_open/1", resumed_key.as_str()),
                ("roko.verdict/1", resumed_key.as_str()),
            ]
        );
        let settled: Vec<&str> = lines
            .iter()
            .filter(|(schema, _)| *schema == "roko.verdict/1")
            .map(|(_, key)| *key)
            .collect();
        let abandoned: Vec<&str> = lines
            .iter()
            .filter(|(schema, key)| *schema == "roko.attempt_open/1" && !settled.contains(key))
            .map(|(_, key)| *key)
            .collect();
        assert_eq!(abandoned, [killed.as_str()]);
        // One per-run seq runs across every record kind (S01 §4.7), so the
        // decision records between these rows leave gaps; a resumed writer
        // that restarted the count would repeat a number.
        let seqs: Vec<u64> = rows.iter().filter_map(|row| row["seq"].as_u64()).collect();
        assert_eq!(seqs.len(), 3, "{seqs:?}");
        assert!(
            seqs.windows(2).all(|pair| pair[0] < pair[1]),
            "the resumed writer continues the run's seq: {seqs:?}"
        );
    }

    /// Verify and provider results settle into the outcomes, blame and
    /// learning labels of S01 §4.3, and the pre-S01 success flag still
    /// counts an unverified attempt.
    #[test]
    fn settlements_follow_the_outcome_table() {
        let book = AttemptBook::default();
        let task = make_task_def("focused");
        let spec = make_spec(&task);
        let settle = |settlement: Settlement| {
            book.open(None, "run-1", &spec, &task, None)
                .settle(settlement, "model-a", None)
        };
        let verify_error = RokoError::Verify {
            gate: "graph-verify".to_string(),
            message: "1/1 verify step(s) failed".to_string(),
        };
        let cases = [
            (
                Settlement::verified(&Ok(TaskGateVerdict::Passed)),
                "passed",
                Blame::None,
                Some(1),
                true,
            ),
            (
                Settlement::verified(&Ok(TaskGateVerdict::Unverified)),
                "unverified",
                Blame::None,
                None,
                true,
            ),
            (
                Settlement::verified(&Err(verify_error)),
                "gate_failed",
                Blame::Agent,
                Some(0),
                false,
            ),
            (
                Settlement::provider_failure_of(
                    &FailedCall::of_message("error: provider unavailable"),
                    false,
                ),
                "provider_error",
                Blame::Infra,
                None,
                false,
            ),
            (
                Settlement::harness_failure(&RokoError::Planning(
                    "prompt assembly failed: invalid context file".to_string(),
                )),
                "harness_error",
                Blame::Harness,
                None,
                false,
            ),
        ];
        for (settlement, outcome, blame, label, succeeded) in cases {
            let settled = settle(settlement);
            let verdict = &settled.verdict;
            let wire = serde_json::to_value(verdict.outcome).expect("outcome");
            assert_eq!(wire, outcome);
            assert_eq!(
                (verdict.blame, verdict.learning_label, settled.succeeded()),
                (blame, label, succeeded),
                "{outcome}"
            );
            let learned = label.map(|label| label == 1);
            assert_eq!(settled.learning_success(), learned, "{outcome}");
            assert_eq!(verdict.failure_class.is_some(), !succeeded, "{outcome}");
            assert_eq!(settled.failure_reason.is_some(), !succeeded, "{outcome}");
            assert_eq!(verdict.executed.model_requested.as_deref(), Some("model-a"));
        }
        let keys: Vec<u32> = (0..2)
            .map(|_| {
                settle(Settlement::verified(&Ok(TaskGateVerdict::Passed)))
                    .key()
                    .attempt
            })
            .collect();
        assert_eq!(keys, [6, 7], "each open mints the chain's next ordinal");
    }

    /// An attempt whose prompt cannot be assembled settles as a harness
    /// error with no learning label, so it neither reads as abandoned nor
    /// teaches a learner, and names no model: it never reached routing.
    #[tokio::test]
    async fn a_prompt_assembly_failure_settles_as_a_harness_error() {
        let temp = tempdir().expect("tempdir");
        let runs_dir = temp.path().join(".roko/runs");
        let feedback = GraphFeedbackContext {
            runs_dir: Some(runs_dir.clone()),
            ..GraphFeedbackContext::default()
        };
        let (dispatcher, mut task) =
            make_test_dispatcher(&temp, VERIFY_PROVIDER, no_auto_fix, feedback).await;
        // A declared context file outside the workspace fails prompt
        // assembly; a missing one no longer does (bug-41791b).
        task.context = Some(crate::task_parser::TaskContext {
            read_files: vec![crate::task_parser::ReadFile {
                path: "../outside.rs".to_string(),
                lines: None,
                why: "context".to_string(),
            }],
            ..crate::task_parser::TaskContext::default()
        });
        let spec = make_spec(&task);
        let ctx = CellContext::new().with_run_id(RUN.to_string());
        let error = dispatcher
            .dispatch(&spec, Vec::new(), &ctx)
            .await
            .expect_err("prompt assembly fails");
        assert!(matches!(error, RokoError::Planning(_)), "{error:?}");
        drop(dispatcher);

        let rows = jsonl_rows(&runs_dir.join(RUN).join("attempts.jsonl"), 2).await;
        assert_eq!(
            field(&rows, "schema_version"),
            ["roko.attempt_open/1", "roko.verdict/1"]
        );
        let verdict = &rows[1];
        assert_eq!(verdict["attempt_key"], rows[0]["attempt_key"]);
        assert_eq!(verdict["outcome"], "harness_error");
        assert_eq!(verdict["blame"], "harness");
        assert!(verdict["learning_label"].is_null(), "{verdict}");
        assert_eq!(verdict["failure_class"]["kind"], "harness_error");
        assert!(
            verdict["executed"]["model_requested"].is_null(),
            "{verdict}"
        );
        assert!(
            verdict["timing"]["prompt_assembled_at"].is_null(),
            "{verdict}"
        );
    }

    /// A fake Claude CLI that keeps what it was sent beside itself: its
    /// arguments, the system prompt among them, in `args`, and its prompt in
    /// `prompt`.
    const PROMPT_KEEPING_PROVIDER: &str = r#"#!/bin/sh
set -eu
dir=$(dirname -- "$0")
printf '%s\n' "$@" > "$dir/args"
cat > "$dir/prompt"
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"verify-output"}}'
printf '%s\n' '{"type":"result","session_id":"sess-v1","model":"claude-sonnet-4-6","total_cost_usd":0.01,"usage":{"input_tokens":5,"output_tokens":10}}'
"#;

    /// bug-fa22cc (Undertow phase 5.1, run 814a7340): T2#1 cut
    /// `tools/render-demos.sh` from 121 lines to 43 and failed its gate, and
    /// T2#2 to #4, in its checkout, each died in pre-validation on the
    /// declared `1-121`, before any model call. A try fits its declared
    /// ranges to the files in its checkout, whichever task changed them:
    /// `1-121` reads the whole 43-line script, and `4-30` of a 10-line file
    /// is cut at its last line.
    #[tokio::test]
    async fn a_try_fits_declared_ranges_to_its_checkout() {
        let temp = tempdir().expect("tempdir");
        let (dispatcher, mut task) = make_test_dispatcher(
            &temp,
            PROMPT_KEEPING_PROVIDER,
            no_auto_fix,
            GraphFeedbackContext::default(),
        )
        .await;
        let numbered = |name: &str, count: usize| {
            (1..=count)
                .map(|n| format!("echo {name}-{n:02}\n"))
                .collect::<String>()
        };
        std::fs::create_dir(temp.path().join("tools")).expect("tools");
        std::fs::write(
            temp.path().join("tools/render-demos.sh"),
            numbered("demo", 43),
        )
        .expect("the script");
        std::fs::write(temp.path().join("tools/notes.txt"), numbered("note", 10))
            .expect("the notes");
        let read = |path: &str, lines: &str| crate::task_parser::ReadFile {
            path: path.to_string(),
            lines: Some(lines.to_string()),
            why: "context".to_string(),
        };
        task.context = Some(crate::task_parser::TaskContext {
            read_files: vec![
                read("tools/render-demos.sh", "1-121"),
                read("tools/notes.txt", "4-30"),
            ],
            ..crate::task_parser::TaskContext::default()
        });
        task.verify = vec![verify_step("structural", "true")];
        let ctx = CellContext::new().with_run_id(RUN.to_string());

        dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &ctx)
            .await
            .expect("the try runs");

        let sent: String = ["args", "prompt"]
            .iter()
            .map(|name| {
                std::fs::read_to_string(temp.path().join(name)).expect("what the provider was sent")
            })
            .collect();
        for shown in [
            "echo demo-01",
            "echo demo-43",
            "echo note-04",
            "echo note-10",
        ] {
            assert!(sent.contains(shown), "{shown}: {sent}");
        }
        assert!(!sent.contains("echo note-03"), "{sent}");
    }

    /// bug-41791b: a try whose declared files no longer hold a symbol its
    /// plan anchors, or no longer include a file it declares, runs: the
    /// anchor becomes a note that keeps its text, the missing file drops out
    /// of its reads, and the prompt shows the files as they are. Both used
    /// to fail prompt assembly before any model call, on every later try of
    /// the task, as a stale line range did (bug-fa22cc).
    #[tokio::test]
    async fn a_missing_anchor_never_fails_a_try() {
        let temp = tempdir().expect("tempdir");
        let (dispatcher, mut task) = make_test_dispatcher(
            &temp,
            PROMPT_KEEPING_PROVIDER,
            no_auto_fix,
            GraphFeedbackContext::default(),
        )
        .await;
        std::fs::create_dir(temp.path().join("tools")).expect("tools");
        std::fs::write(
            temp.path().join("tools/render.cpp"),
            "void renderEveryPreset() {}\n",
        )
        .expect("the renderer");
        let read = |path: &str| crate::task_parser::ReadFile {
            path: path.to_string(),
            lines: None,
            why: "context".to_string(),
        };
        task.context = Some(crate::task_parser::TaskContext {
            read_files: vec![read("tools/render.cpp"), read("tools/render-old.sh")],
            symbols: vec!["renderAll — the renderer's entry point".to_string()],
            ..crate::task_parser::TaskContext::default()
        });
        task.verify = vec![verify_step("structural", "true")];
        let ctx = CellContext::new().with_run_id(RUN.to_string());

        dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &ctx)
            .await
            .expect("the try runs");

        let prompt = std::fs::read_to_string(temp.path().join("prompt")).expect("the prompt");
        assert!(
            prompt.contains(
                "- Symbol: renderAll (in no file the task reads): the renderer's entry point"
            ),
            "{prompt}"
        );
        assert!(prompt.contains("- Read `tools/render.cpp`"), "{prompt}");
        assert!(!prompt.contains("render-old.sh"), "{prompt}");
        let sent = std::fs::read_to_string(temp.path().join("args")).expect("the arguments");
        assert!(
            format!("{sent}{prompt}").contains("void renderEveryPreset() {}"),
            "{sent}{prompt}"
        );
    }

    /// An attempt the pre-verify screen rejected settles as the agent's
    /// failed gate, so no learner credits it, and its rung names the check.
    #[test]
    fn a_pre_verify_rejection_names_its_check_as_the_rung() {
        let book = AttemptBook::default();
        let task = make_task_def("focused");
        let spec = make_spec(&task);
        let rung = |gate: &str| {
            let error = RokoError::Verify {
                gate: gate.to_string(),
                message: "rejected".to_string(),
            };
            let settled = book.open(None, "run-1", &spec, &task, None).settle(
                Settlement::verified(&Err(error)),
                "model-a",
                None,
            );
            let verdict = &settled.verdict;
            assert_eq!(
                (verdict.outcome, verdict.blame, verdict.learning_label),
                (AttemptOutcome::GateFailed, Blame::Agent, Some(0)),
                "{gate}"
            );
            assert!(!settled.succeeded());
            verdict
                .failure_class
                .as_ref()
                .and_then(|class| class.rung.clone())
        };
        assert_eq!(
            rung("pre_verify:no_changes").as_deref(),
            Some("pre_verify:no_changes")
        );
        assert_eq!(rung("graph-verify"), None, "a failed verify step");
    }

    /// A fake Claude CLI that streams its first output after 200 ms.
    const SLOW_FIRST_TOKEN_PROVIDER: &str = r#"#!/bin/sh
set -eu
cat >/dev/null
sleep 0.2
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"verify-output"}}'
printf '%s\n' '{"type":"result","session_id":"sess-v1","model":"claude-sonnet-4-6","total_cost_usd":0.01,"usage":{"input_tokens":5,"output_tokens":10}}'
"#;

    /// backlog 2102: the verdict places the first token by the stream's time
    /// to first token, and records when verification started and ended. An
    /// attempt with no measured first token records none, never 0.
    #[tokio::test]
    async fn verdict_records_first_token_and_verify_times() {
        let temp = tempdir().expect("tempdir");
        let runs_dir = temp.path().join(".roko/runs");
        let feedback = GraphFeedbackContext {
            runs_dir: Some(runs_dir.clone()),
            ..GraphFeedbackContext::default()
        };
        let (dispatcher, mut task) =
            make_test_dispatcher(&temp, SLOW_FIRST_TOKEN_PROVIDER, no_auto_fix, feedback).await;
        task.verify = vec![verify_step("structural", "true")];
        let spec = make_spec(&task);
        let ctx = CellContext::new().with_run_id(RUN.to_string());
        dispatcher
            .dispatch(&spec, Vec::new(), &ctx)
            .await
            .expect("the verified attempt passes");
        drop(dispatcher);

        let attempts = jsonl_rows(&runs_dir.join(RUN).join("attempts.jsonl"), 2).await;
        let timing = &attempts[1]["timing"];
        let at = |name: &str| {
            timing[name]
                .as_i64()
                .unwrap_or_else(|| panic!("no {name}: {timing}"))
        };
        assert_eq!(timing["ttft_source"], "stream", "{timing}");
        assert!(at("first_token_at") > at("dispatch_started_at"), "{timing}");
        assert!(
            at("dispatch_ended_at") <= at("verify_started_at"),
            "{timing}"
        );
        assert!(at("verify_started_at") <= at("verify_ended_at"), "{timing}");
        assert!(at("verify_ended_at") <= at("settled_at"), "{timing}");

        let passed = Settlement::verified(&Ok(TaskGateVerdict::Passed));
        let settled = AttemptBook::default()
            .open(None, "run-1", &spec, &task, None)
            .settle(passed, "", None);
        let timing = &settled.verdict.timing;
        assert_eq!(timing.first_token_at, None);
        assert_eq!(timing.ttft_source.as_deref(), Some("unavailable"));
        assert_eq!(timing.verify_started_at, None);
    }

    /// gap-6a319c: an attempt's phases come from its stamps, its tool calls
    /// and its verify steps, and those of the try itself add up to its
    /// duration; a provider call whose tool results never showed leaves the
    /// split of model and tool time unknown.
    #[test]
    fn attempt_phases_add_up_to_its_duration() {
        let timing = AttemptTiming {
            attempt_started_at: Some(10_000),
            prompt_assembled_at: Some(10_050),
            dispatch_started_at: Some(10_060),
            first_token_at: Some(10_460),
            dispatch_ended_at: Some(20_060),
            verify_started_at: Some(20_100),
            verify_ended_at: Some(58_100),
            settled_at: Some(58_200),
            ..AttemptTiming::default()
        };
        let tools = ToolTiming {
            tools_ms: Some(3_000),
            tool_calls: 4,
            by_name: vec![roko_core::dashboard_snapshot::ToolTime {
                tool: "bash".to_string(),
                calls: 4,
                ms: 3_000,
            }],
            model_calls: Some(5),
        };
        let steps = [VerifyStepVerdict {
            rung: "verify:0/test".to_string(),
            command_sha256: None,
            passed: Some(true),
            exit_code: Some(0),
            duration_ms: Some(37_900),
            timed_out: false,
            skipped: false,
            skip_reason: None,
            self_checked: false,
            confirmed_by_user: false,
        }];
        let setup = AttemptSetup {
            queue_ms: Some(1_200),
            workspace_ms: Some(400),
            workspace: None,
        };

        let phases = attempt_phases(&timing, Some(&tools), &steps, &setup);

        assert_eq!(phases.queue_ms, Some(1_200));
        assert_eq!(phases.workspace_ms, Some(400));
        assert_eq!(phases.prompt_ms, Some(50));
        assert_eq!(phases.ttft_ms, Some(400));
        assert_eq!(phases.model_ms, Some(7_000));
        assert_eq!(phases.tools_ms, Some(3_000));
        assert_eq!((phases.model_calls, phases.tool_calls), (Some(5), Some(4)));
        assert_eq!(phases.checks_ms, Some(38_000));
        assert_eq!(phases.checks.len(), 1);
        assert_eq!(phases.checks[0].name, "verify[0:test]");
        assert_eq!(phases.checks[0].ms, Some(37_900));
        let parts = [
            phases.prompt_ms,
            phases.model_ms,
            phases.tools_ms,
            phases.checks_ms,
            phases.other_ms,
        ];
        let sum: u64 = parts.iter().map(|part| part.expect("measured")).sum();
        assert_eq!(sum, 48_200, "{phases:?}");

        let unknown = ToolTiming {
            tools_ms: None,
            ..tools
        };
        let phases = attempt_phases(&timing, Some(&unknown), &steps, &setup);
        assert_eq!((phases.model_ms, phases.tools_ms), (None, None));
        assert_eq!(phases.other_ms, Some(150));

        // A phase the gate pipeline does not know is `custom:<phase>` in the
        // verdict; its gate result numbers it among the task's verify steps.
        let rungs = [
            "verify:0/test",
            "custom:build",
            "pre_verify:no_changes",
            "custom:",
        ];
        let steps: Vec<VerifyStepVerdict> = rungs
            .iter()
            .map(|rung| VerifyStepVerdict {
                rung: (*rung).to_string(),
                ..VerifyStepVerdict::default()
            })
            .collect();
        assert_eq!(
            check_names(&steps),
            [
                "verify[0:test]",
                "verify[1:build]",
                "pre_verify:no_changes",
                "verify[2]"
            ]
        );
    }

    /// gap-6a319c: a dispatched attempt's verdict row carries its phases, and
    /// they add up to its duration.
    #[tokio::test]
    async fn attempt_phases_reach_the_verdict_row() {
        let temp = tempdir().expect("tempdir");
        let runs_dir = temp.path().join(".roko/runs");
        let feedback = GraphFeedbackContext {
            runs_dir: Some(runs_dir.clone()),
            ..GraphFeedbackContext::default()
        };
        let (dispatcher, mut task) =
            make_test_dispatcher(&temp, SLOW_FIRST_TOKEN_PROVIDER, no_auto_fix, feedback).await;
        task.verify = vec![verify_step("structural", "true")];
        let spec = make_spec(&task);
        let ctx = CellContext::new().with_run_id(RUN.to_string());
        dispatcher
            .dispatch(&spec, Vec::new(), &ctx)
            .await
            .expect("the verified attempt passes");
        drop(dispatcher);

        let attempts = jsonl_rows(&runs_dir.join(RUN).join("attempts.jsonl"), 2).await;
        let timing = &attempts[1]["timing"];
        let phases = &timing["phases"];
        let ms = |name: &str| {
            phases[name]
                .as_u64()
                .unwrap_or_else(|| panic!("no {name}: {phases}"))
        };
        let duration = timing["settled_at"].as_i64().expect("settled")
            - timing["attempt_started_at"].as_i64().expect("started");
        let parts = ms("prompt_ms") + ms("model_ms") + ms("tools_ms") + ms("checks_ms");
        assert_eq!(
            parts + ms("other_ms"),
            u64::try_from(duration).expect("a positive duration"),
            "{phases}"
        );
        assert!(ms("ttft_ms") >= 150, "{phases}");
        assert!(phases["queue_ms"].is_u64(), "{phases}");
        // The name the step's gate result has.
        assert_eq!(
            phases["checks"][0]["name"], "verify[0:structural]",
            "{phases}"
        );
        assert_eq!(phases["checks"][0]["passed"], true);
    }

    /// gap-5c3347: a try's spend reaches the hub as each model call returns,
    /// not only when the try settles: one `call_cost` per call, priced at its
    /// model's rates, with the attempt's spend so far growing with each.
    /// gap-1ba0ac: each also says what its reasoning cost, why it ended and
    /// how long it took.
    #[tokio::test]
    async fn a_running_try_reports_its_spend_per_model_call() {
        use roko_core::DashboardEvent;

        let temp = tempdir().expect("tempdir");
        std::fs::write(temp.path().join("notes.txt"), "notes\n").expect("seed notes");
        // Two calls read the notes and the third answers; call n reads
        // 1,000 x n tokens and writes 100, at $1 and $2 per million.
        let read = serde_json::json!({ "path": "notes.txt" });
        let mut turns = vec![
            tool_call_turn("call-1", "read_file", read.clone()),
            tool_call_turn("call-2", "read_file", read),
            final_turn("done"),
        ];
        for (call, turn) in (1_u32..).zip(&mut turns) {
            turn["usage"] = serde_json::json!({
                "prompt_tokens": 1_000 * call,
                "completion_tokens": 100,
                "total_tokens": 1_000 * call + 100,
                "completion_tokens_details": { "reasoning_tokens": 10 * call }
            });
        }
        let (base_url, _requests) = spawn_openai_mock(turns);
        let hub = crate::state_hub::StateHub::default_capacity();
        let mut events = hub.subscribe_events();
        let dispatcher = make_bare_dispatcher(priced_api_config(base_url), temp.path())
            .await
            .with_tui_bridge(TuiBridge::new(hub.sender()));
        let task = TaskDef {
            model_hint: Some("api-model".to_string()),
            timeout_secs: FIXTURE_HANG_GUARD_SECS,
            verify: vec![verify_step("structural", "true")],
            ..make_task_def("focused")
        };
        let ctx = CellContext::new().with_run_id(RUN.to_string());
        dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &ctx)
            .await
            .expect("the verified attempt passes");

        // The calls' costs, in the order the hub published them, where the
        // attempt's settlement came, and its cost row, whether the
        // settlement had come yet.
        let mut calls = Vec::new();
        let mut reasoning = Vec::new();
        let mut settled_after = None;
        let mut cost_row = None;
        while let Ok(envelope) = events.try_recv() {
            match envelope.payload {
                DashboardEvent::CallCost {
                    task_id,
                    attempt,
                    call,
                    model,
                    input_tokens,
                    output_tokens,
                    cost_usd,
                    attempt_cost_usd,
                    reasoning_tokens,
                    finish_reason,
                    wall_ms,
                    first_token_ms,
                    ..
                } => {
                    assert_eq!((task_id.as_str(), attempt), (task.id.as_str(), 1));
                    assert_eq!(model, "api-model-1");
                    assert!(wall_ms.is_some(), "call {call} says how long it took");
                    // The streamed call says when its first token came, within
                    // its time (gap-0eb14e).
                    assert!(
                        first_token_ms.is_some_and(|ms| wall_ms.is_some_and(|wall| ms <= wall)),
                        "call {call}: first token {first_token_ms:?}, took {wall_ms:?}"
                    );
                    calls.push((
                        call,
                        input_tokens,
                        output_tokens,
                        cost_usd,
                        attempt_cost_usd,
                    ));
                    reasoning.push((reasoning_tokens, finish_reason));
                }
                DashboardEvent::AttemptSettled { .. } => settled_after = Some(calls.len()),
                DashboardEvent::EfficiencyEvent {
                    metric,
                    attempt,
                    value,
                    ..
                } if metric == "cost_usd" => {
                    cost_row = Some((attempt, value, settled_after.is_some()));
                }
                _ => {}
            }
        }
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert_eq!(
            settled_after,
            Some(3),
            "every call's cost came before the try settled"
        );
        // bug-80c642: the try's cost row names it and comes before its
        // settlement, so that a reader of the hub's events moves the try's
        // spend from its calls to its cost at one event, and counts it once.
        let (attempt, value, after_settled) = cost_row.expect("the try's cost row");
        assert_eq!(attempt, Some(1), "the cost row names its try");
        assert!(!after_settled, "the try's cost row came before it settled");
        let so_far = calls.last().map(|call| call.4).expect("the try's calls");
        assert!(
            (value - so_far).abs() < 1e-6,
            "the try cost ${value}; its calls ${so_far}"
        );
        assert_eq!(
            reasoning,
            [
                (10, Some("tool_calls".to_string())),
                (20, Some("tool_calls".to_string())),
                (30, Some("stop".to_string())),
            ]
        );
        let mut total = 0.0;
        for (n, (call, input, output, cost, so_far)) in (1_u32..).zip(&calls) {
            let expected = 0.001 * f64::from(n) + 0.000_2;
            total += expected;
            assert_eq!(
                (*call, *input, *output),
                (n, 1_000 * u64::from(n), 100),
                "{calls:?}"
            );
            let cost = cost.expect("the model's rates price the call");
            assert!(
                (cost - expected).abs() < 1e-6,
                "call {n} cost ${cost}, not ${expected}"
            );
            assert!(
                (so_far - total).abs() < 1e-6,
                "after call {n}: ${so_far}, not ${total}"
            );
        }
    }

    /// bug-8bcd98: a model call that failed left no call_cost row, so the
    /// per-call book lost the call, its time and how it ended: in run
    /// bdc4461e, T1's two tries lost 4 min of model time to two 120 s
    /// response waits. A call that times out now writes its row: no tokens,
    /// no cost, `timeout`, and how long it waited.
    #[tokio::test]
    async fn a_call_that_fails_writes_its_call_cost_row() {
        use roko_core::DashboardEvent;

        let temp = tempdir().expect("tempdir");
        // A provider that starts its answer and then never sends a byte.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind the provider");
        let base_url = crate::graph_task_dispatch::tests::stand_in_base_url(&listener);
        std::thread::spawn(move || {
            let mut held = Vec::new();
            for _ in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let _ = crate::graph_task_dispatch::tests::read_mock_request(&mut stream);
                let _ = std::io::Write::write_all(
                    &mut stream,
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                );
                held.push(stream);
            }
            std::thread::sleep(std::time::Duration::from_secs(30));
        });
        let mut config = priced_api_config(base_url);
        config
            .providers
            .get_mut("mock_api")
            .expect("the provider")
            .ttft_timeout_ms = Some(300);
        let hub = crate::state_hub::StateHub::default_capacity();
        let mut events = hub.subscribe_events();
        let dispatcher = make_bare_dispatcher(config, temp.path())
            .await
            .with_tui_bridge(TuiBridge::new(hub.sender()));
        let task = TaskDef {
            model_hint: Some("api-model".to_string()),
            timeout_secs: FIXTURE_HANG_GUARD_SECS,
            ..make_task_def("focused")
        };
        let ctx = CellContext::new().with_run_id(RUN.to_string());

        dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &ctx)
            .await
            .expect_err("the call times out");

        let mut rows = Vec::new();
        while let Ok(envelope) = events.try_recv() {
            if let DashboardEvent::CallCost {
                model,
                input_tokens,
                output_tokens,
                cost_usd,
                outcome,
                wall_ms,
                ..
            } = envelope.payload
            {
                rows.push((
                    model,
                    input_tokens,
                    output_tokens,
                    cost_usd,
                    outcome,
                    wall_ms,
                ));
            }
        }
        assert_eq!(rows.len(), 1, "{rows:?}");
        let (model, input, output, cost, outcome, wall_ms) = &rows[0];
        assert_eq!(model, "api-model-1");
        assert_eq!((*input, *output), (0, 0));
        assert_eq!(*cost, Some(0.0));
        assert_eq!(outcome.as_deref(), Some("timeout"));
        assert!(wall_ms.is_some_and(|ms| ms >= 300), "{wall_ms:?}");
    }

    /// gap-770cb5: an agent in a C++ task runs its task's own checks mid-try
    /// with `run_tests` and `build: "checks"`. It sees the compiler's error,
    /// fixes the file, sees the checks pass, and the try passes first time.
    #[tokio::test]
    async fn a_cmake_task_can_run_its_checks_mid_try() {
        let temp = tempdir().expect("tempdir");
        // A build check that prints what CMake would, and fails until
        // src/voice.cpp returns 1.
        std::fs::write(
            temp.path().join("check.sh"),
            "echo '[ 50%] Building CXX object CMakeFiles/undertow.dir/src/voice.cpp.o'\n\
             if ! grep -q 'return 1' src/voice.cpp 2>/dev/null; then\n\
             echo 'src/voice.cpp:1:1: error: voice() needs a body' >&2\n\
             exit 2\n\
             fi\n\
             echo '[100%] Built target undertow'\n",
        )
        .expect("check.sh");
        let checks = serde_json::json!({ "build": "checks" });
        let fix = serde_json::json!({
            "path": "src/voice.cpp",
            "content": "int voice() { return 1; }\n"
        });
        let (base_url, requests) = spawn_openai_mock(vec![
            tool_call_turn("c1", "run_tests", checks.clone()),
            tool_call_turn("c2", "write_file", fix),
            tool_call_turn("c3", "run_tests", checks),
            final_turn("done"),
            final_turn("done"),
        ]);
        let dispatcher = make_bare_dispatcher(priced_api_config(base_url), temp.path()).await;
        let task = TaskDef {
            model_hint: Some("api-model".to_string()),
            timeout_secs: FIXTURE_HANG_GUARD_SECS,
            files: vec!["src/voice.cpp".to_string()],
            verify: vec![verify_step("build", "bash check.sh")],
            ..make_task_def("focused")
        };
        let ctx = CellContext::new().with_run_id(RUN.to_string());

        dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &ctx)
            .await
            .expect("the try passes first time");

        // What each run_tests call told the agent: the tool message answering it.
        let answer = |call: &str| -> String {
            let requests = requests.lock();
            requests
                .iter()
                .flat_map(|request| request["messages"].as_array().cloned().unwrap_or_default())
                .find(|message| message["role"] == "tool" && message["tool_call_id"] == call)
                .and_then(|message| message["content"].as_str().map(str::to_string))
                .unwrap_or_else(|| panic!("no answer to {call}"))
        };
        let first = answer("c1");
        assert!(
            first.contains("check 1 of 1 (verify[0:build]) failed (exit 2)"),
            "{first}"
        );
        assert!(first.contains("error: voice() needs a body"), "{first}");
        let second = answer("c3");
        assert!(second.contains("\"status\":\"ok\""), "{second}");
        assert!(second.contains("verify[0:build]"), "{second}");
        // The checks were left for the try only.
        let left = temp.path().join(".roko/state/task-checks");
        let files = std::fs::read_dir(&left).map_or(0, Iterator::count);
        assert_eq!(files, 0, "the try's checks file outlived it");
    }

    /// A build check that fails, as CMake would, until `src/voice.cpp` returns 1.
    const VOICE_CHECK: &str = "echo '[ 50%] Building CXX object CMakeFiles/undertow.dir/src/voice.cpp.o'\n\
         if ! grep -q 'return 1' src/voice.cpp 2>/dev/null; then\n\
         echo 'src/voice.cpp:1:1: error: voice() needs a body' >&2\n\
         exit 2\n\
         fi\n\
         echo '[100%] Built target undertow'\n";

    /// A try at a task whose one check is [`VOICE_CHECK`], its implementer
    /// the mock at `base_url`, and the verdicts it writes, once there are
    /// `verdicts` of them: whether the try passed, and what the model was sent.
    async fn voice_try(
        temp: &Path,
        replies: Vec<serde_json::Value>,
        verdicts: usize,
    ) -> (bool, Vec<serde_json::Value>, Vec<serde_json::Value>) {
        std::fs::write(temp.join("check.sh"), VOICE_CHECK).expect("check.sh");
        let (base_url, requests) = spawn_openai_mock(replies);
        let runs_dir = temp.join(".roko/runs");
        let dispatcher = make_bare_dispatcher(priced_api_config(base_url), temp)
            .await
            .with_feedback(GraphFeedbackContext {
                runs_dir: Some(runs_dir.clone()),
                ..GraphFeedbackContext::default()
            });
        let task = TaskDef {
            model_hint: Some("api-model".to_string()),
            timeout_secs: FIXTURE_HANG_GUARD_SECS,
            files: vec!["src/voice.cpp".to_string()],
            verify: vec![verify_step("build", "bash check.sh")],
            ..make_task_def("focused")
        };
        let ctx = CellContext::new().with_run_id(RUN.to_string());
        let passed = dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &ctx)
            .await
            .is_ok();
        drop(dispatcher);
        let is_verdict = |row: &serde_json::Value| row["schema_version"] == "roko.verdict/1";
        let rows = jsonl_rows_where(
            &runs_dir.join(RUN).join("attempts.jsonl"),
            verdicts,
            is_verdict,
        )
        .await;
        let sent = requests.lock().clone();
        (passed, rows, sent)
    }

    /// The last two messages a model call was sent, when it was sent two.
    fn last_two(request: &serde_json::Value) -> Option<(serde_json::Value, serde_json::Value)> {
        let messages = request["messages"].as_array()?;
        let [.., reply, note] = messages.as_slice() else {
            return None;
        };
        Some((reply.clone(), note.clone()))
    }

    /// bug-cbbaa8: in Undertow's phase 3 every strong try ran its spec tests,
    /// saw them fail and handed back with most of its 120 turns left, and
    /// each hand-off spent a whole try. An implementer that hands back while
    /// its check fails, with turns left, now goes back with what the check
    /// says, in the same try: here it then fixes the code and the try passes,
    /// first time, its verdict saying it went back once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_red_hand_off_with_turns_left_continues_the_same_try() {
        let temp = tempdir().expect("tempdir");
        let fix = serde_json::json!({
            "path": "src/voice.cpp",
            "content": "int voice() { return 1; }\n"
        });
        let (passed, verdicts, sent) = voice_try(
            temp.path(),
            vec![
                final_turn("done"),
                tool_call_turn("c1", "write_file", fix),
                final_turn("fixed"),
                final_turn("spare"),
            ],
            1,
        )
        .await;

        assert!(passed, "the try passes: {verdicts:?}");
        assert_eq!(verdicts.len(), 1, "one try: {verdicts:?}");
        assert_eq!(verdicts[0]["attempt"], 1);
        assert_eq!(verdicts[0]["outcome"], "passed");
        assert_eq!(verdicts[0]["continues"], 1);
        // The call after the red hand-off: the agent's reply, then what the
        // check said, as the next try's feedback says it.
        assert!(sent.len() >= 3, "{sent:?}");
        let (reply, note) = last_two(&sent[1]).expect("the call after the hand-off");
        assert_eq!(reply["role"], "assistant");
        assert_eq!(reply["content"], "done");
        assert_eq!(note["role"], "user");
        let note = note["content"].as_str().expect("the note is text");
        for expected in [
            "# Your checks still fail",
            "your task's check verify[0:build] still fails, so this try goes on",
            "`run_tests` with `\"build\": \"checks\"`",
            "It can go back once more",
            "verify[0:build] (`bash check.sh`): exit code: 2",
            "error: voice() needs a body",
        ] {
            assert!(note.contains(expected), "{expected}: {note}");
        }
    }

    /// bug-cbbaa8: an implementer whose check stays red goes back
    /// `[gates] hand_off_continues` times (2), then the try settles on its
    /// check as before, as `gate_failed`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_try_that_stays_red_settles_after_its_returns() {
        let temp = tempdir().expect("tempdir");
        let (passed, verdicts, sent) = voice_try(temp.path(), vec![final_turn("done"); 8], 1).await;

        assert!(!passed, "the try fails: {verdicts:?}");
        assert_eq!(verdicts.len(), 1, "one try: {verdicts:?}");
        assert_eq!(verdicts[0]["outcome"], "gate_failed");
        assert_eq!(verdicts[0]["continues"], 2);
        // Three hand-offs: two sent back, the last one settles. A call after
        // them (the failure's diagnosis) carries no note.
        let notes: Vec<String> = sent
            .iter()
            .filter_map(last_two)
            .filter(|(_, note)| {
                note["content"]
                    .as_str()
                    .is_some_and(|text| text.starts_with("# Your checks still fail"))
            })
            .map(|(_, note)| note["content"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(notes.len(), 2, "{sent:?}");
        assert!(
            notes[0].contains("It can go back once more"),
            "{}",
            notes[0]
        );
        assert!(
            notes[1].contains("This try does not go back again"),
            "{}",
            notes[1]
        );
    }

    /// `api-model` on an OpenAI-compatible provider the mock at `base_url`
    /// serves, priced at $1 in and $2 out per million tokens.
    fn priced_api_config(base_url: String) -> RokoConfig {
        let mut config = RokoConfig::default();
        config.providers.clear();
        config.models.clear();
        config.agent.default_model = "api-model".to_string();
        config.agent.bare_mode = false;
        config.gates.cargo_fix_enabled = false;
        // `PATH` is always set, standing in for the provider's key.
        config.providers.insert(
            "mock_api".to_string(),
            ProviderConfig {
                kind: ProviderKind::OpenAiCompat,
                base_url: Some(base_url),
                api_key_env: Some("PATH".to_string()),
                timeout_ms: Some(FIXTURE_PROVIDER_TIMEOUT_MS),
                ttft_timeout_ms: Some(FIXTURE_PROVIDER_TIMEOUT_MS),
                connect_timeout_ms: Some(FIXTURE_PROVIDER_TIMEOUT_MS),
                ..ProviderConfig::default()
            },
        );
        config.models.insert(
            "api-model".to_string(),
            ModelProfile {
                provider: "mock_api".to_string(),
                slug: "api-model-1".to_string(),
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
        // No stall watchdog: the mock answers whether or not the call
        // streams.
        config.conductor.silence_timeout_secs = 0;
        config.conductor.task_stall_secs = 0;
        config
    }

    /// backlog 2103: settling fills the verdict's token classes and cost
    /// amounts from what the provider reported. A Claude CLI attempt keeps
    /// the CLI's own figure as `vendor_usd`; an OpenAI-compatible attempt
    /// counts its cached input once, and bills what its cost row records.
    #[tokio::test]
    async fn settle_fills_usage_and_cost_amounts() {
        let ctx = CellContext::new().with_run_id(RUN.to_string());

        let cli = tempdir().expect("tempdir");
        let runs_dir = cli.path().join(".roko/runs");
        let feedback = GraphFeedbackContext {
            runs_dir: Some(runs_dir.clone()),
            ..GraphFeedbackContext::default()
        };
        let (dispatcher, mut task) =
            make_test_dispatcher(&cli, VERIFY_PROVIDER, no_auto_fix, feedback).await;
        task.verify = vec![verify_step("structural", "true")];
        dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &ctx)
            .await
            .expect("the verified attempt passes");
        drop(dispatcher);
        let attempts = jsonl_rows(&runs_dir.join(RUN).join("attempts.jsonl"), 2).await;
        let verdict = &attempts[1];
        assert_eq!(verdict["usage"]["tokens_out"], 10, "{verdict}");
        assert_eq!(verdict["cost"]["source"], "cli_usage", "{verdict}");
        assert_eq!(verdict["cost"]["vendor_usd"], 0.01, "{verdict}");
        assert!(verdict["cost"]["billed_usd"].is_null(), "{verdict}");

        let api = tempdir().expect("tempdir");
        let roko = api.path().join(".roko");
        let mut answer = final_turn("done");
        answer["usage"] = serde_json::json!({
            "prompt_tokens": 100,
            "completion_tokens": 10,
            "total_tokens": 110,
            "prompt_tokens_details": { "cached_tokens": 40 }
        });
        let (base_url, _requests) = spawn_openai_mock(vec![answer.clone(), answer]);
        let feedback = GraphFeedbackContext {
            costs_path: Some(roko.join("learn/costs.jsonl")),
            runs_dir: Some(roko.join("runs")),
            ..GraphFeedbackContext::default()
        };
        let dispatcher = make_bare_dispatcher(priced_api_config(base_url), api.path())
            .await
            .with_feedback(feedback);
        let task = TaskDef {
            model_hint: Some("api-model".to_string()),
            timeout_secs: FIXTURE_HANG_GUARD_SECS,
            verify: vec![verify_step("structural", "true")],
            ..make_task_def("focused")
        };
        dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &ctx)
            .await
            .expect("the verified attempt passes");
        drop(dispatcher);
        let attempts = jsonl_rows(&roko.join("runs").join(RUN).join("attempts.jsonl"), 2).await;
        let verdict = &attempts[1];
        let usage = &verdict["usage"];
        assert_eq!(usage["tokens_in"], 60, "{verdict}");
        assert_eq!(usage["tokens_cache_read"], 40, "{verdict}");
        assert_eq!(usage["tokens_out"], 10, "{verdict}");
        assert_eq!(usage["tokens_cache_write_5m"], 0, "{verdict}");
        assert_eq!(verdict["cost"]["source"], "provider_usage", "{verdict}");
        assert!(verdict["cost"]["vendor_usd"].is_null(), "{verdict}");
        let costs = jsonl_rows(&roko.join("learn/costs.jsonl"), 1).await;
        let billed = verdict["cost"]["billed_usd"].as_f64().expect("billed_usd");
        let recorded = costs[0]["cost_usd"].as_f64().expect("cost row");
        assert!(billed > 0.0, "{verdict}");
        assert!((billed - recorded).abs() < 1e-12, "{billed} != {recorded}");
    }

    /// bug-29014c: an attempt on an OpenAI reasoning model calls tools, so its
    /// requests carry function tools and no `reasoning_effort`, whatever
    /// `[agent] default_effort` or the model's own effort says: chat
    /// completions refuses the two together for the GPT-5.4 family. Its
    /// verdict records `none`, the effort that ran.
    #[tokio::test]
    async fn a_verdict_records_the_reasoning_effort_sent() {
        use roko_core::agent::ReasoningEffort;

        for own in [None, Some(ReasoningEffort::High)] {
            let temp = tempdir().expect("tempdir");
            let roko = temp.path().join(".roko");
            let answer = final_turn("done");
            let (base_url, requests) = spawn_openai_mock(vec![answer.clone(), answer]);
            let mut config = priced_api_config(base_url);
            config.agent.default_effort = "medium".to_string();
            let model = config.models.get_mut("api-model").expect("api model");
            model.slug = "gpt-5.4-mini".to_string();
            model.reasoning_effort = own;
            let feedback = GraphFeedbackContext {
                runs_dir: Some(roko.join("runs")),
                ..GraphFeedbackContext::default()
            };
            let dispatcher = make_bare_dispatcher(config, temp.path())
                .await
                .with_feedback(feedback);
            let task = TaskDef {
                model_hint: Some("api-model".to_string()),
                timeout_secs: FIXTURE_HANG_GUARD_SECS,
                verify: vec![verify_step("structural", "true")],
                ..make_task_def("focused")
            };
            let ctx = CellContext::new().with_run_id(RUN.to_string());
            dispatcher
                .dispatch(&make_spec(&task), Vec::new(), &ctx)
                .await
                .expect("the verified attempt passes");
            drop(dispatcher);

            let request = requests
                .lock()
                .first()
                .cloned()
                .expect("the attempt's call");
            assert!(request.get("tools").is_some(), "{request}");
            assert!(request.get("reasoning_effort").is_none(), "{request}");
            let attempts = jsonl_rows(&roko.join("runs").join(RUN).join("attempts.jsonl"), 2).await;
            let verdict = &attempts[1];
            assert_eq!(verdict["executed"]["reasoning_effort"], "none", "{verdict}");
        }
    }

    /// The verdict and the cost row of one verified attempt of `slug` on the
    /// OpenAI-compatible mock, which reports `usage`, in a workspace whose
    /// run prices from `prices-2026-09-28` (backlog 2115).
    async fn snapshot_priced_attempt(
        slug: &str,
        usage: serde_json::Value,
    ) -> (serde_json::Value, serde_json::Value) {
        let temp = tempdir().expect("tempdir");
        let roko = temp.path().join(".roko");
        // The workspace's own copy of the snapshot, which a newer built-in
        // one does not replace.
        let prices = temp.path().join("config/prices");
        std::fs::create_dir_all(&prices).expect("prices dir");
        std::fs::write(
            prices.join("2026-09-28.toml"),
            include_str!("../../../../config/prices/2026-09-28.toml"),
        )
        .expect("write the snapshot");
        let mut answer = final_turn("done");
        answer["usage"] = usage;
        let (base_url, _requests) = spawn_openai_mock(vec![answer.clone(), answer]);
        let mut config = priced_api_config(base_url);
        config.pricing.snapshot = "prices-2026-09-28".to_string();
        config.models.get_mut("api-model").expect("api model").slug = slug.to_string();
        let feedback = GraphFeedbackContext {
            costs_path: Some(roko.join("learn/costs.jsonl")),
            runs_dir: Some(roko.join("runs")),
            ..GraphFeedbackContext::default()
        };
        let dispatcher = make_bare_dispatcher(config, temp.path())
            .await
            .with_feedback(feedback);
        let task = TaskDef {
            model_hint: Some("api-model".to_string()),
            timeout_secs: FIXTURE_HANG_GUARD_SECS,
            verify: vec![verify_step("structural", "true")],
            ..make_task_def("focused")
        };
        let ctx = CellContext::new().with_run_id(RUN.to_string());
        dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &ctx)
            .await
            .expect("the verified attempt passes");
        drop(dispatcher);
        let attempts = jsonl_rows(&roko.join("runs").join(RUN).join("attempts.jsonl"), 2).await;
        let costs = jsonl_rows(&roko.join("learn/costs.jsonl"), 1).await;
        (attempts[1].clone(), costs[0].clone())
    }

    /// backlog 2115: a verified attempt of a model the run's price snapshot
    /// lists carries the snapshot price on its verdict and its cost row: the
    /// API-equivalent cost, the uncached cost and the snapshot's id. Cached
    /// input makes the uncached cost the higher one. An attempt of a model
    /// the snapshot lacks has none of them.
    #[tokio::test]
    async fn verdict_and_cost_rows_carry_the_snapshot_price() {
        // S01 §5.5: 38,211 tokens in at $0.35 and 2,904 out at $0.75 per
        // million.
        let usage = serde_json::json!({
            "prompt_tokens": 38_211,
            "completion_tokens": 2_904,
            "total_tokens": 41_115
        });
        let (verdict, row) = snapshot_priced_attempt("gpt-oss-120b", usage).await;
        let cost = &verdict["cost"];
        let api_equiv = cost["api_equiv_usd"].as_f64().expect("api_equiv_usd");
        assert!((api_equiv - 0.01555185).abs() < 1e-9, "{verdict}");
        assert_eq!(cost["price_snapshot_id"], "prices-2026-09-28", "{verdict}");
        let uncached = cost["without_cache_usd"].as_f64().expect("uncached");
        assert!((uncached - api_equiv).abs() < 1e-12, "{verdict}");
        let recorded = row["api_equiv_usd"].as_f64().expect("cost row");
        assert!((recorded - api_equiv).abs() < 1e-12, "{row}");
        assert_eq!(row["price_snapshot_id"], "prices-2026-09-28", "{row}");

        // kimi-k2.6 reads cached input at $0.16 per million, not at its
        // $0.95 input rate: 60 tokens in, 40 cached and 10 out at $4.00.
        let usage = serde_json::json!({
            "prompt_tokens": 100,
            "completion_tokens": 10,
            "total_tokens": 110,
            "prompt_tokens_details": { "cached_tokens": 40 }
        });
        let (verdict, _) = snapshot_priced_attempt("kimi-k2.6", usage).await;
        let cost = &verdict["cost"];
        let api_equiv = cost["api_equiv_usd"].as_f64().expect("api_equiv_usd");
        let uncached = cost["without_cache_usd"].as_f64().expect("uncached");
        assert!((api_equiv - 103.4e-6).abs() < 1e-12, "{verdict}");
        assert!((uncached - 135e-6).abs() < 1e-12, "{verdict}");
        assert!(uncached > api_equiv, "{verdict}");

        // The snapshot does not list the mock's own model.
        let usage = serde_json::json!({
            "prompt_tokens": 100,
            "completion_tokens": 10,
            "total_tokens": 110
        });
        let (verdict, row) = snapshot_priced_attempt("api-model-1", usage).await;
        for figure in ["api_equiv_usd", "without_cache_usd", "price_snapshot_id"] {
            assert!(verdict["cost"][figure].is_null(), "{figure}: {verdict}");
        }
        assert!(row["api_equiv_usd"].is_null(), "{row}");
        assert!(row["price_snapshot_id"].is_null(), "{row}");
    }

    /// backlog 2115 (decision 2113): a CLI attempt bills what its provider's
    /// `billing` says: nothing on a subscription, the CLI's own figure when
    /// metered. With no `billing` what it bills is unknown
    /// (`settle_fills_usage_and_cost_amounts`).
    #[tokio::test]
    async fn a_cli_attempt_bills_by_its_providers_billing() {
        let ctx = CellContext::new().with_run_id(RUN.to_string());
        for (billing, billed) in [
            (ProviderBilling::Subscription, 0.0),
            (ProviderBilling::Metered, 0.01),
        ] {
            let temp = tempdir().expect("tempdir");
            let runs_dir = temp.path().join(".roko/runs");
            let feedback = GraphFeedbackContext {
                runs_dir: Some(runs_dir.clone()),
                ..GraphFeedbackContext::default()
            };
            let configure = |config: &mut RokoConfig| {
                no_auto_fix(config);
                let provider = config.providers.get_mut("stream-cli").expect("provider");
                provider.billing = Some(billing);
            };
            let (dispatcher, mut task) =
                make_test_dispatcher(&temp, VERIFY_PROVIDER, configure, feedback).await;
            task.verify = vec![verify_step("structural", "true")];
            dispatcher
                .dispatch(&make_spec(&task), Vec::new(), &ctx)
                .await
                .expect("the verified attempt passes");
            drop(dispatcher);
            let attempts = jsonl_rows(&runs_dir.join(RUN).join("attempts.jsonl"), 2).await;
            let cost = &attempts[1]["cost"];
            assert_eq!(cost["source"], "cli_usage", "{billing:?}: {cost}");
            assert_eq!(cost["vendor_usd"], 0.01, "{billing:?}: {cost}");
            assert_eq!(cost["billed_usd"], billed, "{billing:?}: {cost}");
        }
    }

    /// A fake Claude CLI whose session ran `main` with a background
    /// claude-haiku-4-5, reporting $0.16 of its own (backlog 6105).
    fn session_provider(main: &str) -> String {
        format!(
            r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{{"type":"system","subtype":"init","claude_code_version":"2.1.250"}}'
printf '%s\n' '{{"type":"content_block_delta","delta":{{"text":"session-output"}}}}'
printf '%s\n' '{{"type":"result","session_id":"sess-m","model":"{main}","total_cost_usd":0.16,"usage":{{"input_tokens":38,"output_tokens":3120}},"modelUsage":{{"{main}":{{"inputTokens":38,"outputTokens":3120,"cacheReadInputTokens":186112,"cacheCreationInputTokens":21904,"costBasis":"list"}},"claude-haiku-4-5":{{"inputTokens":2513,"outputTokens":196,"cacheReadInputTokens":0,"cacheCreationInputTokens":0,"costBasis":"list"}}}}}}'
"#
        )
    }

    /// backlog 6105: a Claude CLI session's models are priced one by one at
    /// the run's snapshot, so a background model's tokens are not priced at
    /// the main model's rate. A model the snapshot does not list leaves the
    /// attempt's API-equivalent cost unknown, while the CLI's own figure
    /// stays the vendor's, and its usage the CLI's (bug-c67afc).
    #[tokio::test]
    async fn a_cli_session_is_priced_model_by_model() {
        // claude-sonnet-5 at the named snapshot's rates, cache writes at the
        // 1-hour rate, and the background claude-haiku-4-5 at its own.
        let sonnet = 38.0 * 2.0 + 186_112.0 * 0.20 + 21_904.0 * 4.0 + 3_120.0 * 10.0;
        let haiku = 2_513.0 * 1.0 + 196.0 * 5.0;
        let ctx = CellContext::new().with_run_id(RUN.to_string());
        for (main, api_equiv) in [
            ("claude-sonnet-5", Some((sonnet + haiku) / 1e6)),
            ("claude-sonnet-4-6", None),
        ] {
            let temp = tempdir().expect("tempdir");
            let prices = temp.path().join("config/prices");
            std::fs::create_dir_all(&prices).expect("prices dir");
            std::fs::write(
                prices.join("2026-09-28.toml"),
                include_str!("../../../../config/prices/2026-09-28.toml"),
            )
            .expect("write the snapshot");
            let runs_dir = temp.path().join(".roko/runs");
            let feedback = GraphFeedbackContext {
                runs_dir: Some(runs_dir.clone()),
                ..GraphFeedbackContext::default()
            };
            let configure = |config: &mut RokoConfig| {
                no_auto_fix(config);
                config.pricing.snapshot = "prices-2026-09-28".to_string();
            };
            let script = session_provider(main);
            let (dispatcher, mut task) =
                make_test_dispatcher(&temp, &script, configure, feedback).await;
            task.verify = vec![verify_step("structural", "true")];
            dispatcher
                .dispatch(&make_spec(&task), Vec::new(), &ctx)
                .await
                .expect("the verified attempt passes");
            drop(dispatcher);
            let attempts = jsonl_rows(&runs_dir.join(RUN).join("attempts.jsonl"), 2).await;
            let cost = &attempts[1]["cost"];
            assert_eq!(cost["vendor_usd"], 0.16, "{main}: {cost}");
            match api_equiv {
                Some(expected) => {
                    let priced = cost["api_equiv_usd"].as_f64().expect("api_equiv_usd");
                    assert!((priced - expected).abs() < 1e-9, "{main}: {cost}");
                    assert_eq!(cost["price_snapshot_id"], "prices-2026-09-28", "{cost}");
                    assert_eq!(cost["source"], "cli_usage", "{main}: {cost}");
                }
                None => {
                    assert!(cost["api_equiv_usd"].is_null(), "{main}: {cost}");
                    assert_eq!(cost["source"], "cli_usage", "{main}: {cost}");
                }
            }
        }
    }

    /// bug-c67afc: a Claude CLI session on a model the run's price snapshot
    /// does not list keeps the source of its usage, the CLI's own report:
    /// only its API-equivalent figures are unknown. Its cost row says
    /// `cli_usage` and is priced, at the CLI's own figure.
    #[tokio::test]
    async fn cli_attempt_on_an_unlisted_model_keeps_its_cost_source() {
        let temp = tempdir().expect("tempdir");
        let prices = temp.path().join("config/prices");
        std::fs::create_dir_all(&prices).expect("prices dir");
        // This snapshot has no row for claude-sonnet-4-6.
        std::fs::write(
            prices.join("2026-09-28.toml"),
            include_str!("../../../../config/prices/2026-09-28.toml"),
        )
        .expect("write the snapshot");
        let roko = temp.path().join(".roko");
        let feedback = GraphFeedbackContext {
            runs_dir: Some(roko.join("runs")),
            costs_path: Some(roko.join("learn/costs.jsonl")),
            ..GraphFeedbackContext::default()
        };
        let configure = |config: &mut RokoConfig| {
            no_auto_fix(config);
            config.pricing.snapshot = "prices-2026-09-28".to_string();
        };
        let script = session_provider("claude-sonnet-4-6");
        let (dispatcher, mut task) =
            make_test_dispatcher(&temp, &script, configure, feedback).await;
        task.verify = vec![verify_step("structural", "true")];
        let ctx = CellContext::new().with_run_id(RUN.to_string());
        dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &ctx)
            .await
            .expect("the verified attempt passes");
        drop(dispatcher);

        let attempts = jsonl_rows(&roko.join("runs").join(RUN).join("attempts.jsonl"), 2).await;
        let cost = &attempts[1]["cost"];
        assert_eq!(cost["source"], "cli_usage", "{cost}");
        assert_eq!(cost["vendor_usd"], 0.16, "{cost}");
        assert!(cost["api_equiv_usd"].is_null(), "{cost}");
        let costs = jsonl_rows(&roko.join("learn/costs.jsonl"), 1).await;
        let row = &costs[0];
        assert_eq!(row["cost_source"], "cli_usage", "{row}");
        assert_eq!(row["priced"], true, "{row}");
        let cost_usd = row["cost_usd"].as_f64().expect("cost_usd");
        assert!((cost_usd - 0.16).abs() < 1e-6, "{row}");
        assert!(row.get("priced_as").is_none(), "{row}");
    }

    /// bug-eb55eb: the Claude CLI attempt of round v6 dogfood run 4, on
    /// claude-sonnet-4-6 with the built-in price snapshot: 4 input, 4,334
    /// output, 41,276 cache-read and 23,178 one-hour cache-write tokens, and
    /// $0.2165 by the CLI's own count. Its verdict keeps the CLI's figure as
    /// the vendor's, says where its usage came from, and prices its tokens at
    /// the snapshot's row, cache writes at the 1-hour rate Claude Code's print
    /// mode writes at: $0.2165, where a table without cache-write rates gave
    /// $0.08. A model the snapshot does not list keeps its source too
    /// (`cli_attempt_on_an_unlisted_model_keeps_its_cost_source`).
    #[tokio::test]
    async fn cli_attempt_cost_is_priced_and_sourced() {
        let temp = tempdir().expect("tempdir");
        let runs_dir = temp.path().join(".roko/runs");
        let feedback = GraphFeedbackContext {
            runs_dir: Some(runs_dir.clone()),
            ..GraphFeedbackContext::default()
        };
        let script = r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"system","subtype":"init","claude_code_version":"2.1.250"}'
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"svf-output"}}'
printf '%s\n' '{"type":"result","session_id":"sess-r4","model":"claude-sonnet-4-6","num_turns":3,"total_cost_usd":0.2165,"usage":{"input_tokens":4,"output_tokens":4334},"modelUsage":{"claude-sonnet-4-6":{"inputTokens":4,"outputTokens":4334,"cacheReadInputTokens":41276,"cacheCreationInputTokens":23178,"costBasis":"list"}}}'
"#;
        let (dispatcher, mut task) =
            make_test_dispatcher(&temp, script, no_auto_fix, feedback).await;
        task.verify = vec![verify_step("structural", "true")];
        let ctx = CellContext::new().with_run_id(RUN.to_string());
        dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &ctx)
            .await
            .expect("the verified attempt passes");
        drop(dispatcher);

        let attempts = jsonl_rows(&runs_dir.join(RUN).join("attempts.jsonl"), 2).await;
        let cost = &attempts[1]["cost"];
        assert_eq!(cost["source"], "cli_usage", "{cost}");
        assert_eq!(cost["vendor_usd"], 0.2165, "{cost}");
        let snapshot = roko_core::pricing_snapshot::PriceSnapshot::builtin().expect("built-in");
        assert_eq!(cost["price_snapshot_id"], snapshot.id(), "{cost}");
        let row = snapshot
            .row("claude-sonnet-4-6")
            .expect("the snapshot lists the model");
        let expected = (4.0 * row.input
            + 4_334.0 * row.output
            + 41_276.0 * row.cache_read
            + 23_178.0 * row.cache_write_1h)
            / 1e6;
        let priced = cost["api_equiv_usd"].as_f64().expect("api_equiv_usd");
        assert!(
            (priced - expected).abs() < 1e-9,
            "{priced} for {expected}: {cost}"
        );
        assert!(
            (priced - 0.2165).abs() < 5e-4,
            "the CLI's own figure: {cost}"
        );
    }

    /// SL-02: a call on a model with no price is counted at the rates of the
    /// priciest model the price snapshot knows, Fable's, and its cost row says
    /// so (`priced_as`): an estimate, which counts, so every cap binds on it.
    /// A model priced at 0/0 is free, and its row says nothing more.
    #[tokio::test]
    async fn cost_rows_count_a_model_with_no_price_at_the_fallback_rate() {
        let fable = roko_core::pricing_snapshot::PriceSnapshot::builtin()
            .expect("the built-in snapshot")
            .row("claude-fable-5-1")
            .map(|row| (row.input, row.output))
            .expect("Fable's row");
        // Each `final_turn` reports 12 input and 3 output tokens.
        let estimate = (12.0 * fable.0 + 3.0 * fable.1) / 1e6;
        for (prices, cost_usd, priced_as) in [
            (None, estimate, Some("claude-fable-5-1")),
            (Some(0.0), 0.0, None),
        ] {
            let temp = tempdir().expect("tempdir");
            let roko = temp.path().join(".roko");
            let answers = vec![final_turn("done"), final_turn("done")];
            let (base_url, _requests) = spawn_openai_mock(answers);
            let mut config = priced_api_config(base_url);
            let model = config.models.get_mut("api-model").expect("api model");
            model.cost_input_per_m = prices;
            model.cost_output_per_m = prices;
            let feedback = GraphFeedbackContext {
                costs_path: Some(roko.join("learn/costs.jsonl")),
                ..GraphFeedbackContext::default()
            };
            let dispatcher = make_bare_dispatcher(config, temp.path())
                .await
                .with_feedback(feedback);
            let task = TaskDef {
                model_hint: Some("api-model".to_string()),
                timeout_secs: FIXTURE_HANG_GUARD_SECS,
                verify: vec![verify_step("structural", "true")],
                ..make_task_def("focused")
            };
            let spec = make_spec(&task);
            dispatcher
                .dispatch(&spec, Vec::new(), &CellContext::new())
                .await
                .expect("the verified attempt passes");
            let spent = dispatcher.plan_budget_snapshot(&spec.plan_id).spent_usd;
            drop(dispatcher);

            let costs = jsonl_rows(&roko.join("learn/costs.jsonl"), 1).await;
            let row = &costs[0];
            assert_eq!(row["priced"], true, "{prices:?}: {row}");
            let counted = row["cost_usd"].as_f64().expect("cost_usd");
            assert!((counted - cost_usd).abs() < 1e-7, "{prices:?}: {row}");
            assert!(
                (spent - counted).abs() < 1e-7,
                "the plan counts it: {spent}"
            );
            assert_eq!(row["priced_as"].as_str(), priced_as, "{prices:?}: {row}");
            assert!(row["api_equiv_usd"].is_null(), "{prices:?}: {row}");
        }
    }

    /// S06 T13 (8123): every attempt writes one `harness_policy` row, with
    /// its chain's arm on M1's fixed holdout, and a θ the controller swaps in
    /// between attempts shows in the next row's version and digest.
    #[tokio::test]
    async fn harness_policy_decision_row_per_dispatch() {
        use roko_core::config::harness_params::{HarnessLadders, HarnessParams, Knob, Step};
        use roko_core::config::homeostasis::{HomeostasisConfig, HomeostasisMode};
        use roko_learn::homeostasis::controller::Controller;
        use roko_learn::homeostasis::detect::Baseline;
        use roko_learn::homeostasis::holdout::HarnessHoldout;
        use roko_learn::homeostasis::policy::ViabilityPolicy;
        use roko_learn::loop_audit::assign::takes_default;
        use roko_learn::telemetry::DecisionSource;
        use roko_learn::telemetry::report::RunRecords;

        use crate::runtime_feedback::HomeostasisSink;

        const POLICY: &str = "policy_version = 1\nholdout = 0.0\n\
            ev.pass_rate = { lo = 0.70 }\nev.usd_per_verified_success = { hi = 0.12 }\n\
            ev.false_green = { hi = 0.10 }\nev.latency_p90_s = { hi = 900 }\n";

        let temp = tempdir().expect("tempdir");
        let runs_dir = temp.path().join(".roko/runs");
        let config = roko_core::config::schema::RokoConfig::default();
        let theta0 = HarnessParams::baseline(&config);
        let ladders = HarnessLadders::from_config(&config);
        let policy = ViabilityPolicy::parse(POLICY).expect("the policy parses");
        let settings = HomeostasisConfig {
            mode: HomeostasisMode::On,
            ..HomeostasisConfig::default()
        };
        let baseline = Baseline {
            pass_rate: 0.80,
            usd_per_resolution: 0.05,
            wall_ms: 300_000.0,
        };
        let controller = Controller::new(
            &settings,
            policy,
            theta0.clone(),
            ladders.clone(),
            baseline,
            0,
        );
        let sink = Arc::new(HomeostasisSink::new(temp.path(), Some(controller), None));
        let feedback = GraphFeedbackContext {
            runs_dir: Some(runs_dir.clone()),
            homeostasis: Some(Arc::clone(&sink)),
            ..GraphFeedbackContext::default()
        };
        let (dispatcher, task) =
            make_test_dispatcher(&temp, VERIFY_PROVIDER, no_auto_fix, feedback).await;
        let ctx = CellContext::new().with_run_id(RUN.to_string());
        let tasks: Vec<TaskDef> = ["H1", "H2", "H3"]
            .into_iter()
            .map(|id| TaskDef {
                id: id.to_string(),
                ..task.clone()
            })
            .collect();

        // The controller raises the retry knob after the first attempt opens.
        let first = dispatcher.open_attempt(&make_spec(&tasks[0]), &tasks[0], &ctx);
        let raised = theta0
            .step(Knob::RetryDelta, Step::Up, &ladders)
            .expect("one more retry");
        assert_eq!(sink.handle().swap(raised.clone(), "raised"), 1);
        let second = dispatcher.open_attempt(&make_spec(&tasks[1]), &tasks[1], &ctx);
        let third = dispatcher.open_attempt(&make_spec(&tasks[2]), &tasks[2], &ctx);
        for attempt in [first, second, third] {
            let passed = Settlement::verified(&Ok(TaskGateVerdict::Passed));
            attempt.settle(passed, "stream-model", None);
        }
        dispatcher.close_run_attempts(RUN);

        let run = RunRecords::load(&runs_dir.join(RUN)).expect("load the run");
        assert!(run.invalid.is_empty(), "{:?}", run.invalid);
        assert_eq!(run.harness_decisions.len(), 3);
        for (line, (task, version)) in
            run.harness_decisions
                .iter()
                .zip([("H1", 0), ("H2", 1), ("H3", 1)])
        {
            let row = &line.record;
            assert_eq!(row.identity.task_id, task);
            assert_eq!(
                (row.source, row.mode),
                (DecisionSource::Control, HomeostasisMode::On)
            );
            assert_eq!(row.policy_version, version);
            // The arm is the chain's draw on the harness_policy layer.
            let epoch = row
                .assignment
                .salt_id
                .strip_prefix("harness_policy@")
                .expect("a harness_policy salt");
            let key = AttemptKey::new(RUN, "stream-plan", task, 1);
            let drawn = HarnessHoldout::new(0.0).assign(epoch, 0, &key);
            assert_eq!((row.arm, row.assignment.arm), (drawn.arm, drawn.arm));
            // The learned arm runs the controller's θ; the others run θ₀.
            let chosen = if version == 0 { &theta0 } else { &raised };
            let ran = if takes_default(row.arm) {
                &theta0
            } else {
                chosen
            };
            assert_eq!(row.params_digest, ran.params_digest());
            assert_eq!(&row.chosen, chosen);
            assert_eq!(row.default, theta0);
            assert_eq!(row.differs, version == 1);
            // The attempt's verdict carries the same stamp.
            let verdict = run
                .verdicts
                .iter()
                .find(|verdict| verdict.record.identity.task_id == task)
                .expect("a verdict");
            let stamp = verdict.record.harness.as_ref().expect("a harness stamp");
            assert_eq!(
                (
                    stamp.arm,
                    stamp.policy_version,
                    stamp.params_digest.as_str()
                ),
                (row.arm, version, row.params_digest.as_str())
            );
        }
    }

    /// bug-2410e1: a run resumed by another process on a later day keeps
    /// each chain's arm set and the epoch its arms were drawn for. The first
    /// process keeps them in the run's arm-set file; the second reads them
    /// back, so a retry gets its chain's own arms, not today's redraw, and a
    /// new chain draws for the run's epoch.
    #[test]
    fn resumed_run_in_a_new_process_keeps_its_arm_sets() {
        const EARLIER: &str = "2000-01-01";
        let temp = tempdir().expect("tempdir");
        let runs = temp.path().join(".roko/runs");
        let loops = Registry::embedded().expect("the embedded registry");
        let auditor = LoopAuditor::from_records(loops, &LearningAuditConfig::default(), &[]);
        let mode = ArmMode::Normal;
        let key = |task: &str, attempt: u32| AttemptKey::new("run-resumed", "plan", task, attempt);

        // The first process opened the run and drew T1's arms on an earlier
        // day.
        let mut first = RunAttempts::open(Some(runs.as_path()), "run-resumed", None);
        first.epoch = EARLIER.to_string();
        let drawn = first.arm_set(&key("T1", 1), &auditor, &mode);
        drop(first);

        let resumed = RunAttempts::open(Some(runs.as_path()), "run-resumed", None);
        assert_eq!(resumed.epoch, EARLIER, "the run keeps its epoch");
        let retry = resumed.arm_set(&key("T1", 2), &auditor, &mode);
        assert_eq!(*retry, *drawn, "the retry keeps its chain's arms");
        let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let draws = auditor.arm_draws(ARM_SEED, today);
        let redraw = ArmSet::assign(&key("T1", 2), auditor.registry(), &mode, &draws);
        assert_ne!(*retry, redraw, "a redraw today would change them");
        let fresh = resumed.arm_set(&key("T2", 1), &auditor, &mode);
        let at = format!("@{EARLIER}");
        let on_epoch = fresh.arms.values().all(|arm| arm.salt_id.ends_with(&at));
        assert!(on_epoch, "{fresh:?}");
        drop(resumed);

        // Each chain was kept once, as it was first drawn.
        let kept = read_arm_sets(&runs.join("run-resumed").join(ARM_SETS_FILE));
        let chains: Vec<&str> = kept
            .iter()
            .map(|row| row.arm_set.chain_key.as_str())
            .collect();
        let expected = [drawn.chain_key.as_str(), fresh.chain_key.as_str()];
        assert_eq!(chains, expected);
    }

    /// A loop-audit ledger in which L-know is live and L-play demoted for
    /// harm.
    const AUDITED_LEDGER: &str = concat!(
        r#"{"schema_version":"roko.loop_audit/1","kind":"loop.health","loop_id":"L-know","#,
        r#""state":"live","h":0.05,"n_opp":400,"n_L":380,"n_D":20,"#,
        r#""eps":{"est":1.0,"ucb":1.0,"read":1.0,"reach":1.0,"honest":1.0,"receipt":1.0},"#,
        r#""iota":{"act":0.5,"aa":0.0,"net":0.5,"lcb":0.4},"beta":{"est":null},"#,
        r#""srm_evalue":1.0,"placebo_ok":true,"evidence":"measured"}"#,
        "\n",
        r#"{"schema_version":"roko.loop_audit/1","kind":"loop.health","loop_id":"L-play","#,
        r#""state":"demoted","reason":"harm","h":0.5,"n_opp":400,"n_L":200,"n_D":200,"#,
        r#""eps":{"est":1.0,"ucb":1.0,"read":1.0,"reach":1.0,"honest":1.0,"receipt":1.0},"#,
        r#""iota":{"act":0.5,"aa":0.0,"net":0.5,"lcb":0.4},"beta":{"est":null},"#,
        r#""srm_evalue":1.0,"placebo_ok":true,"evidence":"measured"}"#,
        "\n"
    );

    /// gap-addf2a: a chain's arms are drawn under the loop auditor. With the
    /// ledger holding L-know live and L-play demoted, L-know's layer draws
    /// at h_live and L-play's at h_suspect. Once `[learning.audit] enforce`
    /// and L-play's own `enforce` let the demotion act, L-play's layer draws
    /// at h = 1: every chain runs π⁰ for it.
    #[test]
    fn arm_assignment_consults_the_loop_auditor() {
        let temp = tempdir().expect("tempdir");
        let learn = temp.path().join(".roko/learn");
        std::fs::create_dir_all(&learn).expect("the learn dir");
        std::fs::write(learn.join("loop-audit.jsonl"), AUDITED_LEDGER).expect("the ledger");
        let registry = "[[loop]]\nid = \"L-play\"\nenforce = true\n";
        std::fs::write(learn.join("loop-registry.toml"), registry).expect("the override");
        let mode = ArmMode::Normal;
        let draw = |config: &LearningAuditConfig, task: &str| {
            let auditor = load_loop_auditor(temp.path(), config).expect("an auditor");
            let run = RunAttempts::open(None, "run-audited", None);
            let key = AttemptKey::new("run-audited", "plan", task, 1);
            run.arm_set(&key, &auditor, &mode)
        };
        let h = |arms: &Arc<ArmSet>, layer: &str| arms.get(layer).map(|arm| arm.h);

        let observed = LearningAuditConfig::default();
        let arms = draw(&observed, "T1");
        assert_eq!(h(&arms, "knowledge"), Some(0.05), "live: h_live");
        assert_eq!(h(&arms, "playbooks"), Some(0.5), "demoted: h_suspect");

        let enforced = LearningAuditConfig {
            enforce: true,
            ..LearningAuditConfig::default()
        };
        let arms = draw(&enforced, "T1");
        assert_eq!(h(&arms, "playbooks"), Some(1.0), "an enforced demotion");
        assert_eq!(h(&arms, "knowledge"), Some(0.05));
        let defaults = (0..20)
            .map(|index| draw(&enforced, &format!("T{index}")))
            .filter(|arms| arms.takes_default("playbooks"))
            .count();
        assert_eq!(defaults, 20, "every chain runs L-play's default policy");
    }
}
