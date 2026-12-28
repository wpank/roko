//! The C-Factor's cohort metrics and their learnable weights.
//!
//! The C-Factor implements Woolley et al.'s five process variables for measuring
//! collective intelligence; roko-runtime's derived lenses compute the composite score.
//!
//! Five core process variables:
//! 1. Turn-taking equality   (Pulse authorship entropy on Bus)
//! 2. Social perceptiveness  (peer.prediction vs peer.outcome residuals)
//! 3. Trust calibration      (citation reciprocity + gate survival in Store)
//! 4. Channel openness       (Bus delivery confirmation + subscriber reach)
//! 5. Cognitive diversity    (HDC distance across cohort Engrams)

use serde::{Deserialize, Serialize};

/// The five Woolley process variables measured per cohort.
///
/// This is the spec-aligned struct from `docs/00-architecture/14-c-factor-collective-intelligence.md`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CohortMetrics {
    /// Authorship entropy across Bus messages (0=monopoly, 1=perfectly equal).
    pub turn_taking_entropy: f64,
    /// Mean accuracy of peer predictions vs actual outcomes.
    pub peer_prediction_accuracy: f64,
    /// Ratio of reciprocated citations in shared knowledge.
    pub citation_reciprocity: f64,
    /// Fraction of Bus messages successfully delivered to all subscribers.
    pub delivery_rate: f64,
    /// Average HDC cosine distance between cohort members' Signal vectors.
    pub hdc_diversity: f64,
}

impl CohortMetrics {
    /// Compute the composite C-Factor score given weights.
    pub fn composite(&self, weights: &CohortWeights) -> f64 {
        let raw = weights.turn_taking * self.turn_taking_entropy
            + weights.social_perceptiveness * self.peer_prediction_accuracy
            + weights.trust_calibration * self.citation_reciprocity
            + weights.channel_openness * self.delivery_rate
            + weights.cognitive_diversity * self.hdc_diversity
            + weights.bias;
        raw.clamp(0.0, 1.0)
    }
}

/// Learnable per-variable weights for the C-Factor composite score.
///
/// These can be fit online via gradient descent on cohort performance outcomes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CohortWeights {
    /// Weight for turn-taking equality.
    pub turn_taking: f64,
    /// Weight for social perceptiveness.
    pub social_perceptiveness: f64,
    /// Weight for trust calibration (citation reciprocity).
    pub trust_calibration: f64,
    /// Weight for channel openness (delivery rate).
    pub channel_openness: f64,
    /// Weight for cognitive diversity (HDC distance).
    pub cognitive_diversity: f64,
    /// Bias term.
    pub bias: f64,
}

impl Default for CohortWeights {
    /// Equal weights summing to ~1.0 with zero bias (uniform prior).
    fn default() -> Self {
        Self {
            turn_taking: 0.2,
            social_perceptiveness: 0.2,
            trust_calibration: 0.2,
            channel_openness: 0.2,
            cognitive_diversity: 0.2,
            bias: 0.0,
        }
    }
}

impl CohortWeights {
    /// Update weights via simple gradient step given observed outcome.
    ///
    /// `metrics`: the input features (cohort metrics).
    /// `actual_performance`: the observed collective performance (target in [0,1]).
    /// `learning_rate`: step size for gradient update.
    pub fn update(&mut self, metrics: &CohortMetrics, actual_performance: f64, learning_rate: f64) {
        let predicted = metrics.composite(self);
        let error = actual_performance - predicted;

        self.turn_taking += learning_rate * error * metrics.turn_taking_entropy;
        self.social_perceptiveness += learning_rate * error * metrics.peer_prediction_accuracy;
        self.trust_calibration += learning_rate * error * metrics.citation_reciprocity;
        self.channel_openness += learning_rate * error * metrics.delivery_rate;
        self.cognitive_diversity += learning_rate * error * metrics.hdc_diversity;
        self.bias += learning_rate * error;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cohort_metrics_composite_with_equal_weights() {
        let metrics = CohortMetrics {
            turn_taking_entropy: 0.8,
            peer_prediction_accuracy: 0.7,
            citation_reciprocity: 0.6,
            delivery_rate: 0.9,
            hdc_diversity: 0.5,
        };
        let weights = CohortWeights::default(); // equal 0.2 each, bias=0
        let composite = metrics.composite(&weights);

        // Expected: 0.2*(0.8+0.7+0.6+0.9+0.5) = 0.2*3.5 = 0.70
        assert!((composite - 0.70).abs() < 0.001);
    }

    #[test]
    fn cohort_weights_update_reduces_error() {
        let metrics = CohortMetrics {
            turn_taking_entropy: 0.8,
            peer_prediction_accuracy: 0.7,
            citation_reciprocity: 0.6,
            delivery_rate: 0.9,
            hdc_diversity: 0.5,
        };
        let mut weights = CohortWeights::default();
        let target = 0.85;

        let initial_error = (metrics.composite(&weights) - target).abs();

        // Run several updates.
        for _ in 0..20 {
            weights.update(&metrics, target, 0.1);
        }

        let final_error = (metrics.composite(&weights) - target).abs();
        assert!(
            final_error < initial_error,
            "weight update should reduce error: {initial_error} -> {final_error}"
        );
    }

    // --- Serialization roundtrip tests ---

    #[test]
    fn cohort_metrics_json_roundtrip() {
        let metrics = CohortMetrics {
            turn_taking_entropy: 0.82,
            peer_prediction_accuracy: 0.73,
            citation_reciprocity: 0.61,
            delivery_rate: 0.95,
            hdc_diversity: 0.47,
        };
        let json = serde_json::to_string(&metrics).expect("serialize CohortMetrics");
        let deserialized: CohortMetrics =
            serde_json::from_str(&json).expect("deserialize CohortMetrics");
        assert_eq!(metrics, deserialized);
    }

    #[test]
    fn cohort_metrics_default_is_all_zeros() {
        let metrics = CohortMetrics::default();
        assert_eq!(metrics.turn_taking_entropy, 0.0);
        assert_eq!(metrics.peer_prediction_accuracy, 0.0);
        assert_eq!(metrics.citation_reciprocity, 0.0);
        assert_eq!(metrics.delivery_rate, 0.0);
        assert_eq!(metrics.hdc_diversity, 0.0);
    }

    #[test]
    fn cohort_weights_json_roundtrip() {
        let weights = CohortWeights {
            turn_taking: 0.3,
            social_perceptiveness: 0.25,
            trust_calibration: 0.15,
            channel_openness: 0.1,
            cognitive_diversity: 0.2,
            bias: -0.05,
        };
        let json = serde_json::to_string(&weights).expect("serialize CohortWeights");
        let deserialized: CohortWeights =
            serde_json::from_str(&json).expect("deserialize CohortWeights");
        assert_eq!(weights, deserialized);
    }

    #[test]
    fn cohort_weights_default_values() {
        let weights = CohortWeights::default();
        assert_eq!(weights.turn_taking, 0.2);
        assert_eq!(weights.social_perceptiveness, 0.2);
        assert_eq!(weights.trust_calibration, 0.2);
        assert_eq!(weights.channel_openness, 0.2);
        assert_eq!(weights.cognitive_diversity, 0.2);
        assert_eq!(weights.bias, 0.0);
        // Weights (excluding bias) should sum to 1.0
        let sum = weights.turn_taking
            + weights.social_perceptiveness
            + weights.trust_calibration
            + weights.channel_openness
            + weights.cognitive_diversity;
        assert!((sum - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn cohort_weights_default_roundtrip() {
        let weights = CohortWeights::default();
        let json = serde_json::to_string(&weights).expect("serialize default CohortWeights");
        let deserialized: CohortWeights =
            serde_json::from_str(&json).expect("deserialize default CohortWeights");
        assert_eq!(weights, deserialized);
    }

    // --- Edge case: zero values ---

    #[test]
    fn cohort_metrics_zero_values_composite() {
        let metrics = CohortMetrics::default(); // all zeros
        let weights = CohortWeights::default();
        let composite = metrics.composite(&weights);
        // 0.2*(0+0+0+0+0) + 0.0 = 0.0
        assert_eq!(composite, 0.0);
    }

    #[test]
    fn cohort_metrics_zero_values_roundtrip() {
        let metrics = CohortMetrics::default();
        let json = serde_json::to_string(&metrics).expect("serialize zero metrics");
        let deserialized: CohortMetrics =
            serde_json::from_str(&json).expect("deserialize zero metrics");
        assert_eq!(metrics, deserialized);
    }

    // --- Edge case: max values (all 1.0) ---

    #[test]
    fn cohort_metrics_max_values_composite() {
        let metrics = CohortMetrics {
            turn_taking_entropy: 1.0,
            peer_prediction_accuracy: 1.0,
            citation_reciprocity: 1.0,
            delivery_rate: 1.0,
            hdc_diversity: 1.0,
        };
        let weights = CohortWeights::default();
        let composite = metrics.composite(&weights);
        // 0.2*(1+1+1+1+1) + 0.0 = 1.0
        assert!((composite - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn cohort_metrics_max_values_roundtrip() {
        let metrics = CohortMetrics {
            turn_taking_entropy: 1.0,
            peer_prediction_accuracy: 1.0,
            citation_reciprocity: 1.0,
            delivery_rate: 1.0,
            hdc_diversity: 1.0,
        };
        let json = serde_json::to_string(&metrics).expect("serialize max metrics");
        let deserialized: CohortMetrics =
            serde_json::from_str(&json).expect("deserialize max metrics");
        assert_eq!(metrics, deserialized);
    }

    // --- Edge case: composite clamp behavior ---

    #[test]
    fn composite_clamps_above_one() {
        let metrics = CohortMetrics {
            turn_taking_entropy: 1.0,
            peer_prediction_accuracy: 1.0,
            citation_reciprocity: 1.0,
            delivery_rate: 1.0,
            hdc_diversity: 1.0,
        };
        // Large weights + large bias should exceed 1.0 raw but clamp to 1.0
        let weights = CohortWeights {
            turn_taking: 0.5,
            social_perceptiveness: 0.5,
            trust_calibration: 0.5,
            channel_openness: 0.5,
            cognitive_diversity: 0.5,
            bias: 0.5,
        };
        let composite = metrics.composite(&weights);
        assert_eq!(composite, 1.0);
    }

    #[test]
    fn composite_clamps_below_zero() {
        let metrics = CohortMetrics {
            turn_taking_entropy: 0.1,
            peer_prediction_accuracy: 0.1,
            citation_reciprocity: 0.1,
            delivery_rate: 0.1,
            hdc_diversity: 0.1,
        };
        // Large negative bias should push raw below 0.0 but clamp to 0.0
        let weights = CohortWeights {
            turn_taking: 0.1,
            social_perceptiveness: 0.1,
            trust_calibration: 0.1,
            channel_openness: 0.1,
            cognitive_diversity: 0.1,
            bias: -1.0,
        };
        let composite = metrics.composite(&weights);
        assert_eq!(composite, 0.0);
    }

    // --- CohortWeights::update behavior ---

    #[test]
    fn cohort_weights_update_direction_positive_error() {
        let metrics = CohortMetrics {
            turn_taking_entropy: 0.5,
            peer_prediction_accuracy: 0.5,
            citation_reciprocity: 0.5,
            delivery_rate: 0.5,
            hdc_diversity: 0.5,
        };
        let mut weights = CohortWeights::default();
        let initial_turn_taking = weights.turn_taking;

        // Target above predicted => positive error => weights should increase
        weights.update(&metrics, 0.9, 0.1);

        assert!(
            weights.turn_taking > initial_turn_taking,
            "turn_taking should increase when actual > predicted"
        );
        assert!(
            weights.bias > 0.0,
            "bias should increase when actual > predicted"
        );
    }

    #[test]
    fn cohort_weights_update_direction_negative_error() {
        let metrics = CohortMetrics {
            turn_taking_entropy: 0.5,
            peer_prediction_accuracy: 0.5,
            citation_reciprocity: 0.5,
            delivery_rate: 0.5,
            hdc_diversity: 0.5,
        };
        let mut weights = CohortWeights::default();
        let initial_turn_taking = weights.turn_taking;

        // Target below predicted => negative error => weights should decrease
        weights.update(&metrics, 0.1, 0.1);

        assert!(
            weights.turn_taking < initial_turn_taking,
            "turn_taking should decrease when actual < predicted"
        );
        assert!(
            weights.bias < 0.0,
            "bias should decrease when actual < predicted"
        );
    }

    #[test]
    fn cohort_weights_update_zero_learning_rate_is_noop() {
        let metrics = CohortMetrics {
            turn_taking_entropy: 0.8,
            peer_prediction_accuracy: 0.7,
            citation_reciprocity: 0.6,
            delivery_rate: 0.9,
            hdc_diversity: 0.5,
        };
        let mut weights = CohortWeights::default();
        let original = weights.clone();

        weights.update(&metrics, 0.99, 0.0); // learning_rate = 0

        assert_eq!(
            weights, original,
            "zero learning rate should not change weights"
        );
    }

    #[test]
    fn cohort_weights_update_converges_over_many_iterations() {
        let metrics = CohortMetrics {
            turn_taking_entropy: 0.8,
            peer_prediction_accuracy: 0.7,
            citation_reciprocity: 0.6,
            delivery_rate: 0.9,
            hdc_diversity: 0.5,
        };
        let mut weights = CohortWeights::default();
        let target = 0.85;

        for _ in 0..200 {
            weights.update(&metrics, target, 0.05);
        }

        let final_prediction = metrics.composite(&weights);
        assert!(
            (final_prediction - target).abs() < 0.01,
            "should converge close to target after many iterations: predicted={final_prediction}, target={target}"
        );
    }

    #[test]
    fn cohort_weights_update_with_zero_metrics() {
        let metrics = CohortMetrics::default(); // all zeros
        let mut weights = CohortWeights::default();

        // With zero features, only bias should update
        weights.update(&metrics, 0.5, 0.1);

        // Predicted = 0.0, error = 0.5
        // Only bias gets: 0.0 + 0.1 * 0.5 = 0.05
        assert_eq!(
            weights.turn_taking, 0.2,
            "turn_taking unchanged (feature=0)"
        );
        assert_eq!(
            weights.social_perceptiveness, 0.2,
            "social_perceptiveness unchanged"
        );
        assert!(
            (weights.bias - 0.05).abs() < f64::EPSILON,
            "only bias should change"
        );
    }

    // --- CohortWeights with negative weights ---

    #[test]
    fn cohort_weights_negative_values_roundtrip() {
        let weights = CohortWeights {
            turn_taking: -0.3,
            social_perceptiveness: -0.1,
            trust_calibration: 0.0,
            channel_openness: 0.5,
            cognitive_diversity: -0.2,
            bias: -0.5,
        };
        let json = serde_json::to_string(&weights).expect("serialize negative weights");
        let deserialized: CohortWeights =
            serde_json::from_str(&json).expect("deserialize negative weights");
        assert_eq!(weights, deserialized);
    }

    // --- Deserialize from known JSON ---

    #[test]
    fn cohort_metrics_from_known_json() {
        let json = r#"{
            "turn_taking_entropy": 0.9,
            "peer_prediction_accuracy": 0.85,
            "citation_reciprocity": 0.7,
            "delivery_rate": 0.95,
            "hdc_diversity": 0.6
        }"#;
        let metrics: CohortMetrics =
            serde_json::from_str(json).expect("deserialize CohortMetrics from known JSON");
        assert!((metrics.turn_taking_entropy - 0.9).abs() < f64::EPSILON);
        assert!((metrics.peer_prediction_accuracy - 0.85).abs() < f64::EPSILON);
        assert!((metrics.citation_reciprocity - 0.7).abs() < f64::EPSILON);
        assert!((metrics.delivery_rate - 0.95).abs() < f64::EPSILON);
        assert!((metrics.hdc_diversity - 0.6).abs() < f64::EPSILON);
    }
}
