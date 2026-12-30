//! Phase-2 affect-engine stubs: contrarian retrieval, fatigue tracking,
//! and somatic-marker integration points. These types are defined and
//! tested but not yet wired into the runtime dispatch path.

use std::collections::{HashMap, VecDeque};

use chrono::{DateTime, Utc};
use roko_core::{BehavioralState, PadVector};
use serde::{Deserialize, Serialize};

use super::{
    AffectState, CONTRARIAN_FRACTION, DaimonState, STRATEGY_DIMENSIONS, SomaticLandscape,
    SomaticMarker,
};

/// Stable identifier for a peer agent in a shared fleet.
pub type AgentId = String;

/// PAD cosine similarity mapped into `[0.0, 1.0]`.
#[must_use]
pub fn pad_cosine_similarity(a: &PadVector, b: &PadVector) -> f64 {
    (*a).cosine_similarity(*b)
}

/// Entry and exit thresholds used to add hysteresis to state classification.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BehavioralStateThresholds {
    /// Confidence below this enters [`BehavioralState::Struggling`].
    pub struggling_entry_confidence: f64,
    /// Confidence above this exits [`BehavioralState::Struggling`].
    pub struggling_exit_confidence: f64,
    /// Dominance below this enters [`BehavioralState::Struggling`].
    pub struggling_entry_dominance: f64,
    /// Dominance above this exits [`BehavioralState::Struggling`].
    pub struggling_exit_dominance: f64,
    /// Pleasure above this enters [`BehavioralState::Coasting`].
    pub coasting_entry_pleasure: f64,
    /// Pleasure below this exits [`BehavioralState::Coasting`].
    pub coasting_exit_pleasure: f64,
    /// Arousal below this enters [`BehavioralState::Resting`].
    pub resting_entry_arousal: f64,
    /// Arousal above this exits [`BehavioralState::Resting`].
    pub resting_exit_arousal: f64,
}

impl Default for BehavioralStateThresholds {
    fn default() -> Self {
        Self {
            struggling_entry_confidence: 0.30,
            struggling_exit_confidence: 0.40,
            struggling_entry_dominance: -0.25,
            struggling_exit_dominance: -0.15,
            coasting_entry_pleasure: 0.35,
            coasting_exit_pleasure: 0.25,
            resting_entry_arousal: -0.20,
            resting_exit_arousal: -0.10,
        }
    }
}

/// Classify the next behavioral state using documented hysteresis thresholds.
#[must_use]
pub fn classify_with_hysteresis(
    state: &AffectState,
    current: BehavioralState,
    thresholds: &BehavioralStateThresholds,
) -> BehavioralState {
    let pad = state.pad;
    let confidence = state.confidence.clamp(0.0, 1.0);

    if current == BehavioralState::Struggling {
        let exits_struggling = confidence > thresholds.struggling_exit_confidence
            && pad.dominance > thresholds.struggling_exit_dominance;
        if !exits_struggling {
            return BehavioralState::Struggling;
        }
    } else if confidence < thresholds.struggling_entry_confidence
        || pad.dominance < thresholds.struggling_entry_dominance
        || (pad.pleasure < -0.30 && pad.arousal > 0.30)
    {
        return BehavioralState::Struggling;
    }

    if current == BehavioralState::Coasting {
        if pad.pleasure >= thresholds.coasting_exit_pleasure && confidence > 0.65 {
            return BehavioralState::Coasting;
        }
    } else if pad.pleasure > thresholds.coasting_entry_pleasure && confidence > 0.65 {
        return BehavioralState::Coasting;
    }

    if current == BehavioralState::Resting {
        if pad.arousal <= thresholds.resting_exit_arousal {
            return BehavioralState::Resting;
        }
    } else if pad.arousal < thresholds.resting_entry_arousal {
        return BehavioralState::Resting;
    }

    BehavioralState::classify(pad, confidence)
}

/// Stateful tracker that applies hysteresis and minimum dwell time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BehavioralStateTracker {
    /// Current stable state.
    pub current_state: BehavioralState,
    /// Tick at which the current state was entered.
    pub entered_at: u64,
    /// Minimum ticks to remain in a state before another transition is allowed.
    pub min_dwell_ticks: u64,
    /// Threshold configuration for hysteresis.
    pub thresholds: BehavioralStateThresholds,
}

impl Default for BehavioralStateTracker {
    fn default() -> Self {
        Self {
            current_state: BehavioralState::Engaged,
            entered_at: 0,
            min_dwell_ticks: 10,
            thresholds: BehavioralStateThresholds::default(),
        }
    }
}

impl BehavioralStateTracker {
    /// Update the tracked state for the current tick.
    pub fn update(&mut self, state: &AffectState, current_tick: u64) -> BehavioralState {
        let candidate = classify_with_hysteresis(state, self.current_state, &self.thresholds);
        if candidate != self.current_state {
            let dwell = current_tick.saturating_sub(self.entered_at);
            if dwell >= self.min_dwell_ticks {
                self.current_state = candidate;
                self.entered_at = current_tick;
            }
        }
        self.current_state
    }
}

/// Threshold deltas applied to cascade-routing cutoffs.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TierBias {
    /// Delta added to the T0→T1 threshold.
    pub t0_threshold_delta: f64,
    /// Delta added to the T1→T2 threshold.
    pub t1_threshold_delta: f64,
}

impl TierBias {
    /// Zero bias.
    pub const ZERO: Self = Self {
        t0_threshold_delta: 0.0,
        t1_threshold_delta: 0.0,
    };
}

impl Default for TierBias {
    fn default() -> Self {
        Self::ZERO
    }
}

/// Absolute routing thresholds derived from behavioral state.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TierThresholds {
    /// Maximum prediction error that stays on T0.
    pub t0_ceiling: f64,
    /// Maximum prediction error that stays on T1.
    pub t1_ceiling: f64,
}

impl Default for TierThresholds {
    fn default() -> Self {
        Self {
            t0_ceiling: 0.20,
            t1_ceiling: 0.60,
        }
    }
}

/// Return the documented tier thresholds for a behavioral state.
#[must_use]
pub const fn adjusted_thresholds(state: &BehavioralState) -> TierThresholds {
    match state {
        BehavioralState::Struggling => TierThresholds {
            t0_ceiling: 0.10,
            t1_ceiling: 0.40,
        },
        BehavioralState::Coasting => TierThresholds {
            t0_ceiling: 0.30,
            t1_ceiling: 0.80,
        },
        BehavioralState::Focused => TierThresholds {
            t0_ceiling: 0.25,
            t1_ceiling: 0.70,
        },
        BehavioralState::Exploring => TierThresholds {
            t0_ceiling: 0.15,
            t1_ceiling: 0.55,
        },
        BehavioralState::Resting => TierThresholds {
            t0_ceiling: 0.20,
            t1_ceiling: 0.90,
        },
        BehavioralState::Engaged => TierThresholds {
            t0_ceiling: 0.20,
            t1_ceiling: 0.60,
        },
    }
}

/// Lightweight efficiency telemetry payload keyed off Daimon effort selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct EfficiencyEvent {
    /// Task identifier.
    pub task_id: String,
    /// Model slug used for the run.
    pub model_used: String,
    /// Effort label selected by the Daimon.
    pub effort_label: String,
    /// Input token count.
    pub tokens_in: u64,
    /// Output token count.
    pub tokens_out: u64,
    /// Total wall-clock time in milliseconds.
    pub wall_time_ms: u64,
    /// Whether the task ultimately passed its gate.
    pub gate_passed: bool,
}

// Internal bookkeeping for ContrarianTracker window; fields written but struct
// never exposed outside the tracker.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct ContrarianEvent {
    tick: u64,
    was_contrarian: bool,
}

/// Runtime settings for contrarian retrieval.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ContrarianConfig {
    /// Rolling window size in ticks.
    pub window_size: usize,
    /// Minimum contrarian fraction within the window.
    pub min_contrarian_fraction: f64,
    /// Blend weight for contrarian somatic neighbours.
    pub somatic_blend_weight: f64,
    /// Minimum pleasure-distance required to count as contrarian.
    pub min_valence_delta: f64,
    /// Affect-weight override for contrarian knowledge queries.
    pub contrarian_alpha: f64,
}

impl Default for ContrarianConfig {
    fn default() -> Self {
        Self {
            window_size: 200,
            min_contrarian_fraction: CONTRARIAN_FRACTION,
            somatic_blend_weight: CONTRARIAN_FRACTION,
            min_valence_delta: 0.10,
            contrarian_alpha: 0.5,
        }
    }
}

/// Rolling tracker that enforces a minimum contrarian retrieval rate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContrarianTracker {
    /// Recent retrievals within the rolling window.
    window: VecDeque<ContrarianEvent>,
    /// Maximum tracked window size.
    pub window_size: usize,
    /// Minimum contrarian fraction to maintain.
    pub min_contrarian_fraction: f64,
}

impl Default for ContrarianTracker {
    fn default() -> Self {
        let config = ContrarianConfig::default();
        Self {
            window: VecDeque::new(),
            window_size: config.window_size,
            min_contrarian_fraction: config.min_contrarian_fraction,
        }
    }
}

impl ContrarianTracker {
    /// Determine whether the next retrieval should be forced contrarian.
    #[must_use]
    pub fn should_inject(&self, current_tick: u64) -> bool {
        let window_start = current_tick.saturating_sub(self.window_size as u64);
        let recent = self
            .window
            .iter()
            .filter(|event| event.tick >= window_start)
            .collect::<Vec<_>>();

        if recent.is_empty() {
            return true;
        }

        let contrarian_count = recent.iter().filter(|event| event.was_contrarian).count();
        let contrarian_rate = contrarian_count as f64 / recent.len() as f64;
        contrarian_rate < self.min_contrarian_fraction
    }

    /// Record a retrieval outcome into the rolling window.
    pub fn record(&mut self, tick: u64, was_contrarian: bool) {
        self.window.push_back(ContrarianEvent {
            tick,
            was_contrarian,
        });
        while self.window.len() > self.window_size.saturating_mul(2) {
            let _ = self.window.pop_front();
        }
    }
}

/// Per-dimension weights applied before distance calculations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DimensionWeights {
    /// Weight for each of the eight dimensions.
    pub weights: [f64; STRATEGY_DIMENSIONS],
}

impl Default for DimensionWeights {
    fn default() -> Self {
        Self {
            weights: [1.0; STRATEGY_DIMENSIONS],
        }
    }
}

impl DimensionWeights {
    /// Apply the configured weights to a coordinate vector.
    #[must_use]
    pub fn apply(&self, coords: &[f64; STRATEGY_DIMENSIONS]) -> [f64; STRATEGY_DIMENSIONS] {
        let mut weighted = [0.0; STRATEGY_DIMENSIONS];
        for index in 0..STRATEGY_DIMENSIONS {
            weighted[index] = coords[index] * self.weights[index].sqrt();
        }
        weighted
    }
}

/// Resource-pressure model used to compress strategy coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ResourcePressure {
    /// Token budget remaining as a fraction of total budget.
    pub token_budget_remaining: f64,
    /// Time budget remaining as a fraction of total budget.
    pub time_budget_remaining: f64,
}

impl ResourcePressure {
    /// Compute the scalar compression factor induced by resource pressure.
    #[must_use]
    pub fn scalar(&self) -> f64 {
        self.token_budget_remaining
            .min(self.time_budget_remaining)
            .sqrt()
            .clamp(0.0, 1.0)
    }

    /// Compress coordinates toward the neutral midpoint as pressure rises.
    #[must_use]
    pub fn apply(&self, coords: &[f64; STRATEGY_DIMENSIONS]) -> [f64; STRATEGY_DIMENSIONS] {
        let scalar = self.scalar();
        let mut compressed = [0.0; STRATEGY_DIMENSIONS];
        for index in 0..STRATEGY_DIMENSIONS {
            compressed[index] = scalar * coords[index] + (1.0 - scalar) * 0.5;
        }
        compressed
    }
}

/// Emotional provenance transferred from episodes into derived knowledge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmotionalProvenance {
    /// Average PAD vector observed across supporting evidence.
    pub average_pad: PadVector,
    /// Human-readable emotion label at initial discovery time.
    pub discovery_emotion: String,
    /// Narrative validation arc across supporting episodes.
    pub validation_arc: Option<ValidationArc>,
    /// Normalized emotional diversity across supporting evidence.
    pub emotional_diversity: f64,
}

impl Default for EmotionalProvenance {
    fn default() -> Self {
        Self {
            average_pad: PadVector::neutral(),
            discovery_emotion: "neutral".to_string(),
            validation_arc: None,
            emotional_diversity: 0.0,
        }
    }
}

/// Validation-trajectory labels used for emotional provenance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ValidationArc {
    /// Adversity leading to a positive outcome.
    Redemptive,
    /// Initial success followed by failure.
    Contaminating,
    /// Consistent tone throughout validation.
    Stable,
    /// Gradual improvement over time.
    Progressive,
}

/// Per error category, how often it was seen and resolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ErrorPatternTracker {
    /// Error category to `(seen_count, resolved_count)` counts.
    pub patterns: HashMap<String, (u32, u32)>,
}

/// Per-task fatigue state used by the coding-agent integration stubs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FatigueState {
    /// Consecutive failures recorded for the task.
    pub consecutive_failures: u32,
    /// Timestamp of the first failure in the active streak.
    pub first_failure_at: DateTime<Utc>,
    /// Timestamp of the most recent failure in the active streak.
    pub last_failure_at: DateTime<Utc>,
    /// Pleasure at the start of the streak.
    pub pleasure_at_start: f64,
    /// Current pleasure after the latest failure.
    pub current_pleasure: f64,
}

/// Failure-streak detector for repeated task frustration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FatigueDetector {
    /// Per-task fatigue state.
    pub task_failures: HashMap<String, FatigueState>,
}

/// Per-crate confidence and fatigue tracking for coding-domain integrations.
///
/// Tracks gate pass/fail rates per crate, consecutive streaks, and a fatigue
/// score that increases with sustained work on the same crate without breaks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrateConfidence {
    /// Crate name (e.g. "roko-agent", "roko-dreams").
    pub crate_name: String,
    /// Confidence score from 0.0 (no confidence) to 1.0 (high confidence).
    pub confidence: f64,
    /// Number of consecutive gate failures on this crate.
    pub consecutive_failures: u32,
    /// Number of consecutive gate successes on this crate.
    pub consecutive_successes: u32,
    /// Fatigue score: increases with consecutive work on the same crate,
    /// decreases with time away.  Range [0.0, 1.0].
    pub fatigue: f64,
    /// Timestamp of the last task completion on this crate (epoch ms).
    pub last_worked_at_ms: i64,
    /// Total tasks attempted on this crate.
    pub total_tasks: u32,
    /// Total gate passes on this crate.
    pub total_passes: u32,
}

/// Borrowed affect contribution awaiting decay or replacement by local evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BorrowedAffect {
    /// Source agent that originated the affect.
    pub source: AgentId,
    /// Borrowed pleasure delta after attenuation.
    pub p_delta: f64,
    /// Borrowed arousal delta after attenuation and capping.
    pub a_delta: f64,
    /// Timestamp at which the borrowed affect was applied.
    pub applied_at: DateTime<Utc>,
}

/// Aggregate somatic field formed from multiple agents' marker sets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SomaticField {
    /// Merged somatic landscape across peers.
    pub landscape: SomaticLandscape,
    /// Contribution weight per peer agent.
    pub agent_weights: HashMap<AgentId, f64>,
}

impl SomaticField {
    /// Merge one peer's markers into the shared field.
    pub fn merge(&mut self, agent_id: AgentId, markers: &[SomaticMarker]) {
        let weight = *self.agent_weights.entry(agent_id).or_insert(1.0);
        for marker in markers {
            let mut weighted = marker.clone();
            weighted.valence *= weight;
            weighted.intensity *= weight;
            self.landscape.record_marker(weighted);
        }
    }
}

// ---------------------------------------------------------------------------
// DAIM-07: Collective emotional contagion with maturity-based decay.
// ---------------------------------------------------------------------------

/// Compute the contagion susceptibility for an agent based on its maturity.
///
/// Older agents are less susceptible to peer emotions. The susceptibility
/// decays exponentially from 1.0 toward a floor of 0.1 as `tick_count` grows.
/// The half-life is 500 ticks (configurable via the constant).
#[must_use]
pub fn contagion_susceptibility(tick_count: u64) -> f64 {
    const HALF_LIFE_TICKS: f64 = 500.0;
    const FLOOR: f64 = 0.1;
    let raw = 0.5_f64.powf(tick_count as f64 / HALF_LIFE_TICKS);
    FLOOR + (1.0 - FLOOR) * raw
}

const CONTAGION_BASE_ATTENUATION: f64 = 0.3;
const CONTAGION_AROUSAL_CAP: f64 = 0.3;

/// Apply peer-derived emotional contagion with susceptibility attenuation.
///
/// The resulting PAD delta is:
///   `delta = peer_pad * base_attenuation * susceptibility`
///
/// Susceptibility decays with agent maturity (`tick_count`). Arousal deltas
/// are capped at 0.3 to prevent runaway cascades.
#[must_use]
pub fn contagion(my_affect: &PadVector, peer_affects: &[PadVector], tick_count: u64) -> PadVector {
    if peer_affects.is_empty() {
        return *my_affect;
    }

    let susceptibility = contagion_susceptibility(tick_count);

    let mut p_sum = 0.0;
    let mut a_sum = 0.0;
    let mut d_sum = 0.0;

    for peer in peer_affects {
        p_sum += peer.pleasure;
        a_sum += peer.arousal;
        d_sum += peer.dominance;
    }

    let n = peer_affects.len() as f64;
    let p_delta = (p_sum / n) * CONTAGION_BASE_ATTENUATION * susceptibility;
    let a_delta = ((a_sum / n) * CONTAGION_BASE_ATTENUATION * susceptibility)
        .clamp(-CONTAGION_AROUSAL_CAP, CONTAGION_AROUSAL_CAP);
    let d_delta = (d_sum / n) * CONTAGION_BASE_ATTENUATION * susceptibility;

    PadVector::new(
        my_affect.pleasure + p_delta,
        my_affect.arousal + a_delta,
        my_affect.dominance + d_delta,
    )
    .clamped()
}

impl DaimonState {
    /// Return the current cascade thresholds implied by the live behavioral state.
    #[must_use]
    pub fn tier_thresholds(&self) -> TierThresholds {
        adjusted_thresholds(&self.state.behavioral_state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pad_cosine_similarity_uses_neutral_fallback() {
        assert_eq!(
            pad_cosine_similarity(&PadVector::neutral(), &PadVector::new(1.0, 0.0, 0.0)),
            0.5
        );
    }

    #[test]
    fn contrarian_tracker_bootstraps_when_empty() {
        let tracker = ContrarianTracker::default();
        assert!(tracker.should_inject(42));
    }

    #[test]
    fn resource_pressure_compresses_toward_midpoint() {
        let pressure = ResourcePressure {
            token_budget_remaining: 0.25,
            time_budget_remaining: 1.0,
        };

        let compressed = pressure.apply(&[1.0; STRATEGY_DIMENSIONS]);

        assert!(compressed.iter().all(|value| *value < 1.0));
        assert!(compressed.iter().all(|value| *value > 0.5));
    }
}
