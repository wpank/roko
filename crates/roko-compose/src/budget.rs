//! Prompt budgets: the per-role section caps, scaled to the model's context
//! window, and their complexity-adaptive adjustment with cache alignment
//! markers.
//!
//! [`budget_for`] holds Roko's cold-start caps for each role (tuned around a
//! 200k-token model, [`REFERENCE_CONTEXT_WINDOW_TOKENS`]);
//! [`adaptive_budget_for`] scales them to the selected model's window. On top
//! of those this module adds:
//!
//! - Complexity-based budget scaling (Fast/Standard/Complex)
//! - Section dropping for trivial tasks (cross-plan context, skills)
//! - Prefix cache alignment markers (hints for LLM cache break points)
//!
//! Anti-pattern #8: **no `std::fs`**. All content arrives via parameters.

use roko_core::AgentRole;

// ─── Per-role budgets ────────────────────────────────────────────────────────

/// Per-section character caps for a given agent role.
///
/// Each field is a maximum character count; `SystemPromptBuilder` caps the
/// matching section to fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PromptBudget {
    /// Plan markdown content cap.
    pub plan: usize,
    /// Workspace map (file tree) cap.
    pub workspace_map: usize,
    /// Cross-plan context cap: CONTEXT.md, domain notes and pheromone signals.
    pub context: usize,
    /// The task's own runner context cap: the `context_layer` block (files in
    /// scope, acceptance criteria, verify commands, dependency outputs) and the
    /// retry `gate_feedback`. A role with no cross-plan context still checks
    /// its task against these (gap-c8bfc8).
    pub runner_context: usize,
    /// Strategist brief cap.
    pub brief: usize,
    /// Prior review feedback cap.
    pub reviews: usize,
    /// Instruction block cap.
    pub instructions: usize,
    /// Inline file context cap.
    pub file_context: usize,
    /// Playbook / skill library context cap.
    pub skills: usize,
}

/// Reference model context window used by the built-in static budget table.
///
/// `budget_for()` values were tuned around 200k-token Claude-class models.
/// Adaptive callers should pass the actual model context window to
/// [`adaptive_budget_for`] instead of relying on this reference size.
pub const REFERENCE_CONTEXT_WINDOW_TOKENS: usize = 200_000;

/// Return the per-section character budget for a given agent role.
///
/// Budget values are Roko's built-in cold-start defaults. Model-specific
/// budget tuning can layer on top of this function.
#[must_use]
pub const fn budget_for(role: AgentRole) -> PromptBudget {
    match role {
        AgentRole::Implementer => PromptBudget {
            plan: 50_000,
            workspace_map: 20_000,
            context: 4_000,
            runner_context: 4_000,
            brief: 8_000,
            reviews: 3_000,
            instructions: 4_000,
            file_context: 8_000,
            skills: 8_000,
        },
        AgentRole::Strategist => PromptBudget {
            plan: 50_000,
            workspace_map: 20_000,
            context: 4_000,
            runner_context: 4_000,
            brief: 6_000,
            reviews: 3_000,
            instructions: 4_000,
            file_context: 0,
            skills: 4_000,
        },
        AgentRole::Architect | AgentRole::Auditor => PromptBudget {
            plan: 50_000,
            workspace_map: 6_000,
            context: 2_000,
            runner_context: 2_000,
            brief: 4_000,
            reviews: 3_000,
            instructions: 4_000,
            file_context: 6_000,
            skills: 4_000,
        },
        AgentRole::Scribe | AgentRole::Critic => PromptBudget {
            plan: 50_000,
            workspace_map: 6_000,
            context: 4_000,
            runner_context: 4_000,
            brief: 6_000,
            reviews: 3_000,
            instructions: 4_000,
            file_context: 6_000,
            skills: 4_000,
        },
        AgentRole::QuickReviewer => PromptBudget {
            plan: 50_000,
            workspace_map: 6_000,
            context: 0,
            runner_context: 2_000,
            brief: 4_000,
            reviews: 3_000,
            instructions: 2_000,
            file_context: 0,
            skills: 0,
        },
        AgentRole::AutoFixer => PromptBudget {
            plan: 0,
            workspace_map: 0,
            context: 0,
            runner_context: 2_000,
            brief: 0,
            reviews: 0,
            instructions: 2_000,
            file_context: 0,
            skills: 0,
        },
        _ => PromptBudget {
            plan: 50_000,
            workspace_map: 8_000,
            context: 4_000,
            runner_context: 4_000,
            brief: 4_000,
            reviews: 2_000,
            instructions: 4_000,
            file_context: 6_000,
            skills: 4_000,
        },
    }
}

// ─── Adaptive budgets ───────────────────────────────────────────────────────

/// Model-aware budget that scales with available context window.
///
/// Rather than fixed character caps, an `AdaptiveBudget` expresses a section
/// budget as a fraction of the model's context window, clamped between an
/// absolute minimum and maximum.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdaptiveBudget {
    /// Fraction of total context tokens to allocate (0.0..=1.0).
    pub fraction: f64,
    /// Minimum character budget regardless of model size.
    pub min_chars: usize,
    /// Maximum character budget regardless of model size.
    pub max_chars: usize,
}

impl AdaptiveBudget {
    /// Create a new adaptive budget with the given fraction and clamp bounds.
    #[must_use]
    pub const fn new(fraction: f64, min_chars: usize, max_chars: usize) -> Self {
        Self {
            fraction,
            min_chars,
            max_chars,
        }
    }

    /// Compute the effective character budget for a model with `context_tokens` capacity.
    ///
    /// Assumes ~4 characters per token for the conversion.
    #[must_use]
    pub fn compute(&self, context_tokens: usize) -> usize {
        let chars_from_fraction = (context_tokens as f64 * 4.0 * self.fraction) as usize;
        chars_from_fraction.clamp(self.min_chars, self.max_chars)
    }
}

/// Return a role-aware adaptive budget scaled to the model's context window.
///
/// This complements [`budget_for`] by providing model-sensitive budgets. The
/// returned budget represents the total prompt section allocation for the role.
#[must_use]
pub fn adaptive_budget_for(role: AgentRole, model_context_tokens: usize) -> PromptBudget {
    let base = budget_for(role);

    // Scale each field proportionally based on model context size.
    // Reference model: 200k tokens (800k chars). Budgets are designed for that baseline.
    let reference_chars: f64 = REFERENCE_CONTEXT_WINDOW_TOKENS as f64 * 4.0;
    let model_chars = model_context_tokens as f64 * 4.0;
    let scale = (model_chars / reference_chars).clamp(0.25, 2.0);

    let scaled = |v: usize| -> usize {
        let raw = (v as f64 * scale) as usize;
        // Never go below 25% of original or above 200%
        raw.clamp(v / 4, v * 2)
    };

    PromptBudget {
        plan: scaled(base.plan),
        workspace_map: scaled(base.workspace_map),
        context: scaled(base.context),
        runner_context: scaled(base.runner_context),
        brief: scaled(base.brief),
        reviews: scaled(base.reviews),
        instructions: scaled(base.instructions),
        file_context: scaled(base.file_context),
        skills: scaled(base.skills),
    }
}

// ─── Complexity adjustment ──────────────────────────────────────────────────

/// Which complexity band the current plan/task falls into.
///
/// This is a local enum mirroring `TaskComplexityBand` from roko-core but
/// oriented toward prompt budget decisions rather than task routing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Complexity {
    /// Single-file, trivial change. Drop the cross-plan context and skills sections.
    Trivial,
    /// Standard multi-file task. Full budget at role defaults.
    #[default]
    Standard,
    /// Cross-crate or architectural work. Inflated budgets for context.
    Complex,
}

/// A complexity-adjusted budget derived from the base per-role budget.
///
/// Contains the 9 section caps from [`PromptBudget`] plus metadata about
/// which sections were dropped and where cache breaks should go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdjustedBudget {
    /// The per-section character caps (possibly scaled or zeroed).
    pub budget: PromptBudget,
    /// Sections that were dropped entirely for this complexity level.
    pub dropped_sections: Vec<&'static str>,
    /// Suggested cache break points (section names after which a cache
    /// layer boundary should be inserted). Aligns with the 4-tier
    /// `CacheLayer` model in `prompt.rs`.
    pub cache_breaks: Vec<&'static str>,
    /// The complexity band that produced this budget.
    pub complexity: Complexity,
    /// The role that produced the base budget.
    pub role: AgentRole,
}

/// Compute a complexity-adjusted budget for a given role.
///
/// # Algorithm
///
/// 1. Start with the base per-role budget from `budget_for(role)`.
/// 2. Apply complexity adjustments:
///    - **Trivial**: zero out `context` and `skills`; halve `workspace_map`
///      and `brief`. These sections add noise to simple single-file tasks;
///      the task's own `runner_context` stays.
///    - **Standard**: use the base budget as-is.
///    - **Complex**: inflate `workspace_map` by 50%, `context` and
///      `runner_context` by 100%, `file_context` by 50%. Complex tasks need
///      more spatial awareness.
/// 3. Compute cache break hints based on section stability tiers.
#[must_use]
pub fn adjusted_budget_for(role: AgentRole, complexity: Complexity) -> AdjustedBudget {
    adjusted_budget_from_base(role, budget_for(role), complexity)
}

/// Compute a context-window-aware, complexity-adjusted budget for a role.
#[must_use]
pub fn adjusted_adaptive_budget_for(
    role: AgentRole,
    complexity: Complexity,
    context_window_tokens: usize,
) -> AdjustedBudget {
    adjusted_budget_from_base(
        role,
        adaptive_budget_for(role, context_window_tokens),
        complexity,
    )
}

fn adjusted_budget_from_base(
    role: AgentRole,
    mut budget: PromptBudget,
    complexity: Complexity,
) -> AdjustedBudget {
    let mut dropped = Vec::new();

    match complexity {
        Complexity::Trivial => {
            // Drop heavy context sections that add noise for trivial tasks.
            // The task's own runner context (its verify commands and gate
            // feedback) stays: it is never noise (gap-c8bfc8).
            if budget.context > 0 {
                budget.context = 0;
                dropped.push("context");
            }
            if budget.skills > 0 {
                budget.skills = 0;
                dropped.push("skills");
            }
            // Halve remaining large sections.
            budget.workspace_map /= 2;
            budget.brief /= 2;
        }
        Complexity::Standard => {
            // Use base budget as-is.
        }
        Complexity::Complex => {
            // Inflate sections that help with cross-crate awareness.
            budget.workspace_map = budget.workspace_map.saturating_mul(3) / 2;
            budget.context = budget.context.saturating_mul(2);
            budget.runner_context = budget.runner_context.saturating_mul(2);
            budget.file_context = budget.file_context.saturating_mul(3) / 2;
        }
    }

    // Cache break hints: insert breaks after stable layers so the LLM
    // prefix cache can reuse the system/session prefix across turns.
    //
    // Layer boundaries (from CacheLayer enum):
    //   System  → role identity, agents.md, conventions
    //   Session → plan, workspace_map, brief
    //   Task    → tasks, file_context, enhancements
    //   Dynamic → reviews, error digest
    let cache_breaks = vec![
        "conventions",   // end of System layer
        "workspace_map", // end of Session layer
        "file_context",  // end of Task layer
    ];

    AdjustedBudget {
        budget,
        dropped_sections: dropped,
        cache_breaks,
        complexity,
        role,
    }
}

/// Total character budget across all 9 sections.
///
/// Useful for estimating whether a prompt will fit in a model's context window
/// when fully populated.
#[must_use]
pub const fn total_budget(budget: &PromptBudget) -> usize {
    budget.plan
        + budget.workspace_map
        + budget.context
        + budget.runner_context
        + budget.brief
        + budget.reviews
        + budget.instructions
        + budget.file_context
        + budget.skills
}

/// Check whether a given section name is at a cache break boundary.
#[must_use]
pub fn is_cache_break(adjusted: &AdjustedBudget, section_name: &str) -> bool {
    adjusted.cache_breaks.contains(&section_name)
}

/// Format a cache alignment marker for prompt insertion.
///
/// Returns a string like `<!-- cache:session -->` that downstream prompt
/// renderers can detect and use to set `cache_control` on API calls.
#[must_use]
pub fn cache_marker(layer_name: &str) -> String {
    format!("<!-- cache:{layer_name} -->")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trivial_drops_context_and_skills() {
        let adj = adjusted_budget_for(AgentRole::Implementer, Complexity::Trivial);
        assert_eq!(adj.budget.context, 0);
        assert_eq!(adj.budget.skills, 0);
        assert!(adj.dropped_sections.contains(&"context"));
        assert!(adj.dropped_sections.contains(&"skills"));
    }

    #[test]
    fn trivial_keeps_the_runner_context() {
        let base = budget_for(AgentRole::Implementer);
        let adj = adjusted_budget_for(AgentRole::Implementer, Complexity::Trivial);
        assert_eq!(adj.budget.runner_context, base.runner_context);
        let fixer = adjusted_budget_for(AgentRole::AutoFixer, Complexity::Trivial);
        assert!(fixer.budget.runner_context > 0);
    }

    #[test]
    fn trivial_halves_workspace_and_brief() {
        let base = budget_for(AgentRole::Implementer);
        let adj = adjusted_budget_for(AgentRole::Implementer, Complexity::Trivial);
        assert_eq!(adj.budget.workspace_map, base.workspace_map / 2);
        assert_eq!(adj.budget.brief, base.brief / 2);
    }

    #[test]
    fn standard_matches_base() {
        let base = budget_for(AgentRole::Implementer);
        let adj = adjusted_budget_for(AgentRole::Implementer, Complexity::Standard);
        assert_eq!(adj.budget, base);
        assert!(adj.dropped_sections.is_empty());
    }

    #[test]
    fn complex_inflates_workspace_and_context() {
        let base = budget_for(AgentRole::Implementer);
        let adj = adjusted_budget_for(AgentRole::Implementer, Complexity::Complex);
        assert!(adj.budget.workspace_map > base.workspace_map);
        assert!(adj.budget.context > base.context);
        assert!(adj.budget.file_context > base.file_context);
        // Specifically: 50% inflation on workspace_map.
        assert_eq!(adj.budget.workspace_map, base.workspace_map * 3 / 2);
    }

    #[test]
    fn auto_fixer_trivial_drops_nothing_already_zero() {
        let adj = adjusted_budget_for(AgentRole::AutoFixer, Complexity::Trivial);
        // AutoFixer already has context=0, skills=0.
        assert!(adj.dropped_sections.is_empty());
        // Plan and brief are already 0 for AutoFixer.
        assert_eq!(adj.budget.plan, 0);
    }

    #[test]
    fn cache_breaks_present() {
        let adj = adjusted_budget_for(AgentRole::Implementer, Complexity::Standard);
        assert_eq!(adj.cache_breaks.len(), 3);
        assert!(is_cache_break(&adj, "conventions"));
        assert!(is_cache_break(&adj, "workspace_map"));
        assert!(is_cache_break(&adj, "file_context"));
        assert!(!is_cache_break(&adj, "plan"));
    }

    #[test]
    fn total_budget_sums_all_sections() {
        let b = budget_for(AgentRole::Implementer);
        let total = total_budget(&b);
        assert_eq!(
            total,
            b.plan
                + b.workspace_map
                + b.context
                + b.runner_context
                + b.brief
                + b.reviews
                + b.instructions
                + b.file_context
                + b.skills
        );
    }

    #[test]
    fn cache_marker_format() {
        let marker = cache_marker("session");
        assert_eq!(marker, "<!-- cache:session -->");
    }

    #[test]
    fn per_role_budgets_differ() {
        let impl_budget = adjusted_budget_for(AgentRole::Implementer, Complexity::Standard);
        let rev_budget = adjusted_budget_for(AgentRole::QuickReviewer, Complexity::Standard);
        // Implementer gets more file_context than QuickReviewer.
        assert!(impl_budget.budget.file_context > rev_budget.budget.file_context);
        // QuickReviewer has no cross-plan context.
        assert_eq!(rev_budget.budget.context, 0);
    }

    #[test]
    fn reviewer_gets_reviews_budget() {
        let rev = adjusted_budget_for(AgentRole::QuickReviewer, Complexity::Standard);
        assert!(rev.budget.reviews > 0);
    }

    #[test]
    fn complexity_stored_in_result() {
        let adj = adjusted_budget_for(AgentRole::Strategist, Complexity::Complex);
        assert_eq!(adj.complexity, Complexity::Complex);
        assert_eq!(adj.role, AgentRole::Strategist);
    }

    #[test]
    fn scribe_complex_has_inflated_context() {
        let base = budget_for(AgentRole::Scribe);
        let adj = adjusted_budget_for(AgentRole::Scribe, Complexity::Complex);
        assert_eq!(adj.budget.context, base.context * 2);
    }
}

#[cfg(test)]
mod base_budget_tests {
    use super::*;

    #[test]
    fn budget_for_implementer_has_largest_caps() {
        let b = budget_for(AgentRole::Implementer);
        assert_eq!(b.plan, 50_000);
        assert_eq!(b.workspace_map, 20_000);
        assert_eq!(b.file_context, 8_000);
        assert_eq!(b.skills, 8_000);
    }

    #[test]
    fn budget_for_quick_reviewer_is_minimal() {
        let b = budget_for(AgentRole::QuickReviewer);
        assert_eq!(b.context, 0);
        assert_eq!(b.file_context, 0);
        assert_eq!(b.skills, 0);
        // Still gets plan and brief
        assert_eq!(b.plan, 50_000);
        assert_eq!(b.brief, 4_000);
    }

    #[test]
    fn review_and_fix_roles_keep_a_runner_context() {
        for role in [AgentRole::QuickReviewer, AgentRole::AutoFixer] {
            let b = budget_for(role);
            assert_eq!(b.context, 0, "{role:?}");
            assert!(b.runner_context > 0, "{role:?}");
        }
        let implementer = budget_for(AgentRole::Implementer);
        assert_eq!(implementer.runner_context, implementer.context);
    }

    #[test]
    fn budget_for_auto_fixer_is_bare_minimum() {
        let b = budget_for(AgentRole::AutoFixer);
        assert_eq!(b.plan, 0);
        assert_eq!(b.workspace_map, 0);
        assert_eq!(b.brief, 0);
        assert_eq!(b.instructions, 2_000);
    }

    #[test]
    fn budget_for_default_role_returns_balanced_caps() {
        let b = budget_for(AgentRole::Researcher);
        assert_eq!(b.plan, 50_000);
        assert_eq!(b.workspace_map, 8_000);
        assert_eq!(b.context, 4_000);
        assert_eq!(b.brief, 4_000);
    }
}

#[cfg(test)]
mod adaptive_tests {
    use super::*;

    #[test]
    fn adaptive_budget_compute_clamps_min() {
        let ab = AdaptiveBudget::new(0.1, 5_000, 100_000);
        // Tiny model: 1k tokens = 4k chars, fraction gives 400 chars, clamp to min
        assert_eq!(ab.compute(1_000), 5_000);
    }

    #[test]
    fn adaptive_budget_compute_clamps_max() {
        let ab = AdaptiveBudget::new(0.5, 1_000, 50_000);
        // Huge model: 1M tokens = 4M chars, fraction gives 2M chars, clamp to max
        assert_eq!(ab.compute(1_000_000), 50_000);
    }

    #[test]
    fn adaptive_budget_compute_mid_range() {
        let ab = AdaptiveBudget::new(0.1, 1_000, 200_000);
        // 200k tokens = 800k chars, 10% = 80k chars
        assert_eq!(ab.compute(200_000), 80_000);
    }

    #[test]
    fn adaptive_budget_for_scales_with_context() {
        let baseline = budget_for(AgentRole::Implementer);
        // 200k tokens is the reference model — should return approximately baseline
        let scaled = adaptive_budget_for(AgentRole::Implementer, 200_000);
        assert_eq!(scaled.plan, baseline.plan);
        assert_eq!(scaled.workspace_map, baseline.workspace_map);
    }

    #[test]
    fn adaptive_budget_for_small_model_reduces() {
        let baseline = budget_for(AgentRole::Implementer);
        // 50k tokens = 200k chars, scale = 200k/800k = 0.25
        let scaled = adaptive_budget_for(AgentRole::Implementer, 50_000);
        assert!(scaled.plan <= baseline.plan);
        assert!(scaled.workspace_map <= baseline.workspace_map);
    }

    #[test]
    fn adaptive_budget_for_large_model_increases() {
        let baseline = budget_for(AgentRole::Implementer);
        // 400k tokens = 1.6M chars, scale = 1.6M/800k = 2.0
        let scaled = adaptive_budget_for(AgentRole::Implementer, 400_000);
        assert!(scaled.plan >= baseline.plan);
    }

    #[test]
    fn adaptive_budget_for_zero_fields_stay_zero() {
        // AutoFixer has many zero fields — they should remain zero after scaling
        let scaled = adaptive_budget_for(AgentRole::AutoFixer, 200_000);
        assert_eq!(scaled.plan, 0);
        assert_eq!(scaled.workspace_map, 0);
        assert_eq!(scaled.brief, 0);
    }
}
