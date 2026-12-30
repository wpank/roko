//! `roko config validate`, roko's one config health check, and
//! [`check_config_text`], its offline part, which every writer of
//! `roko.toml` runs before it writes.
//!
//! The check runs in phases (TOML syntax, known config paths, no secret in a
//! file agents read, the schema, the core loader's invariants), stopping at
//! the first that fails, then the semantic checks: provider and model
//! references, unset API key variables and the settings `plan run` ignores.
//! Only the probes of the providers' base URLs need the network, and they
//! only warn: `--quick` leaves them out.

use crate::config::{ConfigPaths, resolve_paths};
use anyhow::{Context as _, Result, anyhow};
use roko_core::agent::ProviderKind;
use roko_core::config::schema::{CURRENT_CONFIG_VERSION, CURRENT_SCHEMA_VERSION, RokoConfig};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const VALIDATION_REACHABILITY_TIMEOUT_SECS: u64 = 2;

/// What `roko config validate` found in a `roko.toml`: under `--json`, the
/// report every `validate` command prints, `{"valid", "path", "errors",
/// "warnings"}`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ConfigValidation {
    /// Whether the file passes: no phase failed, and the semantic phase
    /// found no error. Warnings do not fail it.
    pub valid: bool,
    /// The file checked.
    pub path: String,
    /// What fails it: the failed phase's errors, or the semantic errors.
    pub errors: Vec<String>,
    /// The warnings of the semantic phase, the settings `plan run` ignores
    /// included, as the text's `Result:` line counts them.
    pub warnings: Vec<String>,
}

/// `roko config validate`: check the active `roko.toml`
/// ([`validate_config`]) and print the report, as text line by line or,
/// with `json`, as a [`ConfigValidation`] at the end. Returns the exit code:
/// 0 when the file is valid, 1 when it is not. A file that cannot be found
/// or read is an error.
pub async fn cmd_validate(workdir: &Path, quick: bool, json: bool) -> Result<i32> {
    let validation = validate_config(workdir, quick, !json).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&validation)?);
    }
    Ok(if validation.valid {
        crate::exit_codes::EXIT_SUCCESS
    } else {
        crate::exit_codes::EXIT_FAILURE
    })
}

/// Where the phase report goes: printed line by line as the check runs, or
/// left out when the caller prints the [`ConfigValidation`] instead.
struct PhaseReport {
    print: bool,
}

impl PhaseReport {
    fn line(&self, line: impl std::fmt::Display) {
        if self.print {
            println!("{line}");
        }
    }

    fn phase(&self, label: &str, ok: bool) {
        let symbol = if ok { "✓" } else { "✗" };
        self.line(format_args!("{label:.<32} {symbol}"));
    }

    /// A phase that failed: its errors, and the result line.
    fn failed(&self, label: &str, path: &Path, errors: Vec<String>) -> ConfigValidation {
        self.phase(label, false);
        for error in &errors {
            self.line(format_args!("  ✗ {error}"));
        }
        self.line("");
        if errors.len() == 1 {
            self.line("Result: 0 warnings, 1 error");
        } else {
            self.line(format_args!("Result: 0 warnings, {} errors", errors.len()));
        }
        ConfigValidation {
            valid: false,
            path: path.display().to_string(),
            errors,
            warnings: Vec::new(),
        }
    }

    fn warning_section(&self, label: &str, warnings: &[String]) {
        if warnings.is_empty() {
            return;
        }
        self.line(format_args!("  {label}:"));
        for warning in warnings {
            self.line(format_args!("    ⚠ {warning}"));
        }
    }

    fn semantic_result(&self, label: &str, errors: &[String]) {
        if errors.is_empty() {
            self.line(format_args!("  ✓ {label}"));
            return;
        }
        for error in errors {
            self.line(format_args!("  ✗ {error}"));
        }
    }
}

/// Validate the active `roko.toml` in phases: syntax, config paths, secrets,
/// schema, the core loader's invariants, and semantics, which include the
/// settings `plan run` ignores. It is roko's one config health check
/// (find-026cb8): `roko config doctor` and `roko config providers validate`
/// run it too. `quick` leaves out the network probes of the providers' base
/// URLs, the only part that is not offline. With `print`, each phase's
/// report is printed as it ends.
pub async fn validate_config(workdir: &Path, quick: bool, print: bool) -> Result<ConfigValidation> {
    let out = PhaseReport { print };
    let paths = resolve_paths(workdir);
    let config_path = validate_config_path(&paths, workdir)?;
    let text = match fs::read_to_string(&config_path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(anyhow!("config file not found: {}", config_path.display()));
        }
        Err(e) => {
            return Err(
                anyhow::Error::new(e).context(format!("read config {}", config_path.display()))
            );
        }
    };

    let parsed_value = match toml::from_str::<toml::Value>(&text) {
        Ok(v) => v,
        Err(err) => {
            return Ok(out.failed("Phase 1: TOML syntax", &config_path, vec![err.to_string()]));
        }
    };
    out.phase("Phase 1: TOML syntax", true);

    // Phase 1b: validate all TOML paths against the RokoConfig schema.
    // Unknown paths are errors in `roko config validate`.
    let path_diagnostics = roko_core::config::loader::validate_known_config_paths(&parsed_value);
    if !path_diagnostics.is_empty() {
        let errors = path_diagnostics
            .iter()
            .map(|diag| format!("{}: {}", config_path.display(), diag.message))
            .collect();
        return Ok(out.failed("Phase 1b: Config path validation", &config_path, errors));
    }
    out.phase("Phase 1b: Config path validation", true);

    // Phase 1c: the loader refuses a config file agents can read while it
    // holds a secret, so validation does too.
    let secrets = roko_core::config::loader::refuse_readable_secrets(&config_path, &parsed_value);
    if let Err(err) = secrets {
        return Ok(out.failed("Phase 1c: Secrets", &config_path, vec![err.to_string()]));
    }
    out.phase("Phase 1c: Secrets", true);

    let config = match toml::from_str::<RokoConfig>(&text) {
        Ok(config) => config,
        Err(err) => {
            return Ok(out.failed(
                "Phase 2: Schema validation",
                &config_path,
                vec![err.to_string()],
            ));
        }
    };
    out.phase("Phase 2: Schema validation", true);

    // Phase 2b: the core loader, which every command loads roko.toml
    // through. It merges the global config and env overrides and then
    // enforces the cross-section invariants (budget ceilings, model ->
    // provider references), so a file it rejects must fail here too.
    let effective = match load_like_commands(&config_path, config.clone()) {
        Ok(effective) => effective,
        Err(err) => {
            return Ok(out.failed(
                "Phase 2b: Loader invariants",
                &config_path,
                vec![format!("{err:#}")],
            ));
        }
    };
    out.phase("Phase 2b: Loader invariants", true);
    out.line(format_args!(
        "  {}: config_version {} (roko reads up to {CURRENT_CONFIG_VERSION}), schema_version {} \
         (up to {CURRENT_SCHEMA_VERSION}); with the global config, {} providers and {} models",
        config_path.display(),
        config.config_version,
        config.schema_version,
        effective.effective_providers().len(),
        effective.effective_models().len(),
    ));

    let client = if quick {
        None
    } else {
        Some(
            reqwest::Client::builder()
                .user_agent("roko-cli/0.1")
                .timeout(Duration::from_secs(VALIDATION_REACHABILITY_TIMEOUT_SECS))
                .build()
                .context("build validation HTTP client")?,
        )
    };
    let mut report = semantic_validate_config(&config, client.as_ref()).await;
    if let Some(warning) = legacy_layout_warning(&config) {
        report.schema_warnings.push(warning);
    }
    report.schema_warnings.extend(loader_warnings(&effective));
    report.ignored_settings = crate::graph_task_dispatch::graph_engine_inert_settings(&config)
        .iter()
        .map(|setting| {
            format!(
                "{}: set, but no effect on `plan run` ({})",
                setting.key, setting.reason
            )
        })
        .collect();

    if quick {
        out.line("Phase 3: Semantic validation (offline: no provider is probed):");
    } else {
        out.line("Phase 3: Semantic validation:");
    }
    out.warning_section("Schema warnings", &report.schema_warnings);
    out.warning_section("Field warnings", &report.field_warnings);
    out.warning_section("Migration warnings", &report.migration_warnings);
    out.warning_section("Settings `plan run` ignores", &report.ignored_settings);
    out.semantic_result("API key env vars are set", &report.api_key_errors);

    out.line("");
    out.line(format_args!(
        "Summary: schema {} warnings, field {} warnings, migration {} warnings, {} ignored \
         settings, {} errors",
        report.schema_warning_count(),
        report.field_warning_count(),
        report.migration_warning_count(),
        report.ignored_settings.len(),
        report.error_count()
    ));
    out.line(format_args!(
        "Result: {} warnings, {} errors",
        report.warning_count(),
        report.error_count()
    ));

    Ok(ConfigValidation {
        valid: report.error_count() == 0,
        path: config_path.display().to_string(),
        warnings: report
            .schema_warnings
            .iter()
            .chain(&report.field_warnings)
            .chain(&report.migration_warnings)
            .chain(&report.ignored_settings)
            .cloned()
            .collect(),
        errors: report.api_key_errors,
    })
}

/// Check prospective `roko.toml` text before a command writes it to `path`.
///
/// Runs every offline check of [`cmd_validate`]: TOML syntax, no secret in a
/// file agents can read, known config paths, the schema, the core loader
/// (global config merge, env overrides and its cross-section invariants) and
/// the provider/model semantic errors. Only the network probes, which can
/// only warn, are left out. Text that passes loads in every command and
/// passes `roko config validate`.
pub fn check_config_text(path: &Path, text: &str) -> Result<()> {
    let value = toml::from_str::<toml::Value>(text).context("invalid TOML")?;
    roko_core::config::loader::refuse_readable_secrets(path, &value)?;
    let unknown_paths = roko_core::config::loader::validate_known_config_paths(&value);
    if !unknown_paths.is_empty() {
        let messages = unknown_paths
            .iter()
            .map(|diag| diag.message.as_str())
            .collect::<Vec<_>>();
        return Err(anyhow!("unknown config paths: {}", messages.join("; ")));
    }
    let config = toml::from_str::<RokoConfig>(text).context("config does not match the schema")?;
    let errors = semantic_errors(&config);
    load_like_commands(path, config)?;
    if !errors.is_empty() {
        return Err(anyhow!(errors.join("; ")));
    }
    Ok(())
}

#[derive(Debug, Default)]
struct SemanticValidationReport {
    schema_warnings: Vec<String>,
    field_warnings: Vec<String>,
    migration_warnings: Vec<String>,
    /// Settings set to a non-default value that `plan run` never reads.
    ignored_settings: Vec<String>,
    api_key_errors: Vec<String>,
}

impl SemanticValidationReport {
    fn error_count(&self) -> usize {
        self.api_key_errors.len()
    }

    fn schema_warning_count(&self) -> usize {
        self.schema_warnings.len()
    }

    fn field_warning_count(&self) -> usize {
        self.field_warnings.len()
    }

    fn migration_warning_count(&self) -> usize {
        self.migration_warnings.len()
    }

    fn warning_count(&self) -> usize {
        self.schema_warnings.len()
            + self.field_warnings.len()
            + self.migration_warnings.len()
            + self.ignored_settings.len()
    }
}

/// The `roko.toml` that `config validate` and `config migrate` work on: the
/// project's, else one in `workdir`.
pub(super) fn validate_config_path(paths: &ConfigPaths, workdir: &Path) -> Result<PathBuf> {
    if let Some(path) = &paths.project {
        return Ok(path.clone());
    }

    let direct = workdir.join("roko.toml");
    if direct.is_file() {
        return Ok(direct);
    }

    Err(anyhow!("no roko.toml found to validate"))
}

fn legacy_layout_warning(config: &RokoConfig) -> Option<String> {
    // Only warn for genuinely legacy (v0/v1) configs.  A config_version >= 2
    // config with an empty [providers] table is perfectly valid — the user may
    // rely on CLI-based agents or env-var providers.
    if config.config_version <= 1 {
        if !config.providers.is_empty() {
            return Some(
                "roko.toml uses config version 1; run `roko config migrate` to upgrade".to_string(),
            );
        }
        return Some(
            "roko.toml uses config version 1 (no [providers] section)\n  hint: run `roko config migrate` to upgrade"
                .to_string(),
        );
    }

    None
}

/// Resolve a parsed `roko.toml` the way every command loads it: global config
/// merge, env overrides, interpolation, file secrets and the loader's
/// cross-section invariants.
fn load_like_commands(path: &Path, config: RokoConfig) -> Result<RokoConfig> {
    let effective = roko_core::config::loader::resolve_config_source(
        config,
        path,
        &roko_core::config::loader::LoadOptions::default(),
    )
    .map_err(|err| anyhow!("{err}"))?;
    // Commands then build their CLI config from it (`load_resolved_config`),
    // which validates the dream schedule and the daimon strategy space.
    crate::config::Config::from_roko_config(&effective)?;
    Ok(effective)
}

/// The invariant warnings the loader logs for a resolved config.
fn loader_warnings(config: &RokoConfig) -> Vec<String> {
    roko_core::config::validate_invariants(config)
        .into_iter()
        .filter(|result| result.severity == roko_core::config::InvariantSeverity::Warning)
        .map(|result| format!("{} (invariant {})", result.message, result.invariant_id))
        .collect()
}

/// The errors of the semantic phase of `roko config validate`.
///
/// They need no network access; the reachability probes only ever warn.
fn semantic_errors(config: &RokoConfig) -> Vec<String> {
    let mut providers = config.providers.iter().collect::<Vec<_>>();
    providers.sort_by(|a, b| a.0.cmp(b.0));
    let mut errors = providers
        .into_iter()
        .filter(|(_, provider)| {
            provider
                .api_key_env
                .as_deref()
                .is_some_and(|env_name| env_name.trim().is_empty())
        })
        .map(|(name, _)| format!("Provider '{name}' has an empty api_key_env value"))
        .collect::<Vec<_>>();
    errors.extend(
        roko_core::config::validate_provider_semantics(config)
            .into_iter()
            .filter(|finding| finding.severity == roko_core::config::InvariantSeverity::Error)
            .map(|finding| format!("[{}] {}", finding.code, finding.message)),
    );
    errors
}

/// The semantic phase of [`cmd_validate`]. Without a `client` it probes no
/// provider's base URL, and needs no network.
async fn semantic_validate_config(
    config: &RokoConfig,
    client: Option<&reqwest::Client>,
) -> SemanticValidationReport {
    let mut report = SemanticValidationReport::default();
    // Use effective_providers for model-reference validation (includes synthesized),
    // but iterate config.providers for base_url reachability probes (synthesized
    // providers have hardcoded URLs that shouldn't be probed).
    let providers = config.effective_providers();
    let models = config.effective_models();

    let mut model_entries = config.models.iter().collect::<Vec<_>>();
    model_entries.sort_by(|a, b| a.0.cmp(b.0));
    for (model_key, profile) in model_entries {
        let provider_name = profile.provider.trim();
        if provider_name.is_empty() {
            report.schema_warnings.push(format!(
                "Model '{model_key}' has an empty provider reference"
            ));
            continue;
        }
        if !providers.contains_key(provider_name) {
            report.schema_warnings.push(format!(
                "Model '{model_key}' references missing provider '{provider_name}'"
            ));
        }
    }

    // A model reference resolves to a `[models]` key or a builtin model, as at
    // runtime; only a name that neither knows is missing.
    let resolves = |name: &str| {
        models.contains_key(name)
            || roko_core::config::model_registry::builtin_model(name).is_some()
    };

    let default_model = config.agent.default_model.trim();
    if !default_model.is_empty() && !resolves(default_model) {
        report.schema_warnings.push(format!(
            "agent.default_model references missing model '{default_model}'"
        ));
    }

    if let Some(fallback_model) = config.agent.fallback_model.as_deref() {
        let fallback_model = fallback_model.trim();
        if fallback_model.is_empty() {
            report
                .schema_warnings
                .push("agent.fallback_model must not be empty".to_string());
        } else if !resolves(fallback_model) {
            report.schema_warnings.push(format!(
                "agent.fallback_model references missing model '{fallback_model}'"
            ));
        }
    }

    let mut tier_models = config.agent.tier_models.iter().collect::<Vec<_>>();
    tier_models.sort_by(|a, b| a.0.cmp(b.0));
    for (tier, model) in tier_models {
        if tier.trim().is_empty() {
            report
                .schema_warnings
                .push("agent.tier_models contains an empty tier name".to_string());
        }
        if model.trim().is_empty() {
            report
                .schema_warnings
                .push(format!("agent.tier_models.{tier} must not be empty"));
        } else if !resolves(model.trim()) {
            report.schema_warnings.push(format!(
                "agent.tier_models.{tier} references missing model '{}'",
                model.trim()
            ));
        }
    }

    // Only probe user-declared providers (not synthesized ones with hardcoded URLs).
    let mut provider_entries = config.providers.iter().collect::<Vec<_>>();
    provider_entries.sort_by(|a, b| a.0.cmp(b.0));
    let mut unreachable_providers = BTreeSet::new();

    for (provider_name, provider) in provider_entries {
        if let Some(env_name) = provider
            .api_key_env
            .as_deref()
            .map(str::trim)
            .filter(|env_name| !env_name.is_empty())
        {
            let is_set = std::env::var(env_name)
                .ok()
                .is_some_and(|value| !value.trim().is_empty());
            if !is_set {
                // Demoted to warning: a provider with a missing key is
                // simply skipped at runtime. Only providers actually used
                // in routing cause failures, and that check happens at
                // dispatch time, not during static config validation.
                report.schema_warnings.push(format!(
                    "Provider '{provider_name}' env var '{env_name}' is not set \
                     (provider will be unavailable at runtime)"
                ));
            }
        }

        if let Some(client) = client
            && let Some(base_url) = provider
                .base_url
                .as_deref()
                .map(str::trim)
                .filter(|base_url| !base_url.is_empty())
            && let Some(warning) = probe_validation_base_url(client, provider_name, base_url).await
        {
            unreachable_providers.insert(provider_name.to_string());
            report.field_warnings.push(warning);
        }
    }

    if !unreachable_providers.is_empty() {
        let mut model_entries = config.models.iter().collect::<Vec<_>>();
        model_entries.sort_by(|a, b| a.0.cmp(b.0));
        for (model_key, profile) in model_entries {
            if unreachable_providers.contains(profile.provider.trim()) {
                report.field_warnings.push(format!(
                    "Model '{model_key}' references provider '{}' which is unreachable",
                    profile.provider.trim()
                ));
            }
        }
    }

    // -- Harness-aware provider-kind checks (Hermes / OpenClaw) --
    for (provider_name, provider) in &config.providers {
        let has_base_url = provider
            .base_url
            .as_deref()
            .map(str::trim)
            .is_some_and(|u| !u.is_empty());
        let has_command = provider
            .command
            .as_deref()
            .map(str::trim)
            .is_some_and(|c| !c.is_empty());
        let args_contain_acp = provider
            .args
            .as_deref()
            .unwrap_or_default()
            .iter()
            .any(|a| a.trim() == "acp");

        match provider.kind {
            ProviderKind::Hermes => {
                if !has_base_url && !has_command {
                    report.field_warnings.push(format!(
                        "Provider '{provider_name}' (Hermes): no base_url or command set; \
                         will use default \"hermes\" binary on PATH"
                    ));
                }
                if has_command {
                    let cmd = provider.command.as_deref().unwrap_or_default().trim();
                    if !cmd.is_empty() && !command_exists_on_path(cmd) {
                        report.field_warnings.push(format!(
                            "Provider '{provider_name}' (Hermes): command \"{cmd}\" \
                             not found on PATH"
                        ));
                    }
                }
                if args_contain_acp && has_base_url {
                    report.field_warnings.push(format!(
                        "Provider '{provider_name}' (Hermes): args contain \"acp\" but \
                         base_url is also set; base_url takes precedence for HTTP transport"
                    ));
                }
            }
            ProviderKind::OpenClaw => {
                if !has_command {
                    report.field_warnings.push(format!(
                        "Provider '{provider_name}' (OpenClaw): no command set; \
                         will use default \"openclaw\" binary on PATH"
                    ));
                } else {
                    let cmd = provider.command.as_deref().unwrap_or_default().trim();
                    if !cmd.is_empty() && !command_exists_on_path(cmd) {
                        report.field_warnings.push(format!(
                            "Provider '{provider_name}' (OpenClaw): command \"{cmd}\" \
                             not found on PATH"
                        ));
                    }
                }
                if args_contain_acp && has_base_url {
                    report.field_warnings.push(format!(
                        "Provider '{provider_name}' (OpenClaw): args contain \"acp\" but \
                         base_url is also set; transport tier may be ambiguous"
                    ));
                }
            }
            _ => {}
        }
    }

    // Run roko-core provider/model semantic validation and merge findings.
    // Its errors come from `semantic_errors`, which config writers share.
    let semantic_findings = roko_core::config::validate_provider_semantics(config);
    for finding in semantic_findings {
        if finding.severity == roko_core::config::InvariantSeverity::Warning {
            report
                .field_warnings
                .push(format!("[{}] {}", finding.code, finding.message));
        }
    }
    report.api_key_errors = semantic_errors(config);

    report
}

async fn probe_validation_base_url(
    client: &reqwest::Client,
    provider_name: &str,
    base_url: &str,
) -> Option<String> {
    match client.head(base_url).send().await {
        Ok(_) => None,
        Err(err) if err.is_timeout() => Some(format!(
            "Provider '{provider_name}' base_url unreachable (timeout {}s)",
            VALIDATION_REACHABILITY_TIMEOUT_SECS
        )),
        Err(err) if err.is_builder() => Some(format!(
            "Provider '{provider_name}' base_url is invalid ({err})"
        )),
        Err(err) => Some(format!(
            "Provider '{provider_name}' base_url unreachable ({err})"
        )),
    }
}

/// Check whether `cmd` is resolvable on `PATH` using the system `which`.
///
/// Non-blocking in the async sense (spawns a short-lived process). Returns
/// `false` if the command is not found or if `which` itself cannot run.
fn command_exists_on_path(cmd: &str) -> bool {
    std::process::Command::new("which")
        .arg(cmd)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use roko_core::config::schema::{ModelProfile, ProviderConfig};

    #[tokio::test]
    async fn validate_rejects_invalid_dream_schedule_before_semantic_checks() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("roko.toml"),
            r#"
[dreams]
scheduled_cron = "invalid cron"
"#,
        )
        .unwrap();

        let validation = validate_config(dir.path(), false, false).await.unwrap();

        assert!(!validation.valid, "{validation:?}");
        assert_eq!(validation.errors.len(), 1, "{validation:?}");
        assert_eq!(
            cmd_validate(dir.path(), false, true).await.unwrap(),
            crate::exit_codes::EXIT_FAILURE
        );
    }

    /// bug-8465a2: `config validate` passed budget tables the core loader
    /// rejected, and the loader rejected an uncapped turn beneath a finite
    /// plan cap. Validation now runs the loader, and 0 means no cap in both.
    #[tokio::test]
    async fn config_validate_matches_the_core_loader_on_budgets() {
        let loader_options = roko_core::config::loader::LoadOptions {
            merge_global: false,
            apply_env_overrides: false,
            apply_hierarchical_env: false,
            strict_validation: false,
        };
        for (budget, valid) in [
            // The old README example: plan and task caps, no turn cap.
            ("[budget]\nmax_plan_usd = 10\nmax_task_usd = 1\n", true),
            (
                "[budget]\nmax_plan_usd = 10.0\nmax_task_usd = 1.0\nmax_turn_usd = 0.5\n",
                true,
            ),
            // A turn cap above the plan cap contradicts it.
            ("[budget]\nmax_plan_usd = 1.0\nmax_turn_usd = 2.0\n", false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("roko.toml");
            fs::write(&path, budget).unwrap();

            let loaded = roko_core::config::loader::load_config_file(&path, &loader_options);
            assert_eq!(loaded.is_ok(), valid, "loader on {budget:?}: {loaded:?}");
            let validated = validate_config(dir.path(), false, false).await.unwrap();
            assert_eq!(
                validated.valid, valid,
                "config validate on {budget:?}: {validated:?}"
            );
        }
    }

    #[tokio::test]
    async fn semantic_validate_reports_missing_provider_reference() {
        let client = reqwest::Client::builder().build().unwrap();
        let mut config = RokoConfig::default();
        config.agent.default_model = "kimi-k2-5".to_string();
        config.models.insert(
            "kimi-k2-5".to_string(),
            ModelProfile {
                provider: "moonshot".to_string(),
                slug: "kimi-k2.5".to_string(),
                context_window: 256_000,
                max_output: None,
                supports_tools: true,
                supports_thinking: false,
                supports_vision: false,
                supports_web_search: false,
                supports_mcp_tools: false,
                supports_partial: false,
                provider_routing: None,
                tool_format: "openai_json".to_string(),
                cost_input_per_m: None,
                cost_output_per_m: None,
                cost_cache_read_per_m: None,
                cost_cache_write_per_m: None,
                max_tools: None,
                tokenizer_ratio: None,
                ..Default::default()
            },
        );

        let report = semantic_validate_config(&config, Some(&client)).await;
        // The CLI-level check produces 1 schema_warning; the core
        // `validate_provider_semantics` also fires model.unknown_provider as
        // an Error, so we expect 1 error + 1 schema_warning.
        assert_eq!(report.error_count(), 1);
        assert_eq!(report.schema_warning_count(), 1);
        assert_eq!(report.field_warning_count(), 0);
        assert_eq!(
            report.schema_warnings,
            vec!["Model 'kimi-k2-5' references missing provider 'moonshot'".to_string()]
        );
    }

    #[tokio::test]
    async fn semantic_validate_reports_missing_api_key_env_var() {
        let client = reqwest::Client::builder().build().unwrap();
        let env_name = "ROKO_TEST_VALIDATE_API_KEY_THAT_SHOULD_NOT_EXIST";

        let mut config = RokoConfig::default();
        config.agent.default_model.clear();
        config.providers.insert(
            "moonshot".to_string(),
            ProviderConfig {
                kind: ProviderKind::OpenAiCompat,
                base_url: None,
                api_key_env: Some(env_name.to_string()),
                command: None,
                args: None,
                timeout_ms: None,
                ttft_timeout_ms: None,
                connect_timeout_ms: None,
                extra_headers: None,
                max_concurrent: None,
                limits: None,
                require_confirmation: false,
                stream_usage: None,
                billing: None,
            },
        );

        let report = semantic_validate_config(&config, Some(&client)).await;

        // Missing API key is now a warning (not an error): the provider is
        // simply unavailable at runtime rather than making config invalid.
        assert_eq!(report.error_count(), 0);
        assert_eq!(report.schema_warning_count(), 1);
        assert!(
            report.schema_warnings[0].contains("moonshot"),
            "expected moonshot in warning: {:?}",
            report.schema_warnings
        );
        assert!(
            report.schema_warnings[0].contains(env_name),
            "expected env var name in warning: {:?}",
            report.schema_warnings
        );
    }

    #[tokio::test]
    async fn semantic_validate_reports_missing_fallback_model_reference() {
        let client = reqwest::Client::builder().build().unwrap();
        let mut config = RokoConfig::default();
        config.agent.default_model.clear();
        config.agent.fallback_model = Some("missing-model".to_string());

        let report = semantic_validate_config(&config, Some(&client)).await;

        // The CLI-level check produces 1 schema_warning; the core
        // `validate_provider_semantics` also fires routing.unresolved_model
        // as an Error for agent.fallback_model.
        assert_eq!(report.error_count(), 1);
        assert_eq!(report.schema_warning_count(), 1);
        assert_eq!(report.field_warning_count(), 0);
        assert_eq!(
            report.schema_warnings,
            vec!["agent.fallback_model references missing model 'missing-model'".to_string()]
        );
    }

    #[tokio::test]
    async fn semantic_validate_warns_for_legacy_default_tier_and_fallback_models() {
        let client = reqwest::Client::builder().build().unwrap();
        let mut config = RokoConfig::default();
        config.models.clear();
        // Names that neither `[models]` nor the builtin models know.
        config.agent.default_model = "no-default".to_string();
        config
            .agent
            .tier_models
            .insert("mechanical".to_string(), "no-tier-model".to_string());
        config.agent.fallback_model = Some("no-fallback".to_string());

        let report = semantic_validate_config(&config, Some(&client)).await;

        assert!(
            report
                .schema_warnings
                .contains(&"agent.default_model references missing model 'no-default'".to_string())
        );
        assert!(
            report.schema_warnings.contains(
                &"agent.fallback_model references missing model 'no-fallback'".to_string()
            )
        );
        assert!(report.schema_warnings.contains(
            &"agent.tier_models.mechanical references missing model 'no-tier-model'".to_string()
        ));
    }

    /// bug-c1950e: a builtin model needs no `[models]` entry, yet validation
    /// warned that it was missing.
    #[tokio::test]
    async fn validate_accepts_a_builtin_default_model() {
        let client = reqwest::Client::builder().build().unwrap();
        let mut config = RokoConfig::default();
        config.models.clear();
        config.agent.default_model = "claude-sonnet-4-6".to_string();
        config.agent.fallback_model = Some("claude-haiku-4-5".to_string());
        // A builtin alias resolves too.
        config
            .agent
            .tier_models
            .insert("mechanical".to_string(), "haiku".to_string());

        let report = semantic_validate_config(&config, Some(&client)).await;
        let model_warnings = report
            .schema_warnings
            .iter()
            .filter(|warning| warning.contains("references missing model"))
            .collect::<Vec<_>>();
        assert!(model_warnings.is_empty(), "{model_warnings:?}");

        // A name that neither `[models]` nor the builtins know still warns.
        config.agent.default_model = "not-a-model".to_string();
        let report = semantic_validate_config(&config, Some(&client)).await;
        let missing = "agent.default_model references missing model 'not-a-model'".to_string();
        assert!(
            report.schema_warnings.contains(&missing),
            "{:?}",
            report.schema_warnings
        );
    }

    #[tokio::test]
    async fn semantic_validate_warns_when_provider_is_unreachable() {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(100))
            .build()
            .unwrap();
        let mut config = RokoConfig::default();
        config.agent.default_model = "kimi-k2-5".to_string();
        config.providers = indexmap::IndexMap::from([(
            "moonshot".to_string(),
            ProviderConfig {
                kind: ProviderKind::OpenAiCompat,
                base_url: Some("http://127.0.0.1:9".to_string()),
                api_key_env: None,
                command: None,
                args: None,
                timeout_ms: None,
                ttft_timeout_ms: None,
                connect_timeout_ms: None,
                extra_headers: None,
                max_concurrent: None,
                limits: None,
                require_confirmation: false,
                stream_usage: None,
                billing: None,
            },
        )]);
        config.models.insert(
            "kimi-k2-5".to_string(),
            ModelProfile {
                provider: "moonshot".to_string(),
                slug: "kimi-k2.5".to_string(),
                context_window: 256_000,
                max_output: None,
                supports_tools: true,
                supports_thinking: false,
                supports_vision: false,
                supports_web_search: false,
                supports_mcp_tools: false,
                supports_partial: false,
                provider_routing: None,
                tool_format: "openai_json".to_string(),
                cost_input_per_m: None,
                cost_output_per_m: None,
                cost_cache_read_per_m: None,
                cost_cache_write_per_m: None,
                max_tools: None,
                tokenizer_ratio: None,
                ..Default::default()
            },
        );

        let report = semantic_validate_config(&config, Some(&client)).await;

        assert_eq!(report.error_count(), 0);
        assert_eq!(report.warning_count(), 2);
        assert_eq!(report.schema_warning_count(), 0);
        assert_eq!(report.field_warning_count(), 2);
        assert!(
            report
                .field_warnings
                .iter()
                .any(|warning| warning.contains("Provider 'moonshot' base_url unreachable"))
        );
        assert_eq!(
            report.field_warnings[1],
            "Model 'kimi-k2-5' references provider 'moonshot' which is unreachable"
        );
    }

    #[test]
    fn legacy_layout_warning_reports_version_one_only() {
        let mut legacy = RokoConfig::default();
        legacy.config_version = 1;
        assert_eq!(
            legacy_layout_warning(&legacy).as_deref(),
            Some(
                "roko.toml uses config version 1 (no [providers] section)\n  hint: run `roko config migrate` to upgrade"
            )
        );

        // A v2 config with empty providers should NOT warn — empty providers
        // is a valid configuration (user may rely on CLI agents or env vars).
        let current = RokoConfig::default();
        assert_eq!(legacy_layout_warning(&current).as_deref(), None);
    }
}
