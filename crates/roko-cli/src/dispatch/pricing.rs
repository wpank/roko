//! What a call's usage costs, priced the one way every reader of roko's cost
//! records expects (backlog 2114, decision 2113): the provider's reported cost,
//! else the dated price snapshot's row for the model, else the model's profile
//! in roko.toml, else roko's built-in registry rates, else unknown. An unknown
//! cost stays 0 and is marked unpriced, never recorded as free.
//!
//! Graph attempts and helper calls ([`super::provider`]), direct agent calls
//! (`agent_exec`), plan writing and research price their cost rows here, and
//! [`api_equiv`] gives what a call is worth at API rates when a subscription
//! paid for it.

use std::path::Path;
use std::sync::Arc;

use roko_agent::AgentResult;
use roko_core::config::schema::ModelProfile;
use roko_core::pricing_snapshot::{PriceSnapshot, PricingConfig, TokenCounts};

use super::provider::{ProviderDispatchSpec, runs_own_tools};

/// The dated price snapshot that calls in `workspace_root` are priced from
/// (backlog 2114): the one decision 2113 picks, `[pricing] snapshot` else the
/// newest in `config/prices/` else the copy built into the binary. Loaded
/// once per process and workspace. `None`, with a warning, when it cannot be
/// read: calls are then priced from roko.toml and the built-in rates.
pub(crate) fn pricing_snapshot(
    pricing: &PricingConfig,
    workspace_root: &Path,
) -> Option<Arc<PriceSnapshot>> {
    PriceSnapshot::shared(pricing, workspace_root)
}

/// Which rates priced a call's usage (backlog 2114).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallPricing {
    /// The provider reported the cost: no rate applied.
    Reported,
    /// The model's row in the dated price snapshot the caller passed, whose
    /// id the cost records carry.
    Snapshot,
    /// The model's profile in roko.toml.
    Profile,
    /// roko's built-in registry rates.
    Registry,
    /// No rate: the cost stays unknown.
    Unpriced,
}

/// `usage` in a price snapshot's token classes. Cache writes count at the
/// 5-minute TTL, the API default; reasoning is inside the output.
pub(crate) fn usage_token_counts(usage: &roko_core::Usage) -> TokenCounts {
    TokenCounts {
        input: u64::from(usage.input_tokens),
        cache_read: u64::from(usage.cache_read_tokens),
        cache_write_5m: u64::from(usage.cache_create_tokens),
        cache_write_1h: 0,
        output: u64::from(usage.output_tokens),
        reasoning: u64::from(usage.reasoning_tokens),
    }
}

/// [`price_target_usage`] for a dispatch result and its target.
pub(super) fn fill_cost_from_profile(
    result: &mut AgentResult,
    target: &ProviderDispatchSpec,
    snapshot: Option<&PriceSnapshot>,
) {
    price_target_usage(&mut result.usage, target, snapshot);
}

/// Price `usage` of a call to `target` ([`fill_usage_cost_from_pricing`]),
/// the dated `snapshot` first (decision 2113). An agent roko's own tool loop
/// runs reports tokens and no dollar amount, so the cost it carries is the
/// loop's estimate from the model's profile: the snapshot's row prices it
/// instead when there is one (find-c3da60). The profile is priced as the
/// target's provider bills it ([`ModelProfile::with_provider_cache_rate`]).
pub(crate) fn price_target_usage(
    usage: &mut roko_core::Usage,
    target: &ProviderDispatchSpec,
    snapshot: Option<&PriceSnapshot>,
) -> CallPricing {
    if !runs_own_tools(target)
        && snapshot.is_some_and(|snapshot| snapshot.row(&target.model_slug).is_some())
    {
        usage.cost_usd = 0.0;
    }
    let profile = target
        .model_profile
        .clone()
        .map(|profile| match &target.provider_config {
            Some(provider) => profile.with_provider_cache_rate(provider),
            None => profile,
        });
    fill_usage_cost_from_pricing(usage, snapshot, profile.as_ref(), &target.model_slug)
}

/// Back-fill `usage.cost_usd` when the provider did not report a dollar
/// amount (backlog 2114): at the dated price `snapshot`'s row for
/// `model_slug` first, else the model profile's per-million prices, else the
/// shared registry rates for known slugs (glm-5.1, kimi-k2.5, sonar, gpt-5.x,
/// codex, …), so token-bearing usage is not silently recorded as $0.00. A
/// model none of them prices stays at 0.0, which `Usage::has_known_cost`
/// reports as unknown rather than free. Returns which rates priced the call.
pub(crate) fn fill_usage_cost_from_pricing(
    usage: &mut roko_core::Usage,
    snapshot: Option<&PriceSnapshot>,
    profile: Option<&ModelProfile>,
    model_slug: &str,
) -> CallPricing {
    if usage.cost_usd.abs() > f32::EPSILON {
        return CallPricing::Reported;
    }
    if let Some(snapshot) = snapshot
        && let Some(priced) = snapshot.price(model_slug, &usage_token_counts(usage))
    {
        usage.cost_usd = priced.api_equiv_usd as f32;
        return CallPricing::Snapshot;
    }
    let profile = profile.filter(|profile| {
        profile.cost_input_per_m.is_some() && profile.cost_output_per_m.is_some()
    });
    if let Some(profile) = profile {
        usage.fill_cost_from_pricing(
            profile.cost_input_per_m,
            profile.cost_output_per_m,
            profile.cost_cache_read_per_m,
            profile.cost_cache_write_per_m,
        );
        if usage.cost_usd.abs() > f32::EPSILON {
            return CallPricing::Profile;
        }
    }
    if let Some(pricing) = roko_core::config::model_registry::builtin_pricing(model_slug) {
        usage.fill_cost_from_pricing(
            Some(pricing.input_per_m),
            Some(pricing.output_per_m),
            Some(pricing.cache_read_per_m),
            Some(pricing.cache_write_per_m),
        );
        return CallPricing::Registry;
    }
    // A profile priced at 0/0 is free, and still a rate (backlog 2109).
    if profile.is_some() {
        CallPricing::Profile
    } else {
        CallPricing::Unpriced
    }
}

/// Whether roko has a rate for `model_slug`, as
/// [`fill_usage_cost_from_pricing`] applies one: the price snapshot's row,
/// the profile's per-million prices, or the model's built-in pricing. A rate
/// of 0 is free, and still a rate (backlog 2109).
pub(crate) use roko_core::config::model_registry::model_has_price;

/// Whether a call's `usage` is priced, for its cost row (backlog 2109): its
/// cost is known, or roko has a rate for the model, which prices even a
/// free call. An unpriced call's `cost_usd` of 0 is unknown, not free.
pub(crate) fn usage_is_priced(
    usage: &roko_core::Usage,
    snapshot: Option<&PriceSnapshot>,
    profile: Option<&ModelProfile>,
    model_slug: &str,
) -> bool {
    usage.has_known_cost() || model_has_price(snapshot, profile, model_slug)
}

/// What the call of `result` to `model_slug` costs at API rates, with the id of the price
/// snapshot that priced it (S01 §4.4, gap-546e8a), as an attempt's verdict prices its own: the
/// agent's figure when it priced its tokens at the run's `snapshot` itself (a CLI agent,
/// backlog 6105), else its usage at the snapshot's row for `model_slug`. `None` when neither
/// prices the call, or the run has no snapshot. Graph helper calls and plan authoring's calls
/// (gap-d10a97) price their cost rows with it.
pub(crate) fn api_equiv(
    result: &AgentResult,
    snapshot: Option<&PriceSnapshot>,
    model_slug: &str,
) -> Option<(f64, String)> {
    let snapshot = snapshot?;
    let agent_priced = result
        .usage_obs
        .as_ref()
        .filter(|observation| observation.price_snapshot_id.as_deref() == Some(snapshot.id()));
    let usd = match agent_priced {
        Some(observation) => observation.api_equiv_usd?,
        None => {
            let tokens = usage_token_counts(&result.usage);
            snapshot.price(model_slug, &tokens)?.api_equiv_usd
        }
    };
    Some((usd, snapshot.id().to_string()))
}

/// What `usage` would have cost with no prompt caching, priced like
/// [`fill_usage_cost_from_pricing`]: the price snapshot's input and output
/// rates, else the profile's, else the model's built-in pricing. `None` when
/// none prices the model (gap-7a8474).
pub(crate) fn usage_cost_without_cache(
    usage: &roko_core::Usage,
    snapshot: Option<&PriceSnapshot>,
    profile: Option<&ModelProfile>,
    model_slug: &str,
) -> Option<f64> {
    if let Some(row) = snapshot.and_then(|snapshot| snapshot.row(model_slug)) {
        return Some(usage.cost_without_cache(row.input, row.output));
    }
    if let Some((input, output)) =
        profile.and_then(|profile| profile.cost_input_per_m.zip(profile.cost_output_per_m))
    {
        return Some(usage.cost_without_cache(input, output));
    }
    let pricing = roko_core::config::model_registry::builtin_pricing(model_slug)?;
    Some(usage.cost_without_cache(pricing.input_per_m, pricing.output_per_m))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::provider::ProviderRuntime;
    use roko_core::agent::ProviderKind;
    use roko_core::config::schema::ProviderConfig;
    use roko_core::{Body, Kind, Signal};

    fn cost_test_target(model_slug: &str, profile: Option<ModelProfile>) -> ProviderDispatchSpec {
        ProviderDispatchSpec {
            model_key: model_slug.to_string(),
            model_slug: model_slug.to_string(),
            provider_id: "test".to_string(),
            provider_kind: ProviderKind::OpenAiCompat,
            model_profile: profile,
            provider_config: None,
            runtime: ProviderRuntime::AgentResultBridge {
                provider_kind: ProviderKind::OpenAiCompat,
            },
        }
    }

    #[test]
    fn fill_cost_falls_back_to_registry_pricing_for_known_slug() {
        // No profile at all (or a profile without cost fields): known slugs
        // still get priced from the shared registry instead of staying $0.
        let target = cost_test_target("glm-5.1", None);
        let mut result = AgentResult::ok(
            Signal::builder(Kind::AgentOutput)
                .body(Body::text("done"))
                .build(),
        );
        result.usage.input_tokens = 1_000_000;
        result.usage.output_tokens = 1_000_000;

        fill_cost_from_profile(&mut result, &target, None);

        // glm-5.1 registry rates: $1.40/M input + $4.40/M output.
        assert!(
            (f64::from(result.usage.cost_usd) - 5.80).abs() < 1e-6,
            "registry-priced cost, got {}",
            result.usage.cost_usd
        );
        assert!(result.usage.has_known_cost());
    }

    #[test]
    fn fill_cost_leaves_unknown_slug_zero_and_marked_unknown() {
        let target = cost_test_target("totally-unknown-llm-9000", None);
        let mut result = AgentResult::ok(
            Signal::builder(Kind::AgentOutput)
                .body(Body::text("done"))
                .build(),
        );
        result.usage.input_tokens = 1_000;

        fill_cost_from_profile(&mut result, &target, None);

        // Unknown model: cost stays 0.0 and reports as unknown, not free.
        assert!(result.usage.cost_usd.abs() <= f32::EPSILON);
        assert!(!result.usage.has_known_cost());
    }

    #[test]
    fn fill_cost_profile_pricing_wins_over_registry() {
        let profile = ModelProfile {
            provider: "zai".to_string(),
            slug: "glm-5.1".to_string(),
            cost_input_per_m: Some(9.0),
            cost_output_per_m: Some(9.0),
            ..ModelProfile::default()
        };
        let target = cost_test_target("glm-5.1", Some(profile));
        let mut result = AgentResult::ok(
            Signal::builder(Kind::AgentOutput)
                .body(Body::text("done"))
                .build(),
        );
        result.usage.input_tokens = 1_000_000;
        result.usage.output_tokens = 1_000_000;

        fill_cost_from_profile(&mut result, &target, None);

        // Configured profile rates ($9/$9) beat the registry ($1.40/$4.40).
        assert!(
            (f64::from(result.usage.cost_usd) - 18.0).abs() < 1e-6,
            "profile-priced cost, got {}",
            result.usage.cost_usd
        );
    }

    /// find-c3da60: a Cerebras model priced in roko.toml without a cache-read
    /// rate pays its input rate for cache reads, which Cerebras bills in full,
    /// not a tenth of it; a call of an agent roko's own tool loop runs is
    /// priced at the dated snapshot's row, not at the cost the loop estimated
    /// from the model's profile (decision 2113); and a CLI agent's own cost
    /// stands.
    #[test]
    fn cerebras_cache_reads_cost_the_input_rate() {
        let snapshot = PriceSnapshot::from_toml(
            include_str!("../../../../config/prices/2026-09-28.toml"),
            "config/prices/2026-09-28.toml",
        )
        .expect("the 2026-09-28 snapshot");
        let cerebras = ProviderConfig {
            kind: ProviderKind::OpenAiCompat,
            base_url: Some("https://api.cerebras.ai/v1".to_string()),
            ..ProviderConfig::default()
        };
        let target = |slug: &str| {
            let profile = ModelProfile {
                provider: "cerebras".to_string(),
                slug: slug.to_string(),
                cost_input_per_m: Some(0.65),
                cost_output_per_m: Some(1.0),
                ..ModelProfile::default()
            };
            ProviderDispatchSpec {
                provider_config: Some(cerebras.clone()),
                ..cost_test_target(slug, Some(profile))
            }
        };
        let cached = || roko_core::Usage {
            cache_read_tokens: 1_000_000,
            ..roko_core::Usage::zero()
        };

        let mut usage = cached();
        let pricing = price_target_usage(&mut usage, &target("llama-4-scout"), Some(&snapshot));
        assert_eq!(pricing, CallPricing::Profile);
        let cost = f64::from(usage.cost_usd);
        assert!((cost - 0.65).abs() < 1e-6, "{cost}");

        // What the loop priced at the profile's rates gives way to the row.
        let mut usage = cached();
        usage.cost_usd = 0.065;
        let pricing = price_target_usage(&mut usage, &target("gpt-oss-120b"), Some(&snapshot));
        assert_eq!(pricing, CallPricing::Snapshot);
        let cost = f64::from(usage.cost_usd);
        assert!((cost - 0.35).abs() < 1e-6, "{cost}");

        let mut cli = target("gpt-oss-120b");
        cli.runtime = ProviderRuntime::AgentResultBridge {
            provider_kind: ProviderKind::ClaudeCli,
        };
        let mut usage = cached();
        usage.cost_usd = 0.5;
        let pricing = price_target_usage(&mut usage, &cli, Some(&snapshot));
        assert_eq!(pricing, CallPricing::Reported);
        assert!((f64::from(usage.cost_usd) - 0.5).abs() < 1e-6);
    }

    /// backlog 2114: a call to a model the dated price snapshot lists is
    /// priced at the snapshot's rates, even when roko.toml prices it
    /// otherwise; a model the snapshot lacks falls back to its profile.
    #[test]
    fn plan_run_prices_from_the_dated_snapshot() {
        // Named, not the built-in copy, which a newer snapshot replaces.
        let snapshot = PriceSnapshot::from_toml(
            include_str!("../../../../config/prices/2026-09-28.toml"),
            "config/prices/2026-09-28.toml",
        )
        .expect("the 2026-09-28 snapshot");
        let profile = |slug: &str| ModelProfile {
            provider: "cerebras".to_string(),
            slug: slug.to_string(),
            cost_input_per_m: Some(0.5),
            cost_output_per_m: Some(1.5),
            ..ModelProfile::default()
        };
        let million = |usage: &mut roko_core::Usage| {
            usage.input_tokens = 1_000_000;
            usage.output_tokens = 1_000_000;
        };

        let mut usage = roko_core::Usage::zero();
        million(&mut usage);
        let gpt_oss = profile("gpt-oss-120b");
        let pricing = fill_usage_cost_from_pricing(
            &mut usage,
            Some(&snapshot),
            Some(&gpt_oss),
            "gpt-oss-120b",
        );
        assert_eq!(pricing, CallPricing::Snapshot);
        assert_eq!(snapshot.id(), "prices-2026-09-28");
        // 0.35 in + 0.75 out, not the profile's 0.5 + 1.5.
        let cost = f64::from(usage.cost_usd);
        assert!((cost - 1.10).abs() < 1e-6, "{cost}");
        assert!(model_has_price(Some(&snapshot), None, "gpt-oss-120b"));
        let uncached =
            usage_cost_without_cache(&usage, Some(&snapshot), Some(&gpt_oss), "gpt-oss-120b");
        assert!(uncached.is_some_and(|uncached| (uncached - 1.10).abs() < 1e-9));

        let mut usage = roko_core::Usage::zero();
        million(&mut usage);
        let unlisted = profile("qwen-3.8-27b");
        let pricing = fill_usage_cost_from_pricing(
            &mut usage,
            Some(&snapshot),
            Some(&unlisted),
            "qwen-3.8-27b",
        );
        assert_eq!(
            pricing,
            CallPricing::Profile,
            "no snapshot row, so no snapshot id"
        );
        assert!(snapshot.row("qwen-3.8-27b").is_none());
        let cost = f64::from(usage.cost_usd);
        assert!((cost - 2.0).abs() < 1e-6, "{cost}");

        let mut reported = roko_core::Usage::zero();
        million(&mut reported);
        reported.cost_usd = 0.25;
        let pricing =
            fill_usage_cost_from_pricing(&mut reported, Some(&snapshot), None, "gpt-oss-120b");
        assert_eq!(pricing, CallPricing::Reported, "a reported cost stands");
        assert!((f64::from(reported.cost_usd) - 0.25).abs() < 1e-6);
    }

    /// bug-1c0a66: the rates `/api/models` serves (`effective_rates`) price a
    /// call, cache reads included, at what dispatch charges for it: from a
    /// snapshot row, from a profile with a cache-read rate and without one,
    /// from a profile that charges nothing, with a built-in price and
    /// without one, and from built-in pricing.
    #[test]
    fn effective_rates_price_calls_as_dispatch_does() {
        let snapshot = PriceSnapshot::from_toml(
            include_str!("../../../../config/prices/2026-09-28.toml"),
            "config/prices/2026-09-28.toml",
        )
        .expect("the 2026-09-28 snapshot");
        let profile =
            |slug: &str, prices: Option<(f64, f64)>, cache_read: Option<f64>| ModelProfile {
                provider: "openai".to_string(),
                slug: slug.to_string(),
                cost_input_per_m: prices.map(|(input, _)| input),
                cost_output_per_m: prices.map(|(_, output)| output),
                cost_cache_read_per_m: cache_read,
                ..ModelProfile::default()
            };
        let cases = [
            (
                Some(&snapshot),
                profile("glm-4.7", Some((9.0, 9.0)), None),
                "snapshot",
            ),
            (
                None,
                profile("my-own-model", Some((1.0, 2.0)), None),
                "profile",
            ),
            (
                None,
                profile("my-own-model", Some((1.0, 2.0)), Some(0.5)),
                "profile",
            ),
            (
                None,
                profile("claude-sonnet-4-6", Some((0.0, 0.0)), None),
                "builtin",
            ),
            (
                None,
                profile("my-local-model", Some((0.0, 0.0)), None),
                "profile",
            ),
            (None, profile("claude-sonnet-4-6", None, None), "builtin"),
        ];
        for (snapshot, profile, source) in cases {
            let rates = roko_core::config::model_registry::effective_rates(
                snapshot,
                Some(&profile),
                &profile.slug,
            )
            .expect("rates");
            assert_eq!(rates.source.as_str(), source, "{}", profile.slug);
            let mut usage = roko_core::Usage::zero();
            usage.input_tokens = 20_000;
            usage.output_tokens = 4_000;
            usage.cache_read_tokens = 300_000;
            fill_usage_cost_from_pricing(&mut usage, snapshot, Some(&profile), &profile.slug);
            let served = [
                (20_000.0, rates.input_per_m),
                (4_000.0, rates.output_per_m),
                (300_000.0, rates.cache_read_per_m),
            ]
            .iter()
            .map(|(tokens, rate)| tokens * rate)
            .sum::<f64>()
                / 1_000_000.0;
            let charged = f64::from(usage.cost_usd);
            assert!(
                (charged - served).abs() < 1e-6,
                "{}: dispatch charged {charged}, the rates say {served}",
                profile.slug
            );
        }
    }

    /// backlog 2114 (decision 2113): calls are priced from the newest
    /// snapshot in the workspace's `config/prices/`, else the built-in copy,
    /// loaded once per workspace.
    #[test]
    fn pricing_snapshot_is_the_workspaces_newest_loaded_once() {
        let empty = tempfile::tempdir().expect("tempdir");
        let pricing = PricingConfig::default();
        let builtin = pricing_snapshot(&pricing, empty.path()).expect("the built-in copy");
        assert_eq!(
            builtin.id(),
            roko_core::pricing_snapshot::BUILTIN_SNAPSHOT_ID
        );

        let workspace = tempfile::tempdir().expect("tempdir");
        let prices = workspace.path().join("config/prices");
        std::fs::create_dir_all(&prices).expect("prices dir");
        let newer = include_str!("../../../../config/prices/2026-09-28.toml")
            .replace("id = \"prices-2026-09-28\"", "id = \"prices-2026-10-01\"");
        std::fs::write(prices.join("2026-10-01.toml"), newer).expect("write the snapshot");
        let first = pricing_snapshot(&pricing, workspace.path()).expect("the newest snapshot");
        assert_eq!(first.id(), "prices-2026-10-01");
        let again = pricing_snapshot(&pricing, workspace.path()).expect("the newest snapshot");
        assert!(Arc::ptr_eq(&first, &again), "loaded once");
    }
}
