//! `roko config set`: set one dotted key in the global config, or with
//! `--project` in the project's `roko.toml`, under its schema v2 name; a
//! project edit that validation would reject is refused. A secret key such
//! as `serve.auth.api_key` goes to the project's `.roko/.env` instead, as the
//! `ROKO__` variable that sets it, and leaves the config files agents can
//! read (bug-524a3b). The config journal records each change.

use super::EditTarget;
use super::write::write_checked_config;
use crate::config::{
    ConfigPaths, read_toml_file, resolve_paths, set_toml_dotted_key, write_toml_file,
};
use anyhow::{Context as _, Result, anyhow};
use roko_core::config::hot_reload::{self, ConfigChange, ConfigSection};
use std::fs;
use std::path::{Path, PathBuf};

/// Set a single dotted-key value and write it to the chosen layer file.
///
/// See [`set_config_key`]: the key is written under its v2 name, and a
/// project `roko.toml` edit that `roko config validate` would reject is
/// refused. A secret such as `serve.auth.api_key` goes to `.roko/.env`
/// instead, whatever the target ([`set_secret_config_key`]).
pub fn cmd_set(workdir: &Path, target: EditTarget, key: &str, value: &str) -> Result<()> {
    // Only the paths are needed. Loading the config would stop `config set`
    // from repairing a file that no longer loads.
    let paths = resolve_paths(workdir);
    if let Some(stored) = set_secret_config_key(workdir, &paths, key, value)? {
        let StoredSecret {
            key,
            variable,
            env_file,
            removed_from,
        } = stored;
        println!(
            "stored {key} as {variable} in {}, which agents cannot read",
            env_file.display()
        );
        for path in removed_from {
            println!("removed {key} from {}", path.display());
        }
        let summary = format!("config set {key} (stored as {variable} in .roko/.env)");
        journal_config_set(workdir, &key, summary);
        return Ok(());
    }
    let path = match target {
        EditTarget::Global | EditTarget::Auto => paths
            .global
            .ok_or_else(|| anyhow!("cannot determine global config path: HOME is not set"))?,
        EditTarget::Project => paths.project.unwrap_or_else(|| workdir.join("roko.toml")),
    };

    let key = set_config_key(&path, target, key, value)?;
    println!("set {key} = {value} in {}", path.display());
    journal_config_set(workdir, &key, format!("config set {key} = {value}"));

    Ok(())
}

/// Append a `config set` entry to the config journal so changes can be traced.
fn journal_config_set(workdir: &Path, key: &str, summary: String) {
    let journal_path = roko_fs::RokoLayout::for_project(workdir).config_journal_path();
    let change = ConfigChange {
        section: ConfigSection::Other(key.split('.').next().unwrap_or(key).to_string()),
        summary,
    };
    if let Err(err) = hot_reload::append_config_journal(&journal_path, &[change], "config-set") {
        tracing::warn!(error = %err, "failed to append config journal entry");
    }
}

/// A secret that [`set_secret_config_key`] stored in `.roko/.env`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredSecret {
    /// The field, under its v2 name (`serve.auth.api_key`).
    pub key: String,
    /// The variable that now sets it (`ROKO__SERVE__AUTH__API_KEY`).
    pub variable: String,
    /// The `.roko/.env` file written.
    pub env_file: PathBuf,
    /// The config files agents can read that set the field, which no longer do.
    pub removed_from: Vec<PathBuf>,
}

/// Store a secret config field in the project's `.roko/.env`, as its `ROKO__`
/// variable, and remove the field from the config files agents can read.
///
/// roko loads `.roko/.env` at startup, and agents cannot read it; the loader
/// refuses a readable config file that holds a secret. `paths` are the config
/// files of `workdir`: `roko.toml`, the file `ROKO_CONFIG` names and the
/// legacy `~/.config/roko/config.toml`. A key file such as
/// `~/.roko/config.toml` is left as it is. The project is the directory of
/// its `roko.toml`, or `workdir` when there is none.
///
/// Returns `None` when `key = value` is no secret, for example an empty value
/// or a `${VAR}` reference, so the caller writes it to a config file.
///
/// # Errors
///
/// A secret that no `ROKO__` variable can set, such as a provider header, a
/// value that spans lines, or a file that cannot be read or written.
pub fn set_secret_config_key(
    workdir: &Path,
    paths: &ConfigPaths,
    key: &str,
    value: &str,
) -> Result<Option<StoredSecret>> {
    let key = v2_config_key(key);
    let mut probe = toml::Value::Table(toml::map::Map::new());
    set_toml_dotted_key(&mut probe, &key, value).with_context(|| format!("set {key}"))?;
    let fields = roko_core::config::loader::secret_fields(&probe);
    let Some(field) = fields.first() else {
        return Ok(None);
    };
    let variable = roko_core::config::loader::env_override_name(field)
        .filter(|_| *field == key)
        .ok_or_else(|| {
            anyhow!(
                "{field} is a secret, which roko keeps out of the config files agents can \
                 read: set it in .roko/.env instead, and give a provider header a ${{VAR}} \
                 reference to it"
            )
        })?;
    let project = paths.project.as_deref().and_then(Path::parent);
    let env_file = roko_fs::RokoLayout::for_project(project.unwrap_or(workdir)).env_file_path();
    crate::secrets::set_env_file_var(&env_file, &variable, value)?;

    let mut removed_from = Vec::new();
    for path in [&paths.env_override, &paths.project, &paths.global]
        .into_iter()
        .flatten()
    {
        if roko_core::child_env::is_key_file(path) || !path.is_file() {
            continue;
        }
        let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        if let Some(rest) = remove_toml_key(&text, &key) {
            roko_fs::atomic_write_bytes(path, rest.as_bytes())
                .with_context(|| format!("write {}", path.display()))?;
            removed_from.push(path.clone());
        }
    }
    Ok(Some(StoredSecret {
        key,
        variable,
        env_file,
        removed_from,
    }))
}

/// The TOML document `text` without the dotted `key`, the rest kept as
/// written. `None` when `text` does not parse or does not set `key`.
fn remove_toml_key(text: &str, key: &str) -> Option<String> {
    let mut document = text.parse::<toml_edit::DocumentMut>().ok()?;
    let segments = key.split('.').collect::<Vec<_>>();
    remove_table_key(document.as_table_mut(), &segments).then(|| document.to_string())
}

fn remove_table_key(table: &mut dyn toml_edit::TableLike, segments: &[&str]) -> bool {
    match segments {
        [] => false,
        [leaf] => table.remove(leaf).is_some(),
        [parent, rest @ ..] => table
            .get_mut(parent)
            .and_then(toml_edit::Item::as_table_like_mut)
            .is_some_and(|child| remove_table_key(child, rest)),
    }
}

/// Set `key` to `value` in the config file at `path`, the `target` layer,
/// and return the key that was written.
///
/// A v1 key name that schema v2 renamed (`agent.model`) is written under its
/// v2 name (`agent.default_model`), so the file never gains a key that
/// validation rejects. A project file must pass [`check_config_text`] after
/// the edit, or it is not written.
pub fn set_config_key(path: &Path, target: EditTarget, key: &str, value: &str) -> Result<String> {
    let key = v2_config_key(key);
    let mut doc = if path.exists() {
        read_toml_file(path)?
    } else {
        toml::Value::Table(toml::map::Map::new())
    };
    set_toml_dotted_key(&mut doc, &key, value).with_context(|| format!("set {key} = {value}"))?;
    if target == EditTarget::Project {
        let text = toml::to_string_pretty(&doc).context("serialize config")?;
        write_checked_config(path, &text)?;
    } else {
        write_toml_file(path, &doc)?;
    }
    Ok(key)
}

/// The v2 name of a dotted config key (`agent.model` -> `agent.default_model`).
fn v2_config_key(key: &str) -> String {
    roko_core::config::loader::V1_RENAMED_KEYS
        .iter()
        .find(|(table, old, _)| key.split_once('.') == Some((*table, *old)))
        .map_or_else(
            || key.to_string(),
            |(table, _, new)| format!("{table}.{new}"),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_cmd::{check_config_text, validate_config};

    /// Helper: create an empty TOML doc to test set_toml_dotted_key.
    fn empty_doc() -> toml::Value {
        toml::Value::Table(toml::map::Map::new())
    }

    #[test]
    fn set_dotted_key_sets_agent_command() {
        let mut doc = empty_doc();
        set_toml_dotted_key(&mut doc, "agent.command", "ollama").unwrap();
        assert_eq!(doc["agent"]["command"].as_str().unwrap(), "ollama");
    }

    #[test]
    fn set_dotted_key_sets_prompt_budget() {
        let mut doc = empty_doc();
        set_toml_dotted_key(&mut doc, "budget.prompt_token_budget", "12345").unwrap();
        let budget = doc["budget"]["prompt_token_budget"].as_integer();
        assert_eq!(budget, Some(12_345));
    }

    #[test]
    fn set_dotted_key_rejects_unknown() {
        let mut doc = empty_doc();
        assert!(set_toml_dotted_key(&mut doc, "bogus.key", "x").is_err());
    }

    #[test]
    fn set_dotted_key_parses_args_as_json_array() {
        let mut doc = empty_doc();
        set_toml_dotted_key(&mut doc, "agent.args", r#"["run","llama3"]"#).unwrap();
        let arr = doc["agent"]["args"].as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0].as_str().unwrap(), "run");
        assert_eq!(arr[1].as_str().unwrap(), "llama3");
    }

    #[test]
    fn set_dotted_key_parses_args_as_whitespace() {
        let mut doc = empty_doc();
        set_toml_dotted_key(&mut doc, "agent.args", "run llama3").unwrap();
        let arr = doc["agent"]["args"].as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0].as_str().unwrap(), "run");
        assert_eq!(arr[1].as_str().unwrap(), "llama3");
    }

    #[test]
    fn set_dotted_key_sets_serve_auth() {
        let mut doc = empty_doc();
        set_toml_dotted_key(&mut doc, "serve.auth.enabled", "true").unwrap();
        set_toml_dotted_key(&mut doc, "serve.auth.api_key", "secret").unwrap();
        assert!(doc["serve"]["auth"]["enabled"].as_bool().unwrap());
        assert_eq!(doc["serve"]["auth"]["api_key"].as_str().unwrap(), "secret");
    }

    #[test]
    fn set_dotted_key_sets_serve_deploy() {
        let mut doc = empty_doc();
        set_toml_dotted_key(&mut doc, "serve.deploy.provider", "fly").unwrap();
        set_toml_dotted_key(
            &mut doc,
            "serve.deploy.environment",
            r#"["GITHUB_TOKEN", "SLACK_BOT_TOKEN"]"#,
        )
        .unwrap();
        set_toml_dotted_key(
            &mut doc,
            "serve.deploy.webhooks",
            r#"[{"provider":"github","owner":"nunchi","repo":"roko"}]"#,
        )
        .unwrap();
        assert_eq!(doc["serve"]["deploy"]["provider"].as_str().unwrap(), "fly");
        let env = doc["serve"]["deploy"]["environment"].as_array().unwrap();
        assert_eq!(env.len(), 2);
        assert_eq!(env[0].as_str().unwrap(), "GITHUB_TOKEN");
        let webhooks = doc["serve"]["deploy"]["webhooks"].as_array().unwrap();
        assert_eq!(webhooks[0]["provider"].as_str().unwrap(), "github");
        assert_eq!(webhooks[0]["owner"].as_str().unwrap(), "nunchi");
        assert_eq!(webhooks[0]["repo"].as_str().unwrap(), "roko");
    }

    /// bug-1c93b4: `config set --project agent.default_model X` wrote the
    /// legacy `agent.model` key, which validation rejects, and v2 keys such
    /// as `budget.max_plan_usd` were refused as unknown.
    #[tokio::test]
    async fn config_set_project_keeps_the_file_valid() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("roko.toml");
        crate::init::write_init_config(dir.path(), false, crate::init::InitProvider::ClaudeCli)
            .unwrap();

        let set = |key: &str, value: &str| cmd_set(dir.path(), EditTarget::Project, key, value);
        set("agent.default_model", "claude-opus-4-6").unwrap();
        set("budget.max_plan_usd", "10").unwrap();
        // A v1 name is written under its v2 name.
        set("agent.effort", "high").unwrap();

        let doc = read_toml_file(&path).unwrap();
        let agent = &doc["agent"];
        assert_eq!(agent["default_model"].as_str(), Some("claude-opus-4-6"));
        assert_eq!(agent["default_effort"].as_str(), Some("high"));
        assert!(agent.get("model").is_none(), "legacy key written");
        assert!(agent.get("effort").is_none(), "legacy key written");
        assert_eq!(doc["budget"]["max_plan_usd"].as_float(), Some(10.0));
        let validation = validate_config(dir.path(), false, false)
            .await
            .expect("config validate reads the edited file");
        assert!(
            validation.valid,
            "config validate accepts the edited file: {validation:?}"
        );

        // An edit that validation would reject is refused, and the file is
        // left as it was: a $20 turn cap cannot sit beneath a $10 plan cap.
        let before = fs::read_to_string(&path).unwrap();
        let err = set("budget.max_turn_usd", "20").unwrap_err();
        assert!(format!("{err:#}").contains("invariant 1"), "{err:#}");
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
    }

    /// bug-524a3b: `roko config set serve.auth.api_key` wrote the key to a
    /// config file, `roko.toml` with `--project`, which agents read and the
    /// loader now refuses. The key goes to `.roko/.env` as the `ROKO__`
    /// variable that sets it, whatever the target, and leaves the readable
    /// config files; a key file keeps what it holds.
    #[test]
    fn config_set_writes_a_serve_secret_to_the_env_file() {
        let dir = tempfile::tempdir().unwrap();
        let workdir = dir.path();
        let write = |path: &Path, text: &str| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        let project = workdir.join("roko.toml");
        write(
            &project,
            "# serve settings\n[serve.auth]\nenabled = true\napi_key = \"sk-old\"\n",
        );
        let legacy = workdir.join("home/.config/roko/config.toml");
        write(&legacy, "[serve.auth]\napi_key = \"sk-old\"\n");
        let key_file = workdir.join("home/.roko/config.toml");
        write(&key_file, "[serve.auth]\napi_key = \"sk-kept\"\n");
        let opts = roko_core::config::loader::LoadOptions {
            merge_global: false,
            apply_env_overrides: false,
            apply_hierarchical_env: false,
            strict_validation: false,
        };
        let load = |path: &Path| roko_core::config::loader::load_config_file(path, &opts);
        assert!(matches!(
            load(&project),
            Err(roko_core::config::LoadConfigError::SecretInConfig { .. })
        ));

        let paths = ConfigPaths {
            global: Some(legacy.clone()),
            project: Some(project.clone()),
            env_override: Some(key_file.clone()),
        };
        let stored = set_secret_config_key(workdir, &paths, "serve.auth.api_key", "sk-new $1")
            .unwrap()
            .expect("serve.auth.api_key is a secret");
        assert_eq!(stored.variable, "ROKO__SERVE__AUTH__API_KEY");
        assert_eq!(stored.env_file, workdir.join(".roko").join(".env"));
        assert_eq!(stored.removed_from, [project.clone(), legacy.clone()]);

        // roko reads the value back from .roko/.env as it was given.
        let vars = dotenvy::from_path_iter(&stored.env_file)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let expected = (
            "ROKO__SERVE__AUTH__API_KEY".to_string(),
            "sk-new $1".to_string(),
        );
        assert_eq!(vars, [expected]);

        // roko.toml keeps the rest as written and loads again, and a checked
        // write does not put the key back.
        assert_eq!(
            fs::read_to_string(&project).unwrap(),
            "# serve settings\n[serve.auth]\nenabled = true\n"
        );
        assert!(load(&project).unwrap().serve.auth.enabled);
        let secret_text = "[serve.auth]\napi_key = \"sk-new\"\n";
        assert!(check_config_text(&project, secret_text).is_err());
        assert!(!fs::read_to_string(&legacy).unwrap().contains("sk-old"));
        assert!(fs::read_to_string(&key_file).unwrap().contains("sk-kept"));

        // No secret: an empty value, a reference, or another field.
        for (key, value) in [
            ("serve.auth.api_key", ""),
            ("serve.auth.api_key", "${SERVE_KEY}"),
            ("agent.default_model", "sk-looking-model"),
            ("budget.prompt_token_budget", "5000"),
        ] {
            let outcome = set_secret_config_key(workdir, &paths, key, value).unwrap();
            assert_eq!(outcome, None, "{key} = {value}");
        }

        // A secret that no variable can set is refused and written nowhere.
        let header = r#"{"Authorization": "Bearer sk-header"}"#;
        let error = set_secret_config_key(workdir, &paths, "providers.x.extra_headers", header)
            .expect_err("a provider header");
        assert!(format!("{error:#}").contains("${VAR}"), "{error:#}");
        let env_text = fs::read_to_string(&stored.env_file).unwrap();
        assert!(!env_text.contains("sk-header"), "{env_text}");
    }
}
