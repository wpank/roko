//! `roko config secrets`: the one command that keeps roko's secrets, in the
//! two stores that hold them (find-026cb8).
//!
//! - A **provider key** (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, a serve key's
//!   `ROKO__…` variable) lives in the user's `~/.roko/.env` as `NAME=VALUE`.
//!   Every roko command loads that file into its environment before it reads
//!   any config (a workspace's `.roko/.env` after it, overriding it), keeps
//!   the names it sets from the gate commands and provider CLIs it starts,
//!   and scrubs their values from its logs; the sandbox keeps agents from
//!   reading the file. `set`, `get`, `list` and `rotate` work on it.
//! - A **project secret**, a `namespace.key` such as `webhook.github` that a
//!   workspace's webhook triggers read (`SecretRef::Store` in roko serve's
//!   trigger runtime), lives in the workspace's `.roko/secrets.toml`, which
//!   only its owner may read. The same subcommands take `--project` for it.
//!
//! [`set_env_file_var`] is the one writer of a `.env` file, so a key is quoted
//! and replaced by one rule whoever writes it: this command, `roko setup`'s
//! key prompt ([`store_provider_key`]) and `roko config set` of a secret
//! config key. A provider key is never printed back in full: `get` shows its
//! last four characters ([`masked`]), as `roko setup` does (bug-d32a50).
//!
//! `check` reads the `${VAR}` references of the active config file, says
//! whether each is set in the environment those files give a command, and
//! asks GitHub and Slack whether their tokens are accepted.

use anyhow::{Context as _, Result, anyhow, bail};
use chrono::Utc;
use clap::Subcommand;
use roko_core::secrets::namespace::Namespace;
use roko_core::secrets::{FileStore, SecretStore};
use roko_fs::RokoLayout;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

/// `roko config secrets` subcommands. Each works on the provider keys in
/// `~/.roko/.env`, or with `--project` ([`SecretScope::Project`]) on the
/// workspace's `.roko/secrets.toml`.
#[derive(Debug, Subcommand)]
pub enum SecretsCmd {
    /// Store a secret: a provider key such as `ANTHROPIC_API_KEY` in
    /// `~/.roko/.env`, or with `--project` a `namespace.key` such as
    /// `webhook.github` in `.roko/secrets.toml`. Without VALUE it is read from
    /// stdin (on a terminal, without echo), which keeps it out of shell
    /// history.
    Set {
        /// The variable (`ANTHROPIC_API_KEY`), or with `--project` the
        /// `namespace.key` (`webhook.github`).
        name: String,
        /// The value; read from stdin when left out.
        value: Option<String>,
    },
    /// Say whether a secret is set: a provider key by its last four
    /// characters, a project secret in full.
    Get {
        /// The variable, or with `--project` the `namespace.key`.
        name: String,
    },
    /// List the stored secrets' names, never their values.
    List {
        /// Only the names that start with this; with `--project`, only this
        /// namespace.
        filter: Option<String>,
    },
    /// Replace a stored secret's value, record the rotation in
    /// `~/.roko/secrets/audit.jsonl` and ask a running daemon to reload.
    Rotate {
        /// The variable, or with `--project` the `namespace.key`.
        name: String,
        /// The new value; read from stdin when left out.
        value: Option<String>,
    },
    /// Check the `${VAR}` references in the active config file: each must
    /// be set, and a GitHub or Slack token must be one its API accepts.
    Check,
}

impl SecretsCmd {
    /// The secret whose value the command needs and was not given, which a
    /// caller on a terminal asks for before [`dispatch_secrets`] reads stdin.
    #[must_use]
    pub fn missing_value(&self) -> Option<&str> {
        match self {
            Self::Set { name, value: None } | Self::Rotate { name, value: None } => Some(name),
            _ => None,
        }
    }

    /// Give the command the value [`Self::missing_value`] asked for.
    pub fn supply_value(&mut self, given: String) {
        if let Self::Set { value, .. } | Self::Rotate { value, .. } = self {
            *value = Some(given);
        }
    }
}

/// The store a `roko config secrets` subcommand works on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretScope {
    /// The provider keys in the user's `~/.roko/.env`.
    User,
    /// The workspace's namespaced secrets in `.roko/secrets.toml`
    /// (`--project`).
    Project,
}

/// Run `cmd` on the store `scope` names; `workdir` is the workspace whose
/// `.roko/secrets.toml` and config file the project store and `check` read.
pub async fn dispatch_secrets(cmd: &SecretsCmd, scope: SecretScope, workdir: &Path) -> Result<()> {
    match (cmd, scope) {
        (SecretsCmd::Check, SecretScope::User) => check_config_secrets(workdir).await,
        (SecretsCmd::Check, SecretScope::Project) => Err(anyhow!(
            "`roko config secrets check` checks the config file's ${{VAR}} references; it \
             takes no --project"
        )),
        (_, SecretScope::User) => user_store(cmd, &user_env_path()?).await,
        (_, SecretScope::Project) => {
            let path = RokoLayout::for_project(workdir).secrets_path();
            let store = FileStore::open(&path)
                .with_context(|| format!("open the secrets store {}", path.display()))?;
            project_store(cmd, &store).await
        }
    }
}

// -----------------------------------------------------------------------
// Provider keys: ~/.roko/.env
// -----------------------------------------------------------------------

/// `~/.roko/.env`, the file of provider keys every roko command loads before
/// it reads any config.
///
/// # Errors
///
/// When `HOME` is not set.
pub fn user_env_path() -> Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .ok_or_else(|| anyhow!("HOME is not set: roko keeps provider keys in ~/.roko/.env"))?;
    Ok(RokoLayout::for_project(Path::new(&home)).env_file_path())
}

async fn user_store(cmd: &SecretsCmd, path: &Path) -> Result<()> {
    match cmd {
        SecretsCmd::Set { name, value } => {
            let value = value_or_stdin(name, value.as_deref())?;
            set_provider_key(path, name, &value)?;
            println!("set {name} ({}) in {}", masked(&value), path.display());
        }
        SecretsCmd::Get { name } => match env_file_var(path, provider_key_name(name)?)? {
            Some(value) => println!("{name} is set ({}) in {}", masked(&value), path.display()),
            None => println!("{name} is not set in {}", path.display()),
        },
        SecretsCmd::List { filter } => {
            let names: Vec<String> = env_file_vars(path)?
                .into_iter()
                .map(|(name, _)| name)
                .filter(|name| {
                    filter
                        .as_deref()
                        .is_none_or(|start| name.starts_with(start))
                })
                .collect();
            if names.is_empty() {
                println!("(no provider keys in {})", path.display());
            }
            for name in names {
                println!("{name}");
            }
        }
        SecretsCmd::Rotate { name, value } => {
            if env_file_var(path, provider_key_name(name)?)?.is_none() {
                bail!(
                    "{name} is not set in {}: store it with `roko config secrets set {name}`",
                    path.display()
                );
            }
            let value = value_or_stdin(name, value.as_deref())?;
            set_provider_key(path, name, &value)?;
            rotated(name).await?;
            println!("rotated {name} ({}) in {}", masked(&value), path.display());
        }
        SecretsCmd::Check => unreachable!("dispatch_secrets runs `check` itself"),
    }
    Ok(())
}

/// Keep `value` as the provider key `name` in `home`'s `~/.roko/.env`,
/// creating the file from [`USER_ENV_TEMPLATE`] when it is missing. Returns
/// the file's path. `roko setup` keeps a typed key so.
///
/// # Errors
///
/// When `name` is no provider key's variable, the value spans lines, or the
/// file cannot be read or written.
pub fn store_provider_key(home: &Path, name: &str, value: &str) -> Result<PathBuf> {
    let path = RokoLayout::for_project(home).env_file_path();
    set_provider_key(&path, name, value)?;
    Ok(path)
}

fn set_provider_key(path: &Path, name: &str, value: &str) -> Result<()> {
    let name = provider_key_name(name)?;
    ensure_env_file(path, USER_ENV_TEMPLATE)?;
    set_env_file_var(path, name, value)
}

/// `name` when it is a provider key's variable: capitals, digits and `_`,
/// as roko's providers name theirs. A `namespace.key` is a project secret,
/// and the refusal says so, so the older two-word project form never lands
/// in `~/.roko/.env`.
fn provider_key_name(name: &str) -> Result<&str> {
    let valid = name
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_uppercase() || first == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    if valid {
        return Ok(name);
    }
    if name.contains('.') {
        bail!(
            "`{name}` names a project secret: `roko config secrets set --project {name}` keeps \
             it in the workspace's .roko/secrets.toml; a provider key in ~/.roko/.env is a \
             variable such as ANTHROPIC_API_KEY"
        );
    }
    bail!(
        "`{name}` is not a provider key's variable: use capitals, digits and `_`, such as \
         ANTHROPIC_API_KEY (a project secret takes --project and a namespace.key name)"
    )
}

/// What a new `~/.roko/.env` holds: comments only, so it sets no key until
/// one is filled in. [`set_env_file_var`] replaces a `# NAME=` placeholder
/// in place.
pub const USER_ENV_TEMPLATE: &str = "\
# API keys roko loads before every command (then a workspace's .roko/.env).
# Uncomment a line and paste the key after `=`, or run
# `roko config secrets set NAME`. Never put a key in roko.toml.
# `roko init` gives the models of each provider whose key is set rungs on the
# model ladder.
# OPENAI_API_KEY=
# ANTHROPIC_API_KEY=
# OPENROUTER_API_KEY=
# CEREBRAS_API_KEY=
# ZAI_API_KEY=
# MOONSHOT_API_KEY=
# GEMINI_API_KEY=
# PERPLEXITY_API_KEY=
";

/// Create `home`'s `~/.roko/.env` from [`USER_ENV_TEMPLATE`], readable only
/// by its owner, unless it exists. Returns its path when it was created.
///
/// # Errors
///
/// When the file or its directory cannot be created.
pub fn ensure_user_env_file(home: &Path) -> Result<Option<PathBuf>> {
    let path = RokoLayout::for_project(home).env_file_path();
    Ok(ensure_env_file(&path, USER_ENV_TEMPLATE)?.then_some(path))
}

/// Create `path` holding `template`, owner-only, unless it exists. Returns
/// whether it was created.
fn ensure_env_file(path: &Path, template: &str) -> Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(mut file) => file
            .write_all(template.as_bytes())
            .with_context(|| format!("write {}", path.display()))
            .map(|()| true),
        // Another writer created it first: it exists, as asked.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error).with_context(|| format!("create {}", path.display())),
    }
}

/// Set `name` to `value` in the `.env` file at `path`, creating the file and
/// its directory when missing, and leave it readable only by its owner. The
/// line that sets `name` is replaced, else a template's empty `# name=`
/// placeholder, else the assignment is appended; every other line stays.
/// The value is written as roko's startup loader (dotenv) reads it back
/// unchanged ([`env_file_value`]).
///
/// The read, the upsert and the replace hold the file's lock
/// ([`roko_fs::lock_sibling`], `.env.lock`), so two writers at once (`roko
/// setup` and `roko config secrets set`, or two scripted sets) never replace
/// the file from the same old copy and lose one's key.
///
/// # Errors
///
/// When the value spans lines, or the file cannot be locked, read or written.
pub fn set_env_file_var(path: &Path, name: &str, value: &str) -> Result<()> {
    if value.contains(['\n', '\r']) {
        bail!("the value of {name} must fit on one line");
    }
    let _lock = roko_fs::lock_sibling(path).with_context(|| format!("lock {}", path.display()))?;
    let existing = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err).with_context(|| format!("read {}", path.display())),
    };
    let rendered = upsert_env_assignment(&existing, name, &env_file_value(value));
    roko_core::io::atomic_write_owner_only(path, rendered.as_bytes())
        .with_context(|| format!("replace {}", path.display()))
}

/// `value` as a `.env` value that dotenv reads back unchanged: bare when it
/// is plain, else in single quotes, inside which dotenv expands no `$` and
/// no escape.
fn env_file_value(value: &str) -> String {
    if value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_.:/+=@,".contains(c))
    {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}

/// `existing` with `name=value` in place of the line that sets `name`, else
/// of an empty `# name=` placeholder, else appended; it ends with a newline.
fn upsert_env_assignment(existing: &str, name: &str, value: &str) -> String {
    let replacement = format!("{name}={value}");
    let mut lines: Vec<String> = existing.lines().map(str::to_string).collect();
    let assigned = lines
        .iter()
        .position(|line| env_assignment_name(line).as_deref() == Some(name));
    let placeholder = || {
        lines.iter().position(|line| {
            line.trim_start()
                .strip_prefix('#')
                .map(str::trim)
                .is_some_and(|rest| rest == format!("{name}="))
        })
    };
    match assigned.or_else(placeholder) {
        Some(index) => lines[index] = replacement,
        None => lines.push(replacement),
    }
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

fn env_assignment_name(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let trimmed = trimmed.strip_prefix("export ").unwrap_or(trimmed);
    let (name, _) = trimmed.split_once('=')?;
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// The variables the `.env` file at `path` sets, as roko's startup loader
/// reads them; none when the file is missing.
fn env_file_vars(path: &Path) -> Result<Vec<(String, String)>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    dotenvy::from_path_iter(path)
        .with_context(|| format!("open {}", path.display()))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .with_context(|| format!("parse {}", path.display()))
}

fn env_file_var(path: &Path, name: &str) -> Result<Option<String>> {
    Ok(env_file_vars(path)?
        .into_iter()
        .rev()
        .find(|(set, _)| set == name)
        .map(|(_, value)| value))
}

/// `secret` as roko may show it: its last four characters, when it is long
/// enough that they give nothing away.
#[must_use]
pub fn masked(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    if chars.len() < 12 {
        return "…".to_string();
    }
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("…{tail}")
}

// -----------------------------------------------------------------------
// Project secrets: .roko/secrets.toml
// -----------------------------------------------------------------------

async fn project_store(cmd: &SecretsCmd, store: &FileStore) -> Result<()> {
    match cmd {
        SecretsCmd::Set { name, value } => {
            let namespace = project_secret_name(name)?;
            let value = value_or_stdin(name, value.as_deref())?;
            store.set(&namespace, value).map_err(|e| anyhow!("{e}"))?;
            println!("set {name} in {}", store.path().display());
        }
        SecretsCmd::Get { name } => {
            let namespace = project_secret_name(name)?;
            match store.get(&namespace).map_err(|e| anyhow!("{e}"))? {
                Some(value) => println!("{value}"),
                None => println!("(not set)"),
            }
        }
        SecretsCmd::List { filter } => {
            let mut names: Vec<String> = store
                .list_entries()
                .into_iter()
                .filter(|(category, _)| filter.as_deref().is_none_or(|only| category == only))
                .map(|(category, key)| format!("{category}.{key}"))
                .collect();
            names.sort();
            if names.is_empty() {
                match filter {
                    Some(only) => println!("(no secrets in namespace {only})"),
                    None => println!("(no secrets stored)"),
                }
            }
            for name in names {
                println!("{name}");
            }
        }
        SecretsCmd::Rotate { name, value } => {
            let namespace = project_secret_name(name)?;
            let value = value_or_stdin(name, value.as_deref())?;
            store
                .rotate(&namespace, value)
                .map_err(|e| anyhow!("{e}"))?;
            rotated(name).await?;
            println!("rotated {name} in {}", store.path().display());
        }
        SecretsCmd::Check => unreachable!("dispatch_secrets runs `check` itself"),
    }
    Ok(())
}

/// The namespace a project secret's `namespace.key` name gives.
fn project_secret_name(name: &str) -> Result<Namespace> {
    Namespace::parse(name.trim()).map_err(|error| {
        anyhow!("a project secret's name is `namespace.key`, such as webhook.github: {error}")
    })
}

// -----------------------------------------------------------------------
// Shared steps
// -----------------------------------------------------------------------

/// `given`, else the value on stdin, its trailing newline dropped. An empty
/// value is refused: it would only hide that the key is missing.
fn value_or_stdin(name: &str, given: Option<&str>) -> Result<String> {
    let value = match given {
        Some(value) => value.to_string(),
        None => {
            let mut buf = String::new();
            std::io::stdin()
                .read_to_string(&mut buf)
                .context("read the secret's value from stdin")?;
            buf.trim_end_matches(['\n', '\r']).to_string()
        }
    };
    if value.trim().is_empty() {
        bail!("no value for {name}: give it after the name, or on stdin");
    }
    Ok(value)
}

/// Record a rotation of `name` and ask a running daemon to reload.
async fn rotated(name: &str) -> Result<()> {
    log_rotation_event(name)?;
    // A daemon that is not running needs no reload.
    send_reload_signal_to_daemon().await.ok();
    Ok(())
}

/// Audit log entry for secret rotation events.
#[derive(Debug, Serialize, Deserialize)]
struct SecretRotationAuditEntry {
    /// The secret's name: a variable, or a project secret's `namespace.key`.
    key_name: String,
    /// ISO 8601 timestamp of rotation
    rotated_at: String,
    /// User who rotated the secret (from env or "unknown")
    rotated_by: String,
}

/// Append a rotation event to ~/.roko/secrets/audit.jsonl
fn log_rotation_event(name: &str) -> Result<()> {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    let audit_dir = RokoLayout::for_project(&home).secrets_audit_dir();
    fs::create_dir_all(&audit_dir)
        .with_context(|| format!("create audit directory {}", audit_dir.display()))?;

    let audit_path = audit_dir.join("audit.jsonl");
    let entry = SecretRotationAuditEntry {
        key_name: name.to_string(),
        rotated_at: Utc::now().to_rfc3339(),
        rotated_by: std::env::var("USER").unwrap_or_else(|_| "unknown".to_string()),
    };
    let line = serde_json::to_string(&entry).context("serialize rotation audit entry")?;

    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options
        .open(&audit_path)
        .with_context(|| format!("open audit log at {}", audit_path.display()))?;
    file.write_all(format!("{line}\n").as_bytes())
        .with_context(|| format!("write audit log at {}", audit_path.display()))?;
    Ok(())
}

/// Send a hot-swap reload signal to the running daemon via IPC.
///
/// This allows the daemon to re-establish provider connections with the new
/// secret key without requiring a restart. If the daemon is not running,
/// this silently succeeds.
async fn send_reload_signal_to_daemon() -> Result<()> {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    // A daemon under a path too long for `sun_path` listens where its
    // pointer file says (gap-604ff6).
    let home_socket = RokoLayout::for_project(&home).daemon_socket_path();
    let socket_path = crate::state_hub_ipc::bound_socket_path(&home_socket);

    // If socket doesn't exist, daemon isn't running — that's fine.
    if !socket_path.exists() {
        return Ok(());
    }

    let Ok(mut stream) = UnixStream::connect(&socket_path).await else {
        // Daemon not running or socket not accessible — this is fine.
        return Ok(());
    };

    // Send "reload" command (plain text, matching daemon_reload pattern in daemon.rs)
    stream
        .write_all(b"reload")
        .await
        .context("send daemon reload request")?;
    stream
        .shutdown()
        .await
        .context("close daemon reload request")?;

    // Read response to confirm receipt
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf).await;

    Ok(())
}

// -----------------------------------------------------------------------
// check: the config file's ${VAR} references
// -----------------------------------------------------------------------

/// Scan the active config file for `${VAR}` references and check them.
///
/// Every referenced variable must be set and non-empty. `GITHUB_TOKEN` is
/// also checked against the GitHub API, and `SLACK_BOT_TOKEN` against
/// Slack's `auth.test`.
///
/// # Errors
///
/// When no config file is found, it does not parse, or a reference is
/// missing or refused.
pub async fn check_config_secrets(workdir: &Path) -> Result<()> {
    let paths = crate::config::resolve_paths(workdir);
    let config_path = secret_check_config_path(&paths)?;
    let text = fs::read_to_string(&config_path)
        .with_context(|| format!("read config {}", config_path.display()))?;
    let tokens = collect_env_tokens(&text)?;

    if tokens.is_empty() {
        println!("no `${{VAR}}` tokens found in {}", config_path.display());
        return Ok(());
    }

    println!(
        "checking {} referenced secret token(s) in {}",
        tokens.len(),
        config_path.display()
    );

    // The async client: this runs inside the command's runtime, where a
    // blocking client's own runtime cannot be dropped.
    let client = reqwest::Client::builder()
        .user_agent("roko-cli/0.1")
        .timeout(Duration::from_secs(10))
        .build()
        .context("build HTTP client")?;

    let mut missing = Vec::new();
    let mut invalid = Vec::new();

    for token in tokens {
        let verdict = match std::env::var(&token) {
            Ok(value) if !value.is_empty() => match SecretValidationTarget::of(&token) {
                Some(target) => match target.validate(&client, &value).await {
                    Ok(()) => format!("valid ({})", target.label()),
                    Err(err) => {
                        invalid.push(format!("{token}: {err}"));
                        format!("invalid ({err})")
                    }
                },
                None => "present".to_string(),
            },
            _ => {
                missing.push(token.clone());
                "missing".to_string()
            }
        };
        println!("  {token}: {verdict}");
    }

    if missing.is_empty() && invalid.is_empty() {
        println!("all referenced secret tokens are set and valid");
        return Ok(());
    }

    let mut message = String::from("secret check failed");
    if !missing.is_empty() {
        message.push_str(&format!("\nmissing: {}", missing.join(", ")));
    }
    if !invalid.is_empty() {
        message.push_str(&format!("\ninvalid: {}", invalid.join(", ")));
    }
    Err(anyhow!(message))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SecretValidationTarget {
    GitHub,
    Slack,
}

impl SecretValidationTarget {
    fn of(var: &str) -> Option<Self> {
        match var {
            "GITHUB_TOKEN" | "GH_TOKEN" => Some(Self::GitHub),
            "SLACK_BOT_TOKEN" | "SLACK_TOKEN" => Some(Self::Slack),
            _ => None,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub API",
            Self::Slack => "Slack API",
        }
    }

    async fn validate(self, client: &reqwest::Client, token: &str) -> Result<()> {
        match self {
            Self::GitHub => {
                let response = client
                    .get("https://api.github.com/user")
                    .bearer_auth(token)
                    .send()
                    .await
                    .context("call GitHub API")?;
                if response.status().is_success() {
                    return Ok(());
                }
                Err(anyhow!("GitHub API returned {}", response.status()))
            }
            Self::Slack => {
                let response = client
                    .post("https://slack.com/api/auth.test")
                    .bearer_auth(token)
                    .send()
                    .await
                    .context("call Slack API")?;
                let status = response.status();
                let body: serde_json::Value =
                    response.json().await.context("parse Slack API response")?;
                if body.get("ok").and_then(serde_json::Value::as_bool) == Some(true) {
                    return Ok(());
                }
                let error = body
                    .get("error")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unknown error");
                Err(anyhow!("Slack API returned {status} ({error})"))
            }
        }
    }
}

fn secret_check_config_path(paths: &crate::config::ConfigPaths) -> Result<PathBuf> {
    if let Some(path) = &paths.env_override {
        return Ok(path.clone());
    }
    if let Some(path) = &paths.project {
        return Ok(path.clone());
    }
    if let Some(global) = &paths.global
        && global.is_file()
    {
        return Ok(global.clone());
    }
    Err(anyhow!("no config file found to check"))
}

fn collect_env_tokens(text: &str) -> Result<BTreeSet<String>> {
    let value: toml::Value = toml::from_str(text).context("parse config toml")?;
    let mut tokens = BTreeSet::new();
    collect_env_tokens_from_value(&value, &mut tokens);
    Ok(tokens)
}

fn collect_env_tokens_from_value(value: &toml::Value, tokens: &mut BTreeSet<String>) {
    match value {
        toml::Value::String(s) => collect_env_tokens_from_string(s, tokens),
        toml::Value::Array(items) => {
            for item in items {
                collect_env_tokens_from_value(item, tokens);
            }
        }
        toml::Value::Table(entries) => {
            for item in entries.values() {
                collect_env_tokens_from_value(item, tokens);
            }
        }
        _ => {}
    }
}

fn collect_env_tokens_from_string(input: &str, tokens: &mut BTreeSet<String>) {
    let mut rest = input;
    while let Some(start) = rest.find("${") {
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            break;
        };
        let candidate = &after[..end];
        if !candidate.is_empty()
            && candidate
                .chars()
                .all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
        {
            tokens.insert(candidate.to_string());
        }
        rest = &after[end + 1..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Wrapper {
        #[command(subcommand)]
        cmd: SecretsCmd,
    }

    fn parse(args: &[&str]) -> SecretsCmd {
        Wrapper::parse_from(std::iter::once("test").chain(args.iter().copied())).cmd
    }

    #[test]
    fn secrets_cmd_parses_a_name_and_an_optional_value() {
        match parse(&["set", "ANTHROPIC_API_KEY"]) {
            SecretsCmd::Set { name, value } => {
                assert_eq!(name, "ANTHROPIC_API_KEY");
                assert!(value.is_none());
            }
            other => panic!("expected Set, got {other:?}"),
        }
        match parse(&["set", "OPENAI_API_KEY", "sk-proj-x"]) {
            SecretsCmd::Set { value, .. } => assert_eq!(value.as_deref(), Some("sk-proj-x")),
            other => panic!("expected Set, got {other:?}"),
        }
        assert!(
            matches!(parse(&["get", "webhook.github"]), SecretsCmd::Get { name } if name == "webhook.github")
        );
        assert!(matches!(
            parse(&["list"]),
            SecretsCmd::List { filter: None }
        ));
        assert!(
            matches!(parse(&["list", "llm"]), SecretsCmd::List { filter: Some(only) } if only == "llm")
        );
        assert!(matches!(
            parse(&["rotate", "ANTHROPIC_API_KEY"]),
            SecretsCmd::Rotate { value: None, .. }
        ));
        assert!(matches!(parse(&["check"]), SecretsCmd::Check));
    }

    #[test]
    fn a_command_without_its_value_asks_for_it_once() {
        let mut cmd = parse(&["set", "ANTHROPIC_API_KEY"]);
        assert_eq!(cmd.missing_value(), Some("ANTHROPIC_API_KEY"));
        cmd.supply_value("sk-ant-typed".to_string());
        assert_eq!(cmd.missing_value(), None);
        assert!(matches!(cmd, SecretsCmd::Set { value: Some(v), .. } if v == "sk-ant-typed"));
        assert_eq!(parse(&["get", "X"]).missing_value(), None);
    }

    #[test]
    fn provider_key_names_are_variables_and_a_dotted_name_points_at_project() {
        for name in [
            "ANTHROPIC_API_KEY",
            "ROKO__SERVE__AUTH__API_KEY",
            "_PRIVATE",
            "K2",
        ] {
            assert_eq!(provider_key_name(name).unwrap(), name);
        }
        let dotted = provider_key_name("llm.anthropic").unwrap_err().to_string();
        assert!(dotted.contains("--project llm.anthropic"), "{dotted}");
        for name in ["llm", "anthropic_api_key", "2KEY", "KEY-NAME", "", "A B"] {
            assert!(provider_key_name(name).is_err(), "{name:?}");
        }
    }

    #[test]
    fn upsert_env_assignment_appends_replaces_and_fills_a_placeholder() {
        assert_eq!(
            upsert_env_assignment("EXISTING=1\n# comment", "NEW_SECRET", "value"),
            "EXISTING=1\n# comment\nNEW_SECRET=value\n"
        );
        assert_eq!(
            upsert_env_assignment("NAME=old\nOTHER=keep\n", "NAME", "fresh"),
            "NAME=fresh\nOTHER=keep\n"
        );
        assert_eq!(
            upsert_env_assignment("export NAME=old\n", "NAME", "fresh"),
            "NAME=fresh\n"
        );
        // The template's empty placeholder is filled in place; a key a person
        // commented out stays as they left it.
        assert_eq!(
            upsert_env_assignment(
                "# OPENAI_API_KEY=\n# ANTHROPIC_API_KEY=\n",
                "ANTHROPIC_API_KEY",
                "k"
            ),
            "# OPENAI_API_KEY=\nANTHROPIC_API_KEY=k\n"
        );
        assert_eq!(
            upsert_env_assignment("# ANTHROPIC_API_KEY=sk-old\n", "ANTHROPIC_API_KEY", "k"),
            "# ANTHROPIC_API_KEY=sk-old\nANTHROPIC_API_KEY=k\n"
        );
    }

    #[test]
    fn set_env_file_var_writes_an_owner_only_file_dotenv_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".roko").join(".env");
        set_env_file_var(&path, "TOKEN", "abc123").unwrap();
        set_env_file_var(&path, "QUOTED", "it's $HOME and \\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert_eq!(
            env_file_vars(&path).unwrap(),
            [
                ("TOKEN".to_string(), "abc123".to_string()),
                ("QUOTED".to_string(), "it's $HOME and \\n".to_string()),
            ]
        );
        assert!(set_env_file_var(&path, "TOKEN", "two\nlines").is_err());
    }

    /// DUR-10: a set waits for the `.env` file's lock, which every set
    /// takes for its read, upsert and replace, so two writers at once never
    /// replace the file from the same old copy and lose one's key.
    #[test]
    fn set_env_file_var_waits_for_the_files_lock() {
        use fs2::FileExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".env");
        set_env_file_var(&path, "FIRST", "one").unwrap();
        let lock = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(roko_fs::sibling_lock_path(&path))
            .unwrap();
        lock.lock_exclusive().unwrap();

        let setter = {
            let path = path.clone();
            std::thread::spawn(move || set_env_file_var(&path, "SECOND", "two"))
        };
        std::thread::sleep(Duration::from_millis(300));
        assert!(!setter.is_finished(), "the set did not wait for the lock");
        assert!(!fs::read_to_string(&path).unwrap().contains("SECOND"));
        fs2::FileExt::unlock(&lock).unwrap();
        setter.join().unwrap().unwrap();
        assert_eq!(
            env_file_vars(&path).unwrap(),
            [
                ("FIRST".to_string(), "one".to_string()),
                ("SECOND".to_string(), "two".to_string()),
            ]
        );
    }

    /// DUR-10: two writers setting different keys over and over end with
    /// both keys at their last values, in an owner-only file.
    #[test]
    fn concurrent_sets_keep_every_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".env");
        let writers: Vec<_> = ["ALPHA", "BETA"]
            .into_iter()
            .map(|name| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for i in 0..40 {
                        set_env_file_var(&path, name, &format!("v{i}")).unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let mut vars = env_file_vars(&path).unwrap();
        vars.sort();
        assert_eq!(
            vars,
            [
                ("ALPHA".to_string(), "v39".to_string()),
                ("BETA".to_string(), "v39".to_string()),
            ]
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn a_provider_key_lands_in_the_user_env_file_from_its_template() {
        let home = tempfile::tempdir().unwrap();
        let path =
            store_provider_key(home.path(), "ANTHROPIC_API_KEY", "sk-ant-0123456789").unwrap();
        assert_eq!(path, home.path().join(".roko").join(".env"));
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("# OPENAI_API_KEY="),
            "the template's other lines stay: {text}"
        );
        let set: Vec<&str> = text
            .lines()
            .filter(|line| line.contains("ANTHROPIC_API_KEY"))
            .collect();
        assert_eq!(set, ["ANTHROPIC_API_KEY=sk-ant-0123456789"]);
        assert_eq!(
            env_file_var(&path, "ANTHROPIC_API_KEY").unwrap().as_deref(),
            Some("sk-ant-0123456789")
        );
        assert!(store_provider_key(home.path(), "llm.anthropic", "x").is_err());
    }

    /// `roko setup` creates `~/.roko/.env` once, owner-only and setting no
    /// key, and never touches an existing one.
    #[test]
    fn the_user_env_file_is_created_once_from_the_template() {
        let home = tempfile::tempdir().unwrap();
        let path = ensure_user_env_file(home.path())
            .unwrap()
            .expect("a new file");
        assert_eq!(path, home.path().join(".roko/.env"));
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.lines().all(|line| line.starts_with('#')),
            "the template sets a variable: {text}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        fs::write(&path, "KEPT=1\n").unwrap();
        assert_eq!(ensure_user_env_file(home.path()).unwrap(), None);
        assert_eq!(fs::read_to_string(&path).unwrap(), "KEPT=1\n");
    }

    #[test]
    fn masked_shows_only_a_long_secrets_last_four_characters() {
        assert_eq!(masked("sk-ant-api03-0123456789"), "…6789");
        assert_eq!(masked("short"), "…");
    }

    #[test]
    fn collect_env_tokens_dedupes_nested_strings() {
        let text = r#"
            [agent]
            command = "runner-${GITHUB_TOKEN}"
            args = ["--flag=${SLACK_BOT_TOKEN}", "plain", "again-${GITHUB_TOKEN}"]

            [prompt]
            role = "use ${ANTHROPIC_API_KEY}"
        "#;
        let tokens = collect_env_tokens(text).unwrap();
        assert_eq!(
            tokens.into_iter().collect::<Vec<_>>(),
            vec![
                "ANTHROPIC_API_KEY".to_string(),
                "GITHUB_TOKEN".to_string(),
                "SLACK_BOT_TOKEN".to_string(),
            ]
        );
    }

    #[test]
    fn secret_validation_target_recognizes_known_tokens() {
        assert_eq!(
            SecretValidationTarget::of("GITHUB_TOKEN"),
            Some(SecretValidationTarget::GitHub)
        );
        assert_eq!(
            SecretValidationTarget::of("SLACK_BOT_TOKEN"),
            Some(SecretValidationTarget::Slack)
        );
        assert!(SecretValidationTarget::of("ANTHROPIC_API_KEY").is_none());
    }

    #[tokio::test]
    async fn project_get_and_list_on_an_empty_store() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(".roko")).unwrap();
        let get = SecretsCmd::Get {
            name: "llm.anthropic".into(),
        };
        dispatch_secrets(&get, SecretScope::Project, dir.path())
            .await
            .unwrap();
        let list = SecretsCmd::List { filter: None };
        dispatch_secrets(&list, SecretScope::Project, dir.path())
            .await
            .unwrap();
        let bad = SecretsCmd::Get { name: "llm".into() };
        let refused = dispatch_secrets(&bad, SecretScope::Project, dir.path())
            .await
            .unwrap_err();
        assert!(refused.to_string().contains("namespace.key"), "{refused}");
    }
}
