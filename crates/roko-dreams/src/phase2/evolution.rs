//! The fitness settings and classes of the dream cycle's heuristic review.
//!
//! After distillation, [`crate::DreamCycle`] takes the pass rate of each
//! heuristic's source episodes among the cycle's clusters (once it has
//! `min_observations` of them) and sorts the heuristic into a
//! [`FitnessClassification`] against `prior_mean ± prior_std`: a harmful one
//! loses balance, a beneficial one is reinforced. [`BayesianMemeticFitness`]
//! holds the settings it reads.

use serde::{Deserialize, Serialize};

/// Bayesian memetic fitness evaluator for the EVOLUTION phase.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BayesianMemeticFitness {
    /// Prior belief about baseline fitness.
    pub prior_mean: f64,
    /// Prior uncertainty.
    pub prior_std: f64,
    /// Minimum observations before evaluating fitness.
    pub min_observations: usize,
    /// Posterior confidence required to mark a heuristic beneficial.
    pub confidence_threshold: f64,
    /// Whether to account for confounding active heuristics.
    pub control_for_confounders: bool,
    /// Maximum confounders considered during evaluation.
    pub max_confounders: usize,
}

/// Classification assigned to one fitness evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitnessClassification {
    /// Heuristic appears beneficial.
    Beneficial,
    /// Heuristic appears harmful.
    Harmful,
    /// Evidence remains insufficient.
    Uncertain,
}
