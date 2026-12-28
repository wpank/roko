//! Adapter for the Google Gemini CLI subprocess provider.
//!
//! This adapter spawns the `gemini` binary (Google Gemini CLI) as a subprocess.
//! Unlike the Gemini API backends, this uses Google OAuth authentication rather
//! than an API key — users authenticate via `gemini /auth` beforehand.
//!
//! The adapter runs the CLI as an [`ExecAgent`](crate::ExecAgent): `gemini -m
//! <slug> -p`, the system prompt ahead of the prompt on stdin, and what roko
//! holds the run to in a system settings file of the run's own, which the CLI
//! reads above the user's and the workspace's settings: the turn cap, and the
//! tools of a contract that restricts them or keeps its role off the network.
//!
//! # A contract's tools (gap-499894)
//!
//! The CLI runs its own tools, out of reach of roko's tool policy, so a run
//! under a contract that restricts its role's tools, or whose role may not
//! reach the network ([`role_network`]: every role but the researcher), gets
//! them as the CLI's own allowlist, `tools.core`: the built-in tools whose
//! roko counterpart the contract permits ([`GEMINI_TOOLS`]), the web tools
//! only for a role that may reach the network. The CLI registers no built-in
//! tool that list leaves out, which fails closed for a tool roko has no name
//! for (`save_memory`, `invoke_agent`, `activate_skill`, the trackers) and
//! for one a newer CLI adds. The CLI's policy engine also turns the list
//! into allow rules, so a listed tool runs without asking in every approval
//! mode, as the contract permits it. MCP servers and discovered tools are shut
//! out: `mcp.allowed` names a server nobody has (an empty list would allow
//! all), `mcp.excluded = ["*"]` denies every MCP tool, and the discovery and
//! call commands are empty. An argument that would widen that again
//! (`--allowed-tools`, `--allowed-mcp-server-names`, `--policy`,
//! `--admin-policy`) is refused before the CLI starts. The settings only
//! narrow the system settings the run would otherwise read: their own
//! `tools.core` keeps only the tools roko's list holds. The names and the
//! precedence are Gemini CLI 0.41's.
//!
//! # Configuration
//!
//! ```toml
//! [providers.gemini-cli]
//! kind = "gemini_cli"
//! # No api_key_env — uses Google OAuth via `gemini /auth`
//! # Optional: override the binary path
//! command = "gemini"   # default
//!
//! [models.gemini-3-flash]
//! provider = "gemini-cli"
//! slug = "gemini-3-flash-preview"
//! ```

use crate::Agent;
use crate::exec::ExecAgent;
use crate::provider::pre_flight::binary_on_path;
use crate::provider::{
    AgentCreationError, AgentOptions, ContractEnforcement, ProviderAdapter, TurnCapEnforcement,
    configured_resource_limits, provider_credential_scrub,
};
use crate::safety::contract::AgentContract;
use crate::safety::role_network;
use roko_core::agent::ProviderKind;
use roko_core::config::schema::{ModelProfile, ProviderConfig};
use roko_std::tool::builtin::{
    bash, edit_file, glob, grep, ls, read_file, todo_write, web_fetch, web_search, write_file,
};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// Default Gemini CLI binary name.
const DEFAULT_GEMINI_COMMAND: &str = "gemini";

/// The environment variable that points the Gemini CLI at its system
/// settings file, whose settings override the user's and the project's.
const SYSTEM_SETTINGS_ENV: &str = "GEMINI_CLI_SYSTEM_SETTINGS_PATH";

/// The name prefix of the system settings file roko writes for a Gemini CLI
/// run with a turn cap or a contract that narrows its tools
/// ([`run_settings_file`]). The variable that names the file marks the
/// agent's processes as roko's, and `roko safety release` refuses to run
/// under it (find-d05b5e).
pub const SYSTEM_SETTINGS_FILE_PREFIX: &str = "roko-gemini-settings-";

/// The one MCP server a run whose contract restricts its tools may connect
/// to: a name no server has.
const NO_MCP_SERVER: &str = "roko-allows-no-mcp-server";

/// The Gemini CLI's built-in tools a contract can let a run call, each with
/// the roko tool whose permission it needs. A built-in tool missing here
/// never runs under a contract that restricts tools.
const GEMINI_TOOLS: &[(&str, &str)] = &[
    ("read_file", read_file::NAME),
    ("read_many_files", read_file::NAME),
    ("list_directory", ls::NAME),
    ("glob", glob::NAME),
    ("grep_search", grep::NAME),
    // `grep_search`'s name before Gemini CLI 0.2x, which newer CLIs still
    // accept for it.
    ("search_file_content", grep::NAME),
    ("replace", edit_file::NAME),
    ("write_file", write_file::NAME),
    ("run_shell_command", bash::NAME),
    ("list_background_processes", bash::NAME),
    ("read_background_output", bash::NAME),
    ("web_fetch", web_fetch::NAME),
    ("google_web_search", web_search::NAME),
    ("write_todos", todo_write::NAME),
];

/// The built-in tools a run under `contract` may call, in the CLI's names,
/// sorted: those whose roko counterpart the contract permits, the web tools
/// only while its role may reach the network ([`role_network`]). `None` for a
/// contract that restricts no tool and lets its role reach the network: an
/// auto-fixer's restricts none, but its role is kept off the network, so its
/// run gets the list too, and with it no MCP server.
fn permitted_gemini_tools(contract: &AgentContract) -> Option<Vec<&'static str>> {
    let network = role_network(contract);
    if network && !contract.has_tool_restrictions() {
        return None;
    }
    let mut tools: Vec<&'static str> = GEMINI_TOOLS
        .iter()
        .filter(|(_, roko)| {
            contract.permits_tool(roko)
                && (![web_fetch::NAME, web_search::NAME].contains(roko) || network)
        })
        .map(|(gemini, _)| *gemini)
        .collect();
    tools.sort_unstable();
    Some(tools)
}

/// Whether `argument` would widen what the CLI may call past the system
/// settings of a run whose contract restricts its tools: allow rules above
/// the settings' own, or MCP servers past their allowlist.
fn widens_tools(argument: &str) -> bool {
    let flag = argument.split_once('=').map_or(argument, |(flag, _)| flag);
    matches!(
        flag,
        "--allowed-tools" | "--allowed-mcp-server-names" | "--policy" | "--admin-policy"
    )
}

/// What roko holds one run to, in the system settings it writes for it.
#[derive(Debug, Default)]
struct RunSettings {
    /// The turn cap (gap-130413).
    max_turns: Option<u32>,
    /// The built-in tools the run may call, when its contract narrows them
    /// ([`permitted_gemini_tools`]).
    tools: Option<Vec<&'static str>>,
}

impl RunSettings {
    /// Whether the run needs a settings file of its own.
    const fn is_empty(&self) -> bool {
        self.max_turns.is_none() && self.tools.is_none()
    }

    /// `root`, the system settings the run would otherwise read, held to
    /// these settings: a lower turn cap they set is kept, and so is a
    /// narrower `tools.core`.
    fn apply(&self, root: &mut Map<String, Value>) {
        if let Some(max_turns) = self.max_turns {
            let model = object_at(root, "model");
            let turns = model
                .get("maxSessionTurns")
                .and_then(Value::as_i64)
                .filter(|turns| *turns >= 0)
                .map_or(i64::from(max_turns), |turns| {
                    turns.min(i64::from(max_turns))
                });
            model.insert("maxSessionTurns".to_string(), Value::from(turns));
        }
        if let Some(permitted) = &self.tools {
            let tools = object_at(root, "tools");
            // A `tools.core` entry may narrow a tool (`run_shell_command(git
            // status)`); it is kept when roko's list holds the tool.
            let core: Vec<Value> = match tools.get("core").and_then(Value::as_array) {
                Some(inherited) => inherited
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|entry| {
                        let name = entry.split_once('(').map_or(*entry, |(name, _)| name);
                        permitted.contains(&name.trim())
                    })
                    .map(Value::from)
                    .collect(),
                None => permitted.iter().copied().map(Value::from).collect(),
            };
            tools.insert("core".to_string(), Value::Array(core));
            tools.insert("discoveryCommand".to_string(), Value::from(""));
            tools.insert("callCommand".to_string(), Value::from(""));
            let mcp = object_at(root, "mcp");
            mcp.insert("allowed".to_string(), serde_json::json!([NO_MCP_SERVER]));
            mcp.insert("excluded".to_string(), serde_json::json!(["*"]));
        }
    }
}

/// The object at `key` in `root`, made one when it is missing or is not.
fn object_at<'a>(root: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let value = root.entry(key).or_insert_with(|| Value::Object(Map::new()));
    if !value.is_object() {
        *value = Value::Object(Map::new());
    }
    value.as_object_mut().expect("made an object above")
}

/// The Gemini CLI's own system settings file on this platform. This crate's
/// tests look at a path that never exists instead, so that they do not
/// depend on the host's settings.
fn default_system_settings() -> PathBuf {
    if cfg!(test) {
        return PathBuf::from("/nonexistent/roko-tests/gemini-cli-system-settings.json");
    }
    PathBuf::from(if cfg!(target_os = "macos") {
        "/Library/Application Support/GeminiCli/settings.json"
    } else if cfg!(windows) {
        r"C:\ProgramData\gemini-cli\settings.json"
    } else {
        "/etc/gemini-cli/settings.json"
    })
}

/// A system settings file for a run held to `settings`: the system
/// settings at `inherited` (else the platform's) with them applied
/// ([`RunSettings::apply`]). The file is removed when the returned path is
/// dropped.
fn run_settings_file(
    settings: &RunSettings,
    inherited: Option<&Path>,
) -> std::io::Result<tempfile::TempPath> {
    let source = inherited.map_or_else(default_system_settings, Path::to_path_buf);
    let mut root = match std::fs::read_to_string(&source)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    {
        Some(Value::Object(root)) => root,
        _ => Map::new(),
    };
    settings.apply(&mut root);
    let text = serde_json::to_vec_pretty(&Value::Object(root)).map_err(std::io::Error::other)?;
    let mut file = tempfile::Builder::new()
        .prefix(SYSTEM_SETTINGS_FILE_PREFIX)
        .suffix(".json")
        .tempfile()?;
    std::io::Write::write_all(&mut file, &text)?;
    Ok(file.into_temp_path())
}

/// Gemini headless stream-JSON translation.
pub mod stream;

/// Provider adapter for the Gemini CLI subprocess.
pub struct GeminiCliAdapter;

impl ProviderAdapter for GeminiCliAdapter {
    fn kind(&self) -> ProviderKind {
        ProviderKind::GeminiCli
    }

    fn create_agent(
        &self,
        provider: &ProviderConfig,
        model: &ModelProfile,
        options: &AgentOptions,
    ) -> Result<Box<dyn Agent>, AgentCreationError> {
        if provider.kind != self.kind() {
            return Err(AgentCreationError::InvalidKind(provider.kind));
        }

        let command = provider
            .command
            .as_deref()
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty())
            .unwrap_or(DEFAULT_GEMINI_COMMAND);

        // Pre-flight: the binary must be present on PATH before we attempt to
        // spawn. Report a clear error rather than falling back silently.
        if !binary_on_path(command) {
            return Err(AgentCreationError::BinaryNotFound(format!(
                "{command} (Gemini CLI — install from https://github.com/google-gemini/gemini-cli \
                 or configure providers.*.command in roko.toml)"
            )));
        }

        // The contract's tools go in as the CLI's own allowlist (see the
        // module doc); an argument that would widen it is refused.
        let tools = options
            .agent_contract
            .as_ref()
            .and_then(permitted_gemini_tools);
        if tools.is_some()
            && let Some(argument) = provider
                .args
                .iter()
                .flatten()
                .chain(&options.extra_args)
                .find(|argument| widens_tools(argument))
        {
            return Err(AgentCreationError::ConflictingArgument {
                provider: self.kind(),
                argument: argument.clone(),
            });
        }

        let working_dir = options
            .working_dir
            .clone()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

        let timeout_ms = options.effective_timeout_ms(provider.timeout_ms);

        // Build the argument list for `gemini -m <slug> -p`.
        // -m selects the model; -p signals non-interactive prompt mode (reads stdin).
        let mut extra_args = vec!["-m".to_string(), model.slug.clone(), "-p".to_string()];

        // Append provider-level args (e.g. `--sandbox`, `--debug`) before option-level args.
        if let Some(provider_args) = &provider.args {
            extra_args.extend(provider_args.iter().cloned());
        }
        extra_args.extend(options.extra_args.iter().cloned());

        let name = if options.name.is_empty() {
            format!("gemini-cli:{}", model.slug)
        } else {
            options.name.clone()
        };

        let safety = options.safety_layer_for("gemini-cli");
        let mut agent = ExecAgent::new(command, extra_args, safety)
            .with_timeout_ms(timeout_ms)
            .with_name(name)
            .with_current_dir(working_dir)
            .with_credential_scrub(provider_credential_scrub(provider, options));

        if let Some(limits) = configured_resource_limits(provider)? {
            agent = agent.with_resource_limits(limits);
        }

        for (key, value) in &options.env {
            agent = agent.with_env_var(key.clone(), value.clone());
        }
        if let Some(prompt) = &options.system_prompt {
            agent = agent.with_stdin_prefix(prompt.clone());
        }
        // The CLI has no turn flag and no tool flag roko trusts: the turn cap
        // (`model.maxSessionTurns`, gap-130413) and the contract's tools go
        // in through a system settings file of the run's own.
        let run = RunSettings {
            max_turns: options.max_turns,
            tools,
        };
        if !run.is_empty() {
            let inherited = options
                .env
                .iter()
                .rev()
                .find(|(key, _)| key == SYSTEM_SETTINGS_ENV)
                .map(|(_, path)| PathBuf::from(path))
                .or_else(|| std::env::var_os(SYSTEM_SETTINGS_ENV).map(PathBuf::from));
            match run_settings_file(&run, inherited.as_deref()) {
                Ok(settings) => {
                    agent = agent
                        .with_env_var(SYSTEM_SETTINGS_ENV, settings.to_string_lossy().into_owned())
                        .with_scratch_file(settings);
                }
                // Without its settings the run would get every tool.
                Err(error) if run.tools.is_some() => {
                    return Err(AgentCreationError::ContractSettingsUnwritable {
                        provider: self.kind(),
                        reason: error.to_string(),
                    });
                }
                Err(error) => tracing::warn!(
                    %error,
                    "the Gemini CLI's turn cap could not be written: only the attempt timeout \
                     bounds this run"
                ),
            }
        }

        Ok(Box::new(agent))
    }

    /// The Gemini CLI has no turn flag; its cap is the `model.maxSessionTurns`
    /// setting, which this adapter writes into the run's own system settings
    /// file (gap-130413). The CLI stops there, and the stop counts as a
    /// turn-cap hit.
    fn turn_cap_enforcement(&self, _provider: &ProviderConfig) -> TurnCapEnforcement {
        TurnCapEnforcement::Native
    }

    /// The run's settings give the CLI only the built-in tools the contract
    /// permits, the web tools only to a role that may reach the network, and
    /// no MCP server ([`permitted_gemini_tools`]).
    fn contract_enforcement(&self, _provider: &ProviderConfig) -> ContractEnforcement {
        ContractEnforcement::ALL
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roko_core::config::DEFAULT_TTFT_TIMEOUT_MS;

    fn gemini_cli_provider(command: Option<&str>) -> ProviderConfig {
        ProviderConfig {
            kind: ProviderKind::GeminiCli,
            base_url: None,
            api_key_env: None,
            command: command.map(str::to_string),
            args: None,
            timeout_ms: Some(30_000),
            ttft_timeout_ms: Some(DEFAULT_TTFT_TIMEOUT_MS),
            connect_timeout_ms: None,
            extra_headers: None,
            max_concurrent: None,
            limits: None,
            require_confirmation: false,
            stream_usage: None,
            billing: None,
        }
    }

    fn gemini_cli_model() -> ModelProfile {
        ModelProfile {
            provider: "gemini-cli".to_string(),
            slug: "gemini-3-flash-preview".to_string(),
            context_window: 1_048_576,
            max_output: Some(8_192),
            supports_tools: false,
            ..Default::default()
        }
    }

    #[test]
    fn gemini_cli_adapter_kind() {
        assert_eq!(GeminiCliAdapter.kind(), ProviderKind::GeminiCli);
    }

    #[test]
    fn gemini_cli_adapter_rejects_wrong_kind() {
        let provider = ProviderConfig {
            kind: ProviderKind::GeminiApi,
            ..gemini_cli_provider(None)
        };
        let result =
            GeminiCliAdapter.create_agent(&provider, &gemini_cli_model(), &AgentOptions::default());
        let Err(err) = result else {
            panic!("expected Err, got Ok");
        };
        assert!(matches!(err, AgentCreationError::InvalidKind(_)));
    }

    #[test]
    fn gemini_cli_adapter_missing_binary_returns_binary_not_found() {
        let provider = gemini_cli_provider(Some("roko-nonexistent-gemini-binary-xyz-090"));
        let result =
            GeminiCliAdapter.create_agent(&provider, &gemini_cli_model(), &AgentOptions::default());
        let Err(err) = result else {
            panic!("expected Err, got Ok");
        };
        if let AgentCreationError::BinaryNotFound(ref msg) = err {
            assert!(
                msg.contains("roko-nonexistent-gemini-binary-xyz-090"),
                "error message should include the missing binary name: {msg}"
            );
        } else {
            panic!("expected BinaryNotFound, got {err:?}");
        }
    }

    /// The agent runs under the caller's role-scoped safety layer, never a
    /// fixed one of the adapter's own: a layer whose sandbox refuses every
    /// subprocess stops the CLI before it starts, and the layer's own scrub
    /// patterns clean what the CLI prints.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_gemini_cli_agent_runs_under_the_caller_s_safety_layer() {
        use crate::safety::{SafetyLayer, SandboxLevel};
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().expect("tempdir");
        let started = tmp.path().join("started");
        let script = tmp.path().join("gemini-fake.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\ncat >/dev/null\ntouch '{}'\necho 'reviewer-secret-4242'\n",
                started.display()
            ),
        )
        .expect("write fake gemini");
        let mut permissions = std::fs::metadata(&script).expect("metadata").permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&script, permissions).expect("make executable");
        let provider = gemini_cli_provider(Some(&script.display().to_string()));
        let prompt = roko_core::Signal::builder(roko_core::Kind::Prompt)
            .body(roko_core::Body::text("hi"))
            .build();
        let run = |layer: SafetyLayer| {
            let provider = provider.clone();
            let prompt = prompt.clone();
            async move {
                let options = AgentOptions {
                    safety_layer: Some(layer),
                    ..AgentOptions::default()
                };
                let agent = GeminiCliAdapter
                    .create_agent(&provider, &gemini_cli_model(), &options)
                    .expect("create agent");
                let result = agent.run(&prompt, &roko_core::Context::now()).await;
                let text = result.output.body.as_text().expect("output").to_string();
                (result.success, text)
            }
        };
        let reviewer = SafetyLayer::with_defaults().with_role("reviewer");

        let mut quarantined = reviewer.clone();
        quarantined.sandbox_level = SandboxLevel::Quarantine;
        let (success, text) = run(quarantined).await;
        assert!(!success, "a quarantined layer refuses the CLI: {text}");
        assert!(text.contains("blocked by safety layer"), "{text}");
        assert!(!started.exists(), "the CLI must not start");

        let mut scrubbing = reviewer;
        scrubbing
            .scrub_policy
            .extra_patterns
            .push(r"reviewer-secret-\d+".to_string());
        let (success, text) = run(scrubbing).await;
        assert!(success, "{text}");
        assert!(started.exists(), "the CLI ran");
        assert!(!text.contains("reviewer-secret-4242"), "{text}");
    }

    /// gap-130413: a run with a turn cap gets it as the Gemini CLI's
    /// `model.maxSessionTurns`, in a system settings file of its own that
    /// keeps the system settings it would otherwise read and a lower limit
    /// they set, and is removed with the agent; the CLI's stop there is a
    /// turn-cap hit.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_gemini_cli_attempt_runs_under_roko_s_turn_cap() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().expect("tempdir");
        // Prints the settings file it was pointed at, and what is in it.
        let script = tmp.path().join("gemini-fake.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' \"$GEMINI_CLI_SYSTEM_SETTINGS_PATH\"\ncat \"$GEMINI_CLI_SYSTEM_SETTINGS_PATH\"\n",
        )
        .expect("write fake gemini");
        let mut permissions = std::fs::metadata(&script).expect("metadata").permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&script, permissions).expect("make executable");
        let provider = gemini_cli_provider(Some(&script.display().to_string()));
        let prompt = roko_core::Signal::builder(roko_core::Kind::Prompt)
            .body(roko_core::Body::text("hi"))
            .build();
        let run = |options: AgentOptions| {
            let provider = provider.clone();
            let prompt = prompt.clone();
            async move {
                let agent = GeminiCliAdapter
                    .create_agent(&provider, &gemini_cli_model(), &options)
                    .expect("create agent");
                let result = agent.run(&prompt, &roko_core::Context::now()).await;
                assert!(result.success, "{:?}", result.output.body.as_text());
                let text = result.output.body.as_text().expect("output").to_string();
                drop(agent);
                let (path, settings) = text.split_once('\n').expect("path, then settings");
                let settings: Value = serde_json::from_str(settings).expect("settings JSON");
                (PathBuf::from(path), settings)
            }
        };

        let (path, settings) = run(AgentOptions {
            max_turns: Some(7),
            ..AgentOptions::default()
        })
        .await;
        assert_eq!(settings["model"]["maxSessionTurns"], 7, "{settings}");
        assert!(!path.exists(), "removed with the agent: {}", path.display());

        let system = tmp.path().join("system-settings.json");
        std::fs::write(
            &system,
            r#"{"general": {"vimMode": true}, "model": {"maxSessionTurns": 3}}"#,
        )
        .expect("write system settings");
        let (_, settings) = run(AgentOptions {
            max_turns: Some(7),
            env: vec![(
                SYSTEM_SETTINGS_ENV.to_string(),
                system.display().to_string(),
            )],
            ..AgentOptions::default()
        })
        .await;
        assert_eq!(settings["model"]["maxSessionTurns"], 3, "{settings}");
        assert_eq!(settings["general"]["vimMode"], true, "{settings}");

        let stop = "exit 53: Reached max session turns for this session. Increase the number of \
                    turns by specifying maxSessionTurns in settings.json.";
        assert!(super::super::error_classify::detect_turn_cap(stop).is_some());
        assert_eq!(
            GeminiCliAdapter.turn_cap_enforcement(&provider),
            TurnCapEnforcement::Native
        );
    }

    /// A fake `gemini` that prints the system settings file it was pointed
    /// at, or `{}` when it was pointed at none.
    #[cfg(unix)]
    fn settings_printing_gemini(dir: &Path) -> ProviderConfig {
        use std::os::unix::fs::PermissionsExt;

        let script = dir.join("gemini-fake.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\ncat >/dev/null\nif [ -n \"$GEMINI_CLI_SYSTEM_SETTINGS_PATH\" ]; then cat \
             \"$GEMINI_CLI_SYSTEM_SETTINGS_PATH\"; else echo '{}'; fi\n",
        )
        .expect("write fake gemini");
        let mut permissions = std::fs::metadata(&script).expect("metadata").permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&script, permissions).expect("make executable");
        gemini_cli_provider(Some(&script.display().to_string()))
    }

    /// The system settings a Gemini CLI run under `options` starts with.
    #[cfg(unix)]
    async fn run_settings_of(provider: &ProviderConfig, options: AgentOptions) -> Value {
        let agent = GeminiCliAdapter
            .create_agent(provider, &gemini_cli_model(), &options)
            .expect("create agent");
        let prompt = roko_core::Signal::builder(roko_core::Kind::Prompt)
            .body(roko_core::Body::text("hi"))
            .build();
        let result = agent.run(&prompt, &roko_core::Context::now()).await;
        let text = result.output.body.as_text().expect("output").to_string();
        assert!(result.success, "{text}");
        serde_json::from_str(&text).expect("settings JSON")
    }

    /// gap-499894: a Gemini CLI run under a contract that names the only
    /// tools its role may use gets that allowlist in its system settings, in
    /// the CLI's own tool names (`tools.core`), with every MCP server and
    /// discovered tool shut out; a deny-all contract leaves it no tool at
    /// all, and a run without a contract gets no settings of roko's.
    #[cfg(unix)]
    #[tokio::test]
    async fn gemini_cli_contract_allowlist_is_enforced_or_refused() {
        use crate::safety::contract::AgentContract;

        let tmp = tempfile::tempdir().expect("tempdir");
        let provider = settings_printing_gemini(tmp.path());
        let under = |contract: AgentContract| AgentOptions {
            agent_contract: Some(contract),
            ..AgentOptions::default()
        };

        let allowlist = AgentContract {
            allowed_tools: Some(vec!["read_file".to_string(), "grep".to_string()]),
            ..AgentContract::default()
        };
        let settings = run_settings_of(&provider, under(allowlist)).await;
        assert_eq!(
            settings["tools"]["core"],
            serde_json::json!([
                "grep_search",
                "read_file",
                "read_many_files",
                "search_file_content"
            ]),
            "{settings}"
        );
        assert_eq!(settings["tools"]["discoveryCommand"], "", "{settings}");
        assert_eq!(settings["tools"]["callCommand"], "", "{settings}");
        assert_eq!(
            settings["mcp"]["allowed"],
            serde_json::json!([NO_MCP_SERVER]),
            "{settings}"
        );
        assert_eq!(settings["mcp"]["excluded"], serde_json::json!(["*"]));

        let deny_all = AgentContract::restricted("unknown-role");
        let settings = run_settings_of(&provider, under(deny_all)).await;
        assert_eq!(
            settings["tools"]["core"],
            serde_json::json!([]),
            "{settings}"
        );

        let settings = run_settings_of(&provider, AgentOptions::default()).await;
        assert_eq!(settings, serde_json::json!({}));
    }

    /// gap-499894: a role's forbidden tools keep their Gemini CLI tools out
    /// of the run, and so does a tool roko has no name for: a researcher may
    /// read and search the web but not edit, write or run commands, and no
    /// role saves memories or starts a subagent through the CLI.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_gemini_cli_researcher_gets_only_its_roles_tools() {
        use crate::safety::contract::AgentContract;

        let tmp = tempfile::tempdir().expect("tempdir");
        let provider = settings_printing_gemini(tmp.path());
        let core = |settings: &Value| -> Vec<String> {
            settings["tools"]["core"]
                .as_array()
                .expect("tools.core")
                .iter()
                .map(|name| name.as_str().expect("a name").to_string())
                .collect()
        };

        let researcher = AgentContract::load_for_role("researcher").expect("bundled contract");
        let settings = run_settings_of(
            &provider,
            AgentOptions {
                agent_contract: Some(researcher),
                ..AgentOptions::default()
            },
        )
        .await;
        let tools = core(&settings);
        for allowed in [
            "read_file",
            "grep_search",
            "glob",
            "web_fetch",
            "google_web_search",
        ] {
            assert!(
                tools.iter().any(|tool| tool == allowed),
                "{allowed}: {tools:?}"
            );
        }
        for refused in [
            "replace",
            "write_file",
            "run_shell_command",
            "save_memory",
            "invoke_agent",
            "activate_skill",
        ] {
            assert!(
                !tools.iter().any(|tool| tool == refused),
                "{refused}: {tools:?}"
            );
        }

        let implementer = AgentContract::load_for_role("implementer").expect("bundled contract");
        let settings = run_settings_of(
            &provider,
            AgentOptions {
                agent_contract: Some(implementer),
                ..AgentOptions::default()
            },
        )
        .await;
        let tools = core(&settings);
        for allowed in ["replace", "write_file", "run_shell_command"] {
            assert!(
                tools.iter().any(|tool| tool == allowed),
                "{allowed}: {tools:?}"
            );
        }
        for refused in ["web_fetch", "google_web_search"] {
            assert!(
                !tools.iter().any(|tool| tool == refused),
                "{refused}: {tools:?}"
            );
        }
    }

    /// bug-1c8d6f (gap-1149ce): the Gemini CLI's web tools are the researcher's
    /// alone. A strategist's settings leave them out though its contract
    /// names neither among its forbidden tools, and an auto-fixer, whose
    /// contract restricts no tool, gets settings too: every built-in tool
    /// roko names but the web ones, and no MCP server, whose tools could
    /// reach the network. A researcher keeps both web tools.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_gemini_cli_run_reaches_the_web_only_as_a_researcher() {
        use crate::safety::contract::AgentContract;

        let tmp = tempfile::tempdir().expect("tempdir");
        let provider = settings_printing_gemini(tmp.path());
        for (role, reaches_the_web) in [
            ("strategist", false),
            ("auto-fixer", false),
            ("researcher", true),
        ] {
            let contract = AgentContract::load_for_role(role).expect("bundled contract");
            let settings = run_settings_of(
                &provider,
                AgentOptions {
                    agent_contract: Some(contract),
                    ..AgentOptions::default()
                },
            )
            .await;
            let Some(core) = settings["tools"]["core"].as_array() else {
                panic!("{role}: no tools.core in {settings}");
            };
            for tool in ["web_fetch", "google_web_search"] {
                assert_eq!(
                    core.iter().any(|name| name == tool),
                    reaches_the_web,
                    "{role}: {tool} in {core:?}"
                );
            }
            assert_eq!(settings["mcp"]["excluded"], serde_json::json!(["*"]));
            if role == "auto-fixer" {
                for tool in ["replace", "write_file", "run_shell_command"] {
                    assert!(core.iter().any(|name| name == tool), "{tool}: {core:?}");
                }
            }
        }
    }

    /// gap-499894: the run's settings only narrow the system settings it
    /// would otherwise read: a tool they leave out stays out, and their
    /// narrower form of a tool is kept.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_gemini_cli_allowlist_keeps_the_system_settings_narrower_core() {
        use crate::safety::contract::AgentContract;

        let tmp = tempfile::tempdir().expect("tempdir");
        let provider = settings_printing_gemini(tmp.path());
        let system = tmp.path().join("system-settings.json");
        std::fs::write(
            &system,
            r#"{"general": {"vimMode": true},
                "tools": {"core": ["read_file", "run_shell_command(cargo test)", "save_memory"]}}"#,
        )
        .expect("write system settings");
        let implementer = AgentContract::load_for_role("implementer").expect("bundled contract");
        let settings = run_settings_of(
            &provider,
            AgentOptions {
                agent_contract: Some(implementer),
                env: vec![(
                    SYSTEM_SETTINGS_ENV.to_string(),
                    system.display().to_string(),
                )],
                ..AgentOptions::default()
            },
        )
        .await;
        assert_eq!(
            settings["tools"]["core"],
            serde_json::json!(["read_file", "run_shell_command(cargo test)"]),
            "{settings}"
        );
        assert_eq!(settings["general"]["vimMode"], true, "{settings}");
    }

    /// gap-499894: under a contract that restricts its tools, a provider or
    /// caller argument that would widen what the CLI may call past the
    /// settings roko writes is refused before the CLI starts.
    #[cfg(unix)]
    #[test]
    fn a_gemini_cli_argument_that_widens_a_restricted_run_is_refused() {
        use crate::safety::contract::AgentContract;

        let mut provider = gemini_cli_provider(Some("sh"));
        for argument in [
            "--allowed-mcp-server-names=github",
            "--allowed-tools",
            "--policy",
            "--admin-policy=/tmp/allow-all.toml",
        ] {
            provider.args = Some(vec![argument.to_string()]);
            let options = AgentOptions {
                agent_contract: Some(AgentContract::load_for_role("reviewer").expect("contract")),
                ..AgentOptions::default()
            };
            let refused = GeminiCliAdapter.create_agent(&provider, &gemini_cli_model(), &options);
            let Err(error) = refused else {
                panic!("{argument}: expected a refusal");
            };
            assert!(
                matches!(error, AgentCreationError::ConflictingArgument { .. }),
                "{argument}: {error:?}"
            );
            let unrestricted = GeminiCliAdapter.create_agent(
                &provider,
                &gemini_cli_model(),
                &AgentOptions::default(),
            );
            assert!(unrestricted.is_ok(), "{argument}: no contract, no refusal");
        }
    }
}
