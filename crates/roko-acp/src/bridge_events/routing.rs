//! Which model an ACP prompt runs on: the cascade router's pick, when the
//! session asks for it, among providers that are healthy and not near their
//! rate limits.
//!
//! An ACP prompt reads the cascade router to pick its model and never trains
//! it: a prompt is a capture, with no check to settle it, and the router
//! learns from settled verdicts on Graph runs (find-e6f156). For the same
//! reason a prompt draws no prompt-experiment arm (find-c4e0f8).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use roko_agent::rate_limit::{ProviderRateLimitSnapshot, ProviderRateLimiter};
use roko_core::agent::{ResolvedModel, resolve_model};
use roko_core::config::schema::RokoConfig;
use roko_learn::{
    model_call_feedback::load_recovered_router, provider_health::ProviderHealthRegistry,
};
use tracing::{info, warn};

use super::cost::acp_routing_context;
use crate::mode::AcpMode;

pub(crate) fn cascade_router_model_slugs(
    roko_config: &RokoConfig,
    resolved_slug: &str,
) -> Vec<String> {
    let mut model_slugs = roko_config.models.keys().cloned().collect::<Vec<_>>();
    if model_slugs.is_empty() {
        model_slugs.push(resolved_slug.to_owned());
    }
    model_slugs.sort();
    model_slugs
}

pub(crate) fn acp_model_providers(
    roko_config: &RokoConfig,
    model_keys: &[String],
) -> HashMap<String, String> {
    let models = roko_config.effective_models();
    model_keys
        .iter()
        .filter_map(|key| {
            models
                .get(key)
                .or_else(|| models.values().find(|profile| profile.slug == *key))
                .map(|profile| (key.clone(), profile.provider.clone()))
        })
        .collect()
}

pub(crate) fn provider_near_rate_limit(snapshot: &ProviderRateLimitSnapshot) -> bool {
    let rpm_pressured = snapshot.rpm_limit > 0
        && snapshot.rpm_used.saturating_mul(5) >= u64::from(snapshot.rpm_limit).saturating_mul(4);
    let tpm_pressured = snapshot.tpm_limit > 0
        && snapshot.tpm_used.saturating_mul(5) >= snapshot.tpm_limit.saturating_mul(4);
    rpm_pressured || tpm_pressured
}

pub(crate) fn rate_aware_model_candidates(
    model_keys: Vec<String>,
    model_providers: &HashMap<String, String>,
    snapshots: &[ProviderRateLimitSnapshot],
) -> (Vec<String>, Vec<String>) {
    let pressured = snapshots
        .iter()
        .filter(|snapshot| provider_near_rate_limit(snapshot))
        .map(|snapshot| snapshot.provider_id.clone())
        .collect::<HashSet<_>>();
    let preferred = model_keys
        .iter()
        .filter(|key| {
            model_providers
                .get(key.as_str())
                .is_none_or(|provider| !pressured.contains(provider))
        })
        .cloned()
        .collect::<Vec<_>>();
    if preferred.is_empty() {
        (model_keys, pressured.into_iter().collect())
    } else {
        (preferred, pressured.into_iter().collect())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AcpCascadeSelection {
    pub(crate) model_key: String,
    pub(crate) stage: String,
}

pub(crate) struct AcpCascadeRequest<'a> {
    pub(crate) workdir: &'a Path,
    pub(crate) roko_config: &'a RokoConfig,
    pub(crate) mode: AcpMode,
    pub(crate) prompt: &'a str,
    pub(crate) effort: &'a str,
    pub(crate) resolved_slug: &'a str,
    pub(crate) model_selection_explicit: bool,
    pub(crate) provider_health: &'a ProviderHealthRegistry,
    pub(crate) rate_limiter: &'a ProviderRateLimiter,
}

pub(crate) fn acp_cascade_selection_enabled() -> bool {
    roko_core::config::env_flag("ROKO_ACP_CASCADE_SELECT")
}

/// Select a model for an ACP session using the cascade router.
///
/// Returns a model key and routing stage when:
/// 1. The `ROKO_ACP_CASCADE_SELECT` switch is on (`1`, `true`, `yes` or `on`,
///    read by `roko_core::config::env_flag`).
/// 2. The cascade router state file exists at `workdir/.roko/learn/cascade-router.json`.
///
/// Returns `None` (leaving model selection to the caller) when the env var is
/// absent, disabled, or the router file does not yet exist (cold start).
pub(crate) fn cascade_select_model(request: AcpCascadeRequest<'_>) -> Option<AcpCascadeSelection> {
    let AcpCascadeRequest {
        workdir,
        roko_config,
        mode,
        prompt,
        effort,
        resolved_slug,
        model_selection_explicit,
        provider_health,
        rate_limiter,
    } = request;
    if model_selection_explicit || !acp_cascade_selection_enabled() {
        return None;
    }

    let router_path = roko_core::layout::RokoLayout::for_project(workdir).cascade_router_path();

    if !router_path.exists() {
        return None;
    }

    let model_slugs = cascade_router_model_slugs(roko_config, resolved_slug);
    let initial_candidate_count = model_slugs.len();
    let model_providers = acp_model_providers(roko_config, &model_slugs);
    let (model_slugs, mut pressured_providers) =
        rate_aware_model_candidates(model_slugs, &model_providers, &rate_limiter.snapshot());
    let rate_candidates_filtered = model_slugs.len() < initial_candidate_count;
    pressured_providers.sort();
    let candidate_providers = model_slugs
        .iter()
        .filter_map(|model| model_providers.get(model))
        .cloned()
        .collect::<HashSet<_>>();
    let mut degraded_providers = candidate_providers
        .iter()
        .filter(|provider| !provider_health.is_healthy(provider))
        .cloned()
        .collect::<Vec<_>>();
    degraded_providers.sort();
    let has_healthy_provider = candidate_providers
        .iter()
        .any(|provider| provider_health.is_healthy(provider));
    // The snapshot first takes what a crashed writer journaled and never
    // saved (bug-8a78e1).
    let router = load_recovered_router(&router_path, model_slugs);
    let ctx = acp_routing_context(mode, prompt, effort, workdir);
    let cascade_model =
        router.route_with_health_scored(&ctx, provider_health, &model_providers, None, None);
    if rate_candidates_filtered {
        info!(
            selected_model = %cascade_model.primary.slug,
            providers = ?pressured_providers,
            reason = "RPM/TPM utilization at or above 80%",
            "ACP adaptive routing deprioritized rate-pressured providers"
        );
    } else if !pressured_providers.is_empty() {
        warn!(
            selected_model = %cascade_model.primary.slug,
            providers = ?pressured_providers,
            reason = "all ACP candidates are near RPM/TPM limits",
            "ACP adaptive routing retained least-bad rate-pressured candidates"
        );
    }
    if !degraded_providers.is_empty() && has_healthy_provider {
        info!(
            selected_model = %cascade_model.primary.slug,
            providers = ?degraded_providers,
            reason = "canonical provider circuit health",
            "ACP adaptive routing deprioritized degraded providers"
        );
    } else if !degraded_providers.is_empty() {
        warn!(
            selected_model = %cascade_model.primary.slug,
            providers = ?degraded_providers,
            reason = "all ACP candidates have open provider circuits",
            "ACP adaptive routing retained least-bad degraded candidates"
        );
    }
    Some(AcpCascadeSelection {
        model_key: cascade_model.primary.slug,
        stage: cascade_model.stage.label().to_owned(),
    })
}

pub(crate) fn resolve_acp_dispatch_model(
    roko_config: &RokoConfig,
    requested_model_key: &str,
    cascade_selection: Option<AcpCascadeSelection>,
) -> (ResolvedModel, String, Option<AcpCascadeSelection>) {
    let requested = resolve_model(roko_config, requested_model_key);
    let requested_dispatch_key = requested.model_key.clone();
    let Some(selection) = cascade_selection else {
        return (requested, requested_dispatch_key, None);
    };

    let selected = resolve_model(roko_config, &selection.model_key);
    if selected.profile.is_none() {
        warn!(
            requested_model = requested_model_key,
            selected_model = %selection.model_key,
            stage = %selection.stage,
            "cascade router selected an unconfigured ACP model; retaining requested model"
        );
        return (requested, requested_dispatch_key, None);
    }

    let dispatch_model_key = selected.model_key.clone();
    (selected, dispatch_model_key, Some(selection))
}
