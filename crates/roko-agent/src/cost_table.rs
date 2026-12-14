//! Per-model token prices for the model-call boundary: `ModelCallService`
//! predicts a call's cost and checks budgets with a [`CostTable`], which the
//! serve and CLI runtimes build from the configured model profiles. A table
//! starts from the profiles' prices and falls back to the shared registry
//! (`roko_core::config::model_registry`) for the rest.
//!
//! roko-learn keeps cost tables of its own and roko-core a price snapshot
//! (`pricing_snapshot`); the providers audit's PROV-15 asks for one price
//! source.

use std::collections::HashMap;

use indexmap::IndexMap;
use roko_core::config::model_registry::{
    DEFAULT_CACHE_READ_MULTIPLIER, DEFAULT_CACHE_WRITE_MULTIPLIER, builtin_pricing, is_snapshot_of,
    warn_unpriced_model,
};
use roko_core::config::schema::ModelProfile;

use crate::Usage;

/// Pricing for a single model slug.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelPricing {
    /// Cost in USD per million input tokens.
    pub input_per_m: f64,
    /// Cost in USD per million output tokens.
    pub output_per_m: f64,
    /// Cost in USD per million cache-read tokens.
    pub cache_read_per_m: f64,
    /// Cost in USD per million cache-write tokens.
    pub cache_write_per_m: f64,
}

impl From<roko_core::config::model_registry::ModelPricing> for ModelPricing {
    fn from(pricing: roko_core::config::model_registry::ModelPricing) -> Self {
        Self {
            input_per_m: pricing.input_per_m,
            output_per_m: pricing.output_per_m,
            cache_read_per_m: pricing.cache_read_per_m,
            cache_write_per_m: pricing.cache_write_per_m,
        }
    }
}

/// Per-model pricing table of the model-call boundary.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CostTable {
    /// Pricing entries keyed by model slug.
    pub models: HashMap<String, ModelPricing>,
}

impl CostTable {
    /// Insert or replace pricing for a model.
    pub fn insert(&mut self, model_slug: impl Into<String>, pricing: ModelPricing) {
        self.models.insert(model_slug.into(), pricing);
    }

    /// Build a cost table from config model profiles, then merge hardcoded defaults
    /// for known models (without overriding config-supplied pricing). A profile
    /// with no cache prices gets the shared default multiples of its input
    /// price (bug-0c0747).
    #[must_use]
    pub fn from_config_with_defaults(models: &IndexMap<String, ModelProfile>) -> Self {
        let mut table = Self::default();

        // Populate from config profiles.
        for profile in models.values() {
            if let (Some(input), Some(output)) =
                (profile.cost_input_per_m, profile.cost_output_per_m)
            {
                table.insert(
                    profile.slug.clone(),
                    ModelPricing {
                        input_per_m: input,
                        output_per_m: output,
                        cache_read_per_m: profile
                            .cost_cache_read_per_m
                            .unwrap_or(input * DEFAULT_CACHE_READ_MULTIPLIER),
                        cache_write_per_m: profile
                            .cost_cache_write_per_m
                            .unwrap_or(input * DEFAULT_CACHE_WRITE_MULTIPLIER),
                    },
                );
            }
        }

        // Merge defaults from the canonical shared registry (won't override config).
        for (slug, reg) in roko_core::config::model_registry::BUILTIN_PRICING {
            table
                .models
                .entry((*slug).to_string())
                .or_insert(ModelPricing::from(*reg));
        }

        table
    }

    /// The table's pricing row for `model_slug`: its own, else the row under
    /// the longest slug it is a dated or versioned snapshot of
    /// ([`is_snapshot_of`]), as roko-learn's cost table looks rows up.
    #[must_use]
    pub fn lookup(&self, model_slug: &str) -> Option<&ModelPricing> {
        if let Some(pricing) = self.models.get(model_slug) {
            return Some(pricing);
        }
        self.models
            .iter()
            .filter(|(key, _)| is_snapshot_of(model_slug, key))
            .max_by_key(|(key, _)| key.len())
            .map(|(_, pricing)| pricing)
    }

    /// Calculate request cost from raw token counts, at the table's row for
    /// `model_slug` ([`lookup`](Self::lookup)), else the shared registry's
    /// ([`builtin_pricing`]). A model neither prices costs `0.0`, which
    /// `Usage::has_known_cost` reads as unknown rather than free, and is
    /// logged once; it used to be priced at Sonnet's rates (gap-ad0d39).
    #[must_use]
    pub fn calculate(&self, model_slug: &str, usage: &Usage) -> f64 {
        let total_tokens = usage.input_tokens
            + usage.output_tokens
            + usage.cache_read_tokens
            + usage.cache_create_tokens;

        let pricing = self
            .lookup(model_slug)
            .cloned()
            .or_else(|| builtin_pricing(model_slug).map(ModelPricing::from));
        let Some(pricing) = pricing else {
            if total_tokens > 0 {
                warn_unpriced_model(model_slug);
            }
            return 0.0;
        };

        (usage.input_tokens as f64 * pricing.input_per_m / 1_000_000.0)
            + (usage.output_tokens as f64 * pricing.output_per_m / 1_000_000.0)
            + (usage.cache_read_tokens as f64 * pricing.cache_read_per_m / 1_000_000.0)
            + (usage.cache_create_tokens as f64 * pricing.cache_write_per_m / 1_000_000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// gap-ad0d39: a model the table lacks is priced from the shared
    /// registry, and one the registry lacks stays unpriced rather than being
    /// priced at Sonnet's rates.
    #[test]
    fn an_unknown_model_is_unpriced_rather_than_priced_as_sonnet() {
        let table = CostTable::default();
        let usage = Usage {
            input_tokens: 1_000_000,
            ..Usage::default()
        };
        assert!(table.calculate("mystery-model", &usage).abs() < 1e-12);
        let opus = table.calculate("claude-opus-4-6-20260101", &usage);
        assert!((opus - 5.00).abs() < 1e-9, "registry-priced opus {opus}");
    }
}
