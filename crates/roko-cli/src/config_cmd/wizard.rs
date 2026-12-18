//! `roko setup --global`: the global-config wizard, which `roko config
//! init` (and `config wizard`) still runs under its old name.
//!
//! It detects the LLM CLIs on `PATH`, asks for the agent command, the token
//! budget and whether to write the default cargo gates (an answer given as a
//! flag is not asked), and writes the global config with only the keys it
//! set, all of the current schema, so `roko config validate` accepts it. A
//! commented `.env` template goes beside it when there is none.

use super::{prompt_bool, prompt_string, prompt_usize};
use crate::config::{DetectedCli, detect_clis, global_config_path, set_toml_dotted_key};
use anyhow::{Context as _, Result, anyhow};
use roko_core::config::GateRungConfig;
use std::path::PathBuf;

/// The wizard's answers given ahead, by `roko setup --global`'s flags (and
/// by CI and tests); a question whose answer is `None` is asked.
#[derive(Clone, Debug, Default)]
pub struct WizardInputs {
    /// Pre-selected agent command (skip CLI picker).
    pub agent_command: Option<String>,
    /// Extra args for the agent (replaces the detected defaults).
    pub agent_args: Option<Vec<String>>,
    /// Preferred model slug, if the backend supports one.
    pub model: Option<String>,
    /// Token budget for prompt composition (`budget.prompt_token_budget`).
    pub token_budget: Option<usize>,
    /// Ignored: no config key sets the agent persona since `[prompt] role`
    /// was removed. The wizard says so when one is given.
    pub role: Option<String>,
    /// Whether to enable cargo compile+clippy gates by default.
    pub enable_gates: Option<bool>,
    /// Skip the final confirmation and write without asking.
    pub yes: bool,
}

/// Run the global-config wizard (`roko setup --global`) and write the
/// global config file; return its path.
///
/// `target` overrides the global path (for tests). `inputs` pre-fills
/// answers; any field left `None` triggers an interactive prompt.
pub fn run_init_wizard(target: Option<PathBuf>, inputs: &WizardInputs) -> Result<PathBuf> {
    let path = target
        .or_else(global_config_path)
        .ok_or_else(|| anyhow!("cannot determine global config path: HOME is not set"))?;
    println!("\nRoko config wizard");
    println!("==================");
    println!("Writing global config to: {}\n", path.display());

    // 1. Agent backend.
    let detected = detect_clis();
    let agent_command = resolve_agent_command(inputs.agent_command.clone(), &detected)?;
    let suggested_args = detected
        .iter()
        .find(|d| d.command == agent_command)
        .map(|d| d.default_args.clone())
        .unwrap_or_default();
    let agent_args = resolve_agent_args(inputs.agent_args.clone(), &agent_command, suggested_args)?;

    // 2. Token budget.
    let token_budget = match inputs.token_budget {
        Some(b) => b,
        None => prompt_usize("Token budget for prompt composition", 8000)?,
    };

    // 3. Default gates.
    let enable_gates = match inputs.enable_gates {
        Some(v) => v,
        None => prompt_bool("Enable default cargo gates (compile + clippy)?", false)?,
    };
    if inputs.role.is_some() {
        println!("note: the role text is not saved: no config key sets the agent persona");
    }

    // Build the wizard config as a raw TOML document so only explicitly set
    // keys appear in the output file (no default inflation). Every key is in
    // the current schema, so `roko config validate` accepts the file.
    let mut doc = toml::Value::Table(toml::map::Map::new());
    set_toml_dotted_key(&mut doc, "agent.command", &agent_command)?;
    if !agent_args.is_empty() {
        let args_json = serde_json::to_string(&agent_args).context("serialize agent args")?;
        set_toml_dotted_key(&mut doc, "agent.args", &args_json)?;
    }
    if let Some(model) = &inputs.model {
        set_toml_dotted_key(&mut doc, "agent.default_model", model)?;
    }
    set_toml_dotted_key(
        &mut doc,
        "budget.prompt_token_budget",
        &token_budget.to_string(),
    )?;
    if enable_gates {
        let rungs = default_cargo_gate_rungs();
        let rungs = toml::Value::try_from(rungs).context("serialize gates")?;
        let mut gates = toml::map::Map::new();
        gates.insert("rungs".to_string(), rungs);
        doc.as_table_mut()
            .ok_or_else(|| anyhow!("config root is not a table"))?
            .insert("gates".to_string(), toml::Value::Table(gates));
    }
    set_toml_dotted_key(&mut doc, "runner.plan_timeout_secs", "3600")?;
    set_toml_dotted_key(&mut doc, "serve.auth.enabled", "false")?;
    set_toml_dotted_key(&mut doc, "serve.auth.api_key", "")?;
    let rendered = toml::to_string_pretty(&doc).context("serialize config")?;

    println!("\n--- generated config ---");
    println!("{rendered}");
    println!("--- end config ---\n");

    if !inputs.yes && path.exists() {
        let diff_ok = prompt_bool(
            &format!("{} already exists. Overwrite?", path.display()),
            false,
        )?;
        if !diff_ok {
            return Err(anyhow!("cancelled"));
        }
    } else if !inputs.yes {
        let confirm = prompt_bool(&format!("Write to {}?", path.display()), true)?;
        if !confirm {
            return Err(anyhow!("cancelled"));
        }
    }

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    std::fs::write(&path, rendered).with_context(|| format!("write {}", path.display()))?;
    println!("wrote {}", path.display());

    // Also create ~/.roko/.env with a commented template if it doesn't exist.
    if let Some(parent) = path.parent() {
        let env_path = parent.join(".env");
        if !env_path.exists() {
            let template = "\
# Roko environment — secrets and API keys.
# This file is loaded at startup by load_startup_env_files().
#
# ANTHROPIC_API_KEY=sk-ant-...
# GITHUB_TOKEN=ghp_...
# SLACK_BOT_TOKEN=xoxb-...
";
            std::fs::write(&env_path, template)
                .with_context(|| format!("write {}", env_path.display()))?;
            println!("wrote {}", env_path.display());
        }
    }

    Ok(path)
}

/// The compile and clippy rungs the wizard writes for cargo gates: the
/// commands `roko config migrate` gives the legacy cargo `[[gate]]` entries.
fn default_cargo_gate_rungs() -> Vec<GateRungConfig> {
    [
        ("compile", "cargo check --workspace"),
        (
            "clippy",
            "cargo clippy --workspace --no-deps -- -D warnings",
        ),
    ]
    .into_iter()
    .map(|(name, command)| GateRungConfig {
        name: name.to_string(),
        command: command.to_string(),
        timeout_secs: 600,
        required: true,
        parallel_with: Vec::new(),
        ..Default::default()
    })
    .collect()
}

fn resolve_agent_command(preset: Option<String>, detected: &[DetectedCli]) -> Result<String> {
    if let Some(cmd) = preset {
        return Ok(cmd);
    }
    if detected.is_empty() {
        println!("no LLM CLIs found on PATH — defaulting to `cat` (echo smoke-test mode).");
        return Ok("cat".into());
    }
    println!("Detected agent backends:");
    for (i, d) in detected.iter().enumerate() {
        println!("  [{}] {} — {}", i + 1, d.command, d.description);
    }
    loop {
        let raw = prompt_string(
            "Pick an agent backend (number or name)",
            &detected[0].command,
        )?;
        if let Ok(idx) = raw.parse::<usize>() {
            if idx >= 1 && idx <= detected.len() {
                return Ok(detected[idx - 1].command.clone());
            }
        }
        if detected.iter().any(|d| d.command == raw) {
            return Ok(raw);
        }
        println!("  (didn't match — try again)");
    }
}

fn resolve_agent_args(
    preset: Option<Vec<String>>,
    command: &str,
    suggested: Vec<String>,
) -> Result<Vec<String>> {
    if let Some(args) = preset {
        return Ok(args);
    }
    // Special-case ollama: ask for model name.
    if command == "ollama" {
        let model = prompt_string(
            "Ollama model (e.g. llama3, codellama, qwen2.5-coder)",
            "llama3",
        )?;
        return Ok(vec!["run".into(), model]);
    }
    let suggested_str = if suggested.is_empty() {
        "(none)".to_string()
    } else {
        suggested.join(" ")
    };
    let raw = prompt_string(
        &format!("Args for `{command}` (space-separated, default: {suggested_str})"),
        &suggested.join(" "),
    )?;
    if raw.trim().is_empty() {
        return Ok(suggested);
    }
    Ok(raw.split_whitespace().map(String::from).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::read_toml_file;
    use roko_core::config::schema::RokoConfig;
    use std::fs;

    #[test]
    fn wizard_writes_global_with_yes_flag() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let inputs = WizardInputs {
            agent_command: Some("cat".into()),
            agent_args: Some(vec![]),
            model: None,
            token_budget: Some(4000),
            role: Some("test role".into()),
            enable_gates: Some(false),
            yes: true,
        };
        let written = run_init_wizard(Some(path.clone()), &inputs).unwrap();
        assert_eq!(written, path);
        assert!(path.exists());
        // Read back the file as raw TOML and verify the wizard-set keys.
        let doc = read_toml_file(&path).unwrap();
        assert_eq!(doc["agent"]["command"].as_str().unwrap(), "cat");
        let budget = doc["budget"]["prompt_token_budget"].as_integer();
        assert_eq!(budget, Some(4000));
        assert_eq!(doc["serve"]["auth"]["enabled"].as_bool().unwrap(), false);
        assert_eq!(doc["serve"]["auth"]["api_key"].as_str().unwrap(), "");
    }

    /// bug-49a966: the wizard writes only keys of the current schema, so the
    /// file it writes passes path validation and parses strictly. It used to
    /// write v1 keys: `[executor]`, `[tools]`, `[prompt]` and `[[gate]]`.
    #[test]
    fn init_wizard_output_validates_against_the_core_schema() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("config.toml");
        let inputs = WizardInputs {
            agent_command: Some("cat".into()),
            agent_args: Some(vec!["--quiet".into()]),
            model: Some("claude-haiku-4-5".into()),
            token_budget: Some(4000),
            role: Some("test role".into()),
            enable_gates: Some(true),
            yes: true,
        };
        run_init_wizard(Some(path.clone()), &inputs).expect("run the wizard");

        let text = fs::read_to_string(&path).expect("read the written config");
        let value: toml::Value = text.parse().expect("parse the written config");
        let unknown = roko_core::config::loader::validate_known_config_paths(&value);
        assert!(unknown.is_empty(), "unknown keys: {unknown:?}\n{text}");
        let config = RokoConfig::from_toml(&text).expect("the written config parses");
        assert_eq!(config.agent.command.as_deref(), Some("cat"));
        assert_eq!(config.agent.default_model, "claude-haiku-4-5");
        assert_eq!(config.budget.prompt_token_budget, 4000);
        let rungs = config
            .gates
            .custom_rungs
            .iter()
            .map(|rung| rung.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(rungs, ["compile", "clippy"]);
    }
}
