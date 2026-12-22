//! `roko config show` and `roko config path`: the effective config, with
//! the layer each field came from or as the resolved TOML (secrets redacted
//! either way), and the files it is read from.

use crate::config::{ResolvedConfig, Source, load_resolved_config};
use anyhow::{Context as _, Result, anyhow};
use roko_core::config::schema::RokoConfig;
use std::path::Path;

/// Print the effective merged config with `[source]` tags on each field.
pub fn cmd_show(workdir: &Path) -> Result<()> {
    let resolved = load_resolved_config(workdir)?;
    print_resolved(&resolved);
    Ok(())
}

/// Print the fully-resolved config as TOML after global merge and env var overrides.
///
/// Secret values (API keys, tokens, credentials, extra headers) are redacted
/// before display so that `roko config show --effective` never leaks secrets
/// to stdout or logs.
pub fn cmd_show_effective(workdir: &Path) -> Result<()> {
    let config = roko_core::config::loader::load_config_unified(workdir)
        .map_err(|e| anyhow::anyhow!("load config: {e}"))?;
    let toml_str = roko_core::config::loader::serialize_effective_redacted(&config)
        .map_err(|e| anyhow::anyhow!("serialize config: {e}"))?;
    print!("{toml_str}");
    Ok(())
}

/// Print one section of the fully-resolved config as TOML, secrets redacted as
/// for `--effective`. `section` is a top-level table such as `agent` or a dotted
/// path such as `providers.anthropic`.
pub fn cmd_show_section(workdir: &Path, section: &str) -> Result<()> {
    let config = roko_core::config::loader::load_config_unified(workdir)
        .map_err(|e| anyhow::anyhow!("load config: {e}"))?;
    print!("{}", render_config_section(&config, section)?);
    Ok(())
}

/// The value at the dotted path `section` of the redacted effective config,
/// rendered as TOML under its own table header.
fn render_config_section(config: &RokoConfig, section: &str) -> Result<String> {
    let effective = roko_core::config::loader::serialize_effective_redacted(config)
        .map_err(|e| anyhow!("serialize config: {e}"))?;
    let root = toml::Value::Table(toml::from_str(&effective).context("parse the config")?);
    let keys: Vec<&str> = section.split('.').collect();
    let mut value = &root;
    for (depth, key) in keys.iter().enumerate() {
        let table = value
            .as_table()
            .ok_or_else(|| anyhow!("`{}` is a value, not a section", keys[..depth].join(".")))?;
        value = table.get(*key).ok_or_else(|| {
            let known: Vec<&str> = table.keys().map(String::as_str).collect();
            anyhow!(
                "the config has no section `{}`; the keys at that level are: {}",
                keys[..=depth].join("."),
                known.join(", ")
            )
        })?;
    }
    // Nest the value under its keys again so it prints with its table header.
    let mut wrapped = value.clone();
    for key in keys.iter().rev() {
        let mut table = toml::Table::new();
        table.insert(String::from(*key), wrapped);
        wrapped = toml::Value::Table(table);
    }
    toml::to_string_pretty(&wrapped).context("render the config section")
}

/// Print the resolved config paths (global + project + env override).
pub fn cmd_path(workdir: &Path) -> Result<()> {
    let resolved = load_resolved_config(workdir)?;
    let (global_display, global_exists) = match resolved.paths.global.as_deref() {
        Some(p) if p.is_file() => (p.display().to_string(), "exists"),
        Some(p) => (p.display().to_string(), "missing"),
        None => ("(unavailable)".to_string(), "missing"),
    };
    println!("global : {global_display} ({global_exists})");
    match &resolved.paths.project {
        Some(p) => println!("project: {}", p.display()),
        None => println!("project: (none)"),
    }
    if let Some(env) = &resolved.paths.env_override {
        println!("env    : {} (via ROKO_CONFIG)", env.display());
    }
    Ok(())
}

fn print_resolved(r: &ResolvedConfig) {
    println!("effective config:");
    println!(
        "  agent.command      = {:?} {}",
        r.config.agent.command,
        r.sources.agent_command.tag()
    );
    println!(
        "  agent.args         = {:?} {}",
        r.config.agent.args,
        r.sources.agent_args.tag()
    );
    println!(
        "  agent.model        = {:?} {}",
        r.config.agent.model,
        r.sources.agent_model.tag()
    );
    println!(
        "  agent.effort       = {:?} {}",
        r.config.agent.effort,
        r.sources.agent_effort.tag()
    );
    println!(
        "  agent.bare_mode    = {} {}",
        r.config.agent.bare_mode,
        r.sources.agent_bare_mode.tag()
    );
    println!(
        "  agent.fallback_model = {:?} {}",
        r.config.agent.fallback_model,
        r.sources.agent_fallback_model.tag()
    );
    println!(
        "  agent.timeout_ms   = {} {}",
        r.config.agent.timeout_ms,
        r.sources.agent_timeout_ms.tag()
    );
    // Serialize providers to TOML and redact secret fields (api_key, tokens,
    // extra_headers values, etc.) before printing so that `roko config show`
    // never leaks literal API keys or bearer tokens to stdout.
    let providers_display = toml::to_string_pretty(&r.config.providers)
        .map(|s| roko_core::config::loader::redact_secrets_in_toml_str(&s))
        .unwrap_or_else(|_| "***REDACTED***".to_string());
    println!(
        "  providers         = {} {}",
        providers_display.trim(),
        r.sources.providers.tag()
    );
    let models_display = toml::to_string_pretty(&r.config.models)
        .unwrap_or_else(|_| format!("{:?}", r.config.models));
    println!(
        "  models            = {} {}",
        models_display.trim(),
        r.sources.models.tag()
    );
    println!(
        "  dreams.auto_dream  = {} {}",
        r.config.dreams.auto_dream,
        r.sources.dreams_auto_dream.tag()
    );
    println!(
        "  dreams.idle_threshold_mins = {} {}",
        r.config.dreams.idle_threshold_mins,
        r.sources.dreams_idle_threshold_mins.tag()
    );
    println!(
        "  dreams.min_episodes_for_dream = {} {}",
        r.config.dreams.min_episodes_for_dream,
        r.sources.dreams_min_episodes_for_dream.tag()
    );
    println!(
        "  dreams.scheduled_cron = {:?} {}",
        r.config.dreams.scheduled_cron,
        r.sources.dreams_scheduled_cron.tag()
    );
    println!(
        "  dreams.episode_count_trigger = {} {}",
        r.config.dreams.episode_count_trigger,
        r.sources.dreams_episode_count_trigger.tag()
    );
    println!(
        "  dreams.quality_gain = {} {}",
        r.config.dreams.quality_gain,
        r.sources.dreams_quality_gain.tag()
    );
    println!(
        "  dreams.quality_penalty = {} {}",
        r.config.dreams.quality_penalty,
        r.sources.dreams_quality_penalty.tag()
    );
    println!(
        "  gates              = {} entries {}",
        r.config.gates.len(),
        r.sources.gates.tag()
    );
    println!(
        "  runner.plan_timeout_secs = {} {}",
        r.config.runner.plan_timeout_secs,
        r.sources.runner_plan_timeout_secs.tag()
    );
    println!();
    println!("sources:");
    match r.paths.global.as_deref() {
        Some(p) => println!("  global : {}", p.display()),
        None => println!("  global : (unavailable)"),
    }
    match &r.paths.project {
        Some(p) => println!("  project: {}", p.display()),
        None => println!("  project: (none)"),
    }
    if let Some(env) = &r.paths.env_override {
        println!("  env    : {} (ROKO_CONFIG)", env.display());
    }
    let fully_default = r.sources.agent_command == Source::Default
        && r.sources.prompt_token_budget == Source::Default
        && r.sources.providers == Source::Default
        && r.sources.models == Source::Default
        && r.sources.dreams_auto_dream == Source::Default
        && r.sources.dreams_idle_threshold_mins == Source::Default
        && r.sources.dreams_min_episodes_for_dream == Source::Default
        && r.sources.dreams_scheduled_cron == Source::Default
        && r.sources.dreams_episode_count_trigger == Source::Default
        && r.sources.dreams_quality_gain == Source::Default
        && r.sources.dreams_quality_penalty == Source::Default
        && r.sources.runner_plan_timeout_secs == Source::Default;
    if fully_default {
        println!(
            "\nhint: no config files found — run `roko setup` to set up this workspace, or \
             `roko setup --global` for the global config."
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roko_core::agent::ProviderKind;
    use roko_core::config::schema::ProviderConfig;
    use std::collections::HashMap;

    /// Proves that `cmd_show_effective` uses the redacted serialization path
    /// so that interpolated secrets never appear in stdout.
    #[test]
    fn config_show_effective_redacts_interpolated_secret() {
        // Build a config with a secret-bearing provider, exactly as the
        // loader would produce after `interpolate_env_vars` + `resolve_file_secrets`.
        let mut config = RokoConfig::default();
        let mut headers = HashMap::new();
        headers.insert(
            "authorization".to_string(),
            "Bearer sk-live-INTERPOLATED".to_string(),
        );
        config.providers.insert(
            "acme".into(),
            ProviderConfig {
                kind: ProviderKind::OpenAiCompat,
                base_url: Some("https://acme.test/v1".into()),
                api_key_env: Some("ACME_API_KEY".into()),
                command: None,
                args: None,
                timeout_ms: None,
                ttft_timeout_ms: None,
                connect_timeout_ms: None,
                extra_headers: Some(headers),
                max_concurrent: None,
                limits: None,
                require_confirmation: false,
                stream_usage: None,
                billing: None,
            },
        );

        // Serialize through the same redacted path used by cmd_show_effective.
        let output = roko_core::config::loader::serialize_effective_redacted(&config)
            .expect("redacted serialization");

        // The literal secret values must NOT appear in the output.
        assert!(
            !output.contains("sk-live-INTERPOLATED"),
            "interpolated header secret leaked in effective config output"
        );
        assert!(
            output.contains("ACME_API_KEY"),
            "api_key_env metadata was incorrectly redacted"
        );

        // The redaction marker must be present.
        assert!(
            output.contains(roko_core::config::loader::REDACTED_MARKER),
            "redaction marker absent from effective config output"
        );

        // Non-secret fields (base_url) must remain visible.
        assert!(
            output.contains("https://acme.test/v1"),
            "base_url was incorrectly redacted"
        );
    }

    #[test]
    fn config_show_section_prints_only_that_section() {
        let text = r#"
schema_version = 2

[serve.auth]
enabled = true
api_key = "roko-secret-api-key"

[dreams]
auto_dream = true
"#;
        let config = RokoConfig::from_toml(text).expect("parse config");
        let render = |section: &str| render_config_section(&config, section).unwrap();

        let dreams = render("dreams");
        assert!(dreams.starts_with("[dreams]\n"), "{dreams}");
        assert!(dreams.contains("auto_dream = true"), "{dreams}");
        assert!(!dreams.contains("[serve"), "{dreams}");

        let auth = render("serve.auth");
        assert!(auth.starts_with("[serve.auth]\n"), "{auth}");
        assert!(!auth.contains("roko-secret-api-key"), "{auth}");

        assert_eq!(render("dreams.auto_dream"), "[dreams]\nauto_dream = true\n");
    }

    #[test]
    fn config_show_section_names_the_keys_of_an_unknown_section() {
        let config = RokoConfig::default();
        let error = render_config_section(&config, "agnet").unwrap_err();
        let message = error.to_string();
        assert!(message.contains("`agnet`"), "{message}");
        assert!(message.contains("agent"), "{message}");
    }
}
