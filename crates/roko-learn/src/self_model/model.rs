//! The `SelfModel` handle: forecast, observe, a versioned state file and a cold start:
//! backlog task 6116.
//!
//! One object wires L0 ([`HierarchicalBeta`]), L1 ([`GateForecaster`]), the false-green head
//! ([`FalseGreenHead`]), the cost model ([`CostModel`]) and recalibration ([`Recalibrator`])
//! together, so the version, cold-start and state rules live in one place for every consumer
//! (S04 §5). Units carry one gate
//! verdict, so L1 learns a single `gate` rung until units carry per-rung outcomes. The model
//! counts gate labels toward its cold start and shadow period: S05's VS labels join later
//! (decision 6102, 1b). An attempt the cost model's rows do not support is forecast from a
//! bounded prior around the arm's observed level (bug-f6682e), and an arm the cost model has not
//! observed is priced from the snapshot (bug-09173e).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use roko_core::pricing_snapshot::PriceSnapshot;
use serde::{Deserialize, Serialize};

use super::cost::{CostModel, TYPICAL_ATTEMPT};
use super::false_green::FalseGreenHead;
use super::features::{
    FEATURE_SCHEMA, FeatureVector, PassEma, TaskFeatures, feature_vector, price_tier,
};
use super::logit::{FALSE_GREEN_PRIOR, GateForecaster};
use super::prior::HierarchicalBeta;
use super::recal::Recalibrator;
use super::{ArmKey, CandidateForecast, PredictorVersion, Unit};
use crate::telemetry::ForecastBasis;

/// The predictor's class, which its version hashes.
pub const MODEL_CLASS: &str = "m3-l1";
/// `schema_version` of the state file.
pub const STATE_SCHEMA: &str = "roko.self_model_state/1";
/// The state file, under `.roko/`.
pub const STATE_FILE: &str = "learn/self-model/state-v1.json";
/// Below this many labelled outcomes, forecasts use L0 alone (S04 §4.10).
pub const N_MIN: usize = 30;
/// The outcomes a new version spends in shadow before its forecasts may count (S04 §4.2).
pub const SHADOW_OUTCOMES: usize = 30;
/// The rung L1 learns while units carry one gate verdict.
const GATE_RUNG: &str = "gate";
/// How near 0 or 1 an L1 forecast may come before it counts as saturated: a fit that ran away
/// rather than evidence, so the forecast takes L0's rate instead (bug-bce0ed).
const SATURATED: f64 = 1e-6;

/// The version of a predictor of `class` over features `schema`, priced at `snapshot_id`:
/// `m3-l1-` and eight hex digits of their blake3 hash.
#[must_use]
pub fn predictor_version(class: &str, schema: &str, snapshot_id: &str) -> PredictorVersion {
    let digest = blake3::hash(format!("{class}\n{schema}\n{snapshot_id}").as_bytes());
    PredictorVersion(format!("{class}-{}", &digest.to_hex()[..8]))
}

/// The self-model: every part, and what it has learned under its version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelfModel {
    /// The predictor version: forecasts are never compared across versions.
    pub version: PredictorVersion,
    /// The price snapshot the costs are priced at.
    pub price_snapshot_id: String,
    /// Each priced model's tier at that snapshot.
    price_tiers: BTreeMap<String, String>,
    /// What a typical attempt costs at that snapshot, which an arm the cost model has not
    /// observed is forecast around (bug-09173e). Rebuilt from the snapshot, never saved.
    #[serde(skip)]
    attempt_prices: AttemptPrices,
    /// L0.
    prior: HierarchicalBeta,
    /// L1.
    gates: GateForecaster,
    /// The false-green head, read once the model is warm (bug-7683aa). A state saved before it
    /// existed loads with a fresh one, and ignores the logistic head it held in `gates`.
    #[serde(default)]
    false_greens: FalseGreenHead,
    /// The cost and latency regressions.
    costs: CostModel,
    /// The recalibration of `p_gate`.
    recal: Recalibrator,
    /// The (family, model) pass EMA.
    history: PassEma,
    /// Labelled outcomes learned under this version.
    pub outcomes: usize,
}

/// What a [`TYPICAL_ATTEMPT`] costs at a price snapshot, in USD: on each model it prices, and
/// the median over them, which stands in for a model it does not price (bug-09173e).
#[derive(Debug, Clone, Default, PartialEq)]
struct AttemptPrices {
    by_model: BTreeMap<String, f64>,
    median: f64,
}

impl AttemptPrices {
    /// The prices at `snapshot`.
    fn of(snapshot: &PriceSnapshot) -> Self {
        let by_model: BTreeMap<String, f64> = snapshot
            .rows()
            .iter()
            .map(|row| (row.slug.clone(), row.price(&TYPICAL_ATTEMPT).api_equiv_usd))
            .collect();
        let mut prices: Vec<f64> = by_model.values().copied().collect();
        prices.sort_by(f64::total_cmp);
        let middle = prices.len() / 2;
        let median = if prices.is_empty() {
            0.0
        } else if prices.len().is_multiple_of(2) {
            f64::midpoint(prices[middle - 1], prices[middle])
        } else {
            prices[middle]
        };
        Self { by_model, median }
    }

    /// A typical attempt's price on `model`: its own, else the median.
    fn of_model(&self, model: &str) -> f64 {
        self.by_model.get(model).copied().unwrap_or(self.median)
    }
}

/// What [`SelfModel::load_or_new`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateLoad {
    /// No state file: a fresh model.
    Fresh,
    /// The saved model, of the current version.
    Loaded,
    /// A file of another version, or one that did not parse, set aside here; a fresh model.
    SetAside(PathBuf),
}

/// The state file's contents.
#[derive(Serialize, Deserialize)]
struct StateFile {
    schema_version: String,
    model: SelfModel,
}

impl SelfModel {
    /// A fresh model priced at `snapshot`.
    #[must_use]
    pub fn new(snapshot: &PriceSnapshot) -> Self {
        let price_tiers = snapshot
            .rows()
            .iter()
            .filter_map(|row| {
                let tier = price_tier(snapshot, &row.slug)?;
                Some((row.slug.clone(), tier.to_string()))
            })
            .collect();
        Self {
            version: predictor_version(MODEL_CLASS, FEATURE_SCHEMA, snapshot.id()),
            price_snapshot_id: snapshot.id().to_string(),
            price_tiers,
            attempt_prices: AttemptPrices::of(snapshot),
            prior: HierarchicalBeta::new(),
            gates: GateForecaster::default(),
            false_greens: FalseGreenHead::default(),
            costs: CostModel::default(),
            recal: Recalibrator::default(),
            history: PassEma::default(),
            outcomes: 0,
        }
    }

    /// Whether forecasts still come from L0 alone.
    #[must_use]
    pub const fn cold_start(&self) -> bool {
        self.outcomes < N_MIN
    }

    /// Whether this version is still in its shadow period.
    #[must_use]
    pub const fn in_shadow_period(&self) -> bool {
        self.outcomes < SHADOW_OUTCOMES
    }

    /// The forecast for each of `arms` on `task`.
    #[must_use]
    pub fn forecast(&self, task: &TaskFeatures, arms: &[ArmKey]) -> Vec<CandidateForecast> {
        arms.iter()
            .map(|arm| self.forecast_arm(task, arm))
            .collect()
    }

    /// The forecast for `arm` on `task`. A first try takes L0's per-arm rate, also once the
    /// model is warm (gap-3f36a6): the ladder runs a higher rung only after failures, so in its
    /// data, and in an active self-model's, the arm and the attempt order move together, and
    /// L1 credits the order. Warm on ladder data it forecast mid's first try at 0.01 though mid
    /// passed 20/20; once mid started tasks it gave cheap's first try 0.95 after seven failures.
    /// L1 forecasts retries and climbs. Its task features, the lessons a prompt carries
    /// included, inform a first try only once that is decided (q-22bf2c): a check that L1
    /// beats L0 on an arm's recent first tries, or an arm-by-order fix.
    fn forecast_arm(&self, task: &TaskFeatures, arm: &ArmKey) -> CandidateForecast {
        let l0 = self.prior.forecast(&arm.model, &task.family, &task.role);
        let l0_lcb = l0.lcb.min(l0.p);
        let cold_start = self.cold_start();
        let (p_gate, p_gate_lcb, p_fg, basis) = if cold_start {
            (l0.p, l0_lcb, FALSE_GREEN_PRIOR, ForecastBasis::Prior)
        } else {
            let p_fg = self.false_greens.forecast(&arm.model);
            let gate = (task.attempt > 1).then(|| {
                self.gates
                    .forecast(&self.features(task, arm), l0.p, &[GATE_RUNG])
            });
            match gate {
                // A saturated L1 forecast is a fit that ran away, not evidence: L0's rate
                // stands (bug-bce0ed).
                Some(gate) if (SATURATED..=1.0 - SATURATED).contains(&gate.p_gate) => {
                    let p_gate = self.recal.apply(gate.p_gate);
                    (
                        p_gate,
                        gate.p_gate_lcb.min(p_gate),
                        p_fg,
                        ForecastBasis::Logit,
                    )
                }
                Some(_) => (l0.p, l0_lcb, p_fg, ForecastBasis::PriorFallback),
                None => (l0.p, l0_lcb, p_fg, ForecastBasis::Prior),
            }
        };
        let price = self.attempt_prices.of_model(&arm.model);
        let costs = self.costs.forecast(arm, &cost_features(task, arm), price);
        CandidateForecast {
            arm: arm.clone(),
            p_gate,
            p_fg,
            p_vs: p_gate * (1.0 - p_fg),
            p_vs_lcb: p_gate_lcb * (1.0 - p_fg),
            cost_q50: costs.cost_q50,
            cost_q90: costs.cost_q90,
            lat_q50_s: costs.lat_q50_s,
            lat_q90_s: costs.lat_q90_s,
            cold_start,
            basis,
            prior_p_vs: l0.p * (1.0 - p_fg),
            cost_prior: costs.cost_prior,
            latency_prior: costs.latency_prior,
        }
    }

    /// L1's feature vector for `arm` on `task`.
    fn features(&self, task: &TaskFeatures, arm: &ArmKey) -> FeatureVector {
        let tier = self.price_tiers.get(&arm.model).map(String::as_str);
        feature_vector(task, arm, tier, &self.history)
    }

    /// Learn `unit` with weight `w`, from the task features the unit itself carries.
    pub fn observe(&mut self, unit: &Unit, w: f64) {
        self.observe_with(unit, &TaskFeatures::from(unit), w);
    }

    /// Learn `unit` with weight `w` (1/π for an audit-only label), whose task's features are
    /// `task`: L0, L1, the cost model and the history, and the recalibration on its schedule.
    /// A unit with no gate label teaches nothing. A failover substitute's teaches as any other:
    /// it is what the model that ran did (bug-a35286). Only the routing statistics, the
    /// calibration window and policy (a)'s margin, leave it out, since nobody chose it.
    pub fn observe_with(&mut self, unit: &Unit, task: &TaskFeatures, w: f64) {
        let Some(passed) = unit.label.y_gate else {
            return;
        };
        let arm = &unit.arm;
        let l0 = self.prior.forecast(&arm.model, &task.family, &task.role);
        let x = self.features(task, arm);
        let raw = self.gates.forecast(&x, l0.p, &[GATE_RUNG]).p_gate;
        self.recal.observe(raw, passed, w);
        let rungs = [(GATE_RUNG, Some(passed))];
        self.gates.observe(&x, l0.p, &rungs, w);
        // The false-green head learns only from a pass with a VS label (bug-7683aa).
        if passed && let Some(verified) = unit.label.y_vs {
            self.false_greens.observe(&arm.model, !verified, w);
        }
        self.prior
            .observe(&arm.model, &task.family, &task.role, passed, w);
        let cost_x = cost_features(task, arm);
        self.costs.observe(
            &cost_x,
            unit.api_equiv_usd,
            unit.cost_source,
            unit.latency_s,
            w,
        );
        self.history.observe(&task.family, &arm.model, passed);
        self.outcomes += 1;
    }

    /// Learn a late VS label of `unit` (S05's audits, weight 1/π) whose gate label the model has
    /// already learned: only the false-green head moves, for the model that ran, and only for a
    /// pass, a failover substitute's included (bug-a35286).
    pub fn observe_vs(&mut self, unit: &Unit, w: f64) {
        let (Some(true), Some(verified)) = (unit.label.y_gate, unit.label.y_vs) else {
            return;
        };
        self.false_greens.observe(&unit.arm.model, !verified, w);
    }

    /// The state file under the `.roko` directory `roko_dir`.
    #[must_use]
    pub fn state_path(roko_dir: &Path) -> PathBuf {
        roko_dir.join(STATE_FILE)
    }

    /// Save the model to `path` atomically ([`roko_core::io::atomic_write_json`]).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let state = StateFile {
            schema_version: STATE_SCHEMA.to_string(),
            model: self.clone(),
        };
        roko_core::io::atomic_write_json(path, &state)
    }

    /// The model saved at `path`, when it is of the version a fresh model at `snapshot` has,
    /// priced at `snapshot` again. A missing file gives a fresh model. A file of another
    /// version, or one that does not parse, is set aside (renamed with its version) rather than
    /// merged, and a fresh model starts.
    pub fn load_or_new(
        path: &Path,
        snapshot: &PriceSnapshot,
    ) -> std::io::Result<(Self, StateLoad)> {
        let fresh = Self::new(snapshot);
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok((fresh, StateLoad::Fresh));
            }
            Err(error) => return Err(error),
        };
        let saved = serde_json::from_str::<StateFile>(&text)
            .ok()
            .filter(|state| state.schema_version == STATE_SCHEMA);
        match saved {
            Some(state) if state.model.version == fresh.version => {
                let model = Self {
                    attempt_prices: fresh.attempt_prices,
                    ..state.model
                };
                Ok((model, StateLoad::Loaded))
            }
            other => {
                let label =
                    other.map_or_else(|| "unreadable".to_string(), |state| state.model.version.0);
                let aside = path.with_extension(format!("json.{label}"));
                std::fs::rename(path, &aside)?;
                Ok((fresh, StateLoad::SetAside(aside)))
            }
        }
    }
}

/// The cost model's features for `arm` on `task`.
fn cost_features(task: &TaskFeatures, arm: &ArmKey) -> FeatureVector {
    let spec_tokens = task.spec.get("spec_tokens").copied();
    CostModel::features(arm, &task.family, spec_tokens, None)
}

impl From<&Unit> for TaskFeatures {
    /// The features a unit carries itself: no title, description or verify commands.
    fn from(unit: &Unit) -> Self {
        Self {
            family: unit.family.clone(),
            tier: unit.tier.clone(),
            role: unit.role.clone(),
            attempt: unit.attempt,
            has_prior_failure: unit.prior_failure,
            error_class: unit.failure_class.clone(),
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::self_model::features::FEATURE_SCHEMA_VERSION;
    use crate::self_model::{Label, LabelSource, TestRng};
    use crate::telemetry::{AttemptKey, CostSource};

    fn snapshot() -> PriceSnapshot {
        PriceSnapshot::builtin().expect("the built-in snapshot")
    }

    /// A gate-labelled unit of `model`'s attempt `attempt` at task `task`.
    fn unit(model: &str, task: &str, attempt: u32, passed: bool) -> Unit {
        Unit {
            attempt_key: AttemptKey::new("run", "plan", task, attempt),
            plan_id: "plan".to_string(),
            task_id: task.to_string(),
            role: "implementer".to_string(),
            tier: "focused".to_string(),
            family: "focused".to_string(),
            arm: ArmKey::roko("cerebras", model),
            attempt,
            prior_failure: false,
            failure_class: None,
            label: Label {
                y_gate: Some(passed),
                y_vs: None,
                weight: 1.0,
                source: LabelSource::GatePassed,
            },
            api_equiv_usd: Some(0.015),
            cost_source: CostSource::ProviderUsage,
            latency_s: Some(80.0),
            failover: false,
        }
    }

    fn task() -> TaskFeatures {
        TaskFeatures {
            title: "Fix the parser".to_string(),
            family: "focused".to_string(),
            tier: "focused".to_string(),
            role: "implementer".to_string(),
            attempt: 1,
            ..TaskFeatures::default()
        }
    }

    #[test]
    fn state_round_trips_and_version_tracks_schema() {
        let snapshot = snapshot();
        let mut model = SelfModel::new(&snapshot);
        for i in 0..40 {
            model.observe_with(&unit("gpt-oss-120b", "T1", 1, i % 4 != 0), &task(), 1.0);
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let path = SelfModel::state_path(dir.path());
        model.save(&path).expect("save the state");
        let (loaded, load) = SelfModel::load_or_new(&path, &snapshot).expect("load the state");
        assert_eq!(load, StateLoad::Loaded);
        assert_eq!(loaded.version, model.version);
        assert_eq!(loaded.outcomes, model.outcomes);
        let staging: Vec<String> = std::fs::read_dir(path.parent().expect("the state's directory"))
            .expect("read the state's directory")
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| name.contains(".tmp"))
            .collect();
        assert!(staging.is_empty(), "staging files left: {staging:?}");
        // JSON keeps every float to within a rounding step, so the forecasts agree.
        let arms = [
            ArmKey::roko("cerebras", "gpt-oss-120b"),
            ArmKey::roko("zai", "glm-4.7"),
        ];
        let (before, after) = (
            model.forecast(&task(), &arms),
            loaded.forecast(&task(), &arms),
        );
        for (a, b) in before.iter().zip(&after) {
            assert!((a.p_vs - b.p_vs).abs() < 1e-9, "{a:?} against {b:?}");
            assert!((a.cost_q90 / b.cost_q90 - 1.0).abs() < 1e-9, "{a:?}");
        }

        let version = predictor_version(MODEL_CLASS, FEATURE_SCHEMA, snapshot.id());
        assert_eq!(model.version, version);
        assert!(model.version.0.starts_with("m3-l1-"));
        let next_schema = format!("m3-features/{}", FEATURE_SCHEMA_VERSION + 1);
        let next_schema = predictor_version(MODEL_CLASS, &next_schema, snapshot.id());
        assert_ne!(
            next_schema, version,
            "a new feature schema is a new predictor"
        );
    }

    #[test]
    fn observe_moves_the_forecast_in_the_right_direction() {
        let arms = [ArmKey::roko("cerebras", "gpt-oss-120b")];
        let mut passing = SelfModel::new(&snapshot());
        let before = passing.forecast(&task(), &arms)[0].p_vs;
        for _ in 0..40 {
            passing.observe_with(&unit("gpt-oss-120b", "T1", 1, true), &task(), 1.0);
        }
        let after_passes = passing.forecast(&task(), &arms)[0].clone();
        assert!(after_passes.p_vs > before, "{before} then {after_passes:?}");
        assert!(after_passes.p_vs_lcb <= after_passes.p_vs);
        let mut failing = SelfModel::new(&snapshot());
        for _ in 0..40 {
            failing.observe_with(&unit("gpt-oss-120b", "T1", 1, false), &task(), 1.0);
        }
        let after_failures = failing.forecast(&task(), &arms)[0].p_vs;
        assert!(after_failures < before, "{before} then {after_failures}");
        // The cost model learned the attempts' cost.
        let cost = after_passes.cost_q50;
        assert!((cost - 0.015).abs() < 0.002, "{cost}");
    }

    /// gap-3f36a6: the ladder runs a higher rung only after failures, so in its data the arm
    /// and the attempt order move together: cheap fails tries 1 and 2, mid passes try 3. Warm
    /// on 40 such outcomes, the forecast for a first try must still credit the arm, not the
    /// order, and start the task on mid, never on the rung that never ran.
    #[test]
    fn ladder_ordered_outcomes_do_not_confound_the_start_forecast() {
        use crate::self_model::cascade::{BREAK_EVEN_MARGIN, start_rung};

        let ladder = [
            ArmKey::roko("cerebras", "gpt-oss-120b"),
            ArmKey::roko("zai", "glm-4.7"),
            ArmKey::roko("openai", "gpt-5.4-mini"),
        ];
        let mut model = SelfModel::new(&snapshot());
        for index in 0..40 {
            let (arm, attempt, passed) = match index % 3 {
                0 => (&ladder[0], 1, false),
                1 => (&ladder[0], 2, false),
                _ => (&ladder[1], 3, true),
            };
            let mut tried = unit(&arm.model, &format!("T{}", index / 3), attempt, passed);
            tried.arm = arm.clone();
            tried.prior_failure = attempt > 1;
            model.observe(&tried, 1.0);
        }
        assert!(!model.cold_start());

        let first = model.forecast(&task(), &ladder);
        let (cheap, mid) = (first[0].p_vs, first[1].p_vs);
        assert!(mid >= 0.7, "P(mid, first try) {mid}: {first:?}");
        assert!(cheap <= 0.2, "P(cheap, first try) {cheap}: {first:?}");
        assert_eq!(start_rung(&first, BREAK_EVEN_MARGIN), Some(1), "{first:?}");
        let (prior, logit) = (ForecastBasis::Prior, ForecastBasis::Logit);
        assert!(
            first.iter().all(|forecast| forecast.basis == prior),
            "{first:?}"
        );
        // Mid's own third try keeps L1's forecast, which the order features belong to.
        let third = TaskFeatures {
            attempt: 3,
            has_prior_failure: true,
            ..task()
        };
        let retry = model.forecast(&third, &ladder[1..2]);
        assert_eq!(retry[0].basis, logit, "{retry:?}");

        // Then the self-model starts eleven tasks on mid, as an active one does, and they pass:
        // L1 learns "a first try passes" from mid and credited it to cheap's first try (0.95
        // after seven failures in learning-research's active run) and, freshly warm, dipped
        // mid's to 0.11. Every first try still takes L0's per-arm rate.
        for index in 0..11 {
            let mut started = unit("glm-4.7", &format!("M{index}"), 1, true);
            started.arm = ladder[1].clone();
            model.observe(&started, 1.0);
        }
        let first = model.forecast(&task(), &ladder);
        let (cheap, mid) = (first[0].p_vs, first[1].p_vs);
        assert!(mid >= 0.7, "P(mid, first try) {mid}: {first:?}");
        assert!(cheap <= 0.2, "P(cheap, first try) {cheap}: {first:?}");
        assert!(
            first.iter().all(|forecast| forecast.basis == prior),
            "{first:?}"
        );
        assert_eq!(start_rung(&first, BREAK_EVEN_MARGIN), Some(1), "{first:?}");
    }

    /// bug-bce0ed, the shape of phase 4.2's run 1447385e. A task text of dozens of words is
    /// dozens of fresh bag-of-words features, and L1's explicit step on such an outcome threw the
    /// score tens of logits past it: 57 of 66 raw forecasts in Undertow's model were saturated, a
    /// retry's P(VS) came out exactly 0 on every arm, and the shadow self-model flagged a task its
    /// next try passed. Warm on such outcomes, no raw L1 forecast runs away, and a retry's P(VS)
    /// and its bound stay above 0.
    #[test]
    fn a_warm_model_never_forecasts_a_retry_at_exactly_zero() {
        const RUNAWAY: f64 = 1e-6;
        let arms = [
            ArmKey::roko("openai", "gpt-5.4-mini"),
            ArmKey::roko("openai", "gpt-5.4"),
        ];
        let mut model = SelfModel::new(&snapshot());
        let mut rng = TestRng::new(17);
        let wordy = |index: usize, attempt: u32| TaskFeatures {
            title: (0..40)
                .map(|word| format!("w{index}t{word}"))
                .collect::<Vec<_>>()
                .join(" "),
            attempt,
            has_prior_failure: attempt > 1,
            ..task()
        };
        for index in 0..70 {
            let arm = &arms[index % 2];
            let attempt = 1 + u32::from(index % 3 == 0);
            let passed = rng.bernoulli(if attempt == 1 { 0.6 } else { 0.4 });
            let mut tried = unit(&arm.model, &format!("T{index}"), attempt, passed);
            tried.arm = arm.clone();
            tried.prior_failure = attempt > 1;
            model.observe_with(&tried, &wordy(index, attempt), 1.0);
        }
        assert!(!model.cold_start());

        let runaway: Vec<f64> = (0..70)
            .map(|index| {
                let (task, arm) = (wordy(index, 2), &arms[index % 2]);
                let l0 = model.prior.forecast(&arm.model, &task.family, &task.role);
                let x = model.features(&task, arm);
                model.gates.forecast(&x, l0.p, &[GATE_RUNG]).p_gate
            })
            .filter(|p| !(RUNAWAY..=1.0 - RUNAWAY).contains(p))
            .collect();
        assert!(runaway.is_empty(), "raw L1 forecasts ran away: {runaway:?}");
        let retry = model.forecast(&wordy(999, 2), &arms);
        for forecast in &retry {
            assert!(forecast.p_vs > 0.0 && forecast.p_vs_lcb > 0.0, "{retry:?}");
        }
    }

    /// The start-rung demo's chains over its task text (make_rung_project.py; gap-7c041c). Each
    /// task's chain carries the stored lesson on a random half: with it cheap passes its first
    /// try, without it cheap fails twice and mid passes. For each of the first `scored` tasks
    /// after the model warms: L1's raw forecast for cheap's first try, L0's, and the outcome.
    fn first_warm_forecasts(seed: u64, scored: usize) -> Vec<(f64, f64, bool)> {
        use crate::self_model::features::ContentFeatures;
        use crate::telemetry::Arm;

        let (cheap, mid) = (
            ArmKey::roko("cerebras", "gpt-oss-120b"),
            ArmKey::roko("zai", "glm-4.7"),
        );
        let demo = |k: usize, attempt: u32, carried: bool| TaskFeatures {
            title: format!("Slug variant {k} in textkit"),
            description: format!(
                "Write slug_v{k}(text) in textkit/v{k}.py: it turns text into a textkit URL \
                 slug. It must pass tests/test_v{k}.py."
            ),
            verify_commands: vec![format!("python3 -m unittest tests.test_v{k} -q")],
            attempt,
            has_prior_failure: attempt > 1,
            error_class: (attempt > 1).then(|| "verify:0/test".to_string()),
            content: ContentFeatures {
                knowledge_arm: Some(if carried { Arm::Learned } else { Arm::Default }),
                playbook_arm: Some(Arm::Default),
                knowledge: u32::from(carried),
                playbooks: 0,
            },
            ..task()
        };
        let mut rng = TestRng::new(seed);
        let mut model = SelfModel::new(&snapshot());
        let mut forecasts = Vec::with_capacity(scored);
        // The first task finds no stored lesson to carry.
        for k in 1.. {
            if forecasts.len() == scored {
                break;
            }
            let carried = k > 1 && rng.bernoulli(0.5);
            if !model.cold_start() {
                let first = demo(k, 1, carried);
                let l0 = model
                    .prior
                    .forecast(&cheap.model, &first.family, &first.role);
                let x = model.features(&first, &cheap);
                let l1 = model.gates.forecast(&x, l0.p, &[GATE_RUNG]);
                forecasts.push((l1.p_gate, l0.p, carried));
            }
            let chain: &[(&ArmKey, u32, bool)] = if carried {
                &[(&cheap, 1, true)]
            } else {
                &[(&cheap, 1, false), (&cheap, 2, false), (&mid, 3, true)]
            };
            for &(arm, attempt, passed) in chain {
                let mut tried = unit(&arm.model, &format!("T{k}"), attempt, passed);
                tried.arm = arm.clone();
                tried.prior_failure = attempt > 1;
                model.observe_with(&tried, &demo(k, attempt, carried), 1.0);
            }
        }
        forecasts
    }

    /// gap-7c041c: once warm, L1's forecast for cheap's first try follows the lesson that
    /// decides it, not the last outcome. Over the first 16 tasks after warm-up, for 5 seeds, it
    /// scores a lower Brier than L0's per-arm forecast, which cannot see the lesson, and lands
    /// on the outcome's side of 0.5 for at least 80% of them. It is L1's forecast whichever
    /// layer forecasts a first try (gap-3f36a6 gives first tries to L0). With h grown by
    /// p'(1 − p') at the landed forecast it was on the right side for 57 of 80 and followed the
    /// previous task's outcome for 62 of 75. Over 400 seeds the right side averages 79%, so
    /// these 5 seeds clear the bar by one forecast (65 of 80); the Brier beats L0's on all 400.
    #[test]
    fn first_warm_forecasts_beat_l0_on_a_deciding_feature() {
        let forecasts: Vec<_> = (1..=5)
            .flat_map(|seed| first_warm_forecasts(seed, 16))
            .collect();
        let outcome = |passed: bool| if passed { 1.0 } else { 0.0 };
        let brier = |pick: fn(&(f64, f64, bool)) -> f64| -> f64 {
            forecasts
                .iter()
                .map(|forecast| (pick(forecast) - outcome(forecast.2)).powi(2))
                .sum()
        };
        let (l1, l0) = (brier(|forecast| forecast.0), brier(|forecast| forecast.1));
        let n = forecasts.len();
        assert!(l1 < l0, "L1's Brier sum {l1} against L0's {l0}, over {n}");
        let right = forecasts
            .iter()
            .filter(|&&(p, _, passed)| (p > 0.5) == passed)
            .count();
        assert!(
            5 * right >= 4 * n,
            "on the right side of 0.5: {right} of {n}"
        );
    }

    /// gap-d91691: a retry whose raw L1 forecast ran away takes L0's rate, and its basis says so,
    /// `prior_fallback` and not `prior`, so the prediction rows count the fallbacks. A first try
    /// keeps `prior`. Every forecast carries the prior's P(VS).
    #[test]
    fn a_runaway_retry_forecast_is_recorded_as_a_prior_fallback() {
        let arms = [ArmKey::roko("cerebras", "gpt-oss-120b")];
        let mut model = SelfModel::new(&snapshot());
        for i in 0..40 {
            model.observe_with(&unit("gpt-oss-120b", "T1", 1, i % 4 != 0), &task(), 1.0);
        }
        // An L1 fit that ran away, as Undertow's did under the explicit step.
        let mut state = serde_json::to_value(&model).expect("the state");
        state["gates"]["rungs"]["gate"]["weights"]["bias"] = serde_json::json!(-100.0);
        let ran_away: SelfModel = serde_json::from_value(state).expect("the state");
        let retry = TaskFeatures {
            attempt: 2,
            has_prior_failure: true,
            ..task()
        };
        let forecast = &ran_away.forecast(&retry, &arms)[0];
        assert_eq!(forecast.basis, ForecastBasis::PriorFallback, "{forecast:?}");
        assert!(forecast.p_vs > 0.5, "L0's rate: {forecast:?}");
        assert_eq!(forecast.prior_p_vs, forecast.p_vs, "{forecast:?}");
        let first = &ran_away.forecast(&task(), &arms)[0];
        assert_eq!(first.basis, ForecastBasis::Prior, "{first:?}");
    }

    #[test]
    fn the_cold_start_flag_clears_at_n_min() {
        let arms = [ArmKey::roko("cerebras", "gpt-oss-120b")];
        let mut model = SelfModel::new(&snapshot());
        for _ in 0..(N_MIN - 1) {
            model.observe(&unit("gpt-oss-120b", "T1", 1, true), 1.0);
        }
        assert!(model.forecast(&task(), &arms)[0].cold_start);
        assert!(model.in_shadow_period());
        model.observe(&unit("gpt-oss-120b", "T1", 1, true), 1.0);
        assert!(!model.forecast(&task(), &arms)[0].cold_start);
        // An unlabelled unit teaches nothing; a failover substitute's outcome teaches as any
        // other (bug-a35286).
        let mut unlabelled = unit("gpt-oss-120b", "T3", 1, true);
        unlabelled.label.y_gate = None;
        model.observe(&unlabelled, 1.0);
        assert_eq!(model.outcomes, N_MIN);
        let mut substitute = unit("gpt-oss-120b", "T2", 1, true);
        substitute.failover = true;
        model.observe(&substitute, 1.0);
        assert_eq!(model.outcomes, N_MIN + 1);
    }

    /// 6129: a late VS label of a pass moves the false-green forecast and nothing else; one of
    /// a failure teaches nothing.
    #[test]
    fn a_late_vs_label_moves_only_the_false_green_head() {
        let arms = [ArmKey::roko("cerebras", "gpt-oss-120b")];
        let mut model = SelfModel::new(&snapshot());
        for _ in 0..N_MIN {
            model.observe_with(&unit("gpt-oss-120b", "T1", 1, true), &task(), 1.0);
        }
        let before = model.forecast(&task(), &arms)[0].clone();
        let mut failed = unit("gpt-oss-120b", "T2", 1, false);
        failed.label.y_vs = Some(false);
        model.observe_vs(&failed, 5.0);
        assert_eq!(model.forecast(&task(), &arms)[0], before);

        let mut audited = unit("gpt-oss-120b", "T1", 1, true);
        audited.label.y_vs = Some(false);
        audited.label.source = LabelSource::Vs;
        for _ in 0..10 {
            model.observe_vs(&audited, 5.0);
        }
        let after = model.forecast(&task(), &arms)[0].clone();
        assert!(after.p_fg > before.p_fg, "{before:?} then {after:?}");
        assert_eq!(after.p_gate, before.p_gate);
        assert_eq!(model.outcomes, N_MIN);
    }

    /// bug-7683aa: on a warm model, one audited false green at weight 20, S05's heaviest label
    /// (π at its 0.05 floor), leaves the arm's p_fg well under 1, at about 0.14, and its P(VS)
    /// near its pass rate. L1's logistic head put it at 1.0 for every arm. An arm with no label
    /// moves only with the global rate, and a run of false greens still converges towards 1.
    #[test]
    fn one_audit_false_green_does_not_saturate_the_false_green_head() {
        let arms = [
            ArmKey::roko("cerebras", "glm-4.7"),
            ArmKey::roko("cerebras", "gpt-5.4-mini"),
        ];
        let mut model = SelfModel::new(&snapshot());
        for index in 0..N_MIN {
            let passed = unit("glm-4.7", &format!("T{index}"), 1, true);
            model.observe_with(&passed, &task(), 1.0);
        }
        assert!(!model.cold_start());
        let before = model.forecast(&task(), &arms);
        let mut audited = unit("glm-4.7", "T0", 1, true);
        audited.label.y_vs = Some(false);
        audited.label.source = LabelSource::Vs;
        model.observe_vs(&audited, 20.0);
        let after = model.forecast(&task(), &arms);
        let (labelled, other) = (&after[0], &after[1]);
        assert!(
            labelled.p_fg > before[0].p_fg && labelled.p_fg < 0.15,
            "{labelled:?}"
        );
        assert!(
            other.p_fg > before[1].p_fg && other.p_fg < labelled.p_fg,
            "{other:?}"
        );
        assert!(labelled.p_vs > 0.8 * labelled.p_gate, "{labelled:?}");
        for _ in 0..200 {
            model.observe_vs(&audited, 20.0);
        }
        let converged = &model.forecast(&task(), &arms)[0];
        assert!(converged.p_fg > 0.95, "{converged:?}");
    }

    #[test]
    fn the_version_changes_with_the_snapshot_id() {
        let old = snapshot();
        let newer_text = include_str!("../../../../config/prices/2026-09-28.toml")
            .replace("id = \"prices-2026-09-28\"", "id = \"prices-2026-10-01\"");
        let newer = PriceSnapshot::from_toml(&newer_text, "a newer snapshot").expect("snapshot");
        let model = SelfModel::new(&old);
        assert_ne!(model.version, SelfModel::new(&newer).version);

        let dir = tempfile::tempdir().expect("tempdir");
        let path = SelfModel::state_path(dir.path());
        model.save(&path).expect("save the state");
        let (fresh, load) = SelfModel::load_or_new(&path, &newer).expect("load the state");
        let StateLoad::SetAside(aside) = load else {
            panic!("the old version's state is set aside: {load:?}");
        };
        assert!(aside.exists() && !path.exists(), "{}", aside.display());
        assert_eq!(fresh.price_snapshot_id, "prices-2026-10-01");
        assert_eq!(fresh.outcomes, 0);
        let (_, missing) = SelfModel::load_or_new(&path, &newer).expect("no state");
        assert_eq!(missing, StateLoad::Fresh);
    }

    /// bug-09173e: an arm the model has not observed is forecast from its price, not from the
    /// cost model's vague prior, whose q90 reached 6e26 USD and seconds. On a fresh model each
    /// rung's cost q90 is finite and under ten times the snapshot's price of a typical attempt
    /// on its model, its latency q90 under ten minutes, and the forecast says both are the
    /// prior's. After the round-v6 evidence's six outcomes on two of the rungs, those two
    /// forecast from what they cost, and the third, never run, still reads as its price, with
    /// the observed attempts' latency.
    #[test]
    fn cost_forecast_q90_is_bounded_without_observations() {
        let snapshot = snapshot();
        let typical = |slug: &str| {
            let price = snapshot.price(slug, &TYPICAL_ATTEMPT);
            price.expect("a priced model").api_equiv_usd
        };
        let rungs = [
            ArmKey::roko("cerebras", "gpt-oss-120b"),
            ArmKey::roko("zai", "glm-4.7"),
            ArmKey::roko("openai", "gpt-5.4-mini"),
        ];
        let mut model = SelfModel::new(&snapshot);
        for forecast in model.forecast(&task(), &rungs) {
            let price = typical(&forecast.arm.model);
            assert!(
                forecast.cost_prior && forecast.latency_prior,
                "{forecast:?}"
            );
            assert!((forecast.cost_q50 - price).abs() < 1e-12, "{forecast:?}");
            let cost_q90 = forecast.cost_q90;
            assert!(
                cost_q90.is_finite() && cost_q90 < 10.0 * price,
                "{forecast:?}"
            );
            let lat_q90 = forecast.lat_q90_s;
            assert!(lat_q90.is_finite() && lat_q90 < 600.0, "{forecast:?}");
        }

        // The evidence's six outcomes: five quick ones on gpt-oss-120b, a slow one on glm-4.7.
        let ran = [
            ("cerebras", "gpt-oss-120b", 0.020, 7.0, false),
            ("cerebras", "gpt-oss-120b", 0.028, 10.0, false),
            ("cerebras", "gpt-oss-120b", 0.023, 8.0, true),
            ("cerebras", "gpt-oss-120b", 0.019, 9.0, false),
            ("cerebras", "gpt-oss-120b", 0.025, 11.0, false),
            ("zai", "glm-4.7", 0.0075, 55.0, true),
        ];
        for (index, (provider, slug, cost, latency, passed)) in ran.into_iter().enumerate() {
            let mut unit = unit(slug, &format!("T{index}"), 1, passed);
            unit.arm = ArmKey::roko(provider, slug);
            unit.api_equiv_usd = Some(cost);
            unit.latency_s = Some(latency);
            model.observe_with(&unit, &task(), 1.0);
        }
        let forecasts = model.forecast(&task(), &rungs);
        for forecast in &forecasts[..2] {
            assert!(
                !forecast.cost_prior && !forecast.latency_prior,
                "{forecast:?}"
            );
        }
        let never = &forecasts[2];
        let price = typical("gpt-5.4-mini");
        assert!(never.cost_prior && never.latency_prior, "{never:?}");
        assert!((never.cost_q50 - price).abs() < 1e-12, "{never:?}");
        assert!(never.cost_q90 < 10.0 * price, "{never:?}");
        // Its latency prior sits at the six attempts' geometric mean, about 12 s.
        let logs: f64 = ran
            .iter()
            .map(|&(_, _, _, latency, _)| f64::ln(latency))
            .sum();
        let geometric_mean = (logs / 6.0).exp();
        assert!((never.lat_q50_s - geometric_mean).abs() < 1e-6, "{never:?}");
        assert!(never.lat_q90_s < 10.0 * never.lat_q50_s, "{never:?}");
    }

    /// bug-f6682e: an arm the model has observed on one family is forecast on another from what
    /// it costs and takes, not from the regressions' vague prior along the new family, whose q90
    /// ran to $472 for an arm that costs $0.02 and to 2.4 h for one that takes 30 s. After 20
    /// attempts of gpt-oss-120b on focused tasks, at about $0.02 (log sd 0.5) and 30 s (log sd
    /// 0.3), its forecast on an integrative task has a finite q90 within ten times its q50, at
    /// the geometric mean of its attempts' cost and latency, within a factor of two of $0.02 and
    /// 30 s, and says both are a prior. Its forecast on a focused task is still the regression's.
    #[test]
    fn cost_forecast_q90_is_bounded_on_an_unseen_family() {
        let arms = [ArmKey::roko("cerebras", "gpt-oss-120b")];
        let mut model = SelfModel::new(&snapshot());
        let mut rng = TestRng::new(29);
        let (mut cost_logs, mut latency_logs) = (0.0, 0.0);
        for index in 0..20 {
            let mut unit = unit("gpt-oss-120b", &format!("T{index}"), 1, index % 3 != 0);
            let cost = (0.02_f64.ln() + 0.5 * rng.normal()).exp();
            let latency = (30.0_f64.ln() + 0.3 * rng.normal()).exp();
            (cost_logs, latency_logs) = (cost_logs + cost.ln(), latency_logs + latency.ln());
            unit.api_equiv_usd = Some(cost);
            unit.latency_s = Some(latency);
            model.observe_with(&unit, &task(), 1.0);
        }
        let (cost, latency) = ((cost_logs / 20.0).exp(), (latency_logs / 20.0).exp());

        let focused = model.forecast(&task(), &arms).remove(0);
        assert!(!focused.cost_prior && !focused.latency_prior, "{focused:?}");
        assert!(focused.cost_q90 < 10.0 * focused.cost_q50, "{focused:?}");

        let integrative = TaskFeatures {
            family: "integrative".to_string(),
            tier: "integrative".to_string(),
            ..task()
        };
        let unseen = model.forecast(&integrative, &arms).remove(0);
        assert!(unseen.cost_prior && unseen.latency_prior, "{unseen:?}");
        let (q50, q90) = (unseen.cost_q50, unseen.cost_q90);
        assert!(q90.is_finite() && q90 <= 10.0 * q50, "{unseen:?}");
        assert!((q50 - cost).abs() < 1e-12, "{unseen:?}");
        assert!((0.01..=0.04).contains(&q50), "{unseen:?}");
        let (q50, q90) = (unseen.lat_q50_s, unseen.lat_q90_s);
        assert!(q90.is_finite() && q90 <= 10.0 * q50, "{unseen:?}");
        assert!((q50 - latency).abs() < 1e-9, "{unseen:?}");
        assert!((15.0..=60.0).contains(&q50), "{unseen:?}");
    }
}
