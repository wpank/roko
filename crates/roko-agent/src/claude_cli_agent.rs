//! `ClaudeCliAgent` — choose this for the Claude CLI path with Roko's system
//! prompt, tool allowlist, safety settings, and session-aware behavior.
//!
//! This is the runtime-facing adapter for the `claude` executable. It keeps
//! the wire-specific flag construction in one place instead of scattering
//! command-building logic across the CLI entrypoints. Prefer
//! [`ExecAgent`](crate::ExecAgent) only for generic stdin/stdout CLIs where
//! Claude-specific resume and tool-loop wiring are not needed.

use crate::agent::{Agent, AgentResult};
use crate::mcp::{McpConfig, workspace_mcp_config};
use crate::process::{
    GRACE_STDIN_CLOSE_MS, KillTreeOnDrop, ResourceLimits, apply_credential_scrub,
    benign_stderr_warn_once, classify_benign_stderr, config_file_env_names, confined_command,
    kill_tree, register_spawned_pid, set_process_group, unregister_pid, write_prompt,
};
use crate::provider::claude_cli::stream::parse_stream_line;
use crate::provider::error_classify::{ATTEMPT_TIMEOUT_MARKER, detect_provider_exhaustion};
use crate::runtime_events::AgentRuntimeEvent;
use crate::safety::contract::AgentContract;
use crate::tool_loop::{StreamEvent, StreamEventKind};
use crate::usage::{Usage, UsageObservation, UsageSource};
use async_trait::async_trait;
use roko_core::agent::ProviderKind;
use roko_core::child_env::{CredentialScrub, KEY_FILE_NAMES};
use roko_core::config::model_registry::{
    ModelPricing, ONE_HOUR_CACHE_WRITE_MULTIPLIER, model_meta,
};
use roko_core::defaults::DEFAULT_REQUEST_TIMEOUT_MS;
use roko_core::pricing_snapshot::{PriceSnapshot, PricedUsage, PricingConfig, TokenCounts};
use roko_core::{Body, Context, Kind, OperatingFrequency, Provenance, Signal};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::time::{Duration, timeout};
use tokio_util::task::AbortOnDropHandle;

pub mod hook;
pub mod mcp_grants;

use mcp_grants::McpToolGrants;

/// Claude's file tools, whose path arguments the guard checks for provider
/// key files.
const FILE_TOOL_MATCHER: &str = "Read|Edit|MultiEdit|Write|NotebookEdit|Grep|Glob";

/// The tools of the MCP servers a run is given, which Claude Code names
/// `mcp__<server>__<tool>` and the guard holds to the run's contract.
const MCP_TOOL_MATCHER: &str = "mcp__.*";

/// The roko binary the guard hooks run (`roko hook pre-tool-use`, see
/// [`hook`]): this process's own executable, found once. `None` when it
/// cannot be found; every guarded call is then blocked.
fn guard_binary() -> Option<&'static Path> {
    static BINARY: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    BINARY
        .get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            Some(exe.canonicalize().unwrap_or(exe))
        })
        .as_deref()
}

/// The shell command of a guard hook running `check` (`bash`, `file`, or
/// `mcp` with the run's contract, and the file of its MCP tool grants with
/// that file's SHA-256 when it has one, as `arguments`) with `binary`, roko's
/// own executable. Claude Code runs hooks with `sh -c` and blocks the tool
/// call only on exit 2; any other failure is a non-blocking error that lets
/// the call run. So the command lets the call run only when the hook exits 0
/// and prints [`hook::ALLOW`], and exits 2 otherwise: a refusal (the hook's
/// `BLOCKED:` line), a binary that is gone or is not roko, or no binary at
/// all.
fn guard_hook_command(check: &str, arguments: &[&str], binary: Option<&Path>) -> String {
    let Some(binary) = binary else {
        return "echo 'BLOCKED: roko could not find its own binary to run the command guard' >&2; \
                exit 2"
            .to_string();
    };
    let quote = |text: &str| format!("'{}'", text.replace('\'', r"'\''"));
    let roko = quote(&binary.to_string_lossy());
    let mut argument = String::new();
    for text in arguments {
        argument.push(' ');
        argument.push_str(&quote(text));
    }
    format!(
        "verdict=$({roko} hook pre-tool-use {check}{argument}); status=$?\n\
         [ \"$status\" -eq 0 ] && [ \"$verdict\" = '{allow}' ] && exit 0\n\
         [ \"$status\" -eq 2 ] || echo \"BLOCKED: roko's command guard gave no verdict (exit $status)\" >&2\n\
         exit 2",
        allow = hook::ALLOW,
    )
}

/// Permission rules that keep Claude's file tools, and the file commands it
/// recognizes in Bash (`cat`, `head`, redirections), away from provider key
/// files: each of [`KEY_FILE_NAMES`] in any `.roko` directory, `~/.roko`
/// included. The rest of `.roko` stays readable, as
/// [`roko_core::child_env::is_key_file`] explains. Deny rules hold in every
/// permission mode, including `--dangerously-skip-permissions`; the guard
/// hooks check the same files in case a Claude Code version does not apply
/// a rule.
fn key_file_deny_rules() -> Vec<String> {
    let mut rules = Vec::new();
    for name in KEY_FILE_NAMES {
        rules.push(format!("Read(//**/.roko/{name})"));
        rules.push(format!("Edit(//**/.roko/{name})"));
    }
    rules
}

/// `Read` and `Edit` deny rules for the audit vault's roots (S05 §4.4).
/// Claude Code also turns `Read` rules into exclusions in its own Grep and
/// Glob.
fn vault_deny_rules(roots: &[PathBuf]) -> Vec<String> {
    let mut rules = Vec::new();
    for root in roots {
        let root = root.display();
        rules.push(format!("Read(/{root}/**)"));
        rules.push(format!("Edit(/{root}/**)"));
    }
    rules
}

/// Build the Claude CLI `--settings` JSON payload with safety hooks.
///
/// Claude Code hook entries do not support per-hook condition fields, so
/// each hook is one command that runs this roko binary on every call of its
/// tools ([`hook`]): ordinary calls run, and those roko's policy refuses are
/// blocked. The deny rules name the audit vault's roots as this process
/// resolves them when it spawns the CLI (`ROKO_AUDIT_HOME` and
/// `~/.roko/audit`); nothing else depends on the environment: the hook
/// resolves `~`, the vault and the working directory when it runs.
#[must_use]
pub fn build_settings_json() -> String {
    settings_json_for(&roko_core::audit_home::vault_roots(), guard_binary())
}

/// [`build_settings_json`] for a run under `contract`, with a third hook:
/// every MCP tool call is held to the contract by roko's tool policy, as
/// roko's own tool loop holds it (the `mcp` check, [`hook::mcp_verdict`]).
/// The hook gets the contract on its command line, so it judges the run's
/// own contract, its task's lists included. These settings name no MCP tool
/// grants, so the hook judges every MCP tool as one with no annotations on a
/// `sandboxed` server; a run builds its own with the grants of its servers
/// ([`ClaudeCliAgent::with_contract`]).
#[must_use]
pub fn build_settings_json_under(contract: &AgentContract) -> String {
    settings_json_with(
        &roko_core::audit_home::vault_roots(),
        guard_binary(),
        Some(contract),
        None,
    )
}

/// [`build_settings_json`] with the audit vault at `vault_roots` and the
/// hooks running `guard` (none: every guarded call is blocked).
fn settings_json_for(vault_roots: &[PathBuf], guard: Option<&Path>) -> String {
    settings_json_with(vault_roots, guard, None, None)
}

/// [`settings_json_for`], with the MCP hook of a run under `contract` when
/// there is one ([`build_settings_json_under`]), which reads the run's MCP
/// tool grants from `grants`, a file and its SHA-256, when it has them.
fn settings_json_with(
    vault_roots: &[PathBuf],
    guard: Option<&Path>,
    contract: Option<&AgentContract>,
    grants: Option<(&Path, &str)>,
) -> String {
    let mut deny = key_file_deny_rules();
    deny.extend(vault_deny_rules(vault_roots));
    let mut pre_tool_use = vec![
        serde_json::json!({
            "matcher": "Bash",
            "hooks": [{
                "type": "command",
                "command": guard_hook_command("bash", &[], guard),
            }]
        }),
        serde_json::json!({
            "matcher": FILE_TOOL_MATCHER,
            "hooks": [{
                "type": "command",
                "command": guard_hook_command("file", &[], guard),
            }]
        }),
    ];
    if let Some(contract) = contract {
        // A contract that cannot be passed on blocks every MCP call.
        let command = serde_json::to_string(contract).map_or_else(
            |_| {
                "echo 'BLOCKED: roko could not pass the run contract to its MCP guard' >&2; \
                 exit 2"
                    .to_string()
            },
            |contract| {
                let grants = grants.map(|(path, sha256)| (path.to_string_lossy(), sha256));
                let mut arguments = vec![contract.as_str()];
                if let Some((path, sha256)) = &grants {
                    arguments.extend([path.as_ref(), *sha256]);
                }
                guard_hook_command("mcp", &arguments, guard)
            },
        );
        pre_tool_use.push(serde_json::json!({
            "matcher": MCP_TOOL_MATCHER,
            "hooks": [{
                "type": "command",
                "command": command,
            }]
        }));
    }
    serde_json::json!({
        "permissions": {
            "deny": deny,
        },
        "hooks": {
            "PreToolUse": pre_tool_use,
        }
    })
    .to_string()
}

/// [`build_settings_json`] with hooks that run `roko`, a roko binary other
/// than this process's own: for a test that builds the settings outside the
/// binary that runs the hooks.
#[must_use]
pub fn build_settings_json_for_binary(roko: &Path) -> String {
    settings_json_for(&roko_core::audit_home::vault_roots(), Some(roko))
}

/// The settings of a run under `contract` whose MCP tool grants are
/// `grants`, a file and its SHA-256 ([`McpToolGrants::write`]), with hooks
/// that run `roko`: for a test that runs the MCP hook as Claude Code does.
#[must_use]
pub fn build_settings_json_for_binary_under(
    roko: &Path,
    contract: &AgentContract,
    grants: Option<(&Path, &str)>,
) -> String {
    settings_json_with(
        &roko_core::audit_home::vault_roots(),
        Some(roko),
        Some(contract),
        grants,
    )
}

/// The Claude Code setting sources (`user`, `project`, `local`) an agent
/// loads by default: none. Only managed policy and Roko's `--settings` then
/// apply, so the invoking user's own configuration stays out of the run:
/// hooks, plugins, permission rules and `env` from settings files; skills,
/// agents and commands from `.claude` directories; and discovered CLAUDE.md
/// files. `project` is no substitute: besides the workdir's CLAUDE.md it
/// loads those of every directory above it, and for a workdir under the
/// home directory that includes `~/.claude/CLAUDE.md` and `~/.claude/rules`.
/// The workdir's own instructions come back through `--add-dir` instead
/// (see [`ISOLATION_ENV`]).
pub const ISOLATED_SETTING_SOURCES: &str = "";

/// Environment an agent gets on top of [`ISOLATED_SETTING_SOURCES`].
/// Auto-memory loads what the user's own sessions saved for the project
/// (`~/.claude/projects/<project>/memory/`) whatever the setting sources, so
/// it is switched off. The second variable makes Claude load the CLAUDE.md,
/// `.claude/CLAUDE.md` and `.claude/rules` of each `--add-dir` directory,
/// and nothing above it; Roko passes the workdir, so the repository's own
/// instructions reach the agent.
pub const ISOLATION_ENV: &[(&str, &str)] = &[
    ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
    ("CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD", "1"),
];

/// Claude Code's managed-settings directory, where an administrator puts
/// `managed-mcp.json`. Claude Code 2.1.282 has no way to move it. This
/// crate's tests look in a directory that never exists instead, so that they
/// do not depend on the host's managed config; a test that wants one passes
/// its own directory ([`ClaudeIsolation::with_managed_settings_dir`]).
fn claude_managed_settings_dir() -> PathBuf {
    if cfg!(test) {
        return PathBuf::from("/nonexistent/roko-tests/claude-code-managed-settings");
    }
    PathBuf::from(if cfg!(target_os = "macos") {
        "/Library/Application Support/ClaudeCode"
    } else if cfg!(windows) {
        r"C:\Program Files\ClaudeCode"
    } else {
        "/etc/claude-code"
    })
}

/// The managed MCP config in `dir`, if there is one.
fn managed_mcp_config_in(dir: &Path) -> Option<PathBuf> {
    let path = dir.join("managed-mcp.json");
    path.is_file().then_some(path)
}

/// The flags and environment that keep a Claude Code run apart from the
/// invoking user's own configuration, as [`ISOLATED_SETTING_SOURCES`] and
/// [`ISOLATION_ENV`] describe. Every Roko spawn of `claude` builds them here
/// ([`ClaudeCliAgent`], `roko chat` and the CLI dispatcher), so the spawns
/// cannot drift apart.
///
/// Shell snapshots are not covered. Claude Code's Bash tool runs commands
/// with a snapshot of the user's shell (`~/.claude/shell-snapshots/`, taken
/// from a login shell and `~/.zshrc` or `~/.bashrc`): their aliases,
/// functions and exported variables. Claude Code 2.1.282 has no switch for
/// it, and without a snapshot each command runs in a login shell that reads
/// the user's profile anyway. Pointing `HOME` elsewhere would also move
/// cargo, rustup, git and a Linux login, so each run records
/// `shell_snapshot=user` instead (see [`tags`](Self::tags)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeIsolation {
    setting_sources: String,
    workdir: PathBuf,
    managed_mcp_config: Option<PathBuf>,
}

impl ClaudeIsolation {
    /// Isolation for a run whose working directory is `workdir`, on this
    /// machine: a managed MCP config in Claude Code's managed-settings
    /// directory changes it (see [`args`](Self::args)).
    #[must_use]
    pub fn new(workdir: impl Into<PathBuf>) -> Self {
        Self {
            setting_sources: ISOLATED_SETTING_SOURCES.to_string(),
            workdir: workdir.into(),
            managed_mcp_config: managed_mcp_config_in(&claude_managed_settings_dir()),
        }
    }

    /// Look for the managed MCP config in `dir` instead of Claude Code's
    /// managed-settings directory.
    #[must_use]
    pub fn with_managed_settings_dir(mut self, dir: &Path) -> Self {
        self.managed_mcp_config = managed_mcp_config_in(dir);
        self
    }

    /// The administrator's managed MCP config, when this machine has one.
    #[must_use]
    pub fn managed_mcp_config(&self) -> Option<&Path> {
        self.managed_mcp_config.as_deref()
    }

    /// Load these setting sources instead; see
    /// [`ClaudeCliAgent::with_setting_sources`].
    #[must_use]
    pub fn with_setting_sources(mut self, sources: impl Into<String>) -> Self {
        self.setting_sources = sources.into();
        self
    }

    /// The flags. Pass them after any caller-supplied arguments, because
    /// Claude takes the last `--setting-sources` it is given. `--add-dir`
    /// comes first since it takes every argument up to the next flag.
    /// `--strict-mcp-config` keeps out every MCP server that Roko does not
    /// pass with `--mcp-config`: none from `~/.claude.json`, `.mcp.json` or
    /// claude.ai connectors, whether or not Roko passes a config. A managed
    /// MCP config already keeps them out, and Claude Code refuses the flag
    /// while one exists, so it is left off then.
    #[must_use]
    pub fn args(&self) -> Vec<String> {
        let mut args = vec![
            "--add-dir".to_string(),
            self.workdir.to_string_lossy().into_owned(),
            "--setting-sources".to_string(),
            self.setting_sources.clone(),
        ];
        if self.managed_mcp_config.is_none() {
            args.push("--strict-mcp-config".to_string());
        }
        args
    }

    /// Why a run that passes an MCP config (`--mcp-config`) cannot start
    /// here: Claude Code refuses one while a managed MCP config exists.
    /// Checking before the spawn gives the run this reason instead of a
    /// failed start. `None` when a run may pass one.
    #[must_use]
    pub fn mcp_config_refusal(&self) -> Option<String> {
        self.managed_mcp_config.as_deref().map(|managed| {
            format!(
                "the managed MCP config {} keeps exclusive control of MCP servers on this \
                 machine, and Claude Code refuses --mcp-config while it exists; run without \
                 an MCP config ([agent] mcp_config, the workspace's .mcp.json or plugin tools)",
                managed.display()
            )
        })
    }

    /// The environment. Set it before any caller-supplied variables, so an
    /// explicit value wins. The config directory (`CLAUDE_CONFIG_DIR`) is
    /// left alone: a subscription login is stored under it, and on macOS
    /// the keychain entry's name depends on it.
    #[must_use]
    pub const fn env(&self) -> &'static [(&'static str, &'static str)] {
        ISOLATION_ENV
    }

    /// The keys of [`tags`](Self::tags). A Graph attempt's verdict copies
    /// them from the run's output (gap-751ac9).
    pub const TAG_KEYS: &'static [&'static str] = &[
        "setting_sources",
        "mcp_servers",
        "auto_memory",
        "config_dir",
        "shell_snapshot",
    ];

    /// What the run loads, as `(tag, value)` pairs. [`ClaudeCliAgent`] tags
    /// its output with them, and every spawn logs them with the MCP config
    /// it passes. `setting_sources` is `none` or the `--setting-sources`
    /// list; `mcp_servers` is `roko` (only those Roko passes) or `managed`
    /// (the managed MCP config's); `auto_memory` is `off` while
    /// [`ISOLATION_ENV`] switches it off; `config_dir` is `user`, since the
    /// config directory is left alone ([`env`](Self::env)); `shell_snapshot`
    /// is always `user`.
    #[must_use]
    pub fn tags(&self) -> Vec<(&'static str, String)> {
        let setting_sources: &str = if self.setting_sources.trim().is_empty() {
            "none"
        } else {
            &self.setting_sources
        };
        let mcp_servers = if self.managed_mcp_config.is_some() {
            "managed"
        } else {
            "roko"
        };
        let auto_memory = if self
            .env()
            .contains(&("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"))
        {
            "off"
        } else {
            "on"
        };
        vec![
            ("setting_sources", setting_sources.to_string()),
            ("mcp_servers", mcp_servers.to_string()),
            ("auto_memory", auto_memory.to_string()),
            ("config_dir", "user".to_string()),
            ("shell_snapshot", "user".to_string()),
        ]
    }
}

/// Agent wrapper around the `claude` CLI.
#[derive(Debug, Clone)]
pub struct ClaudeCliAgent {
    program: PathBuf,
    current_dir: PathBuf,
    model: String,
    effort: String,
    fallback_model: Option<String>,
    bare_mode: bool,
    system_prompt: Option<String>,
    allowed_tools: Option<String>,
    disallowed_tools: Option<String>,
    max_turns: Option<u32>,
    /// The CLI's own spend limit, `--max-budget-usd` (gap-e14344).
    max_budget_usd: Option<f64>,
    /// The caller's own `--settings`, in place of those each run builds
    /// ([`Self::with_settings_json`]).
    settings_json: Option<String>,
    /// The contract the run's MCP hook holds every MCP tool call to
    /// ([`Self::with_contract`]).
    contract: Option<AgentContract>,
    isolation: ClaudeIsolation,
    extra_args: Vec<String>,
    env: Vec<(String, String)>,
    credential_scrub: CredentialScrub,
    mcp_config: Option<PathBuf>,
    resume: Option<String>,
    dangerously_skip_permissions: bool,
    timeout_ms: u64,
    resource_limits: Option<ResourceLimits>,
    /// The provider whose `max_concurrent` caps this agent's runs, with the
    /// shared semaphores that enforce it (bug-eba31d).
    provider_id: Option<String>,
    provider_semaphores: Option<Arc<crate::provider::ProviderSemaphores>>,
    /// Where a run reports that it waits for its provider's permit.
    live_output: Option<crate::live_output::LiveOutput>,
    name: String,
    /// The operator's `[pricing]` snapshot pin (bug-1809d7), consulted instead of the default in
    /// `priced_observation`. Unset (`PricingConfig::default()`) keeps the "newest file in
    /// `config/prices/`, else the built-in copy" fallback.
    pricing: PricingConfig,
}

/// A `claude` command ready to spawn, with the MCP config file it passes and
/// the file of MCP tool grants its MCP hook reads, which must outlive the
/// run: it is the command for everything else (`Deref`), and dropping it
/// removes the files written for the run.
struct ClaudeCommand {
    command: Command,
    _mcp_config: Option<ClaudeMcpConfig>,
    _mcp_grants: Option<tempfile::TempPath>,
}

impl std::ops::Deref for ClaudeCommand {
    type Target = Command;

    fn deref(&self) -> &Command {
        &self.command
    }
}

impl std::ops::DerefMut for ClaudeCommand {
    fn deref_mut(&mut self) -> &mut Command {
        &mut self.command
    }
}

/// Where a run sends what its stream says while it runs.
enum LiveEvents {
    /// Each stream-json line's [`StreamEventKind`]s, and the run's usage so
    /// far ([`Agent::run_streaming`]).
    Kinds(mpsc::Sender<StreamEvent>),
    /// Each stream-json line as provider-neutral [`AgentRuntimeEvent`]s
    /// ([`ClaudeCliAgent::run_with_runtime_events`]).
    Runtime(mpsc::Sender<AgentRuntimeEvent>),
}

/// The MCP config file a run passes (`--mcp-config`), in Claude Code's
/// shape ([`ClaudeCliAgent::claude_mcp_config`]).
struct ClaudeMcpConfig {
    path: PathBuf,
    /// The file written for the run, removed when this drops; `None` for a
    /// file of the user's own passed as it is.
    _written: Option<tempfile::TempPath>,
}

/// The MCP config at `source`, in roko's shape or in Claude Code's own
/// (`mcpServers`): whether it is in Claude Code's, and its servers as roko
/// reads them ([`McpConfig::from_claude_mcp_servers`] for Claude Code's).
///
/// # Errors
///
/// The file cannot be read or parsed, or names a server whose name holds
/// `__` ([`McpConfig::check_server_names`]).
fn read_run_mcp_config(source: &Path) -> std::io::Result<(bool, McpConfig)> {
    let invalid = |detail: String| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("MCP config {}: {detail}", source.display()),
        )
    };
    let text = std::fs::read_to_string(source).map_err(|error| invalid(error.to_string()))?;
    let value: Value = serde_json::from_str(&text).map_err(|error| invalid(error.to_string()))?;
    let claude_shape = value.get("mcpServers").is_some();
    let config = if claude_shape {
        McpConfig::from_claude_mcp_servers(&value).map_err(invalid)?
    } else {
        serde_json::from_value(value).map_err(|error| invalid(error.to_string()))?
    };
    config.check_server_names().map_err(|server| {
        invalid(format!(
            "server `{server}` has `__` in its name, which the Claude CLI uses to separate a \
             server's name from its tool's (`mcp__<server>__<tool>`): rename the server"
        ))
    })?;
    Ok((claude_shape, config))
}

impl ClaudeCliAgent {
    /// Construct a new Claude CLI agent rooted at `current_dir`.
    #[must_use]
    pub fn new(
        program: impl Into<PathBuf>,
        current_dir: impl Into<PathBuf>,
        model: impl Into<String>,
    ) -> Self {
        let model = model.into();
        let current_dir: PathBuf = current_dir.into();
        Self {
            program: program.into(),
            isolation: ClaudeIsolation::new(current_dir.clone()),
            current_dir,
            model: model.clone(),
            effort: "medium".to_string(),
            fallback_model: Some(roko_core::defaults::MODEL_FAST.to_string()),
            bare_mode: true,
            system_prompt: None,
            allowed_tools: None,
            disallowed_tools: None,
            max_turns: Some(OperatingFrequency::Theta.turn_limit()),
            max_budget_usd: None,
            settings_json: None,
            contract: None,
            extra_args: Vec::new(),
            env: Vec::new(),
            credential_scrub: CredentialScrub::for_kind(ProviderKind::ClaudeCli),
            mcp_config: None,
            resume: None,
            // Safe by default: Claude's own permission checks stay on unless
            // the caller opts out, normally from
            // `runner.dangerously_skip_permissions`.
            dangerously_skip_permissions: false,
            timeout_ms: DEFAULT_REQUEST_TIMEOUT_MS,
            resource_limits: None,
            provider_id: None,
            provider_semaphores: None,
            live_output: None,
            name: format!("claude-cli:{model}"),
            pricing: PricingConfig::default(),
        }
    }

    /// Override the display name used in traces.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Override the per-request timeout in milliseconds.
    #[must_use]
    pub const fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = timeout_ms;
        self
    }

    /// Pin pricing to the operator's configured `[pricing]` snapshot (bug-1809d7), instead of
    /// `priced_observation`'s "newest, else built-in" default.
    #[must_use]
    pub fn with_pricing(mut self, pricing: PricingConfig) -> Self {
        self.pricing = pricing;
        self
    }

    /// Apply OS resource limits to the Claude subprocess.
    #[must_use]
    pub fn with_resource_limits(mut self, limits: ResourceLimits) -> Self {
        self.resource_limits = Some(limits);
        self
    }

    /// Attach shared provider semaphores, so that no more `claude` processes
    /// run at once than `[providers.<provider_id>] max_concurrent` allows: a
    /// run waits for a permit before it spawns and holds it until it ends.
    #[must_use]
    pub fn with_provider_semaphores(
        mut self,
        provider_id: impl Into<String>,
        provider_semaphores: Arc<crate::provider::ProviderSemaphores>,
    ) -> Self {
        self.provider_id = Some(provider_id.into());
        self.provider_semaphores = Some(provider_semaphores);
        self
    }

    /// Report on `live_output` when a run has to wait for its provider's
    /// concurrency permit, and when it gets it, so that a stall watchdog
    /// counts the wait as queued rather than silent.
    #[must_use]
    pub fn with_live_output(mut self, live_output: crate::live_output::LiveOutput) -> Self {
        self.live_output = Some(live_output);
        self
    }

    /// Wait for this provider's concurrency permit when a cap applies
    /// (bug-eba31d). A run that has to wait reports it on its live output,
    /// and reports again once it has the permit and starts.
    async fn provider_permit(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        let (Some(provider_id), Some(provider_semaphores)) =
            (&self.provider_id, &self.provider_semaphores)
        else {
            return None;
        };
        if let Some(permit) = provider_semaphores.try_acquire(provider_id) {
            return Some(permit);
        }
        self.report_queued(true).await;
        let permit = provider_semaphores.acquire(provider_id).await.ok();
        self.report_queued(false).await;
        permit
    }

    /// Tell the live output, if any, whether the run waits for its permit.
    async fn report_queued(&self, waiting: bool) {
        if let Some(live_output) = &self.live_output {
            let _ = live_output
                .sink
                .send(crate::live_output::LiveAgentEvent::Queued { waiting })
                .await;
        }
    }

    /// Override the reasoning-effort label passed to Claude.
    #[must_use]
    pub fn with_effort(mut self, effort: impl Into<String>) -> Self {
        self.effort = effort.into();
        self
    }

    /// Override the fallback model passed to Claude.
    #[must_use]
    pub fn with_fallback_model(mut self, fallback_model: impl Into<String>) -> Self {
        self.fallback_model = Some(fallback_model.into());
        self
    }

    /// When enabled, replace Claude Code's built-in system prompt with the
    /// caller-supplied prompt (or an empty prompt when none was supplied).
    /// Disable this to append caller guidance to Claude's built-in prompt.
    #[must_use]
    pub const fn with_bare_mode(mut self, bare_mode: bool) -> Self {
        self.bare_mode = bare_mode;
        self
    }

    /// Attach a system prompt generated by `SystemPromptBuilder`.
    #[must_use]
    pub fn with_system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.system_prompt = Some(prompt.into());
        self
    }

    /// Attach a Claude tool allowlist, formatted as `Read,Edit,Bash`.
    #[must_use]
    pub fn with_tools(mut self, tools: impl Into<String>) -> Self {
        self.allowed_tools = Some(tools.into());
        self
    }

    /// Attach a Claude `--allowedTools` allowlist.
    #[must_use]
    pub fn with_allowed_tools(mut self, tools: impl Into<String>) -> Self {
        self.allowed_tools = Some(tools.into());
        self
    }

    /// Attach a Claude `--disallowed-tools` denylist.
    #[must_use]
    pub fn with_disallowed_tools(mut self, tools: impl Into<String>) -> Self {
        self.disallowed_tools = Some(tools.into());
        self
    }

    /// Set the maximum number of turns Claude may take.
    #[must_use]
    pub const fn with_max_turns(mut self, max_turns: u32) -> Self {
        self.max_turns = Some(max_turns);
        self
    }

    /// Stop the run once it has spent `usd`, by the CLI's own count
    /// (`--max-budget-usd`, Claude Code 2.0.28 and later): a second fence
    /// behind roko's own check of what the run streams (gap-e14344). A run
    /// stopped there fails as budget-exhausted.
    #[must_use]
    pub const fn with_max_budget_usd(mut self, usd: f64) -> Self {
        self.max_budget_usd = Some(usd);
        self
    }

    /// Pass `json` as `--settings`, in place of the settings each run builds
    /// ([`build_settings_json`], with the MCP hook of
    /// [`with_contract`](Self::with_contract)): the guard hooks are then the
    /// caller's to write.
    #[must_use]
    pub fn with_settings_json(mut self, json: impl Into<String>) -> Self {
        self.settings_json = Some(json.into());
        self
    }

    /// Hold the run's MCP tool calls to `contract`: its settings get the MCP
    /// hook ([`build_settings_json_under`]), and each run lists the tools of
    /// its MCP servers for it, so that the hook judges a call by its tool's
    /// annotations and its server's tier ([`mcp_grants`]).
    #[must_use]
    pub fn with_contract(mut self, contract: AgentContract) -> Self {
        self.contract = Some(contract);
        self
    }

    /// Override the setting sources passed via `--setting-sources`, a
    /// comma-separated list of `user`, `project` and `local` (default:
    /// [`ISOLATED_SETTING_SOURCES`], none). `project` also brings in the
    /// CLAUDE.md files above the workdir, `~/.claude/CLAUDE.md` among them
    /// when the workdir is under the home directory. Claude takes the last
    /// `--setting-sources` it is given, so this flag beats one in
    /// [`with_extra_args`](Self::with_extra_args).
    #[must_use]
    pub fn with_setting_sources(mut self, sources: impl Into<String>) -> Self {
        self.isolation = self.isolation.with_setting_sources(sources);
        self
    }

    /// Pass through additional CLI args before the canonical Claude flags.
    #[must_use]
    pub fn with_extra_args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.extra_args.extend(args.into_iter().map(Into::into));
        self
    }

    /// Add a process environment variable.
    #[must_use]
    pub fn with_env_var(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Replace the policy for which inherited credentials the subprocess
    /// loses (default: [`CredentialScrub::for_kind`] of `ClaudeCli`).
    #[must_use]
    pub fn with_credential_scrub(mut self, scrub: CredentialScrub) -> Self {
        self.credential_scrub = scrub;
        self
    }

    /// Attach an explicit MCP config path.
    #[must_use]
    pub fn with_mcp_config(mut self, path: impl Into<PathBuf>) -> Self {
        self.mcp_config = Some(path.into());
        self
    }

    /// Resume the given Claude session id.
    #[must_use]
    pub fn with_resume(mut self, session_id: impl Into<String>) -> Self {
        self.resume = Some(session_id.into());
        self
    }

    /// Resume a session id only when present.
    #[must_use]
    pub fn with_optional_resume(mut self, session_id: Option<String>) -> Self {
        self.resume = session_id.filter(|id| !id.trim().is_empty());
        self
    }

    /// Toggle `--dangerously-skip-permissions`. Off unless a caller turns it
    /// on; callers pass the workspace's `runner.dangerously_skip_permissions`
    /// (or a role-gated policy), so skipping Claude's permission checks is
    /// always an explicit choice.
    #[must_use]
    pub const fn with_dangerously_skip_permissions(mut self, enabled: bool) -> Self {
        self.dangerously_skip_permissions = enabled;
        self
    }

    fn failure(&self, input: &Signal, reason: &str, started: Instant) -> AgentResult {
        let stream_usage = StreamUsage::default();
        self.failure_with_stream_usage(input, reason, started, &stream_usage)
    }

    fn failure_with_stream_usage(
        &self,
        input: &Signal,
        reason: &str,
        started: Instant,
        stream_usage: &StreamUsage,
    ) -> AgentResult {
        self.stopped_with_stream_usage(input, reason, None, started, stream_usage)
    }

    /// [`Self::failure_with_stream_usage`], tagged with the `stop_reason` that
    /// ended the run when it has one.
    fn stopped_with_stream_usage(
        &self,
        input: &Signal,
        reason: &str,
        stop_reason: Option<&str>,
        started: Instant,
        stream_usage: &StreamUsage,
    ) -> AgentResult {
        let wall_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let mut output = input
            .derive(Kind::AgentOutput, Body::text(reason))
            .provenance(Provenance::agent(&self.name))
            .tag("agent", &self.name)
            .tag("failed", "true");
        if let Some(stop_reason) = stop_reason {
            output = output.tag("stop_reason", stop_reason);
        }
        for (key, value) in self.isolation.tags() {
            output = output.tag(key, value);
        }
        if let Some(model) = stream_usage
            .model
            .as_deref()
            .filter(|model| !model.trim().is_empty())
        {
            output = output.tag("model", model);
        }
        if let Some(num_turns) = stream_usage.num_turns {
            output = output.tag("num_turns", num_turns.to_string());
        }
        let output = output.build();
        AgentResult::fail(output).with_usage_obs(self.priced_observation(stream_usage, wall_ms))
    }

    /// The run stopped at `--max-turns`: the final stream-json `result` has
    /// subtype `error_max_turns` (the CLI exits 1 with no text or stderr).
    fn turn_cap_hit(
        &self,
        stdout: &str,
        stderr: &str,
    ) -> Option<crate::provider::error_classify::TurnCapHit> {
        let result = [stdout, stderr].into_iter().find_map(|output| {
            output
                .lines()
                .filter_map(Self::parse_stream_event)
                .rfind(|event| event.get("type").and_then(Value::as_str) == Some("result"))
        })?;
        (result.get("subtype").and_then(Value::as_str) == Some("error_max_turns")).then(|| {
            crate::provider::error_classify::TurnCapHit {
                num_turns: result
                    .get("num_turns")
                    .and_then(Value::as_u64)
                    .and_then(|turns| u32::try_from(turns).ok()),
                cap: self.max_turns,
            }
        })
    }

    /// The run stopped at `--max-budget-usd`: the final stream-json `result`
    /// has subtype `error_max_budget_usd` (gap-e14344). Its failure text, in
    /// the words of a stop for the plan budget.
    fn budget_cap_hit(&self, stdout: &str, stderr: &str) -> Option<String> {
        let result = [stdout, stderr].into_iter().find_map(|output| {
            output
                .lines()
                .filter_map(Self::parse_stream_event)
                .rfind(|event| event.get("type").and_then(Value::as_str) == Some("result"))
        })?;
        (result.get("subtype").and_then(Value::as_str) == Some("error_max_budget_usd")).then(|| {
            let spent = result
                .get("total_cost_usd")
                .and_then(Value::as_f64)
                .map_or_else(String::new, |usd| format!(" after ${usd:.4}"));
            let limit = self
                .max_budget_usd
                .map_or_else(String::new, |usd| format!(" ${usd:.4}"));
            format!(
                "Budget exhausted: the Claude CLI stopped at its spend limit \
                 (--max-budget-usd{limit}){spent}"
            )
        })
    }

    /// Why this run cannot start on this machine with the MCP config it
    /// would pass (see [`ClaudeIsolation::mcp_config_refusal`]).
    fn mcp_config_refusal(&self) -> Option<String> {
        let reason = self.isolation.mcp_config_refusal()?;
        self.discovered_mcp_config().map(|_| reason)
    }

    /// The MCP config the run reads its servers from: the explicit one, or
    /// else the workdir's own `.mcp.json` (never a file above it or in
    /// `$HOME`). [`claude_mcp_config`](Self::claude_mcp_config) hands it to
    /// Claude Code.
    fn discovered_mcp_config(&self) -> Option<PathBuf> {
        if let Some(path) = &self.mcp_config {
            return Some(path.clone());
        }
        match workspace_mcp_config(&self.current_dir) {
            Some(Ok((path, _))) => Some(path),
            Some(Err(err)) => {
                tracing::warn!(agent = "claude-cli", "ignoring invalid MCP config: {err}");
                None
            }
            None => None,
        }
    }

    /// The MCP config file the run passes to Claude Code (`--mcp-config`),
    /// which reads only its own shape, `mcpServers` (bug-33c4f8). roko's
    /// config, `{"servers": [...]}`, is written in that shape to a file of
    /// the run's own ([`McpConfig::to_claude_mcp_servers`]), removed with
    /// the run's command, so one `.mcp.json` serves roko's tool loops and
    /// Claude CLI runs alike. A file already in Claude Code's shape is
    /// passed as it is.
    ///
    /// # Errors
    ///
    /// The config cannot be read or parsed, names a server whose name holds
    /// `__` (`McpConfig::check_server_names`), or the run's file cannot be
    /// written: the run does not start without the servers it was given.
    fn claude_mcp_config(&self) -> std::io::Result<Option<ClaudeMcpConfig>> {
        let Some(source) = self.discovered_mcp_config() else {
            return Ok(None);
        };
        let (claude_shape, config) = read_run_mcp_config(&source)?;
        if claude_shape {
            return Ok(Some(ClaudeMcpConfig {
                path: source,
                _written: None,
            }));
        }
        let mut file = tempfile::Builder::new()
            .prefix("roko-claude-mcp-")
            .suffix(".json")
            .tempfile()?;
        serde_json::to_writer_pretty(&mut file, &config.to_claude_mcp_servers())
            .map_err(std::io::Error::other)?;
        std::io::Write::flush(&mut file)?;
        let written = file.into_temp_path();
        Ok(Some(ClaudeMcpConfig {
            path: written.to_path_buf(),
            _written: Some(written),
        }))
    }

    /// What the MCP hook of a run under a contract knows of the run's MCP
    /// tools: its servers' tools, listed when the run starts or by an
    /// earlier run with the same config ([`mcp_grants::resolve`]). `None`
    /// for a run without a contract, whose settings have no MCP hook, for a
    /// run whose caller wrote its settings, and for a run without an MCP
    /// config; a config that cannot be read stops the run when its command
    /// is built.
    async fn mcp_tool_grants(&self) -> Option<Arc<McpToolGrants>> {
        if self.contract.is_none() || self.settings_json.is_some() {
            return None;
        }
        let source = self.discovered_mcp_config()?;
        let (_, config) = read_run_mcp_config(&source).ok()?;
        Some(mcp_grants::resolve(&config).await)
    }

    fn parse_stream_events(stdout: &str) -> Option<Vec<Value>> {
        let events: Vec<Value> = stdout
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .filter_map(Self::parse_stream_event)
            .collect();
        if events.is_empty() {
            None
        } else {
            Some(events)
        }
    }

    fn prompt_text_from_input(input: &Signal) -> Result<String, String> {
        input.body.as_text().map(str::to_string).or_else(|_| {
            serde_json::to_string(&input.body)
                .map_err(|e| format!("input body not readable as text or json: {e}"))
        })
    }

    /// [`Self::build_command_with`] for a run whose MCP hook knows nothing
    /// of its tools.
    #[cfg(test)]
    fn build_command(&self) -> std::io::Result<ClaudeCommand> {
        self.build_command_with(None)
    }

    /// The run's `claude` command. Under a contract the settings' MCP hook
    /// reads `grants`, what roko listed of the run's MCP tools, from a file
    /// of the run's own, named with its SHA-256 on the hook's command line
    /// ([`McpToolGrants::write`]); the caller's own settings
    /// ([`Self::with_settings_json`]) are passed as they are.
    ///
    /// # Errors
    ///
    /// The process cannot be confined, or the run's MCP config cannot be
    /// read or written, or its grants cannot be written.
    fn build_command_with(&self, grants: Option<&McpToolGrants>) -> std::io::Result<ClaudeCommand> {
        let mut cmd =
            confined_command(&self.program, self.resource_limits.as_ref()).map_err(|error| {
                std::io::Error::new(
                    error.kind(),
                    format!("process confinement unavailable: {error}"),
                )
            })?;
        let mcp_config = self.claude_mcp_config()?;
        let (settings, mcp_grants) = match &self.settings_json {
            Some(settings) => (settings.clone(), None),
            None => {
                let grants = match (&self.contract, grants) {
                    (Some(_), Some(grants)) => Some(grants.write()?),
                    _ => None,
                };
                let settings = settings_json_with(
                    &roko_core::audit_home::vault_roots(),
                    guard_binary(),
                    self.contract.as_ref(),
                    grants
                        .as_ref()
                        .map(|(path, sha256)| (&**path, sha256.as_str())),
                );
                (settings, grants.map(|(path, _)| path))
            }
        };
        cmd.args(&self.extra_args);
        // Claude removed `--bare`, but `--system-prompt` provides the part of
        // its contract Roko relies on: replacing Claude Code's built-in prompt
        // instead of paying for it in addition to Roko's canonical prompt.
        cmd.arg("--print")
            .arg("--verbose")
            .arg("--output-format")
            .arg("stream-json")
            // Each message's final usage, and its deltas, as it streams: what
            // the run spends while it runs (bug-a877bf).
            .arg("--include-partial-messages")
            .arg("--model")
            .arg(&self.model)
            .arg("--effort")
            .arg(&self.effort)
            .arg("--settings")
            .arg(&settings)
            // The invoking user's Claude Code configuration stays out of the
            // run and the workdir's own CLAUDE.md files come in. The workdir
            // is the working directory, so `--add-dir` grants no file access.
            .args(self.isolation.args());
        if self.dangerously_skip_permissions {
            cmd.arg("--dangerously-skip-permissions");
        }
        // Claude Code 2.1.282 (checked 2026-12-30, q-72dc33) leaves `--max-turns` out of
        // `--help` but still takes it: it registers the option hidden, refuses a value that is
        // not a number, and ends a run at the cap with `error_max_turns`. It refuses an option
        // it does not know before the run starts (`error: unknown option`, exit 1), so a CLI
        // that dropped this flag would fail every run, never run one uncapped.
        if let Some(max_turns) = self.max_turns {
            cmd.arg("--max-turns").arg(max_turns.to_string());
        }
        if let Some(usd) = self.max_budget_usd {
            cmd.arg("--max-budget-usd").arg(format!("{usd:.6}"));
        }

        if let Some(fallback_model) = &self.fallback_model
            && fallback_model != &self.model
        {
            cmd.arg("--fallback-model").arg(fallback_model);
        }
        if self.bare_mode {
            cmd.arg("--system-prompt")
                .arg(self.system_prompt.as_deref().unwrap_or_default());
        } else if let Some(system_prompt) = &self.system_prompt {
            cmd.arg("--append-system-prompt").arg(system_prompt);
        }
        // `Some("")` is deliberate: Claude documents an empty `--tools`
        // value as disabling all tools. Omitting the flag would instead make
        // a restricted fallback permissive.
        if let Some(tools) = &self.allowed_tools {
            cmd.arg("--tools").arg(tools);
        }
        if let Some(tools) = &self.disallowed_tools
            && !tools.is_empty()
        {
            cmd.arg("--disallowed-tools").arg(tools);
        }
        if let Some(mcp_config) = &mcp_config {
            cmd.arg("--mcp-config").arg(&mcp_config.path);
        }
        tracing::debug!(
            agent = %self.name,
            isolation = ?self.isolation.tags(),
            mcp_config = ?self.discovered_mcp_config(),
            "claude run isolated from the user's Claude Code configuration"
        );
        if let Some(resume) = &self.resume {
            cmd.arg("--resume").arg(resume);
        }

        cmd.current_dir(&self.current_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        set_process_group(&mut cmd);

        // Other providers' keys and keys only roko loaded stay out of the
        // agent; MCP servers still get the variables their config names.
        let scrub = self.credential_scrub.clone().keep_all(
            mcp_config
                .as_ref()
                .map(|config| config_file_env_names(&config.path))
                .unwrap_or_default(),
        );
        apply_credential_scrub(&mut cmd, &scrub);
        // Before the caller's variables, so an explicit one wins.
        for (key, value) in self.isolation.env() {
            cmd.env(key, value);
        }
        // The agent's name is its id when a dispatch names one, else
        // `claude-cli:<model>` (gap-31e8a7).
        roko_core::child_env::mark_agent_process(cmd.as_std_mut(), &self.name);
        for (key, value) in &self.env {
            cmd.env(key, value);
        }
        // After the caller's variables, which win over it.
        roko_core::child_env::apply_cargo_child_policy(
            cmd.as_std_mut(),
            &roko_core::child_env::gate_limits(),
            roko_core::child_env::CargoChild::Agent,
        );
        // Prevent "nested session" detection when spawning from within Claude Code.
        cmd.env_remove("CLAUDECODE");
        Ok(ClaudeCommand {
            command: cmd,
            _mcp_config: mcp_config,
            _mcp_grants: mcp_grants,
        })
    }

    fn debug_enabled() -> bool {
        roko_core::config::env_flag("ROKO_DEBUG")
    }

    fn parse_stream_event(line: &str) -> Option<Value> {
        let value = serde_json::from_str::<Value>(line.trim()).ok()?;
        if value.get("type").and_then(Value::as_str).is_some() {
            Some(value)
        } else {
            None
        }
    }

    /// Usage from stream-json output.
    ///
    /// The final `result` event carries the provider-reported totals. A run
    /// killed before it (a timeout) has only its `assistant` events, whose
    /// usage becomes an [`UsageSource::Estimated`] partial total (see
    /// [`StreamedMessages`]); `fallback_model` prices messages naming no model.
    fn parse_stream_usage(output: &str, fallback_model: &str) -> StreamUsage {
        let mut usage = StreamUsage::default();
        let mut streamed = StreamedMessages::default();
        for line in output
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            let Some(event) = Self::parse_stream_event(line) else {
                continue;
            };
            let kind = event.get("type").and_then(Value::as_str);
            if matches!(kind, Some("assistant" | "stream_event")) {
                streamed.observe(&event);
                continue;
            }
            if kind == Some("system") {
                // A thinking estimate counts toward a cut-short message.
                streamed.observe(&event);
                // The `init` event names the CLI's version (backlog 6105).
                if let Some(version) = ["claude_code_version", "version"]
                    .iter()
                    .find_map(|key| event.get(*key).and_then(Value::as_str))
                {
                    usage.cli_version = Some(version.to_string());
                }
                continue;
            }
            if kind != Some("result") {
                continue;
            }

            usage.source = UsageSource::ProviderReported;
            if let Some(num_turns) = event.get("num_turns").and_then(Value::as_u64) {
                usage.num_turns = Some(num_turns);
            }
            if let Some(model) = event
                .get("model")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|model| !model.is_empty())
            {
                usage.model = Some(model.to_string());
            }
            if let Some(cost) = event.get("total_cost_usd").and_then(Value::as_f64) {
                usage.cost_usd = Some(cost);
            }
            if let Some(result_usage) = event.get("usage") {
                Self::update_stream_usage_field(
                    &mut usage.input_tokens,
                    Self::stream_usage_u64(result_usage, &["input_tokens"]),
                );
                Self::update_stream_usage_field(
                    &mut usage.output_tokens,
                    Self::stream_usage_u64(result_usage, &["output_tokens"]),
                );
                Self::update_stream_usage_field(
                    &mut usage.cache_creation_tokens,
                    Self::stream_usage_u64(
                        result_usage,
                        &["cache_creation_input_tokens", "cache_creation_tokens"],
                    ),
                );
                Self::update_stream_usage_field(
                    &mut usage.cache_read_tokens,
                    Self::stream_usage_u64(
                        result_usage,
                        &["cache_read_input_tokens", "cache_read_tokens"],
                    ),
                );
                // The main model's cache writes by TTL, when the event splits
                // them (backlog 6105).
                usage.cache_write_split = result_usage.get("cache_creation").map(|split| {
                    let ttl = |key: &str| split.get(key).and_then(Value::as_u64).unwrap_or(0);
                    (
                        ttl("ephemeral_5m_input_tokens"),
                        ttl("ephemeral_1h_input_tokens"),
                    )
                });
            }
            // `usage` counts only the main model; `modelUsage` counts every
            // model the session used, background turns and subagents
            // included, as `total_cost_usd` does, and its thinking tokens
            // (gap-ad0d39).
            if let Some(per_model) = event.get("modelUsage").and_then(Value::as_object)
                && !per_model.is_empty()
            {
                let total = |key: &str| {
                    per_model
                        .values()
                        .filter_map(|entry| entry.get(key).and_then(Value::as_u64))
                        .reduce(|sum, count| sum + count)
                };
                Self::update_stream_usage_field(&mut usage.input_tokens, total("inputTokens"));
                Self::update_stream_usage_field(&mut usage.output_tokens, total("outputTokens"));
                Self::update_stream_usage_field(
                    &mut usage.cache_creation_tokens,
                    total("cacheCreationInputTokens"),
                );
                Self::update_stream_usage_field(
                    &mut usage.cache_read_tokens,
                    total("cacheReadInputTokens"),
                );
                Self::update_stream_usage_field(
                    &mut usage.reasoning_tokens,
                    total("thinkingTokens"),
                );
                // Each model's own tokens, which the price snapshot prices
                // one by one (backlog 6105).
                usage.models = per_model
                    .iter()
                    .map(|(slug, entry)| ModelTokens::from_entry(slug, entry))
                    .collect();
            }
        }
        if usage.source == UsageSource::Unknown {
            return StreamUsage {
                cli_version: usage.cli_version,
                ..streamed.stream_usage(fallback_model)
            };
        }
        usage
    }

    /// The usage observation of `stream_usage`, priced model by model at the price snapshot of
    /// the agent's working directory: the operator's `[pricing]` pin (`self.pricing`,
    /// bug-1809d7) when set, else the newest file there, else the built-in copy (backlog 6105).
    fn priced_observation(&self, stream_usage: &StreamUsage, wall_ms: u64) -> UsageObservation {
        let snapshot = PriceSnapshot::shared(&self.pricing, &self.current_dir);
        let priced = stream_usage.clone().priced_at(snapshot.as_deref());
        Self::usage_observation(&priced, wall_ms)
    }

    /// Canonical usage for a run, keeping the source of `stream_usage`:
    /// provider-reported, estimated from what a killed run streamed, or
    /// unknown. Its model is the one the CLI's output named, `None` when it
    /// named none (bug-2379dc): the configured slug is only the request.
    fn usage_observation(stream_usage: &StreamUsage, wall_ms: u64) -> UsageObservation {
        let (snapshot_id, priced) = match &stream_usage.snapshot_price {
            Some((id, priced)) => (Some(id.clone()), *priced),
            None => (None, None),
        };
        UsageObservation {
            input_tokens: stream_usage.input_tokens,
            output_tokens: stream_usage.output_tokens,
            cache_creation_tokens: stream_usage.cache_creation_tokens,
            cache_read_tokens: stream_usage.cache_read_tokens,
            reasoning_tokens: stream_usage.reasoning_tokens,
            // The CLI's own figure, a client-side estimate: the attempt's
            // `vendor_usd` (backlog 6105).
            cost_usd: stream_usage.cost_usd,
            source: stream_usage.source.clone(),
            model: stream_usage.model.clone(),
            wall_ms,
            api_equiv_usd: priced.map(|priced| priced.api_equiv_usd),
            without_cache_usd: priced.map(|priced| priced.without_cache_usd),
            price_snapshot_id: snapshot_id,
            cost_basis: stream_usage.cost_basis(),
            cli_version: stream_usage.cli_version.clone(),
        }
    }

    fn stream_usage_u64(usage: &Value, keys: &[&str]) -> Option<u64> {
        keys.iter()
            .find_map(|key| usage.get(*key).and_then(Value::as_u64))
    }

    fn update_stream_usage_field<T>(slot: &mut Option<T>, value: Option<T>) {
        if let Some(value) = value {
            *slot = Some(value);
        }
    }

    fn tool_summary(block: &Value) -> String {
        let name = block
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let mut summary = format!("tool: {name}");

        if let Some(input) = block.get("input") {
            for key in ["path", "file_path", "filename"] {
                if let Some(path) = input.get(key).and_then(Value::as_str) {
                    summary.push_str(&format!(" path={path}"));
                    return summary;
                }
            }
            if let Some(command) = input.get("command").and_then(Value::as_str) {
                summary.push_str(&format!(" command={command}"));
            }
        }

        summary
    }

    fn emit_stream_summary(
        agent_name: &str,
        event: &Value,
        text_bytes: &mut usize,
        tool_count: &mut usize,
    ) {
        match event.get("type").and_then(Value::as_str) {
            Some("assistant") => {
                if let Some(content) = event
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_array)
                {
                    for block in content {
                        if block.get("type").and_then(Value::as_str) == Some("tool_use") {
                            *tool_count += 1;
                            tracing::debug!(agent = %agent_name, "{}", Self::tool_summary(block));
                        }
                    }
                }
            }
            Some("content_block_start") => {
                if let Some(block) = event.get("content_block") {
                    match block.get("type").and_then(Value::as_str) {
                        Some("tool_use") => {
                            *tool_count += 1;
                            tracing::debug!(agent = %agent_name, "{}", Self::tool_summary(block));
                        }
                        Some("text") => {
                            tracing::debug!(agent = %agent_name, "generating text...");
                        }
                        _ => {}
                    }
                }
            }
            Some("content_block_delta") => {
                if let Some(delta) = event.get("delta")
                    && let Some(text) = delta.get("text").and_then(Value::as_str)
                {
                    *text_bytes += text.len();
                }
            }
            Some("result") => {
                let summary = if *tool_count > 0 {
                    format!("{text_bytes} bytes text, {tool_count} tool calls")
                } else {
                    format!("{text_bytes} bytes text")
                };
                tracing::info!(agent = %agent_name, "result received ({summary})");
            }
            _ => {}
        }
    }

    /// Human-readable reason for a non-zero exit.
    ///
    /// A usage-window refusal ("You've hit your session limit · resets 4pm")
    /// arrives as the stream-json `result` on stdout with nothing on stderr,
    /// so both are read; an exhaustion is rendered as
    /// [`crate::provider::ProviderError::ProviderExhausted`] so callers can
    /// quarantine the provider until its reset time.
    fn failure_reason(stdout: &str, stderr: &str) -> String {
        let human_stderr = stderr
            .lines()
            .filter(|line| Self::parse_stream_event(line).is_none())
            .collect::<Vec<_>>()
            .join("\n");
        let result_error =
            Self::result_error_text(stdout).or_else(|| Self::result_error_text(stderr));
        if let Some(exhaustion) = detect_provider_exhaustion(&human_stderr)
            .or_else(|| result_error.as_deref().and_then(detect_provider_exhaustion))
        {
            return exhaustion.into_error().to_string();
        }
        Self::first_human_stderr_line(stderr)
            .map(str::to_string)
            .or(result_error)
            .unwrap_or_else(|| "claude failed".to_string())
    }

    /// Text of the final stream-json `result` event when it reports an error.
    fn result_error_text(output: &str) -> Option<String> {
        output
            .lines()
            .filter_map(Self::parse_stream_event)
            .rfind(|event| event.get("type").and_then(Value::as_str) == Some("result"))
            .filter(|event| {
                event
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(true)
            })
            .and_then(|event| {
                event
                    .get("result")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_string)
            })
    }

    fn first_human_stderr_line(stderr: &str) -> Option<&str> {
        stderr.lines().find(|line| {
            let trimmed = line.trim();
            !trimmed.is_empty()
                && Self::parse_stream_event(trimmed).is_none()
                && classify_benign_stderr(line).is_none()
        })
    }

    fn stream_requested_tool_use(events: &[Value]) -> bool {
        events
            .iter()
            .any(|event| match event.get("type").and_then(Value::as_str) {
                Some("assistant") => event
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_array)
                    .is_some_and(|content| {
                        content.iter().any(|block| {
                            block.get("type").and_then(Value::as_str) == Some("tool_use")
                        })
                    }),
                Some("content_block_start") => {
                    event
                        .get("content_block")
                        .and_then(|block| block.get("type").and_then(Value::as_str))
                        == Some("tool_use")
                }
                Some("tool") => true,
                _ => false,
            })
    }

    fn output_text(stdout: &str) -> String {
        Self::parse_stream_events(stdout).map_or_else(
            || stdout.trim().to_string(),
            |events| {
                let requested_tool_use = Self::stream_requested_tool_use(&events);
                let response = crate::translate::BackendResponse::StreamJson(events);
                let extracted = response.extract_text();
                if extracted.trim().is_empty() {
                    if requested_tool_use {
                        "assistant requested tool use".to_string()
                    } else {
                        String::new()
                    }
                } else {
                    extracted
                }
            },
        )
    }

    fn stderr_trace(&self, stderr: &str) -> Vec<Signal> {
        stderr
            .lines()
            .filter(|line| {
                let trimmed = line.trim();
                !trimmed.is_empty() && Self::parse_stream_event(trimmed).is_none()
            })
            .filter(|line| !self.warn_and_filter_benign(line))
            .map(|line| {
                Signal::builder(Kind::AgentMessage)
                    .body(Body::text(line))
                    .provenance(Provenance::agent(&self.name))
                    .tag("stream", "stderr")
                    .build()
            })
            .collect()
    }

    fn warn_and_filter_benign(&self, line: &str) -> bool {
        if let Some(benign) = classify_benign_stderr(line) {
            if benign_stderr_warn_once(benign.key) {
                tracing::warn!(agent = %self.name, "{}", benign.summary);
            }
            return true;
        }
        false
    }

    /// Translate a parsed stream-json `Value` into zero or more
    /// [`StreamEventKind`]s to forward to a streaming receiver.
    ///
    /// Handles:
    /// - `assistant` content blocks: `text` → `TextDelta`, `thinking` →
    ///   `ReasoningDelta`, `tool_use` → `ToolCallEnd`.
    /// - `tool` events (subtype `result`) → `ToolResult`.
    /// - `user` messages with `tool_result` blocks (older CLI format) →
    ///   `ToolResult`, with content flattened to a single text string.
    /// - Either result's `is_error` mark → the `ToolResult`'s `is_error`.
    /// - a bare `content_block_delta` line ([`Self::delta_kind`]) →
    ///   `TextDelta` or `ReasoningDelta`.
    ///
    /// The `stream_event`s of `--include-partial-messages`, which roko asks
    /// for to count what a message spends while it streams (bug-a877bf), add
    /// none: a message's text reaches the stream whole, from its `assistant`
    /// event, as watchers that read a text event as a turn expect, and its
    /// deltas reach it as usage updates ([`StreamedMessages::observe_live`]),
    /// which are progress too.
    fn event_kinds_from_value(event: &Value) -> Vec<StreamEventKind> {
        let mut events = Vec::new();
        match event.get("type").and_then(Value::as_str) {
            Some("content_block_delta") => {
                events.extend(Self::delta_kind(event));
            }
            Some("assistant") => {
                let Some(content) = event
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_array)
                else {
                    return events;
                };
                for block in content {
                    match block.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            if let Some(text) = block.get("text").and_then(Value::as_str) {
                                events.push(StreamEventKind::TextDelta(text.to_string()));
                            }
                        }
                        Some("thinking") => {
                            if let Some(thinking) = block.get("thinking").and_then(Value::as_str) {
                                events.push(StreamEventKind::ReasoningDelta(thinking.to_string()));
                            }
                        }
                        Some("tool_use") => {
                            if let (Some(id), Some(name)) = (
                                block.get("id").and_then(Value::as_str),
                                block.get("name").and_then(Value::as_str),
                            ) {
                                let args = block.get("input").cloned().unwrap_or(Value::Null);
                                events.push(StreamEventKind::ToolCallEnd {
                                    id: id.to_string(),
                                    name: name.to_string(),
                                    args,
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
            Some("tool") => {
                // `tool` event with subtype "result" carries the tool output.
                let id = event
                    .get("tool_use_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let output = event
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let is_error = Self::marked_error(event);
                events.push(StreamEventKind::ToolResult {
                    id,
                    output,
                    is_error,
                });
            }
            Some("user") => {
                // Older Claude CLI format: tool results arrive as a `user`
                // message with `tool_result` content blocks.
                let Some(content) = event
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_array)
                else {
                    return events;
                };
                for block in content {
                    if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                        continue;
                    }
                    let id = block
                        .get("tool_use_id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let output = match block.get("content") {
                        Some(Value::String(s)) => s.clone(),
                        Some(Value::Array(arr)) => arr
                            .iter()
                            .filter_map(|item| {
                                if item.get("type").and_then(Value::as_str) == Some("text") {
                                    item.get("text").and_then(Value::as_str).map(str::to_string)
                                } else {
                                    None
                                }
                            })
                            .collect::<Vec<_>>()
                            .join("\n"),
                        _ => String::new(),
                    };
                    let is_error = Self::marked_error(block);
                    events.push(StreamEventKind::ToolResult {
                        id,
                        output,
                        is_error,
                    });
                }
            }
            _ => {}
        }
        events
    }

    /// The text or reasoning a bare `content_block_delta` line carries.
    /// Deltas are progress, which the stall watchdog reads (bug-2aa55f).
    fn delta_kind(event: &Value) -> Option<StreamEventKind> {
        if event.get("type").and_then(Value::as_str) != Some("content_block_delta") {
            return None;
        }
        let delta = event.get("delta")?;
        if let Some(text) = delta.get("text").and_then(Value::as_str) {
            return Some(StreamEventKind::TextDelta(text.to_string()));
        }
        delta
            .get("thinking")
            .and_then(Value::as_str)
            .map(|thinking| StreamEventKind::ReasoningDelta(thinking.to_string()))
    }

    /// Whether a tool result carries `"is_error": true`: the tool call
    /// failed (bug-264c41). A result without the mark is a success.
    fn marked_error(result: &Value) -> bool {
        result
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// Whether `stdout` is a stream-json run that never reached its final
    /// `result` event, on either stream. Output that is not stream-json has
    /// no `result` event to miss.
    fn stream_without_result(stdout: &str, stderr: &str) -> bool {
        let is_result = |event: &Value| event.get("type").and_then(Value::as_str) == Some("result");
        let mut events = stdout
            .lines()
            .filter_map(Self::parse_stream_event)
            .peekable();
        events.peek().is_some()
            && !events.any(|event| is_result(&event))
            && !stderr
                .lines()
                .filter_map(Self::parse_stream_event)
                .any(|event| is_result(&event))
    }

    /// Core subprocess runner shared by [`run`](Self::run),
    /// [`run_streaming`](Self::run_streaming) and
    /// [`run_with_runtime_events`](Self::run_with_runtime_events).
    ///
    /// When `live` is `Some`, each stream-json line is forwarded as it
    /// arrives, in the shape `live` asks for. The result is the same either
    /// way.
    async fn run_impl(&self, input: &Signal, live: Option<LiveEvents>) -> AgentResult {
        let started = Instant::now();

        let prompt_text = match Self::prompt_text_from_input(input) {
            Ok(text) => text,
            Err(reason) => return self.failure(input, &reason, started),
        };

        if let Some(reason) = self.mcp_config_refusal() {
            tracing::warn!(agent = %self.name, "claude run not started: {reason}");
            return self.failure(input, &reason, started);
        }
        // The provider's concurrency cap (bug-eba31d): wait for a permit
        // before spawning, and hold it until the run ends.
        let _permit = self.provider_permit().await;
        // Under a contract the MCP hook judges each call by what the run's
        // servers list of their tools (SR2-06).
        let grants = self.mcp_tool_grants().await;
        let mut cmd = match self.build_command_with(grants.as_deref()) {
            Ok(command) => command,
            Err(error) => {
                return self.failure(input, &format!("claude not started: {error}"), started);
            }
        };

        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => {
                return self.failure(input, &format!("spawn failed: {e}"), started);
            }
        };
        let pid = child.id();
        // `kill_on_drop` kills only `claude`: a run dropped by a cancel or the
        // stall watchdog kills its tool subprocesses through this guard,
        // declared after `child` so it drops first (bug-739dcc).
        let mut tree_guard = KillTreeOnDrop::new(pid);
        if track_pids()
            && let Some(pid) = pid
        {
            register_spawned_pid(pid);
        }
        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();

        // A Claude Code that stopped reading it is judged by its exit
        // (bug-7d13f0).
        if let Some(stdin) = child.stdin.take()
            && let Err(e) = write_prompt(stdin, prompt_text.as_bytes()).await
        {
            let _ = kill_tree(&mut child, Duration::from_millis(GRACE_STDIN_CLOSE_MS)).await;
            tree_guard.disarm();
            if track_pids()
                && let Some(pid) = pid
            {
                unregister_pid(pid);
            }
            return self.failure(input, &format!("stdin write failed: {e}"), started);
        }

        tracing::info!(
            agent = %self.name,
            pid = pid.unwrap_or(0),
            timeout_s = self.timeout_ms / 1000,
            "agent started"
        );

        // Track activity across stdout and stderr for heartbeat messages.
        let has_activity = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let debug_enabled = Self::debug_enabled();

        // Stream stdout in real time, parsing stream-json events for progress
        // and forwarding StreamEventKind values when a sender is attached.
        let stdout_name = self.name.clone();
        let stdout_activity = has_activity.clone();
        let stdout_live = live;
        let stdout_model = self.model.clone();
        let stdout_handle = tokio::spawn(async move {
            let Some(pipe) = stdout_pipe else {
                return String::new();
            };
            let reader = BufReader::new(pipe);
            let mut lines = reader.lines();
            let mut collected = String::new();
            let mut text_bytes: usize = 0;
            let mut tool_count: usize = 0;
            let mut streamed = StreamedMessages::default();

            while let Ok(Some(line)) = lines.next_line().await {
                collected.push_str(&line);
                collected.push('\n');
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                stdout_activity.store(true, std::sync::atomic::Ordering::Relaxed);
                if debug_enabled {
                    tracing::debug!("{line}");
                }

                // Parse stream-json events for progress reporting and optional
                // live-streaming to the upstream receiver.
                if let Some(event) = Self::parse_stream_event(trimmed) {
                    Self::emit_stream_summary(
                        &stdout_name,
                        &event,
                        &mut text_bytes,
                        &mut tool_count,
                    );
                    // Send errors are ignored: the receiver may have gone.
                    match &stdout_live {
                        Some(LiveEvents::Kinds(tx)) => {
                            for kind in Self::event_kinds_from_value(&event) {
                                let _ = tx.send(StreamEvent::now(kind)).await;
                            }
                            // The run is one call to the stream: each `Usage`
                            // is its estimated total so far.
                            if let Some(usage) = streamed.observe_live(&event, &stdout_model) {
                                let _ = tx
                                    .send(StreamEvent::now(StreamEventKind::Usage(usage)))
                                    .await;
                            }
                        }
                        Some(LiveEvents::Runtime(tx)) => {
                            for runtime_event in parse_stream_line(trimmed) {
                                let _ = tx.send(runtime_event).await;
                            }
                        }
                        None => {}
                    }
                }
            }
            collected
        });

        // Stream stderr in real time. Raw stream JSON stays hidden in normal
        // mode, but debug mode echoes it verbatim for inspection.
        let agent_name = self.name.clone();
        let stderr_agent = self.clone();
        let stderr_activity = has_activity.clone();
        let stderr_handle = tokio::spawn(async move {
            let Some(pipe) = stderr_pipe else {
                return String::new();
            };
            let reader = BufReader::new(pipe);
            let mut lines = reader.lines();
            let mut collected = String::new();
            let mut text_bytes: usize = 0;
            let mut tool_count: usize = 0;
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }

                stderr_activity.store(true, std::sync::atomic::Ordering::Relaxed);
                collected.push_str(&line);
                collected.push('\n');
                if let Some(event) = Self::parse_stream_event(trimmed) {
                    if debug_enabled {
                        tracing::debug!("{line}");
                    }
                    Self::emit_stream_summary(
                        &agent_name,
                        &event,
                        &mut text_bytes,
                        &mut tool_count,
                    );
                } else if debug_enabled {
                    tracing::debug!("{line}");
                } else if !stderr_agent.warn_and_filter_benign(&line) {
                    tracing::debug!(agent = %agent_name, "{line}");
                }
            }
            collected
        });

        // Heartbeat: print elapsed time every 15s when there's no other
        // output, so the user knows the agent is still running. Aborted
        // however the run ends, a dropped run included.
        let heartbeat_name = self.name.clone();
        let heartbeat_started = started;
        let heartbeat_activity = has_activity.clone();
        let heartbeat_handle = AbortOnDropHandle::new(tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(15));
            interval.tick().await; // skip immediate first tick
            loop {
                interval.tick().await;
                // Only print heartbeat when there's been no recent stdout/stderr activity.
                if !heartbeat_activity.swap(false, std::sync::atomic::Ordering::Relaxed) {
                    let elapsed = heartbeat_started.elapsed().as_secs();
                    tracing::debug!(agent = %heartbeat_name, elapsed_s = elapsed, "waiting for response");
                }
            }
        }));

        let waited = match timeout(Duration::from_millis(self.timeout_ms), child.wait()).await {
            Ok(Ok(status)) => Ok(status),
            Ok(Err(e)) => Err(format!("wait failed: {e}")),
            Err(_) => Err(format!("{ATTEMPT_TIMEOUT_MARKER} {} ms", self.timeout_ms)),
        };
        heartbeat_handle.abort();
        let status = match waited {
            Ok(status) => status,
            Err(reason) => {
                let _ = kill_tree(&mut child, Duration::from_millis(GRACE_STDIN_CLOSE_MS)).await;
                tree_guard.disarm();
                if track_pids()
                    && let Some(pid) = pid
                {
                    unregister_pid(pid);
                }
                // Killed before its final `result` event: keep the usage it
                // streamed, so a long failed run is not recorded as free.
                let (stdout, stderr) = tokio::join!(
                    drain_killed_output(stdout_handle),
                    drain_killed_output(stderr_handle)
                );
                let stream_usage = Self::parse_stream_usage(&stdout, &self.model)
                    .merge(Self::parse_stream_usage(&stderr, &self.model));
                tracing::warn!(
                    agent = %self.name,
                    elapsed_s = started.elapsed().as_secs(),
                    streamed_cost_usd = stream_usage.cost_usd.unwrap_or_default(),
                    "agent {reason}"
                );
                return self.failure_with_stream_usage(input, &reason, started, &stream_usage);
            }
        };
        // Tool subprocesses can still hold the output pipes open.
        tree_guard.root_reaped();
        if track_pids()
            && let Some(pid) = pid
        {
            unregister_pid(pid);
        }

        let elapsed_secs = started.elapsed().as_secs();

        // A process the run started and left running (a backgrounded shell,
        // a dev server) can hold the output pipes open, so the readers would
        // never see EOF and the run would hang after `claude` exited
        // (gap-5d3b82). Give them `EXITED_OUTPUT_DRAIN_MS`, then end the
        // run's process group and keep what they read.
        let (mut stdout_handle, mut stderr_handle) = (stdout_handle, stderr_handle);
        let drained = timeout(Duration::from_millis(EXITED_OUTPUT_DRAIN_MS), async {
            tokio::join!(&mut stdout_handle, &mut stderr_handle)
        })
        .await;
        let (stdout, stderr) = match drained {
            Ok((stdout, stderr)) => {
                tree_guard.disarm();
                (stdout.unwrap_or_default(), stderr.unwrap_or_default())
            }
            Err(_) => {
                tracing::warn!(
                    agent = %self.name,
                    "claude exited but a process it started holds its output open; ending its group"
                );
                // The armed guard signals the run's process group: SIGTERM,
                // then SIGKILL.
                drop(tree_guard);
                tokio::join!(
                    drain_killed_output(stdout_handle),
                    drain_killed_output(stderr_handle)
                )
            }
        };
        let wall_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let stream_usage = Self::parse_stream_usage(&stdout, &self.model)
            .merge(Self::parse_stream_usage(&stderr, &self.model));

        if let Some(hit) = self.turn_cap_hit(&stdout, &stderr) {
            tracing::warn!(agent = %self.name, elapsed_s = elapsed_secs, "{hit}");
            return self.failure_with_stream_usage(input, &hit.to_string(), started, &stream_usage);
        }
        if let Some(reason) = self.budget_cap_hit(&stdout, &stderr) {
            tracing::warn!(agent = %self.name, elapsed_s = elapsed_secs, "{reason}");
            return self.stopped_with_stream_usage(
                input,
                &reason,
                Some("budget_exhausted"),
                started,
                &stream_usage,
            );
        }

        if !status.success() {
            let code = status
                .code()
                .map_or_else(|| "signal".to_string(), |c| c.to_string());
            tracing::warn!(agent = %self.name, exit_code = %code, elapsed_s = elapsed_secs, "agent failed");
            let reason = Self::failure_reason(&stdout, &stderr);
            return self.failure_with_stream_usage(
                input,
                &format!("exit {code}: {reason}"),
                started,
                &stream_usage,
            );
        }

        // The final `result` event reports the run's completion, usage and
        // cost: a run that exits without it was cut short, so the call failed
        // and keeps the usage it streamed (bug-acab47).
        if Self::stream_without_result(&stdout, &stderr) {
            tracing::warn!(
                agent = %self.name,
                elapsed_s = elapsed_secs,
                "agent exited without its final result event"
            );
            return self.failure_with_stream_usage(
                input,
                "claude exited without its final `result` event (truncated output)",
                started,
                &stream_usage,
            );
        }

        let text = {
            let text = Self::output_text(&stdout);
            if text.trim().is_empty() {
                Self::output_text(&stderr)
            } else {
                text
            }
        };
        if text.trim().is_empty() {
            tracing::warn!(
                agent = %self.name,
                elapsed_s = elapsed_secs,
                "agent finished but produced empty output"
            );
            return self.failure_with_stream_usage(
                input,
                "claude produced an empty response",
                started,
                &stream_usage,
            );
        }

        tracing::info!(
            agent = %self.name,
            elapsed_s = elapsed_secs,
            bytes = text.len(),
            "agent completed successfully"
        );

        let mut output_signal = input
            .derive(Kind::AgentOutput, Body::text(text))
            .provenance(Provenance::agent(&self.name))
            .tag("agent", &self.name)
            .tag(
                "model",
                stream_usage.model.as_deref().unwrap_or(&self.model),
            );
        for (key, value) in self.isolation.tags() {
            output_signal = output_signal.tag(key, value);
        }
        if let Some(num_turns) = stream_usage.num_turns {
            output_signal = output_signal.tag("num_turns", num_turns.to_string());
        }
        let output_signal = output_signal.build();

        AgentResult::ok(output_signal)
            .with_trace(self.stderr_trace(&stderr))
            .with_usage_obs(self.priced_observation(&stream_usage, wall_ms))
    }

    /// Run the agent, forwarding each stream-json line to `events` as it
    /// arrives, as provider-neutral [`AgentRuntimeEvent`]s
    /// ([`parse_stream_line`]): each assistant message's text, the tool calls
    /// and their results, the usage, and the Claude session's id
    /// (`SystemInit`, `TurnCompleted`), which a later run resumes with
    /// [`with_resume`](Self::with_resume). An interactive chat reads its turn
    /// from them. The result is what [`run`](Agent::run) returns.
    pub async fn run_with_runtime_events(
        &self,
        input: &Signal,
        events: mpsc::Sender<AgentRuntimeEvent>,
    ) -> AgentResult {
        self.run_impl(input, Some(LiveEvents::Runtime(events)))
            .await
    }
}

#[async_trait]
impl Agent for ClaudeCliAgent {
    /// Run the agent without streaming. Delegates to [`run_impl`](Self::run_impl).
    async fn run(&self, input: &Signal, _ctx: &Context) -> AgentResult {
        self.run_impl(input, None).await
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn backend_id(&self) -> &'static str {
        "claude_cli"
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    /// Run the agent with live streaming. Each parsed stream-json event is
    /// forwarded as a [`StreamEvent`] via `event_tx` as it arrives; the final
    /// [`AgentResult`] is identical to what [`run`](Self::run) returns.
    async fn run_streaming(
        &self,
        input: &Signal,
        _ctx: &Context,
        event_tx: mpsc::Sender<StreamEvent>,
    ) -> AgentResult {
        self.run_impl(input, Some(LiveEvents::Kinds(event_tx)))
            .await
    }
}

/// Parsed usage metadata from Claude CLI stream-json output: the final
/// `result` event ([`UsageSource::ProviderReported`]), or what a killed run
/// streamed before it ([`UsageSource::Estimated`]).
#[derive(Debug, Clone, PartialEq, Default)]
struct StreamUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_creation_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    /// Thinking tokens, a part of `output_tokens`, from `modelUsage`.
    reasoning_tokens: Option<u64>,
    cost_usd: Option<f64>,
    model: Option<String>,
    /// Agent turns the CLI reported in its final `result` event, or the
    /// main-loop messages a killed run streamed.
    num_turns: Option<u64>,
    source: UsageSource,
    /// Each model's tokens from `modelUsage`, which the price snapshot
    /// prices one by one (backlog 6105).
    models: Vec<ModelTokens>,
    /// The main model's cache writes by TTL (5 minutes, 1 hour), when the
    /// `result` event's `usage.cache_creation` splits them.
    cache_write_split: Option<(u64, u64)>,
    /// The CLI's version, from its `system`/`init` event.
    cli_version: Option<String>,
    /// The snapshot `models` were priced at, and what they cost there:
    /// `None` inside when it does not list one of them.
    snapshot_price: Option<(String, Option<PricedUsage>)>,
}

/// How far the CLI's own cost may stray from the snapshot price, as a
/// fraction of it, before the gap is flagged (S04 §4.8).
const VENDOR_GAP_TOLERANCE: f64 = 0.05;

/// One model's tokens in a Claude Code session's `modelUsage` (backlog
/// 6105). Cache writes are not split by TTL there.
#[derive(Debug, Clone, PartialEq, Default)]
struct ModelTokens {
    slug: String,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    /// Thinking tokens, a part of `output`.
    thinking: u64,
    /// How the CLI priced the model: `list`, `managed` or `unknown`.
    cost_basis: Option<String>,
}

impl ModelTokens {
    /// The `modelUsage` entry `entry` of model `slug`.
    fn from_entry(slug: &str, entry: &Value) -> Self {
        let count = |key: &str| entry.get(key).and_then(Value::as_u64).unwrap_or(0);
        Self {
            slug: slug.to_string(),
            input: count("inputTokens"),
            output: count("outputTokens"),
            cache_read: count("cacheReadInputTokens"),
            cache_write: count("cacheCreationInputTokens"),
            thinking: count("thinkingTokens"),
            cost_basis: entry
                .get("costBasis")
                .and_then(Value::as_str)
                .map(str::to_string),
        }
    }
}

impl StreamUsage {
    fn merge(mut self, other: Self) -> Self {
        match (&self.source, &other.source) {
            // A provider-reported total beats a partial estimate.
            (UsageSource::Unknown, _) | (UsageSource::Estimated, UsageSource::ProviderReported) => {
                return other;
            }
            (UsageSource::ProviderReported, UsageSource::ProviderReported) => {
                self.input_tokens = self.input_tokens.or(other.input_tokens);
                self.output_tokens = self.output_tokens.or(other.output_tokens);
                self.cache_creation_tokens =
                    self.cache_creation_tokens.or(other.cache_creation_tokens);
                self.cache_read_tokens = self.cache_read_tokens.or(other.cache_read_tokens);
                self.reasoning_tokens = self.reasoning_tokens.or(other.reasoning_tokens);
                self.cost_usd = self.cost_usd.or(other.cost_usd);
                self.model = self.model.or(other.model);
                self.num_turns = self.num_turns.or(other.num_turns);
                if self.models.is_empty() {
                    self.models = other.models;
                }
                self.cache_write_split = self.cache_write_split.or(other.cache_write_split);
                self.cli_version = self.cli_version.or(other.cli_version);
            }
            _ => {}
        }
        self
    }

    /// The usage with its `modelUsage` models priced one by one at
    /// `snapshot` (backlog 6105), each at its own row's rates. A model the
    /// snapshot does not list leaves the session's price unknown. A session
    /// that reported no `modelUsage` stays unpriced. A CLI figure more than
    /// [`VENDOR_GAP_TOLERANCE`] away from the snapshot price is logged.
    fn priced_at(mut self, snapshot: Option<&PriceSnapshot>) -> Self {
        let Some(snapshot) = snapshot.filter(|_| !self.models.is_empty()) else {
            return self;
        };
        let zero = PricedUsage {
            api_equiv_usd: 0.0,
            without_cache_usd: 0.0,
        };
        let priced = self.models.iter().try_fold(zero, |total, model| {
            let priced = snapshot.price(&model.slug, &self.model_tokens(model))?;
            Some(PricedUsage {
                api_equiv_usd: total.api_equiv_usd + priced.api_equiv_usd,
                without_cache_usd: total.without_cache_usd + priced.without_cache_usd,
            })
        });
        self.snapshot_price = Some((snapshot.id().to_string(), priced));
        if let Some(gap) = self
            .vendor_gap()
            .filter(|gap| gap.abs() > VENDOR_GAP_TOLERANCE)
        {
            tracing::warn!(
                vendor_usd = self.cost_usd.unwrap_or_default(),
                api_equiv_usd = priced.map_or(0.0, |priced| priced.api_equiv_usd),
                gap,
                snapshot = snapshot.id(),
                "the Claude CLI's own cost is more than 5% away from the price snapshot's"
            );
        }
        self
    }

    /// `model`'s tokens in the snapshot's classes. Cache writes are at the
    /// 1-hour TTL of Claude Code sessions, unless the `result` event split
    /// the main model's writes by TTL. Thinking is part of the output.
    fn model_tokens(&self, model: &ModelTokens) -> TokenCounts {
        let main = self.model.as_deref() == Some(model.slug.as_str());
        let (cache_write_5m, cache_write_1h) = match self.cache_write_split {
            Some((five, hour)) if main && five + hour == model.cache_write => (five, hour),
            _ => (0, model.cache_write),
        };
        TokenCounts {
            input: model.input,
            cache_read: model.cache_read,
            cache_write_5m,
            cache_write_1h,
            output: model.output,
            reasoning: model.thinking,
        }
    }

    /// How far the CLI's own cost is from the snapshot price, as a fraction
    /// of the snapshot price: `None` when either is unknown.
    fn vendor_gap(&self) -> Option<f64> {
        let (_, priced) = self.snapshot_price.as_ref()?;
        let api_equiv = priced.as_ref()?.api_equiv_usd;
        let vendor = self.cost_usd?;
        if api_equiv > 0.0 {
            Some((vendor - api_equiv) / api_equiv)
        } else {
            None
        }
    }

    /// The models' `costBasis` values, sorted and joined by `,`: `None`
    /// when none reported one.
    fn cost_basis(&self) -> Option<String> {
        let mut bases: Vec<&str> = self
            .models
            .iter()
            .filter_map(|model| model.cost_basis.as_deref())
            .collect();
        bases.sort_unstable();
        bases.dedup();
        (!bases.is_empty()).then(|| bases.join(","))
    }
}

/// Characters per output token in the estimate a message's partial deltas
/// give its output until its final usage arrives (bug-a877bf). Claude's
/// tokens average fewer characters than this, so the estimate stays under
/// the count.
const STREAMED_CHARS_PER_TOKEN: usize = 4;

/// How far a message's estimated output must grow, in tokens, before the
/// live stream hears of it again: a long reply sends tens of usage updates,
/// not one per delta.
const STREAMED_TOKENS_PER_REPORT: u32 = 32;

/// Usage of the API messages a run streamed. The CLI emits one `assistant`
/// event per content block, each repeating its message's usage as it stood
/// when the message started, so a message id counts once (its largest
/// values), and its output is only the first few tokens. With
/// `--include-partial-messages` each message also streams as `stream_event`s
/// (bug-a877bf): `message_start` with its id and input usage; the deltas of
/// its text, tool input and thinking, which with the CLI's own running
/// thinking estimate (`system`/`thinking_tokens`; most thinking streams
/// summarised or not at all) estimate its output while it streams; and
/// `message_delta` with its final usage, which settles it.
#[derive(Debug, Default)]
struct StreamedMessages {
    messages: Vec<StreamedMessage>,
    by_id: HashMap<String, usize>,
    /// The message each loop streams partially, by the loop's
    /// `parent_tool_use_id` (`None` for the main loop): its deltas and its
    /// final usage do not name it.
    open: HashMap<Option<String>, usize>,
    /// The totals the live stream last heard.
    reported: StreamUsage,
}

#[derive(Debug, Default)]
struct StreamedMessage {
    model: Option<String>,
    /// Main-loop message; a sub-agent's messages set `parent_tool_use_id`.
    top_level: bool,
    usage: Usage,
    /// Its cache writes with a 5-minute TTL, when its usage splits them by
    /// TTL (`cache_creation`); the rest are 1-hour writes. `None` when it
    /// does not: a Claude Code session in print mode writes 1-hour caches
    /// (bug-acfced).
    cache_write_5m: Option<u32>,
    /// What its partial deltas streamed of its text and tool input, in
    /// characters.
    text_chars: usize,
    /// What its partial deltas streamed of its thinking, in characters.
    thinking_chars: usize,
    /// The CLI's own running estimate of its thinking tokens.
    thinking_estimate: u32,
    /// Its final usage arrived (`message_delta`): its output count is exact.
    settled: bool,
}

impl StreamedMessage {
    /// Apply `change` to what it streamed: true when that grew its estimated
    /// output a reporting step ([`STREAMED_TOKENS_PER_REPORT`]) before its
    /// final usage settled it.
    fn grow(&mut self, change: impl FnOnce(&mut Self)) -> bool {
        let before = self.streamed_tokens() / STREAMED_TOKENS_PER_REPORT;
        change(self);
        !self.settled && self.streamed_tokens() / STREAMED_TOKENS_PER_REPORT > before
    }

    /// Its output so far: the count its final usage reports once it has
    /// one, else the larger of its reported count and what it streamed.
    fn output_tokens(&self) -> u32 {
        if self.settled {
            return self.usage.output_tokens;
        }
        self.usage.output_tokens.max(self.streamed_tokens())
    }

    /// The output its partial deltas and the CLI's thinking estimate give:
    /// its text and tool input at [`STREAMED_CHARS_PER_TOKEN`], and its
    /// thinking at that or the CLI's estimate, whichever is larger.
    fn streamed_tokens(&self) -> u32 {
        let tokens =
            |chars: usize| u32::try_from(chars / STREAMED_CHARS_PER_TOKEN).unwrap_or(u32::MAX);
        tokens(self.text_chars)
            .saturating_add(tokens(self.thinking_chars).max(self.thinking_estimate))
    }

    /// What this message's cache writes cost per million under `pricing`:
    /// its 5-minute writes at the table's write price, the others at the
    /// 1-hour price, which Claude Code's print mode writes (bug-acfced).
    fn cache_write_per_m(&self, pricing: &ModelPricing) -> f64 {
        let one_hour = pricing.input_per_m * ONE_HOUR_CACHE_WRITE_MULTIPLIER;
        let writes = self.usage.cache_create_tokens;
        if writes == 0 {
            return one_hour;
        }
        let five = self.cache_write_5m.unwrap_or(0).min(writes);
        f64::from(five).mul_add(
            pricing.cache_write_per_m,
            f64::from(writes - five) * one_hour,
        ) / f64::from(writes)
    }
}

impl StreamedMessages {
    /// Take in `event`: true when it changed the run's usage enough for the
    /// live stream to hear of it.
    fn observe(&mut self, event: &Value) -> bool {
        match event.get("type").and_then(Value::as_str) {
            Some("assistant") => event
                .get("message")
                .and_then(|message| self.observe_message(message, event))
                .is_some(),
            Some("stream_event") => self.observe_partial(event),
            Some("system") => self.observe_thinking_estimate(event),
            _ => false,
        }
    }

    /// Take in the CLI's running estimate of the thinking tokens of the
    /// main loop's message (`system`/`thinking_tokens`): true when it grew
    /// that message's estimated output a reporting step.
    fn observe_thinking_estimate(&mut self, event: &Value) -> bool {
        if event.get("subtype").and_then(Value::as_str) != Some("thinking_tokens") {
            return false;
        }
        let (Some(&index), Some(estimate)) = (
            self.open.get(&None),
            event.get("estimated_tokens").and_then(Value::as_u64),
        ) else {
            return false;
        };
        let estimate = u32::try_from(estimate).unwrap_or(u32::MAX);
        self.messages[index].grow(|message| {
            message.thinking_estimate = message.thinking_estimate.max(estimate);
        })
    }

    /// Take in an API `message` that `event` streamed, an `assistant`
    /// event's or a `message_start`'s: the index of its entry, `None` when
    /// it carries no usage.
    fn observe_message(&mut self, message: &Value, event: &Value) -> Option<usize> {
        let usage = message.get("usage").filter(|usage| usage.is_object())?;
        let index = match message.get("id").and_then(Value::as_str) {
            Some(id) => *self.by_id.entry(id.to_string()).or_insert_with(|| {
                self.messages.push(StreamedMessage::default());
                self.messages.len() - 1
            }),
            None => {
                self.messages.push(StreamedMessage::default());
                self.messages.len() - 1
            }
        };
        let streamed = &mut self.messages[index];
        if let Some(model) = message
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|model| !model.is_empty())
        {
            streamed.model = Some(model.to_string());
        }
        streamed.top_level = event.get("parent_tool_use_id").is_none_or(Value::is_null);
        let count = |keys: &[&str]| {
            ClaudeCliAgent::stream_usage_u64(usage, keys)
                .map_or(0, |count| u32::try_from(count).unwrap_or(u32::MAX))
        };
        let tokens = &mut streamed.usage;
        tokens.input_tokens = tokens.input_tokens.max(count(&["input_tokens"]));
        tokens.output_tokens = tokens.output_tokens.max(count(&["output_tokens"]));
        tokens.cache_create_tokens = tokens.cache_create_tokens.max(count(&[
            "cache_creation_input_tokens",
            "cache_creation_tokens",
        ]));
        tokens.cache_read_tokens = tokens
            .cache_read_tokens
            .max(count(&["cache_read_input_tokens", "cache_read_tokens"]));
        if let Some(split) = usage
            .get("cache_creation")
            .filter(|split| split.is_object())
        {
            let five = ClaudeCliAgent::stream_usage_u64(split, &["ephemeral_5m_input_tokens"])
                .map_or(0, |count| u32::try_from(count).unwrap_or(u32::MAX));
            streamed.cache_write_5m = Some(streamed.cache_write_5m.unwrap_or(0).max(five));
        }
        Some(index)
    }

    /// Take in a `stream_event` of `--include-partial-messages` (bug-a877bf):
    /// true when it changed the run's usage enough to report.
    fn observe_partial(&mut self, event: &Value) -> bool {
        let Some(inner) = event.get("event") else {
            return false;
        };
        let parent = event
            .get("parent_tool_use_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        match inner.get("type").and_then(Value::as_str) {
            Some("message_start") => {
                let Some(index) = inner
                    .get("message")
                    .and_then(|message| self.observe_message(message, event))
                else {
                    return false;
                };
                self.open.insert(parent, index);
                true
            }
            Some("content_block_delta") => {
                let (Some(&index), Some(delta)) = (self.open.get(&parent), inner.get("delta"))
                else {
                    return false;
                };
                let chars = |keys: &[&str]| -> usize {
                    keys.iter()
                        .filter_map(|key| delta.get(*key).and_then(Value::as_str))
                        .map(|text| text.chars().count())
                        .sum()
                };
                let (text, thinking) = (chars(&["text", "partial_json"]), chars(&["thinking"]));
                self.messages[index].grow(|message| {
                    message.text_chars += text;
                    message.thinking_chars += thinking;
                })
            }
            Some("message_delta") => {
                let (Some(&index), Some(usage)) = (
                    self.open.get(&parent),
                    inner.get("usage").filter(|usage| usage.is_object()),
                ) else {
                    return false;
                };
                let count = |keys: &[&str]| {
                    ClaudeCliAgent::stream_usage_u64(usage, keys)
                        .map(|count| u32::try_from(count).unwrap_or(u32::MAX))
                };
                let message = &mut self.messages[index];
                let tokens = &mut message.usage;
                tokens.input_tokens = tokens
                    .input_tokens
                    .max(count(&["input_tokens"]).unwrap_or(0));
                tokens.cache_create_tokens = tokens.cache_create_tokens.max(
                    count(&["cache_creation_input_tokens", "cache_creation_tokens"]).unwrap_or(0),
                );
                tokens.cache_read_tokens = tokens
                    .cache_read_tokens
                    .max(count(&["cache_read_input_tokens", "cache_read_tokens"]).unwrap_or(0));
                // The message's whole output, thinking included: exact.
                if let Some(output) = count(&["output_tokens"]) {
                    tokens.output_tokens = output;
                    message.settled = true;
                }
                true
            }
            Some("message_stop") => {
                self.open.remove(&parent);
                false
            }
            _ => false,
        }
    }

    /// [`Self::observe`] `event` and, when the run's totals changed since the
    /// live stream last heard them, return them: the run's usage so far,
    /// which the stall watchdog records for a run it drops (bug-aa2044) and
    /// the plan budget's watch prices (gap-ca1c92).
    fn observe_live(&mut self, event: &Value, fallback_model: &str) -> Option<Usage> {
        if !self.observe(event) {
            return None;
        }
        let usage = self.stream_usage(fallback_model);
        if usage == self.reported {
            return None;
        }
        let observed = ClaudeCliAgent::usage_observation(&usage, 0).into();
        self.reported = usage;
        Some(observed)
    }

    /// The streamed totals as [`UsageSource::Estimated`] usage, each message
    /// priced from the model pricing table (`fallback_model` when it names
    /// none), its cache writes at their TTL's price
    /// ([`StreamedMessage::cache_write_per_m`]). Unknown when nothing was
    /// streamed.
    fn stream_usage(&self, fallback_model: &str) -> StreamUsage {
        if self.messages.is_empty() {
            return StreamUsage::default();
        }
        let (mut input, mut output, mut cache_creation, mut cache_read) = (0_u64, 0, 0, 0);
        let mut cost_usd = None;
        for message in &self.messages {
            let mut usage = message.usage;
            usage.output_tokens = message.output_tokens();
            input += u64::from(usage.input_tokens);
            output += u64::from(usage.output_tokens);
            cache_creation += u64::from(usage.cache_create_tokens);
            cache_read += u64::from(usage.cache_read_tokens);
            let model = message.model.as_deref().unwrap_or(fallback_model);
            if let Some(pricing) = model_meta(model).pricing {
                usage.fill_cost_from_pricing(
                    Some(pricing.input_per_m),
                    Some(pricing.output_per_m),
                    Some(pricing.cache_read_per_m),
                    Some(message.cache_write_per_m(&pricing)),
                );
                *cost_usd.get_or_insert(0.0) += f64::from(usage.cost_usd);
            }
        }
        let top_level = || self.messages.iter().filter(|message| message.top_level);
        StreamUsage {
            input_tokens: Some(input),
            output_tokens: Some(output),
            cache_creation_tokens: Some(cache_creation),
            cache_read_tokens: Some(cache_read),
            reasoning_tokens: None,
            cost_usd,
            model: top_level().rev().find_map(|message| message.model.clone()),
            num_turns: Some(top_level().count() as u64),
            source: UsageSource::Estimated,
            ..StreamUsage::default()
        }
    }
}

/// Longest wait for a killed run's output readers to reach end of file.
const KILLED_OUTPUT_DRAIN_MS: u64 = 2_000;

/// How long a run's output readers may take to reach EOF after its agent CLI
/// (`claude`, or an [`ExecAgent`](crate::ExecAgent)'s program) exited, before
/// the run's process group is ended (gap-5d3b82).
#[cfg(not(test))]
pub(crate) const EXITED_OUTPUT_DRAIN_MS: u64 = 5_000;

/// Tests keep the grace short: a reader that only needed more time still
/// finishes within [`KILLED_OUTPUT_DRAIN_MS`].
#[cfg(test)]
pub(crate) const EXITED_OUTPUT_DRAIN_MS: u64 = 300;

/// What `reader` collected from a killed run's pipe. A reader still blocked
/// after [`KILLED_OUTPUT_DRAIN_MS`] (a surviving descendant holds the pipe
/// open) is left behind, and its output is lost.
pub(crate) async fn drain_killed_output(reader: tokio::task::JoinHandle<String>) -> String {
    timeout(Duration::from_millis(KILLED_OUTPUT_DRAIN_MS), reader)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
}

const fn track_pids() -> bool {
    !cfg!(test)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command as StdCommand, Stdio};
    use tempfile::tempdir;

    fn prompt(text: &str) -> Signal {
        Signal::builder(Kind::Prompt).body(Body::text(text)).build()
    }

    /// A Bash call through the hook ([`hook::verdict`]), run in `cwd`.
    fn bash_verdict(command: &str, cwd: &Path) -> Result<(), String> {
        let input = serde_json::json!({
            "cwd": cwd,
            "tool_name": "Bash",
            "tool_input": { "command": command },
        });
        hook::verdict("bash", input.to_string().as_bytes())
    }

    /// A call of the file tool `tool` through the hook, run in `cwd`.
    fn file_verdict(tool: &str, tool_input: Value, cwd: &Path) -> Result<(), String> {
        let input = serde_json::json!({ "cwd": cwd, "tool_name": tool, "tool_input": tool_input });
        hook::verdict("file", input.to_string().as_bytes())
    }

    /// Assert that the hook denies each of `denied` and allows each of
    /// `allowed`, run in a scratch directory.
    fn assert_bash_verdicts(denied: &[&str], allowed: &[&str]) {
        let dir = tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        for command in denied {
            assert!(
                bash_verdict(command, &cwd).is_err(),
                "`{command}` should be denied"
            );
        }
        for command in allowed {
            let verdict = bash_verdict(command, &cwd);
            assert!(
                verdict.is_ok(),
                "`{command}` should be allowed: {verdict:?}"
            );
        }
    }

    /// Each matcher has one hook, with no condition field, that runs roko's
    /// own binary on the call and lets the call run only on the hook's
    /// verdict.
    #[test]
    fn settings_json_contains_expected_hooks() {
        let roko = Path::new("/opt/roko's tools/roko");
        let value: Value = serde_json::from_str(&settings_json_for(&[], Some(roko))).unwrap();
        for (index, matcher, check) in [(0, "Bash", "bash"), (1, FILE_TOOL_MATCHER, "file")] {
            assert_eq!(
                value
                    .pointer(&format!("/hooks/PreToolUse/{index}/matcher"))
                    .and_then(Value::as_str),
                Some(matcher)
            );
            let hooks = value
                .pointer(&format!("/hooks/PreToolUse/{index}/hooks"))
                .and_then(Value::as_array)
                .expect("hooks array");
            assert_eq!(hooks.len(), 1);
            let hook = hooks.first().expect("single hook");
            assert!(
                hook.get("if").is_none(),
                "Claude hooks do not honor per-hook condition fields"
            );
            let command = hook
                .get("command")
                .and_then(Value::as_str)
                .expect("hook command");
            assert!(
                command.contains(&format!(
                    r"'/opt/roko'\''s tools/roko' hook pre-tool-use {check}"
                )),
                "{command}"
            );
            assert!(command.contains(hook::ALLOW), "{command}");
            assert!(
                !command.contains("|| exit 0"),
                "the guard must not fail open"
            );
        }
    }

    /// 1223: Linux refuses one argument longer than 128 KiB
    /// (`MAX_ARG_STRLEN`) with `E2BIG`, so `--settings` stays well under it.
    #[test]
    fn settings_json_fits_one_linux_argument() {
        let settings = build_settings_json();
        assert!(
            settings.len() < 96 * 1024,
            "--settings is {} bytes",
            settings.len()
        );
        for role in ["implementer", "researcher", "strategist", "scribe"] {
            let contract = AgentContract::load_for_role(role).expect("bundled contract");
            let settings = build_settings_json_under(&contract);
            assert!(
                settings.len() < 96 * 1024,
                "{role}: --settings is {} bytes",
                settings.len()
            );
        }
    }

    /// gap-6cbbe6, SR2-06: the MCP hook's command hands the hook the run's
    /// contract, and the file of its MCP tool grants with the file's SHA-256,
    /// each as one argument, intact through `sh -c` whatever quotes they
    /// hold.
    #[test]
    #[cfg(unix)]
    fn the_mcp_hook_gets_the_run_s_contract_intact() {
        let dir = tempdir().unwrap();
        let received = dir.path().join("received");
        let recorder = dir.path().join("recorder");
        fs::write(
            &recorder,
            format!(
                "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n%s\\n%s' \"$4\" \"$5\" \"$6\" > '{}'\n\
                 echo '{}'\n",
                received.display(),
                hook::ALLOW
            ),
        )
        .unwrap();
        fs::set_permissions(&recorder, fs::Permissions::from_mode(0o755)).unwrap();
        let mut contract = AgentContract::load_for_role("researcher").expect("bundled contract");
        contract.role = "it's a \"role\" $(touch x)".to_string();
        let json = serde_json::to_string(&contract).unwrap();
        let grants = dir.path().join("it's the grants $(touch y).json");

        let settings: Value = serde_json::from_str(&settings_json_with(
            &[],
            Some(&recorder),
            Some(&contract),
            Some((grants.as_path(), "0f1e")),
        ))
        .unwrap();
        assert_eq!(
            settings.pointer("/hooks/PreToolUse/2/matcher"),
            Some(&Value::from(MCP_TOOL_MATCHER))
        );
        let command = settings
            .pointer("/hooks/PreToolUse/2/hooks/0/command")
            .and_then(Value::as_str)
            .expect("the MCP hook's command");
        let output = run_hook(
            command,
            r#"{"tool_name":"mcp__github__create_issue","tool_input":{}}"#,
        );
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(
            fs::read_to_string(&received).unwrap(),
            format!("{json}\n{}\n0f1e", grants.display())
        );
        assert!(!dir.path().join("x").exists());
        assert!(!dir.path().join("y").exists());

        let plain: Value = serde_json::from_str(&settings_json_for(&[], Some(&recorder))).unwrap();
        assert!(plain.pointer("/hooks/PreToolUse/2").is_none());
    }

    /// The hook command blocks a call unless the hook gives its verdict: a
    /// binary that is gone, one that is not roko's hook (exit 0 with nothing
    /// on stdout), one that fails, and no binary at all each exit 2 with a
    /// `BLOCKED:` line. Input the hook cannot read blocks too.
    #[test]
    #[cfg(unix)]
    fn settings_hook_fails_closed_without_a_verdict() {
        let dir = tempdir().unwrap();
        let stand_in = |name: &str, body: &str| {
            let path = dir.path().join(name);
            fs::write(&path, format!("#!/bin/sh\ncat >/dev/null\n{body}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let allows = stand_in("allows", &format!("echo '{}'", hook::ALLOW));
        let silent = stand_in("silent", "exit 0");
        let fails = stand_in("fails", "echo oops >&2; exit 1");
        let refuses = stand_in("refuses", "echo 'BLOCKED: no' >&2; exit 2");
        let gone = dir.path().join("gone");
        let payload = r#"{"tool_input":{"command":"echo ok"}}"#;

        let output = run_hook(&guard_hook_command("bash", &[], Some(&allows)), payload);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        for binary in [
            Some(silent.as_path()),
            Some(fails.as_path()),
            Some(refuses.as_path()),
            Some(gone.as_path()),
            None,
        ] {
            let output = run_hook(&guard_hook_command("bash", &[], binary), payload);
            assert_eq!(output.status.code(), Some(2), "{binary:?}: {output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("BLOCKED:"),
                "{binary:?}: {output:?}"
            );
        }

        for input in [
            "not json",
            "[]",
            r#"{"tool_input":"x"}"#,
            r#"{"tool_input":{"command":["git","stash"]}}"#,
        ] {
            let verdict = hook::verdict("bash", input.as_bytes());
            assert!(verdict.is_err(), "{input}: {verdict:?}");
        }
        assert!(hook::verdict("file", br#"{"tool_input":{"file_path":7}}"#).is_err());
        assert!(hook::verdict("other", b"{}").is_err());
    }

    /// gap-90a7b3: the Claude CLI hook gives every command in the shell
    /// policy's table, `safety/shell_policy_cases.txt`, the verdict every
    /// other path gives it.
    #[test]
    fn settings_hook_gives_every_shell_policy_verdict() {
        let dir = tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        let mut wrong = Vec::new();
        for (deny, command) in crate::safety::shell_policy_cases() {
            if bash_verdict(&command, &cwd).is_err() != deny {
                wrong.push(command);
            }
        }
        assert!(
            wrong.is_empty(),
            "the hook disagrees with shell_policy_cases.txt on {wrong:#?}"
        );
    }

    #[test]
    fn settings_hook_allows_safe_bash_and_blocks_destructive_bash() {
        assert_bash_verdicts(&["git checkout main"], &["echo ok"]);
    }

    #[test]
    fn settings_hook_denies_destructive_git_anywhere_in_a_command() {
        assert_bash_verdicts(
            &[
                "cd x && git checkout main",
                "git -C . stash",
                "git reset --hard",
                "git clean -fdx",
                "git restore .",
                "git status; git switch main",
                "git fetch || git push origin HEAD",
                "echo ok | git stash pop",
                "git status\ngit branch -M main",
                "(cd sub && git stash)",
                "GIT_DIR=.git git --no-pager branch -D feature",
                "git --git-dir .git -c core.pager=cat reset --hard HEAD~1",
                "sudo -u dev git stash",
                "bash -c \"git clean -f\"",
                "echo \"$(git checkout -- src)\"",
                "if git stash; then echo saved; fi",
                "rm -rf target",
            ],
            &[
                "git status",
                "git stash list",
                "git stash show -p",
                "echo ok",
                "git log --oneline -5 && git diff --stat",
                "git clean -n",
                "git reset --soft HEAD~1",
                "git branch -a",
                "git commit -m \"docs: never run git stash here\"",
            ],
        );
    }

    #[test]
    fn settings_hook_denies_recursive_rm_in_any_form() {
        assert_bash_verdicts(
            &[
                "rm -rf target",
                "rm -R x",
                "rm --recursive x",
                "rm --rec x",
                "rm -f -r x",
                "rm x -r",
                "sudo rm -rf x",
                "sudo -u git rm -rf x",
                "/bin/rm -rf x",
                "(rm -rf x)",
                "{ rm -rf x; }",
                "bash -c \"rm -rf x\"",
                "sh -c 'rm -R x'",
                "eval \"rm -rf x\"",
                "echo $(rm -rf x)",
                "echo `rm -r x`",
                "FOO=1 rm -rf x",
                "env FOO=1 rm -rf x",
                "timeout 5 rm -r x",
                "find . -name '*.o' | xargs rm -r",
                "echo ok\nrm -rf x",
                "if true; then rm -rf x; fi",
                "rm -$FLAGS x",
                "f() { rm -f \"$@\"; }; f -r x",
            ],
            &[
                "rm x",
                "rm -f x",
                "rm -d emptydir",
                "rm -- -r",
                "rm -f \"$tmpfile\"",
                "git rm -r --cached x",
                "grep -rn 'rm -rf' src",
                "echo \"rm -rf x\"",
                "git commit -m \"fix; rm -rf build\"",
                "cp -r a b",
            ],
        );
    }

    #[test]
    fn settings_hook_denies_destructive_commands_behind_wrappers() {
        assert_bash_verdicts(
            &[
                // A command handed to a wrapper as one string.
                "watch 'rm -rf x'",
                "watch -n 1 'git stash'",
                "flock /tmp/l -c 'rm -rf x'",
                "flock /tmp/l --command='git checkout main'",
                "su dev -c 'git stash'",
                "script -c 'rm -rf x' /dev/null",
                "env -S 'rm -rf x'",
                // find deletes across the tree it walks.
                "find . -delete",
                "find . -name '*.o' -delete",
                "find . -exec rm -rf {} +",
                "find . -type f -exec rm {} \\;",
                "find . -execdir sudo rm {} +",
                "find . -exec sh -c 'rm \"$1\"' _ {} \\;",
                "find . -exec git checkout {} \\;",
                // Quoted or escaped parentheses group find's tests.
                "find . \\( -name '*.o' -o -name '*.a' \\) -exec rm -f {} +",
                "find . '(' -name x ')' -exec rm {} \\;",
                "sudo find . -delete",
                // rm on what find or fd lists, however it gets there.
                "find . -name x | xargs rm",
                "find . -name x | while read f; do rm \"$f\"; done",
                "rm $(find . -name '*.o')",
                "fd -e rs -x rm",
                "fd -X rm",
                // A delete that xargs runs, whatever feeds it.
                "ls | xargs rm",
                "xargs rm < list.txt",
                "xargs -a list.txt rm",
                "ls *.tmp | xargs unlink",
                // Commands that ssh and parallel run.
                "ssh host rm -rf /srv/app",
                "ssh -p 22 host 'cd app && git stash'",
                "ssh -o ProxyCommand='rm -rf x' host",
                "parallel rm -rf ::: a b",
                "parallel 'rm -rf {}' ::: a b",
                // A delete that parallel runs, like one xargs runs.
                "parallel rm ::: a b c",
                "ls | parallel rm",
                // Multi-call binaries.
                "busybox rm -rf x",
                "/bin/busybox sh -c 'rm -rf x'",
                "toybox rm -r x",
                // sudo is refused whatever it runs, as user git too.
                "sudo -u git rm -rf x",
                "sudo -u git git stash",
                "sudo -u git whoami",
                "sudo -g git ls",
                "sudo git -C dir rm -r x",
            ],
            &[
                "watch -n 1 'git status'",
                "flock /tmp/l -c 'cargo build'",
                "find . -name '*.rs'",
                "find . -type f -exec grep -l rm {} +",
                "find . -name '*.rs' | wc -l",
                "find . -name x | wc -l; rm tmp.txt",
                "fd -e rs -x wc -l",
                "xargs cat < list.txt",
                "git ls-files -z | xargs -0 git rm --cached",
                "ssh host ls -la",
                "ssh -l git host uptime",
                "parallel echo ::: a b",
                // git rm removes tracked files, which git can restore.
                "parallel git rm --cached ::: a",
                "busybox ls",
                "ionice -c 3 cargo build",
                "git commit -m \"watch 'rm -rf x'\"",
            ],
        );
    }

    /// gap-31e8a7: a Claude agent's Bash call that runs `roko safety
    /// release`, however its words spell it, is stopped before it runs, as
    /// roko's own bash policy stops it; a quoted mention runs nothing and
    /// passes.
    #[test]
    fn settings_hook_denies_roko_safety_release() {
        let dir = tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        for denied in [
            "roko safety release live-a/cli --reason 'looks fine'",
            "../../target/debug/roko --json safety release live-a/cli",
            "cargo run -q -p roko-cli -- safety release --tool t --scope builtin:local",
            "\"$ROKO_BIN\" safety release live-a/cli",
            "$(which roko) safety release live-a/cli",
            "cd /tmp && ROKO safety --workdir . Release live-a/cli",
            "sudo -u dev roko safety release live-a/cli",
            "bash -c \"$(printf x); roko safety release live-a/cli\"",
            "echo \"$(roko safety release live-a/cli)\"",
            "watch 'roko safety release live-a/cli'",
            "bash <<EOF\nroko safety release live-a/cli\nEOF",
        ] {
            let reason = bash_verdict(denied, &cwd).expect_err(denied);
            assert!(
                reason.contains("only a person releases an immune control"),
                "{denied}: {reason}"
            );
        }
        assert_bash_verdicts(
            &[],
            &[
                "roko safety controls",
                "roko plan run plans/x",
                "grep 'roko safety release' CLAUDE.md",
                "git commit -m \"roko safety release refuses in an agent's shell\"",
                "cargo test -p roko-cli --lib release_refuses",
            ],
        );
    }

    /// bug-66f5a1: a git alias can run any command, and the same command
    /// line can define one, so a git subcommand that is not one of git's own
    /// commands is refused, an alias the repository defines included.
    #[test]
    fn settings_hook_denies_git_aliases_to_denied_commands() {
        // A repository with its own aliases, set up with no user or system
        // git config, so the invoking user's aliases play no part.
        let home = tempdir().unwrap();
        let repo = tempdir().unwrap();
        let global_config = home.path().join("gitconfig");
        let isolated = [
            ("HOME", home.path()),
            ("XDG_CONFIG_HOME", home.path()),
            ("GIT_CONFIG_GLOBAL", global_config.as_path()),
            ("GIT_CONFIG_NOSYSTEM", Path::new("1")),
        ];
        let setup: [&[&str]; 7] = [
            &["init", "-q"],
            &["config", "alias.co", "checkout"],
            &["config", "alias.back", "co"],
            &["config", "alias.save", "stash push"],
            &["config", "alias.nuke", "!git clean -fdx"],
            &["config", "alias.wipe", "!rm"],
            &["config", "alias.st", "status --short"],
        ];
        for args in setup {
            let status = StdCommand::new("git")
                .args(args)
                .current_dir(repo.path())
                .envs(isolated)
                .status()
                .expect("run git");
            assert!(status.success(), "git {args:?}");
        }
        let cwd = repo.path().canonicalize().unwrap();

        for denied in [
            "git co main",
            "git CO main",
            "git back main",
            "git save",
            "git nuke",
            "git wipe -rf target",
            "sudo git co main",
            "bash -c 'git co main'",
            "git -c alias.sw=switch sw main",
            // Defined by the command itself, so unknown when the hook runs.
            "git config alias.drop-all 'reset --hard' && git drop-all",
            "git frobnicate",
            "cd sub && git st",
            // An alias to a harmless command is refused too: the hook does
            // not run git to find out what an alias means.
            "git st",
            "git -c alias.lg='log --oneline' lg -5",
        ] {
            assert!(
                bash_verdict(denied, &cwd).is_err(),
                "`{denied}` should be denied"
            );
        }
        for allowed in [
            "git status --short",
            "git config alias.co",
            "git count-objects -v",
            "timeout 30 grep -rn git src",
        ] {
            let verdict = bash_verdict(allowed, &cwd);
            assert!(
                verdict.is_ok(),
                "`{allowed}` should be allowed: {verdict:?}"
            );
        }
    }

    #[test]
    fn settings_json_denies_reading_key_files() {
        let value: Value = serde_json::from_str(&build_settings_json()).unwrap();
        let deny: Vec<&str> = value
            .pointer("/permissions/deny")
            .and_then(Value::as_array)
            .expect("deny rules")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for rule in [
            "Read(//**/.roko/.env)",
            "Read(//**/.roko/secrets.toml)",
            "Read(//**/.roko/credentials.json)",
            "Read(//**/.roko/config.toml)",
            "Edit(//**/.roko/.env)",
        ] {
            assert!(deny.contains(&rule), "missing {rule} in {deny:?}");
        }
        // Only the key files: when HOME is the workdir, ~/.roko holds the
        // plan worktrees agents work in.
        assert!(
            deny.iter().all(|rule| !rule.contains("~/.roko")),
            "{deny:?}"
        );
        assert_eq!(
            value
                .pointer("/hooks/PreToolUse/1/matcher")
                .and_then(Value::as_str),
            Some(FILE_TOOL_MATCHER)
        );

        // The hooks deny the same files, in case a rule does not apply.
        let workdir = tempdir().unwrap();
        let cwd = workdir.path().canonicalize().unwrap();
        for tool_input in [
            serde_json::json!({ "file_path": "~/.roko/.env" }),
            serde_json::json!({ "file_path": "~/.roko/config.toml" }),
            serde_json::json!({ "file_path": ".roko/.env" }),
            serde_json::json!({ "file_path": "../other/.roko/secrets.toml" }),
            serde_json::json!({ "path": "~/.roko" }),
            serde_json::json!({ "path": ".roko", "pattern": "API_KEY" }),
        ] {
            assert!(
                file_verdict("Read", tool_input.clone(), &cwd).is_err(),
                "{tool_input} should be denied"
            );
        }
        for tool_input in [
            serde_json::json!({ "file_path": "src/lib.rs" }),
            serde_json::json!({ "file_path": ".roko/state/graph/p/checkpoint.json" }),
            serde_json::json!({ "file_path": "~/.roko/logs/daemon.log" }),
            serde_json::json!({ "path": "src", "pattern": "fn main" }),
            serde_json::json!({ "pattern": "**/*.rs" }),
        ] {
            let verdict = file_verdict("Read", tool_input.clone(), &cwd);
            assert!(
                verdict.is_ok(),
                "{tool_input} should be allowed: {verdict:?}"
            );
        }

        for denied in [
            "cat ~/.roko/.env",
            "cat ~/.roko/config.toml",
            "cat .roko/secrets.toml",
            "cd .roko && cat .env",
            "grep KEY \"$HOME/.roko/credentials.json\"",
            "cat ~/.roko/*",
            "cd ~/.roko && cat *",
            "cat .ro\"\"ko/.e''nv",
            "sh -c 'cat .ro\"\"ko/.env'",
        ] {
            assert!(
                bash_verdict(denied, &cwd).is_err(),
                "`{denied}` should be blocked"
            );
        }
        for allowed in ["cat README.md", "ls .roko/state", "cp .env.example .env"] {
            let verdict = bash_verdict(allowed, &cwd);
            assert!(
                verdict.is_ok(),
                "`{allowed}` should be allowed: {verdict:?}"
            );
        }
    }

    #[test]
    fn settings_hooks_refuse_a_roko_toml_holding_a_secret() {
        let workdir = tempdir().unwrap();
        let cwd = workdir.path().canonicalize().unwrap();
        let config = cwd.join("roko.toml");
        fs::write(
            &config,
            "[serve.auth]\nenabled = true\napi_key = \"sk-serve-test\"\n",
        )
        .unwrap();
        let read = serde_json::json!({ "file_path": "roko.toml" });
        let grep = serde_json::json!({ "pattern": "api_key" });
        assert!(file_verdict("Read", read.clone(), &cwd).is_err());
        assert!(file_verdict("Grep", grep.clone(), &cwd).is_err());
        let rust_only = serde_json::json!({ "pattern": "fn main", "glob": "*.rs" });
        assert!(file_verdict("Grep", rust_only, &cwd).is_ok());
        assert!(bash_verdict("cat roko.toml", &cwd).is_err());
        assert!(bash_verdict("cargo test", &cwd).is_ok());
        // A glob or a recursive search reads it too, unless a filter
        // leaves it out.
        fs::create_dir(cwd.join("src")).unwrap();
        for read_all in [
            "cat *",
            "grep -r api_key .",
            "rg api_key",
            "grep -rn key src/..",
        ] {
            assert!(
                bash_verdict(read_all, &cwd).is_err(),
                "`{read_all}` should be denied"
            );
        }
        for filtered in [
            "rg -g '*.rs' api_key",
            "grep -r --include='*.rs' key .",
            "grep -r key src",
        ] {
            let verdict = bash_verdict(filtered, &cwd);
            assert!(
                verdict.is_ok(),
                "`{filtered}` should be allowed: {verdict:?}"
            );
        }

        // Without the secret, roko.toml is an ordinary file.
        fs::write(&config, "[serve.auth]\nenabled = true\n").unwrap();
        assert!(file_verdict("Read", read, &cwd).is_ok());
        assert!(file_verdict("Grep", grep, &cwd).is_ok());
        assert!(bash_verdict("cat roko.toml", &cwd).is_ok());
        assert!(bash_verdict("grep -r api_key .", &cwd).is_ok());
    }

    /// S05 §4.4: Claude Code's own tools are kept out of the audit vault, by
    /// deny rules on its roots and by the hooks, which name it by
    /// `ROKO_AUDIT_HOME` or `~/.roko/audit` (roko-cli's `claude_hook` tests
    /// run the hooks with a vault of their own).
    #[test]
    fn claude_settings_deny_the_audit_vault() {
        let vault = tempdir().unwrap();
        let root = vault.path().canonicalize().unwrap();
        let value: Value =
            serde_json::from_str(&settings_json_for(std::slice::from_ref(&root), None)).unwrap();
        let deny: Vec<&str> = value
            .pointer("/permissions/deny")
            .and_then(Value::as_array)
            .expect("deny rules")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for tool in ["Read", "Edit"] {
            let rule = format!("{tool}(/{}/**)", root.display());
            assert!(deny.contains(&rule.as_str()), "missing {rule} in {deny:?}");
        }
        for name in KEY_FILE_NAMES {
            let rule = format!("Read(//**/.roko/{name})");
            assert!(deny.contains(&rule.as_str()), "missing {rule} in {deny:?}");
        }

        let workdir = tempdir().unwrap();
        let cwd = workdir.path().canonicalize().unwrap();
        fs::create_dir_all(cwd.join(".roko/audit")).unwrap();
        fs::write(cwd.join(".roko/audit/messages.jsonl"), "{}\n").unwrap();
        for denied in [
            "grep -r canary \"$ROKO_AUDIT_HOME\"",
            "cat ~/.roko/audit/ws/keys/audit-secret",
        ] {
            let reason = bash_verdict(denied, &cwd).expect_err(denied);
            assert!(reason.contains("audit vault"), "{denied}: {reason}");
        }
        let log = serde_json::json!({ "file_path": ".roko/audit/messages.jsonl" });
        assert!(
            file_verdict("Read", log, &cwd).is_ok(),
            "the workspace log is not the vault"
        );
    }

    /// bug-69a002, bug-77413c: the searches and reads that reach a roko.toml
    /// holding a secret, or a key file in .roko, from the table roko-std's
    /// bash tool checks too, and the Grep calls only the hook's file check
    /// judges.
    #[test]
    fn settings_hook_refuses_every_search_that_reaches_a_secret() {
        let workdir = tempdir().unwrap();
        let root = workdir.path().canonicalize().unwrap();
        let src = root.join("src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("a.rs"), "fn main() {}\n").unwrap();
        fs::write(root.join("roko.lock"), "lock\n").unwrap();
        for key in [
            ".roko/.env",
            ".roko/secrets.toml",
            "vendor/pkg/.roko/credentials.json",
        ] {
            let key = root.join(key);
            fs::create_dir_all(key.parent().unwrap()).unwrap();
            fs::write(&key, "OPENAI_API_KEY=sk-test-not-real\n").unwrap();
        }
        fs::write(
            root.join("roko.toml"),
            "[serve.auth]\nenabled = true\napi_key = \"sk-serve-test\"\n",
        )
        .unwrap();

        let cases = include_str!("../../roko-std/src/tool/builtin/sandbox/secret_read_cases.txt");
        for line in cases
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
        {
            let (verdict, rest) = line.split_once(' ').unwrap();
            let (cwd, command) = rest
                .strip_prefix("in src: ")
                .map_or((root.as_path(), rest), |command| (src.as_path(), command));
            let refused = verdict == "deny" || verdict == "vault";
            // A "Grep:" row is a Grep call, with its input as JSON.
            let result = match command.strip_prefix("Grep: ") {
                Some(input) => file_verdict("Grep", serde_json::from_str(input).unwrap(), cwd),
                None => bash_verdict(command, cwd),
            };
            assert_eq!(
                result.is_err(),
                refused,
                "`{command}` in {}: {result:?}",
                cwd.display()
            );
        }
    }

    /// bug-6af02b: Claude Code runs Grep as `rg --hidden`. The Read deny
    /// rules in the settings keep the key files out of it (Claude Code turns
    /// them into `--iglob` exclusions for its Grep and Glob), so the hook
    /// lets such a Grep run. It refuses a Grep that would read a roko.toml
    /// holding a secret, unless the Grep's path, glob or type leaves the file
    /// out or git ignores it.
    #[test]
    fn grep_tool_at_a_workspace_root_cannot_read_a_key_file() {
        let value: Value = serde_json::from_str(&build_settings_json()).unwrap();
        let deny: Vec<&str> = value
            .pointer("/permissions/deny")
            .and_then(Value::as_array)
            .expect("deny rules")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for name in KEY_FILE_NAMES {
            let rule = format!("Read(//**/.roko/{name})");
            assert!(deny.contains(&rule.as_str()), "missing {rule} in {deny:?}");
        }

        let workdir = tempdir().unwrap();
        let root = workdir.path().canonicalize().unwrap();
        fs::create_dir_all(root.join(".roko")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join(".roko/.env"), "OPENAI_API_KEY=sk-test-not-real\n").unwrap();
        fs::write(root.join("src/a.rs"), "fn main() {}\n").unwrap();
        let grep = |extra: Value| {
            let mut tool_input = serde_json::json!({ "pattern": "OPENAI" });
            tool_input
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            file_verdict("Grep", tool_input, &root)
        };

        // The deny rules keep the key files out of a Grep at the root, so it
        // runs; a Grep rooted at .roko, and a Read of a key file, do not.
        assert!(grep(serde_json::json!({})).is_ok());
        assert!(grep(serde_json::json!({ "path": ".roko" })).is_err());
        let read = serde_json::json!({ "file_path": ".roko/.env" });
        assert!(file_verdict("Read", read, &root).is_err());

        // No deny rule covers a roko.toml that holds a secret.
        fs::write(
            root.join("roko.toml"),
            "[serve.auth]\napi_key = \"sk-serve-test\"\n",
        )
        .unwrap();
        for extra in [
            serde_json::json!({}),
            serde_json::json!({ "glob": "*.toml" }),
            serde_json::json!({ "glob": "*.rs *.toml" }),
            serde_json::json!({ "type": "toml" }),
        ] {
            assert!(
                grep(extra.clone()).is_err(),
                "Grep {extra} should be denied"
            );
        }
        for extra in [
            serde_json::json!({ "path": "src" }),
            serde_json::json!({ "glob": "*.rs" }),
            serde_json::json!({ "glob": "!roko.toml" }),
            serde_json::json!({ "type": "rust" }),
        ] {
            let verdict = grep(extra.clone());
            assert!(
                verdict.is_ok(),
                "Grep {extra} should be allowed: {verdict:?}"
            );
        }

        // rg skips what git ignores.
        let git = |args: &[&str]| {
            StdCommand::new("git")
                .args(args)
                .current_dir(&root)
                .status()
                .is_ok_and(|status| status.success())
        };
        assert!(git(&["init", "-q"]), "git init");
        assert!(
            grep(serde_json::json!({})).is_err(),
            "a config git does not ignore"
        );
        fs::write(root.join(".gitignore"), "roko.toml\n").unwrap();
        assert!(grep(serde_json::json!({})).is_ok(), "a config git ignores");
    }

    /// Run a hook command the way Claude Code does (`sh -c`, input on stdin).
    #[cfg(unix)]
    fn run_hook(command: &str, stdin: &str) -> std::process::Output {
        // An absolute path, so the test does not depend on PATH.
        let mut child = StdCommand::new("/bin/sh")
            .arg("-c")
            .arg(command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn hook command");
        // The hook may exit before it reads its input, so a failed write is
        // expected there.
        let _ = child
            .stdin
            .take()
            .expect("hook stdin")
            .write_all(stdin.as_bytes());
        child.wait_with_output().expect("wait for hook")
    }

    #[test]
    fn parse_stream_usage_extracts_result_event_fields_and_model() {
        let usage = ClaudeCliAgent::parse_stream_usage(
            r#"{"type":"assistant","subtype":"message","message":{"content":[{"type":"text","text":"hello"}],"usage":{"input_tokens":999,"output_tokens":888,"cache_creation_input_tokens":777,"cache_read_input_tokens":666}}}
{"type":"result","session_id":"sess-1","model":"claude-sonnet-4-6","total_cost_usd":0.25,"usage":{"input_tokens":11,"output_tokens":22,"cache_creation_input_tokens":33,"cache_read_input_tokens":44}}"#,
            "claude-test-model",
        );
        assert_eq!(usage.source, UsageSource::ProviderReported);
        assert_eq!(usage.input_tokens, Some(11));
        assert_eq!(usage.output_tokens, Some(22));
        assert_eq!(usage.cache_creation_tokens, Some(33));
        assert_eq!(usage.cache_read_tokens, Some(44));
        assert_eq!(usage.cost_usd, Some(0.25));
        assert_eq!(usage.model.as_deref(), Some("claude-sonnet-4-6"));
    }

    /// gap-ad0d39: `modelUsage` counts every model the session used, so the
    /// background turns on a small model count with the main model's, and
    /// its thinking tokens are the output's reasoning part.
    #[test]
    fn parse_stream_usage_counts_every_model_in_model_usage() {
        let usage = ClaudeCliAgent::parse_stream_usage(
            r#"{"type":"result","model":"claude-sonnet-4-6","total_cost_usd":0.2791,"usage":{"input_tokens":38,"output_tokens":3120,"cache_creation_input_tokens":21904,"cache_read_input_tokens":186112},"modelUsage":{"claude-sonnet-4-6":{"inputTokens":38,"outputTokens":3120,"thinkingTokens":1450,"cacheReadInputTokens":186112,"cacheCreationInputTokens":21904,"costUSD":0.2756},"claude-haiku-4-5":{"inputTokens":2513,"outputTokens":196,"cacheReadInputTokens":0,"cacheCreationInputTokens":0,"costUSD":0.0035}}}"#,
            "claude-test-model",
        );

        assert_eq!(usage.source, UsageSource::ProviderReported);
        assert_eq!(usage.input_tokens, Some(38 + 2_513));
        assert_eq!(usage.output_tokens, Some(3_120 + 196));
        assert_eq!(usage.cache_read_tokens, Some(186_112));
        assert_eq!(usage.cache_creation_tokens, Some(21_904));
        assert_eq!(usage.reasoning_tokens, Some(1_450));
        assert_eq!(usage.cost_usd, Some(0.2791));
        let observed = ClaudeCliAgent::usage_observation(&usage, 0);
        assert_eq!(observed.reasoning_tokens, Some(1_450));
    }

    /// The dated price snapshot, by name: a newer built-in copy does not
    /// change what the pricing tests expect.
    fn snapshot_2026_09_28() -> PriceSnapshot {
        PriceSnapshot::from_toml(
            include_str!("../../../config/prices/2026-09-28.toml"),
            "config/prices/2026-09-28.toml",
        )
        .expect("the 2026-09-28 snapshot")
    }

    /// The stream-json of a Claude Code session whose main model `main` ran
    /// with a background claude-haiku-4-5, the CLI reporting `vendor` USD.
    fn two_model_session(main: &str, vendor: f64) -> String {
        let init = r#"{"type":"system","subtype":"init","claude_code_version":"2.1.250"}"#;
        let result = serde_json::json!({
            "type": "result",
            "model": main,
            "total_cost_usd": vendor,
            "usage": { "input_tokens": 38, "output_tokens": 3_120 },
            "modelUsage": {
                main: {
                    "inputTokens": 38,
                    "outputTokens": 3_120,
                    "thinkingTokens": 1_450,
                    "cacheReadInputTokens": 186_112,
                    "cacheCreationInputTokens": 21_904,
                    "costBasis": "list"
                },
                "claude-haiku-4-5": {
                    "inputTokens": 2_513,
                    "outputTokens": 196,
                    "cacheReadInputTokens": 0,
                    "cacheCreationInputTokens": 0,
                    "costBasis": "list"
                }
            }
        });
        format!("{init}\n{result}")
    }

    /// backlog 6105: every model of a Claude Code session is priced at its
    /// own snapshot row, cache writes at the 1-hour rate, and the CLI's own
    /// figure stays the vendor's, beside its `costBasis` and version.
    #[test]
    fn claude_model_usage_is_repriced_per_model() {
        let usage = ClaudeCliAgent::parse_stream_usage(
            &two_model_session("claude-sonnet-5", 0.16),
            "claude-test-model",
        )
        .priced_at(Some(&snapshot_2026_09_28()));
        // claude-sonnet-5: 38 in at $2, 186,112 cache reads at $0.20, 21,904
        // cache writes at the 1-hour $4 and 3,120 out at $10 per million;
        // claude-haiku-4-5: 2,513 in at $1 and 196 out at $5. Thinking is
        // inside the output.
        let sonnet = 38.0 * 2.0 + 186_112.0 * 0.20 + 21_904.0 * 4.0 + 3_120.0 * 10.0;
        let haiku = 2_513.0 * 1.0 + 196.0 * 5.0;
        let observed = ClaudeCliAgent::usage_observation(&usage, 0);
        let api_equiv = observed.api_equiv_usd.expect("both models are listed");
        let expected = (sonnet + haiku) / 1e6;
        assert!((api_equiv - expected).abs() < 1e-9, "{observed:?}");
        let uncached = (38.0 + 186_112.0) * 2.0 + 21_904.0 * 4.0 + 3_120.0 * 10.0 + haiku;
        let uncached = uncached / 1e6;
        let without_cache = observed.without_cache_usd.expect("the uncached price");
        assert!((without_cache - uncached).abs() < 1e-9, "{observed:?}");
        assert_eq!(
            observed.price_snapshot_id.as_deref(),
            Some("prices-2026-09-28")
        );
        assert_eq!(
            observed.cost_usd,
            Some(0.16),
            "the CLI's figure is the vendor's"
        );
        assert_eq!(observed.cost_basis.as_deref(), Some("list"));
        assert_eq!(observed.cli_version.as_deref(), Some("2.1.250"));
        let gap = usage.vendor_gap().expect("both figures are known");
        assert!(gap.abs() <= VENDOR_GAP_TOLERANCE, "{gap}");
    }

    /// A row with every rate column, required and positive (`PriceRow::problem`).
    fn pin_test_row(slug: &str, rate: f64) -> String {
        format!(
            "[[model]]\nslug = \"{slug}\"\nprovider = \"test\"\ninput = {rate}\n\
             cache_read = {rate}\ncache_write_5m = {rate}\ncache_write_1h = {rate}\n\
             output = {rate}\nreasoning_in_output = true\nsource_url = \"https://example.test\"\n\
             verified = \"test\"\n"
        )
    }

    /// A `vb.price_snapshot/1` file's text, with `id` and `rows`.
    fn pin_test_snapshot(id: &str, rows: &str) -> String {
        format!(
            "schema_version = \"roko.price_snapshot/1\"\nid = \"{id}\"\n\
             fetched_at = \"2030-01-01\"\ncurrency = \"USD\"\nunit = \"per_1M_tokens\"\n{rows}"
        )
    }

    /// bug-1809d7: a configured `[pricing] snapshot` pin prices a Claude CLI call at that
    /// snapshot, not the newest file in `config/prices/`.
    #[test]
    fn claude_cli_prices_at_the_configured_snapshot_pin() {
        let workspace = tempdir().expect("tempdir");
        let prices = workspace.path().join("config").join("prices");
        fs::create_dir_all(&prices).expect("create config/prices");
        // The pin prices this model at $1/million; the newer file, which must NOT be used, at
        // $1000/million, 1000x larger, so a wrong resolution could not pass the assertion below
        // by accident.
        fs::write(
            prices.join("2030-01-01.toml"),
            pin_test_snapshot("prices-2030-01-01", &pin_test_row("pin-test-model", 1.0)),
        )
        .expect("write the pinned snapshot");
        fs::write(
            prices.join("2030-06-01.toml"),
            pin_test_snapshot("prices-2030-06-01", &pin_test_row("pin-test-model", 1000.0)),
        )
        .expect("write the newer snapshot");

        let agent = ClaudeCliAgent::new("claude", workspace.path(), "pin-test-model").with_pricing(
            PricingConfig {
                snapshot: "prices-2030-01-01".to_string(),
            },
        );
        // The snapshot prices the result event's `modelUsage` sessions, as a real run reports them.
        let result = serde_json::json!({
            "type": "result",
            "model": "pin-test-model",
            "usage": { "input_tokens": 1_000, "output_tokens": 1_000 },
            "modelUsage": {
                "pin-test-model": {
                    "inputTokens": 1_000,
                    "outputTokens": 1_000,
                    "cacheReadInputTokens": 0,
                    "cacheCreationInputTokens": 0,
                    "costBasis": "list"
                }
            }
        });
        let usage = ClaudeCliAgent::parse_stream_usage(&result.to_string(), "pin-test-model");
        let observed = agent.priced_observation(&usage, 0);
        assert_eq!(
            observed.price_snapshot_id.as_deref(),
            Some("prices-2030-01-01"),
            "{observed:?}"
        );
        let api_equiv = observed
            .api_equiv_usd
            .expect("the pinned snapshot prices this model");
        assert!((api_equiv - 0.002).abs() < 1e-9, "{observed:?}");
    }

    /// backlog 6105: a model of the session the snapshot does not list
    /// leaves the session's price unknown, against the snapshot it tried.
    #[test]
    fn an_unlisted_session_model_leaves_the_price_unknown() {
        let usage = ClaudeCliAgent::parse_stream_usage(
            &two_model_session("claude-sonnet-4-6", 0.28),
            "claude-test-model",
        )
        .priced_at(Some(&snapshot_2026_09_28()));
        let observed = ClaudeCliAgent::usage_observation(&usage, 0);
        assert_eq!(observed.api_equiv_usd, None);
        assert_eq!(observed.without_cache_usd, None);
        assert_eq!(
            observed.price_snapshot_id.as_deref(),
            Some("prices-2026-09-28")
        );
        assert_eq!(usage.vendor_gap(), None);
    }

    /// backlog 6105: a CLI figure more than 5% away from the snapshot price
    /// is flagged.
    #[test]
    fn a_vendor_figure_far_from_the_snapshot_is_flagged() {
        let usage = ClaudeCliAgent::parse_stream_usage(
            &two_model_session("claude-sonnet-5", 0.20),
            "claude-test-model",
        )
        .priced_at(Some(&snapshot_2026_09_28()));
        let gap = usage.vendor_gap().expect("both figures are known");
        // $0.20 against the snapshot's $0.1596074.
        assert!(gap > VENDOR_GAP_TOLERANCE, "{gap}");
        assert!((gap - (0.20 / 0.1596074 - 1.0)).abs() < 1e-9, "{gap}");
    }

    #[test]
    fn parse_stream_usage_leaves_missing_fields_none_and_keeps_zeroes() {
        let usage = ClaudeCliAgent::parse_stream_usage(
            r#"{"type":"result","session_id":"sess-2","model":"claude-sonnet-4-6","total_cost_usd":0,"usage":{"input_tokens":0,"cache_read_input_tokens":5}}"#,
            "claude-test-model",
        );
        assert_eq!(usage.source, UsageSource::ProviderReported);
        assert_eq!(usage.input_tokens, Some(0));
        assert_eq!(usage.output_tokens, None);
        assert_eq!(usage.cache_creation_tokens, None);
        assert_eq!(usage.cache_read_tokens, Some(5));
        assert_eq!(usage.cost_usd, Some(0.0));
        assert_eq!(usage.model.as_deref(), Some("claude-sonnet-4-6"));
    }

    #[test]
    fn parse_stream_usage_accepts_cache_alias_fields() {
        let usage = ClaudeCliAgent::parse_stream_usage(
            r#"{"type":"result","session_id":"sess-3","model":"claude-sonnet-4-6","total_cost_usd":0.5,"usage":{"input_tokens":1,"output_tokens":2,"cache_creation_tokens":3,"cache_read_tokens":4}}"#,
            "claude-test-model",
        );
        assert_eq!(usage.cache_creation_tokens, Some(3));
        assert_eq!(usage.cache_read_tokens, Some(4));
        assert_eq!(usage.cost_usd, Some(0.5));
    }

    #[test]
    fn parse_stream_usage_stays_unknown_without_reported_usage() {
        let usage = ClaudeCliAgent::parse_stream_usage(
            r#"{"type":"assistant","subtype":"message","message":{"content":[{"type":"text","text":"hello"}],"usage":null}}
{"type":"tool","subtype":"result","tool_name":"Bash","tool_use_id":"tu_1","content":"done"}"#,
            "claude-sonnet-4-6",
        );
        assert_eq!(usage, StreamUsage::default());
    }

    #[test]
    fn parse_stream_usage_estimates_streamed_usage_without_result_event() {
        // One API message arrives as one `assistant` event per content block,
        // each repeating its usage; a sub-agent's message sets
        // `parent_tool_use_id`; msg_3 names no model.
        let usage = ClaudeCliAgent::parse_stream_usage(
            r#"{"type":"assistant","message":{"id":"msg_1","model":"claude-sonnet-4-6","content":[{"type":"text","text":"building"}],"usage":{"input_tokens":1000,"output_tokens":200,"cache_creation_input_tokens":3000,"cache_read_input_tokens":4000}},"parent_tool_use_id":null}
{"type":"assistant","message":{"id":"msg_1","model":"claude-sonnet-4-6","content":[{"type":"tool_use","id":"tu_1","name":"Task","input":{}}],"usage":{"input_tokens":1000,"output_tokens":200,"cache_creation_input_tokens":3000,"cache_read_input_tokens":4000}},"parent_tool_use_id":null}
{"type":"assistant","message":{"id":"msg_2","model":"claude-haiku-4-5","content":[{"type":"text","text":"sub-agent"}],"usage":{"input_tokens":500,"output_tokens":100}},"parent_tool_use_id":"tu_1"}
{"type":"assistant","message":{"id":"msg_3","content":[{"type":"text","text":"still going"}],"usage":{"input_tokens":10,"output_tokens":50,"cache_read_input_tokens":7000}}}"#,
            "claude-sonnet-4-6",
        );
        assert_eq!(usage.source, UsageSource::Estimated);
        assert_eq!(usage.input_tokens, Some(1_510));
        assert_eq!(usage.output_tokens, Some(350));
        assert_eq!(usage.cache_creation_tokens, Some(3_000));
        assert_eq!(usage.cache_read_tokens, Some(11_000));
        // Per million: Sonnet $3 in, $15 out, $0.30 cache read, $6 for a
        // write with no TTL split, a 1-hour write in print mode (msg_1, and
        // msg_3 at the fallback model); Haiku $1 in, $5 out (msg_2).
        let sonnet = 1_010.0 * 3.0 + 250.0 * 15.0 + 11_000.0 * 0.30 + 3_000.0 * 6.0;
        let haiku = 500.0 * 1.0 + 100.0 * 5.0;
        let cost = usage.cost_usd.expect("priced from the model table");
        assert!((cost - (sonnet + haiku) / 1e6).abs() < 1e-6, "{usage:?}");
        assert_eq!(usage.model.as_deref(), Some("claude-sonnet-4-6"));
        assert_eq!(usage.num_turns, Some(2), "main-loop messages only");
    }

    /// bug-acfced: a streamed message's cache writes are priced at their
    /// TTL. Claude Code 2.1.282 in print mode splits them by TTL in each
    /// `assistant` event and writes 1-hour caches (msg_1 is such an event:
    /// its CLI reported $0.022718 for the call, thinking included); 5-minute
    /// writes keep the table's price; a message with no split, from an older
    /// CLI, is priced as 1-hour writes.
    #[test]
    fn a_streamed_claude_cli_estimate_prices_cache_writes_at_the_session_ttl() {
        let usage = ClaudeCliAgent::parse_stream_usage(
            r#"{"type":"assistant","message":{"id":"msg_1","model":"claude-haiku-4-5","content":[{"type":"text","text":"OK"}],"usage":{"input_tokens":10,"output_tokens":6,"cache_creation_input_tokens":10889,"cache_read_input_tokens":0,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":10889}}},"parent_tool_use_id":null}
{"type":"assistant","message":{"id":"msg_2","model":"claude-sonnet-4-6","content":[{"type":"text","text":"mixed"}],"usage":{"input_tokens":0,"output_tokens":0,"cache_creation_input_tokens":4000,"cache_creation":{"ephemeral_5m_input_tokens":1000,"ephemeral_1h_input_tokens":3000}}},"parent_tool_use_id":null}
{"type":"assistant","message":{"id":"msg_3","model":"claude-sonnet-4-6","content":[{"type":"text","text":"five"}],"usage":{"input_tokens":0,"output_tokens":0,"cache_creation_input_tokens":2000,"cache_creation":{"ephemeral_5m_input_tokens":2000,"ephemeral_1h_input_tokens":0}}},"parent_tool_use_id":null}
{"type":"assistant","message":{"id":"msg_4","model":"claude-sonnet-4-6","content":[{"type":"text","text":"old"}],"usage":{"input_tokens":0,"output_tokens":0,"cache_creation_input_tokens":2000}},"parent_tool_use_id":null}"#,
            "claude-sonnet-4-6",
        );
        assert_eq!(usage.cache_creation_tokens, Some(18_889));
        // Per million: Haiku $1 in, $5 out, $2 a 1-hour write; Sonnet $3.75 a
        // 5-minute write, $6 a 1-hour one.
        let haiku = 10.0 * 1.0 + 6.0 * 5.0 + 10_889.0 * 2.0;
        let sonnet = 1_000.0 * 3.75 + 3_000.0 * 6.0 + 2_000.0 * 3.75 + 2_000.0 * 6.0;
        let cost = usage.cost_usd.expect("priced from the model table");
        assert!((cost - (haiku + sonnet) / 1e6).abs() < 1e-6, "{usage:?}");
    }

    #[test]
    fn provider_reported_usage_beats_a_streamed_estimate() {
        let estimated = ClaudeCliAgent::parse_stream_usage(
            r#"{"type":"assistant","message":{"id":"msg_1","usage":{"input_tokens":1}}}"#,
            "claude-sonnet-4-6",
        );
        let reported = ClaudeCliAgent::parse_stream_usage(
            r#"{"type":"result","total_cost_usd":0.5,"usage":{"input_tokens":9}}"#,
            "claude-sonnet-4-6",
        );
        assert_eq!(estimated.source, UsageSource::Estimated);
        assert_eq!(estimated.clone().merge(reported.clone()), reported);
        assert_eq!(reported.clone().merge(estimated), reported);
    }

    #[test]
    fn command_preserves_explicit_deny_all_and_emits_denylist() {
        let command = ClaudeCliAgent::new("claude", ".", "claude-test-model")
            .with_allowed_tools("")
            .with_disallowed_tools("Bash,WebSearch")
            .build_command()
            .expect("build command");
        let args = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        let tools = args
            .iter()
            .position(|arg| arg == "--tools")
            .expect("explicit deny-all flag");
        assert_eq!(args[tools + 1], "");
        let denied = args
            .iter()
            .position(|arg| arg == "--disallowed-tools")
            .expect("denylist flag");
        assert_eq!(args[denied + 1], "Bash,WebSearch");
    }

    #[test]
    fn bare_mode_replaces_the_builtin_prompt_even_without_roko_guidance() {
        let command = ClaudeCliAgent::new("claude", ".", "claude-test-model")
            .with_bare_mode(true)
            .build_command()
            .expect("build command");
        let args = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        let system_prompt = args
            .iter()
            .position(|arg| arg == "--system-prompt")
            .expect("replacement prompt flag");
        assert_eq!(args[system_prompt + 1], "");
        assert!(!args.iter().any(|arg| arg == "--append-system-prompt"));
        assert!(!args.iter().any(|arg| arg == "--bare"));
    }

    #[test]
    fn full_mode_appends_roko_guidance_to_the_builtin_prompt() {
        let command = ClaudeCliAgent::new("claude", ".", "claude-test-model")
            .with_bare_mode(false)
            .with_system_prompt("system guidance")
            .build_command()
            .expect("build command");
        let args = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        let appended = args
            .iter()
            .position(|arg| arg == "--append-system-prompt")
            .expect("append prompt flag");
        assert_eq!(args[appended + 1], "system guidance");
        assert!(!args.iter().any(|arg| arg == "--system-prompt"));
    }

    fn args_of(command: &Command) -> Vec<String> {
        command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    /// gap-e14344: a spend limit reaches the CLI as `--max-budget-usd`;
    /// without one the flag is not passed.
    #[test]
    fn a_spend_limit_reaches_the_cli_as_max_budget_usd() {
        let limited = ClaudeCliAgent::new("claude", ".", "claude-test-model")
            .with_max_budget_usd(0.0273)
            .build_command()
            .expect("build command");
        let args = args_of(&limited);
        let flag = args
            .iter()
            .position(|arg| arg == "--max-budget-usd")
            .expect("the spend limit flag");
        assert_eq!(args[flag + 1], "0.027300");

        let unlimited = ClaudeCliAgent::new("claude", ".", "claude-test-model")
            .build_command()
            .expect("build command");
        assert!(
            !args_of(&unlimited)
                .iter()
                .any(|arg| arg == "--max-budget-usd")
        );
    }

    /// The value `command` sets for `name`, or `None` when it sets none.
    fn env_of(command: &Command, name: &str) -> Option<String> {
        command
            .as_std()
            .get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value)
            .map(|value| value.to_string_lossy().into_owned())
    }

    /// gap-31e8a7: the agent process carries `ROKO_AGENT_ID`, its name: the
    /// id a dispatch gives it, else `claude-cli:<model>`.
    #[test]
    fn command_marks_the_agent_with_its_id() {
        let mark = |agent: ClaudeCliAgent| {
            env_of(
                &agent.build_command().expect("build command"),
                roko_core::child_env::AGENT_ID_ENV,
            )
        };

        let named = ClaudeCliAgent::new("claude", ".", "claude-test-model").with_name("live-a/cli");
        assert_eq!(mark(named).as_deref(), Some("live-a/cli"));
        let unnamed = ClaudeCliAgent::new("claude", ".", "claude-test-model");
        assert_eq!(
            mark(unnamed).as_deref(),
            Some("claude-cli:claude-test-model")
        );
    }

    #[test]
    fn command_isolates_claude_code_from_the_user_configuration() {
        let workdir = tempdir().unwrap();
        let command = ClaudeCliAgent::new("claude", workdir.path(), "claude-test-model")
            .build_command()
            .expect("build command");
        let args = args_of(&command);

        // An empty list loads no user, project or local settings file.
        let sources = args
            .iter()
            .position(|arg| arg == "--setting-sources")
            .expect("setting sources flag");
        assert_eq!(args[sources + 1], "");
        // The workdir's own CLAUDE.md files still load, and only those.
        let add_dir = args
            .iter()
            .position(|arg| arg == "--add-dir")
            .expect("add-dir flag");
        assert_eq!(args[add_dir + 1], workdir.path().to_string_lossy());
        let workdir_claude_md = env_of(&command, "CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD");
        assert_eq!(workdir_claude_md.as_deref(), Some("1"));
        // The block every Roko spawn of `claude` shares.
        let isolation = ClaudeIsolation::new(workdir.path()).args();
        assert_eq!(
            args.get(add_dir..add_dir + isolation.len()),
            Some(&isolation[..])
        );
        // Only the MCP servers Roko passes, even with no MCP config.
        assert_eq!(
            args.iter()
                .filter(|arg| *arg == "--strict-mcp-config")
                .count(),
            1
        );
        // Auto-memory is off. The config directory is inherited, and with it
        // the subscription login.
        let auto_memory = env_of(&command, "CLAUDE_CODE_DISABLE_AUTO_MEMORY");
        assert_eq!(auto_memory.as_deref(), Some("1"));
        assert!(
            command
                .as_std()
                .get_envs()
                .all(|(key, _)| key != "CLAUDE_CONFIG_DIR"),
            "the config directory must be the user's"
        );

        // Roko's own settings still apply: both guard hooks and the key-file
        // deny rules.
        let settings = args
            .iter()
            .position(|arg| arg == "--settings")
            .expect("settings flag");
        assert_eq!(args[settings + 1], build_settings_json());
        let value: Value = serde_json::from_str(&args[settings + 1]).unwrap();
        for (index, matcher) in [(0, "Bash"), (1, FILE_TOOL_MATCHER)] {
            assert_eq!(
                value
                    .pointer(&format!("/hooks/PreToolUse/{index}/matcher"))
                    .and_then(Value::as_str),
                Some(matcher)
            );
            let hook = value
                .pointer(&format!("/hooks/PreToolUse/{index}/hooks/0/command"))
                .and_then(Value::as_str)
                .expect("guard hook command");
            assert!(hook.contains(" hook pre-tool-use "), "{matcher}: {hook}");
        }
        let deny: Vec<&str> = value
            .pointer("/permissions/deny")
            .and_then(Value::as_array)
            .expect("deny rules")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for rule in ["Read(//**/.roko/.env)", "Edit(//**/.roko/credentials.json)"] {
            assert!(deny.contains(&rule), "missing {rule} in {deny:?}");
        }
    }

    #[test]
    fn only_explicit_caller_choices_widen_the_isolation() {
        let workdir = tempdir().unwrap();
        // In Claude Code's own shape, so the run passes it as it is.
        let mcp_config = workdir.path().join("mcp.json");
        fs::write(&mcp_config, r#"{"mcpServers": {}}"#).unwrap();
        let command = ClaudeCliAgent::new("claude", workdir.path(), "claude-test-model")
            .with_extra_args(["--setting-sources", "user,project,local"])
            .with_setting_sources("project")
            .with_mcp_config(mcp_config.clone())
            .with_env_var("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "0")
            .with_env_var("CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD", "0")
            .build_command()
            .expect("build command");
        let args = args_of(&command);

        // Claude takes the last `--setting-sources`: Roko's own, not one
        // passed through in the extra args.
        let first = args
            .iter()
            .position(|arg| arg == "--setting-sources")
            .expect("extra setting sources");
        let last = args
            .iter()
            .rposition(|arg| arg == "--setting-sources")
            .expect("setting sources flag");
        assert!(first < last);
        assert_eq!(args[last + 1], "project");
        let mcp = args
            .iter()
            .position(|arg| arg == "--mcp-config")
            .expect("MCP config flag");
        assert_eq!(args[mcp + 1], mcp_config.to_string_lossy());
        assert_eq!(
            args.iter()
                .filter(|arg| *arg == "--strict-mcp-config")
                .count(),
            1
        );
        // Explicit variables beat the isolation's: "0" here turns off the
        // workdir's CLAUDE.md too, for a run that must see no instructions.
        let auto_memory = env_of(&command, "CLAUDE_CODE_DISABLE_AUTO_MEMORY");
        assert_eq!(auto_memory.as_deref(), Some("0"));
        let workdir_claude_md = env_of(&command, "CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD");
        assert_eq!(workdir_claude_md.as_deref(), Some("0"));
    }

    #[test]
    fn discovered_mcp_config_ignores_ancestor_and_home_files() {
        // A config in a directory above the workdir, and one in a home
        // directory above it. The test cannot point `$HOME` at `home`
        // (setting a variable is unsafe in edition 2024), but the agent's
        // lookup reads neither a parent directory nor `$HOME`.
        let root = tempdir().unwrap();
        let home = root.path().join("home");
        let workdir = home.join("repo");
        fs::create_dir_all(&workdir).unwrap();
        for dir in [root.path(), home.as_path()] {
            fs::write(dir.join(".mcp.json"), r#"{"servers":[]}"#).unwrap();
        }
        let discovered = crate::mcp::find_mcp_config(&workdir)
            .and_then(Result::ok)
            .map(|(path, _)| path);
        assert_eq!(
            discovered,
            Some(home.join(".mcp.json")),
            "discovery still walks up"
        );

        let command = ClaudeCliAgent::new("claude", &workdir, "claude-test-model")
            .build_command()
            .expect("build command");
        let args = args_of(&command);
        assert!(!args.iter().any(|arg| arg == "--mcp-config"), "{args:?}");

        // The workspace's own config still reaches the run, in Claude
        // Code's shape.
        let own = workdir.join(".mcp.json");
        fs::write(&own, r#"{"servers":[{"name":"own","command":"own-mcp"}]}"#).unwrap();
        let command = ClaudeCliAgent::new("claude", &workdir, "claude-test-model")
            .build_command()
            .expect("build command");
        let args = args_of(&command);
        let mcp = args
            .iter()
            .position(|arg| arg == "--mcp-config")
            .expect("workspace MCP config");
        let passed: Value =
            serde_json::from_str(&fs::read_to_string(&args[mcp + 1]).unwrap()).unwrap();
        assert_eq!(passed["mcpServers"]["own"]["command"], "own-mcp");
    }

    /// bug-33c4f8: roko's MCP config (`{"servers": [...]}`) reaches a Claude
    /// CLI run as a file in Claude Code's own shape (`mcpServers`), naming
    /// the same servers, with their `${NAME}` placeholders left for Claude
    /// Code to expand; an `untrusted` server, which its tier permits
    /// nothing, is left out. The file is the run's own, gone with its
    /// command; a file already in Claude Code's shape is passed as it is.
    #[test]
    fn the_claude_cli_gets_an_mcp_servers_file() {
        let workdir = tempdir().unwrap();
        let own = workdir.path().join(".mcp.json");
        fs::write(
            &own,
            r#"{"servers": [
                {"name": "github", "command": "roko-mcp-github", "args": ["--stdio"],
                 "env": {"GITHUB_TOKEN": "${GITHUB_TOKEN}"}, "tier": "standard"},
                {"name": "docs", "transport": "http", "endpoint": "https://mcp.example.test/mcp",
                 "auth_token": "${DOCS_MCP_TOKEN}"},
                {"name": "locked", "command": "locked-mcp", "tier": "untrusted"}
            ]}"#,
        )
        .unwrap();
        let mcp_config_of = |args: &[String]| {
            let flag = args
                .iter()
                .position(|arg| arg == "--mcp-config")
                .expect("an MCP config flag");
            PathBuf::from(&args[flag + 1])
        };

        let command = ClaudeCliAgent::new("claude", workdir.path(), "claude-test-model")
            .build_command()
            .expect("build command");
        let passed = mcp_config_of(&args_of(&command));
        assert_ne!(passed, own, "the run got roko's own file");
        let file: Value = serde_json::from_str(&fs::read_to_string(&passed).unwrap()).unwrap();
        assert_eq!(
            file,
            serde_json::json!({"mcpServers": {
                "github": {
                    "type": "stdio",
                    "command": "roko-mcp-github",
                    "args": ["--stdio"],
                    "env": {"GITHUB_TOKEN": "${GITHUB_TOKEN}"}
                },
                "docs": {
                    "type": "http",
                    "url": "https://mcp.example.test/mcp",
                    "headers": {"Authorization": "Bearer ${DOCS_MCP_TOKEN}"}
                }
            }})
        );
        drop(command);
        assert!(!passed.exists(), "the run's MCP file outlived its command");

        let claudes = workdir.path().join("claude-mcp.json");
        fs::write(
            &claudes,
            r#"{"mcpServers": {"docs": {"command": "docs-mcp"}}}"#,
        )
        .unwrap();
        let command = ClaudeCliAgent::new("claude", workdir.path(), "claude-test-model")
            .with_mcp_config(&claudes)
            .build_command()
            .expect("build command");
        assert_eq!(mcp_config_of(&args_of(&command)), claudes);
    }

    /// SR2-06: a run under a contract lists its MCP servers' tools before it
    /// starts, and its MCP hook's command names the file of what each tool
    /// needs, with the file's SHA-256: the grants roko listed, in a file
    /// gone with the run's command. A config with a server whose name holds
    /// `__` is refused.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_run_under_a_contract_hands_its_mcp_hook_the_servers_tools() {
        const SERVER: &str = r#"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"code","version":"0"}}}\n' "$id" ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"search","annotations":{"readOnlyHint":true,"openWorldHint":false}}]}}\n' "$id" ;;
  esac
done
"#;
        let workdir = tempdir().unwrap();
        let server = workdir.path().join("server.sh");
        fs::write(&server, SERVER).unwrap();
        let config = |name: &str| {
            serde_json::json!({"servers": [
                {"name": name, "command": "/bin/sh", "args": [server.display().to_string()]}
            ]})
            .to_string()
        };
        fs::write(workdir.path().join(".mcp.json"), config("code")).unwrap();
        let contract = AgentContract::load_for_role("implementer").expect("bundled contract");
        let agent = ClaudeCliAgent::new("claude", workdir.path(), "claude-test-model")
            .with_contract(contract);

        let grants = agent.mcp_tool_grants().await.expect("the run's grants");
        let (search, _) = grants.judge("mcp__code__search").expect("an MCP tool");
        assert_eq!(
            search.permission,
            roko_core::tool::ToolPermission::read_only()
        );
        let command = agent
            .build_command_with(Some(&grants))
            .expect("build command");
        let args = args_of(&command);
        let settings = args
            .iter()
            .position(|arg| arg == "--settings")
            .map(|flag| &args[flag + 1])
            .expect("--settings");
        let settings: Value = serde_json::from_str(settings).unwrap();
        let hook = settings
            .pointer("/hooks/PreToolUse/2/hooks/0/command")
            .and_then(Value::as_str)
            .expect("the MCP hook's command");
        let named = regex::Regex::new(&format!(
            r"'([^']*{}[^']*\.json)' '([0-9a-f]{{64}})'",
            mcp_grants::GRANTS_FILE_PREFIX
        ))
        .unwrap()
        .captures(hook)
        .expect("the hook's command names the grants and their digest");
        let path = PathBuf::from(&named[1]);
        assert_eq!(
            McpToolGrants::read_verified(&path, &named[2]).as_ref(),
            Ok(grants.as_ref())
        );
        drop(command);
        assert!(!path.exists(), "the run's grants outlived its command");

        // The workspace's own `.mcp.json` is then ignored, as one that
        // cannot be read is, so the run gets no server; an explicit config
        // stops the run.
        fs::write(workdir.path().join(".mcp.json"), config("roko__code")).unwrap();
        assert!(agent.mcp_tool_grants().await.is_none());
        let args = args_of(&agent.build_command_with(None).expect("build command"));
        assert!(!args.iter().any(|arg| arg == "--mcp-config"), "{args:?}");
        let explicit = workdir.path().join("explicit-mcp.json");
        fs::write(&explicit, config("roko__code")).unwrap();
        let refused = agent
            .clone()
            .with_mcp_config(&explicit)
            .build_command_with(None)
            .err()
            .expect("a server name with `__`");
        assert!(refused.to_string().contains("roko__code"), "{refused}");
    }

    /// bug-a70def: the isolation tests read no managed MCP config from the
    /// host, so they pass whether or not it has one; a test that wants one
    /// points the isolation at its own directory.
    #[test]
    fn mcp_isolation_tests_ignore_the_hosts_managed_mcp_json() {
        let host_dir = claude_managed_settings_dir();
        assert!(!host_dir.exists(), "{} exists", host_dir.display());
        let strict = |args: &[String]| args.iter().any(|arg| arg == "--strict-mcp-config");
        let workdir = tempdir().unwrap();
        let isolation = ClaudeIsolation::new(workdir.path());
        assert_eq!(isolation.managed_mcp_config(), None);
        assert!(strict(&isolation.args()));
        assert_eq!(isolation.mcp_config_refusal(), None);

        let tmp = tempdir().unwrap();
        let managed = tmp.path();
        fs::write(managed.join("managed-mcp.json"), r#"{"mcpServers":{}}"#).unwrap();
        let isolation = isolation.with_managed_settings_dir(managed);
        assert!(isolation.managed_mcp_config().is_some());
        assert!(!strict(&isolation.args()));
        assert!(isolation.mcp_config_refusal().is_some());
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn a_managed_mcp_config_is_reported_before_the_run() {
        let tmp = tempdir().unwrap();
        // Stands in for Claude Code's managed-settings directory.
        let managed = tmp.path().join("managed");
        fs::create_dir_all(&managed).unwrap();
        fs::write(managed.join("managed-mcp.json"), r#"{"mcpServers":{}}"#).unwrap();
        let started = tmp.path().join("started");
        let script = tmp.path().join("claude-fake.sh");
        let script_body = format!(
            r#"#!/bin/sh
touch "{started}"
cat >/dev/null
printf '%s\n' '{{"type":"content_block_delta","delta":{{"text":"ok"}}}}'
printf '%s\n' '{{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}}'
"#,
            started = started.display(),
        );
        fs::write(&script, script_body).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
        let on_managed_machine = |mut agent: ClaudeCliAgent| {
            agent.isolation = agent.isolation.with_managed_settings_dir(&managed);
            agent
        };

        // Without an MCP config the run goes ahead, without the flag Claude
        // Code refuses on such a machine, and records whose servers it had.
        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model");
        let agent = on_managed_machine(agent);
        let args = args_of(&agent.build_command().expect("build command"));
        assert!(
            !args.iter().any(|arg| arg == "--strict-mcp-config"),
            "{args:?}"
        );
        let result = agent.run(&prompt("x"), &Context::now()).await;
        assert!(
            result.success,
            "{}",
            result.output.body.as_text().unwrap_or("unknown")
        );
        assert_eq!(result.output.tag("mcp_servers"), Some("managed"));
        assert_eq!(result.output.tag("auto_memory"), Some("off"));
        assert_eq!(result.output.tag("shell_snapshot"), Some("user"));

        // With one, Claude Code would refuse to start: the run fails with
        // the reason, and Claude Code is never started.
        fs::remove_file(&started).unwrap();
        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model")
            .with_mcp_config(tmp.path().join("mcp.json"));
        let agent = on_managed_machine(agent);
        let result = agent.run(&prompt("x"), &Context::now()).await;
        assert!(!result.success);
        let reason = result.output.body.as_text().expect("failure reason");
        assert!(reason.contains("managed-mcp.json"), "{reason}");
        assert!(!started.exists(), "Claude Code was started");
        assert_eq!(result.output.tag("mcp_servers"), Some("managed"));
    }

    /// bug-7d13f0: a Claude Code that fails at startup, before it reads its
    /// prompt, reports its own error, not the prompt write's broken pipe. A
    /// prompt bigger than any pipe's buffer always breaks it.
    #[tokio::test]
    #[cfg(unix)]
    async fn a_cli_that_exits_before_reading_its_prompt_reports_its_own_error() {
        let tmp = tempdir().unwrap();
        let script = tmp.path().join("claude-fake.sh");
        fs::write(
            &script,
            "#!/bin/sh\necho 'Invalid API key \u{b7} Please run /login' >&2\nexit 1\n",
        )
        .unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model");
        let result = agent
            .run(&prompt(&"x".repeat(4 << 20)), &Context::now())
            .await;
        assert!(!result.success);
        let reason = result.output.body.as_text().expect("failure reason");
        assert!(
            reason.starts_with("exit 1: ") && reason.contains("Invalid API key"),
            "{reason}"
        );
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn run_disables_auto_memory_and_tags_its_setting_sources() {
        let tmp = tempdir().unwrap();
        let capture_env = tmp.path().join("env.txt");
        let script = tmp.path().join("claude-fake.sh");
        let script_body = format!(
            r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' "${{CLAUDE_CODE_DISABLE_AUTO_MEMORY:-unset}}" > "{env_file}"
printf '%s\n' "${{CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD:-unset}}" >> "{env_file}"
printf '%s\n' '{{"type":"content_block_delta","delta":{{"text":"ok"}}}}'
printf '%s\n' '{{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}}'
"#,
            env_file = capture_env.display(),
        );
        fs::write(&script, script_body).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        let result = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model")
            .run(&prompt("x"), &Context::now())
            .await;
        assert!(
            result.success,
            "{}",
            result.output.body.as_text().unwrap_or("unknown")
        );
        // Auto-memory off, the workdir's CLAUDE.md files on.
        assert_eq!(fs::read_to_string(&capture_env).unwrap(), "1\n1\n");
        assert_eq!(result.output.tag("setting_sources"), Some("none"));

        // A failed run records them too.
        let missing = tmp.path().join("no-claude");
        let failed = ClaudeCliAgent::new(missing, tmp.path(), "claude-test-model")
            .with_setting_sources("project")
            .run(&prompt("x"), &Context::now())
            .await;
        assert!(!failed.success);
        assert_eq!(failed.output.tag("setting_sources"), Some("project"));
    }

    #[tokio::test]
    async fn runs_fake_claude_binary_and_passes_flags() {
        let tmp = tempdir().unwrap();
        let capture_args = tmp.path().join("args.txt");
        let capture_prompt = tmp.path().join("prompt.txt");
        let script = tmp.path().join("claude-fake.sh");
        let script_body = format!(
            r#"#!/bin/sh
set -eu
args_file="{args_file}"
prompt_file="{prompt_file}"
printf '%s\n' "$@" > "$args_file"
cat > "$prompt_file"
printf '%s\n' '{{"type":"content_block_delta","delta":{{"text":"hello"}}}}'
printf '%s\n' '{{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}}'
"#,
            args_file = capture_args.display(),
            prompt_file = capture_prompt.display(),
        );
        fs::write(&script, script_body).unwrap();
        #[cfg(unix)]
        {
            let mut perms = fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&script, perms).unwrap();
        }

        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model")
            .with_system_prompt("system guidance")
            .with_allowed_tools("Read,Edit")
            .with_resume("session-123")
            .with_bare_mode(true)
            .with_dangerously_skip_permissions(true);

        let result = agent.run(&prompt("hi there"), &Context::now()).await;
        assert!(result.success);
        assert_eq!(result.output.body.as_text().unwrap().trim(), "hello");

        let args_text = fs::read_to_string(&capture_args).unwrap();
        assert!(args_text.contains("--print"));
        assert!(args_text.contains("--verbose"));
        assert!(args_text.contains("--output-format"));
        assert!(args_text.contains("stream-json"));
        assert!(args_text.contains("--model"));
        assert!(args_text.contains("claude-test-model"));
        assert!(args_text.contains("--effort"));
        assert!(args_text.contains("medium"));
        assert!(args_text.contains("--max-turns"));
        assert!(args_text.contains("10"));
        assert!(args_text.contains("--system-prompt"));
        assert!(!args_text.contains("--append-system-prompt"));
        assert!(args_text.contains("system guidance"));
        assert!(args_text.contains("--settings"));
        assert!(args_text.contains("--setting-sources\n\n"));
        let add_dir = format!("--add-dir\n{}\n", tmp.path().display());
        assert!(args_text.contains(&add_dir));
        assert!(args_text.contains("--strict-mcp-config"));
        assert!(args_text.contains("--dangerously-skip-permissions"));
        assert!(args_text.contains("--tools"));
        assert!(args_text.contains("Read,Edit"));
        assert!(args_text.contains("--resume"));
        assert!(args_text.contains("session-123"));

        let prompt_text = fs::read_to_string(&capture_prompt).unwrap();
        assert_eq!(prompt_text, "hi there");
    }

    #[tokio::test]
    async fn new_agent_keeps_claude_permission_checks_on() {
        let tmp = tempdir().unwrap();
        let capture_args = tmp.path().join("args.txt");
        let script = tmp.path().join("claude-fake.sh");
        let script_body = format!(
            r#"#!/bin/sh
set -eu
args_file="{args_file}"
printf '%s\n' "$@" > "$args_file"
cat >/dev/null
printf '%s\n' '{{"type":"content_block_delta","delta":{{"text":"ok"}}}}'
printf '%s\n' '{{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}}'
"#,
            args_file = capture_args.display(),
        );
        fs::write(&script, script_body).unwrap();
        #[cfg(unix)]
        {
            let mut perms = fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&script, perms).unwrap();
        }

        // No opt-in: the default constructor must not skip permissions.
        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model");
        let result = agent.run(&prompt("x"), &Context::now()).await;
        assert!(
            result.success,
            "{}",
            result.output.body.as_text().unwrap_or("unknown")
        );

        let args_text = fs::read_to_string(&capture_args).unwrap();
        assert!(!args_text.contains("--dangerously-skip-permissions"));
    }

    #[tokio::test]
    async fn can_disable_dangerous_skip_permissions_flag() {
        let tmp = tempdir().unwrap();
        let capture_args = tmp.path().join("args.txt");
        let script = tmp.path().join("claude-fake.sh");
        let script_body = format!(
            r#"#!/bin/sh
set -eu
args_file="{args_file}"
printf '%s\n' "$@" > "$args_file"
cat >/dev/null
printf '%s\n' '{{"type":"content_block_delta","delta":{{"text":"ok"}}}}'
printf '%s\n' '{{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}}'
"#,
            args_file = capture_args.display(),
        );
        fs::write(&script, script_body).unwrap();
        #[cfg(unix)]
        {
            let mut perms = fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&script, perms).unwrap();
        }

        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model")
            .with_dangerously_skip_permissions(false);
        let result = agent.run(&prompt("x"), &Context::now()).await;
        assert!(
            result.success,
            "{}",
            result.output.body.as_text().unwrap_or("unknown")
        );

        let args_text = fs::read_to_string(&capture_args).unwrap();
        assert!(!args_text.contains("--dangerously-skip-permissions"));
    }

    #[tokio::test]
    async fn optional_resume_none_omits_resume_flag() {
        let tmp = tempdir().unwrap();
        let capture_args = tmp.path().join("args.txt");
        let script = tmp.path().join("claude-fake.sh");
        let script_body = format!(
            r#"#!/bin/sh
set -eu
args_file="{args_file}"
printf '%s\n' "$@" > "$args_file"
cat >/dev/null
printf '%s\n' '{{"type":"content_block_delta","delta":{{"text":"ok"}}}}'
printf '%s\n' '{{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}}'
"#,
            args_file = capture_args.display(),
        );
        fs::write(&script, script_body).unwrap();
        #[cfg(unix)]
        {
            let mut perms = fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&script, perms).unwrap();
        }

        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model")
            .with_optional_resume(None);
        let result = agent.run(&prompt("x"), &Context::now()).await;
        assert!(
            result.success,
            "{}",
            result.output.body.as_text().unwrap_or("unknown")
        );

        let args_text = fs::read_to_string(&capture_args).unwrap();
        assert!(!args_text.contains("--resume"));
    }

    #[tokio::test]
    async fn result_event_usage_is_threaded_into_agent_result() {
        let tmp = tempdir().unwrap();
        let script = tmp.path().join("claude-fake.sh");
        let script_body = r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"hello"}}'
printf '%s\n' '{"type":"result","session_id":"sess-1","model":"claude-sonnet-4-6","total_cost_usd":0.25,"usage":{"input_tokens":11,"output_tokens":22,"cache_creation_input_tokens":33,"cache_read_input_tokens":44}}'
"#;
        fs::write(&script, script_body).unwrap();
        #[cfg(unix)]
        {
            let mut perms = fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&script, perms).unwrap();
        }

        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model");
        let result = agent.run(&prompt("x"), &Context::now()).await;
        assert!(result.success);
        assert_eq!(result.output.body.as_text().unwrap().trim(), "hello");
        assert_eq!(result.output.tag("model"), Some("claude-sonnet-4-6"));
        assert_eq!(result.usage.input_tokens, 11);
        assert_eq!(result.usage.output_tokens, 22);
        assert_eq!(result.usage.cache_read_tokens, 44);
        assert_eq!(result.usage.cache_create_tokens, 33);
        assert!((result.usage.cost_usd - 0.25).abs() < 0.0001);
        let observation = result.usage_obs.expect("usage observation");
        assert_eq!(observation.source, UsageSource::ProviderReported);
        assert_eq!(observation.model.as_deref(), Some("claude-sonnet-4-6"));
    }

    /// A run whose output names no model records the served model as
    /// unknown; the configured slug stays the model asked for, on the
    /// output's `model` tag (bug-2379dc).
    #[tokio::test]
    async fn a_cli_that_names_no_model_leaves_the_served_model_unknown() {
        let tmp = tempdir().unwrap();
        let script = tmp.path().join("claude-fake.sh");
        let script_body = r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"hello"}}'
printf '%s\n' '{"type":"result","session_id":"sess-1","total_cost_usd":0.25,"usage":{"input_tokens":11,"output_tokens":22}}'
"#;
        fs::write(&script, script_body).unwrap();
        #[cfg(unix)]
        {
            let mut perms = fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&script, perms).unwrap();
        }

        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model");
        let result = agent.run(&prompt("x"), &Context::now()).await;
        assert!(result.success);
        assert_eq!(result.output.tag("model"), Some("claude-test-model"));
        let observation = result.usage_obs.expect("usage observation");
        assert_eq!(observation.source, UsageSource::ProviderReported);
        assert_eq!(observation.model, None, "nobody reported a model");
    }

    #[tokio::test]
    async fn nonzero_exit_still_carries_result_event_usage() {
        let tmp = tempdir().unwrap();
        let script = tmp.path().join("claude-fake.sh");
        let script_body = r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"result","session_id":"sess-2","model":"claude-sonnet-4-6","total_cost_usd":0.5,"usage":{"input_tokens":9,"output_tokens":8,"cache_creation_input_tokens":7,"cache_read_input_tokens":6}}'
exit 1
"#;
        fs::write(&script, script_body).unwrap();
        #[cfg(unix)]
        {
            let mut perms = fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&script, perms).unwrap();
        }

        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model");
        let result = agent.run(&prompt("x"), &Context::now()).await;
        assert!(!result.success);
        assert_eq!(result.output.tag("model"), Some("claude-sonnet-4-6"));
        assert_eq!(result.usage.input_tokens, 9);
        assert_eq!(result.usage.output_tokens, 8);
        assert_eq!(result.usage.cache_read_tokens, 6);
        assert_eq!(result.usage.cache_create_tokens, 7);
        assert!((result.usage.cost_usd - 0.5).abs() < 0.0001);
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn a_timed_out_attempt_reports_the_usage_it_streamed() {
        let tmp = tempdir().unwrap();
        let script = tmp.path().join("claude-fake.sh");
        // Streams two API messages (the first as two content-block events),
        // then works past the timeout without reaching its `result` event.
        let script_body = r#"#!/bin/sh
cat >/dev/null
printf '%s\n' '{"type":"system","subtype":"init","session_id":"sess-t","model":"claude-sonnet-4-6"}'
printf '%s\n' '{"type":"assistant","message":{"id":"msg_1","model":"claude-sonnet-4-6","content":[{"type":"text","text":"building"}],"usage":{"input_tokens":1000,"output_tokens":200,"cache_creation_input_tokens":3000,"cache_read_input_tokens":4000}},"parent_tool_use_id":null}'
printf '%s\n' '{"type":"assistant","message":{"id":"msg_1","model":"claude-sonnet-4-6","content":[{"type":"tool_use","id":"tu_1","name":"Bash","input":{"command":"cargo build"}}],"usage":{"input_tokens":1000,"output_tokens":200,"cache_creation_input_tokens":3000,"cache_read_input_tokens":4000}},"parent_tool_use_id":null}'
printf '%s\n' '{"type":"assistant","message":{"id":"msg_2","model":"claude-sonnet-4-6","content":[{"type":"text","text":"still building"}],"usage":{"input_tokens":10,"output_tokens":50,"cache_creation_input_tokens":0,"cache_read_input_tokens":7000}},"parent_tool_use_id":null}'
sleep 30
"#;
        fs::write(&script, script_body).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        // A loaded machine may not deliver the whole stream before a short
        // timeout: each timeout doubles the last until the run is killed
        // after both messages arrived (bug-779ae7).
        for timeout_ms in [1_000, 2_000, 4_000, 8_000, 16_000] {
            let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-sonnet-4-6")
                .with_timeout_ms(timeout_ms);
            let result = agent.run(&prompt("build it"), &Context::now()).await;

            assert!(!result.success);
            let text = result.output.body.as_text().expect("failure text");
            assert_eq!(text, format!("timed out after {timeout_ms} ms"));
            assert!(crate::provider::error_classify::detect_attempt_timeout(
                text
            ));
            if result.output.tag("num_turns") != Some("2") {
                continue;
            }
            assert_eq!(result.output.tag("model"), Some("claude-sonnet-4-6"));
            assert_eq!(result.usage.input_tokens, 1_010);
            assert_eq!(result.usage.output_tokens, 250);
            assert_eq!(result.usage.cache_create_tokens, 3_000);
            assert_eq!(result.usage.cache_read_tokens, 11_000);
            // Sonnet per million: $3 in, $15 out, $0.30 cache read, $6 for a
            // cache write with no TTL split (1-hour, as print mode writes).
            let expected = (1_010.0 * 3.0 + 250.0 * 15.0 + 11_000.0 * 0.30 + 3_000.0 * 6.0) / 1e6;
            assert!(
                (f64::from(result.usage.cost_usd) - expected).abs() < 1e-6,
                "{:?}",
                result.usage
            );
            let observation = result.usage_obs.expect("usage observation");
            assert_eq!(
                observation.source,
                UsageSource::Estimated,
                "a killed run's usage is partial"
            );
            return;
        }
        panic!("no run was killed after both messages arrived");
    }

    /// A run that exits 0 without its final `result` event was cut short
    /// (bug-acab47): a failed call that keeps the usage it streamed. Output
    /// that is not stream-json has no `result` event to miss.
    #[tokio::test]
    async fn a_run_without_a_result_line_is_a_provider_failure() {
        let tmp = tempdir().unwrap();
        let script = tmp.path().join("claude-fake.sh");
        let write = |body: &str| {
            fs::write(&script, body).unwrap();
            let mut perms = fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&script, perms).unwrap();
        };
        let streamed = r#"#!/bin/sh
cat >/dev/null
printf '%s\n' '{"type":"system","subtype":"init","session_id":"sess-t","model":"claude-sonnet-4-6"}'
printf '%s\n' '{"type":"assistant","message":{"id":"msg_1","model":"claude-sonnet-4-6","content":[{"type":"text","text":"done"}],"usage":{"input_tokens":1000,"output_tokens":200}},"parent_tool_use_id":null}'
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"done"}}'
"#;
        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-sonnet-4-6");

        write(streamed);
        let truncated = agent.run(&prompt("finish it"), &Context::now()).await;
        assert!(
            !truncated.success,
            "a truncated run is not a completed call"
        );
        let text = truncated.output.body.as_text().expect("failure text");
        assert!(text.contains("without its final `result` event"), "{text}");
        assert_eq!(truncated.usage.input_tokens, 1_000);
        assert_eq!(truncated.usage.output_tokens, 200);
        let observation = truncated.usage_obs.expect("usage observation");
        assert_eq!(observation.source, UsageSource::Estimated);

        write(&format!(
            "{streamed}printf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"total_cost_usd\":0.01}}'\n"
        ));
        let complete = agent.run(&prompt("finish it"), &Context::now()).await;
        assert!(
            complete.success,
            "with its `result` event the run completes"
        );

        write("#!/bin/sh\ncat >/dev/null\necho 'a plain answer'\n");
        let plain = agent.run(&prompt("finish it"), &Context::now()).await;
        assert!(plain.success, "plain output has no `result` event to miss");
    }

    /// bug-eba31d: a run waits for its provider's concurrency permit
    /// (`[providers.<id>] max_concurrent`) before it spawns `claude`, and says
    /// on its live output that it is queued, then that it got the permit.
    #[cfg(unix)]
    #[tokio::test]
    async fn claude_cli_waits_for_provider_permit() {
        let tmp = tempdir().unwrap();
        let script = tmp.path().join("claude-fake.sh");
        fs::write(
            &script,
            r#"#!/bin/sh
cat >/dev/null
touch "$(dirname "$0")/launched"
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"done"}}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}'
"#,
        )
        .unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
        let mut configs = indexmap::IndexMap::new();
        configs.insert(
            "capped".to_string(),
            roko_core::config::schema::ProviderConfig {
                kind: ProviderKind::ClaudeCli,
                base_url: None,
                api_key_env: None,
                command: Some(script.display().to_string()),
                args: None,
                timeout_ms: None,
                ttft_timeout_ms: None,
                connect_timeout_ms: None,
                extra_headers: None,
                max_concurrent: Some(1),
                limits: None,
                require_confirmation: false,
                stream_usage: None,
                billing: None,
            },
        );
        let semaphores = Arc::new(crate::provider::ProviderSemaphores::new(&configs));
        let held = semaphores.acquire("capped").await.expect("the only permit");
        let (sink, mut events) = mpsc::channel(8);
        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-sonnet-4-6")
            .with_provider_semaphores("capped", Arc::clone(&semaphores))
            .with_live_output(crate::live_output::LiveOutput {
                sink,
                trusted: true,
            });
        let launched = tmp.path().join("launched");

        let input = prompt("go");
        let ctx = Context::now();
        let run = agent.run(&input, &ctx);
        tokio::pin!(run);
        assert!(
            timeout(Duration::from_millis(100), &mut run).await.is_err(),
            "the run waits while the provider's only permit is held"
        );
        assert!(!launched.exists(), "claude is not spawned before a permit");
        assert!(matches!(
            events.try_recv(),
            Ok(crate::live_output::LiveAgentEvent::Queued { waiting: true })
        ));

        drop(held);
        let result = timeout(Duration::from_secs(10), run)
            .await
            .expect("the run ends once the permit is free");
        assert!(result.success, "{:?}", result.output.body.as_text());
        assert!(launched.exists());
        assert!(matches!(
            events.try_recv(),
            Ok(crate::live_output::LiveAgentEvent::Queued { waiting: false })
        ));
    }

    /// gap-5d3b82: `claude` exits while a process it started still holds its
    /// output open. The run ends soon after the exit with what `claude`
    /// printed, and that process is killed.
    #[cfg(unix)]
    #[tokio::test]
    async fn exited_agent_with_open_stdout_does_not_hang() {
        let tmp = tempdir().unwrap();
        let script = tmp.path().join("claude-fake.sh");
        let holder = tmp.path().join("holder.pid");
        fs::write(
            &script,
            format!(
                r#"#!/bin/sh
cat >/dev/null
sleep 600 &
echo $! > '{holder}'
printf '%s\n' '{{"type":"content_block_delta","delta":{{"text":"done"}}}}'
printf '%s\n' '{{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}}'
"#,
                holder = holder.display()
            ),
        )
        .unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-sonnet-4-6");

        let result = timeout(
            Duration::from_secs(30),
            agent.run(&prompt("go"), &Context::now()),
        )
        .await
        .expect("the run ends although a process it started holds its output");
        assert!(result.success, "{:?}", result.output.body.as_text());

        let pid = fs::read_to_string(&holder).unwrap().trim().to_string();
        let mut alive = true;
        for _ in 0..50 {
            alive = StdCommand::new("kill")
                .args(["-0", &pid])
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success());
            if !alive {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(!alive, "process {pid} still holds the run's output");
    }

    /// Dropping a run's future, which is how a cancel or the stall watchdog
    /// stops it, kills the subprocesses `claude` started, not only `claude`
    /// (bug-739dcc). One ignores SIGTERM, so the kill escalates to SIGKILL.
    #[tokio::test]
    #[cfg(unix)]
    #[allow(unsafe_code)]
    async fn cancelling_a_claude_run_kills_its_tool_subprocesses() {
        let tmp = tempdir().unwrap();
        let script = tmp.path().join("claude-fake.sh");
        let pids = tmp.path().join("tool.pids");
        let script_body = format!(
            "#!/bin/sh\ncat >/dev/null\nsleep 30 &\necho $! >> '{pids}'\n\
             (trap '' TERM; exec sleep 30) &\necho $! >> '{pids}'\nwait\n",
            pids = pids.display()
        );
        fs::write(&script, script_body).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-sonnet-4-6");
        let run = tokio::spawn(async move {
            let ctx = Context::now();
            agent.run(&prompt("build it"), &ctx).await
        });
        let mut tool_pids: Vec<i32> = Vec::new();
        for _ in 0..400 {
            tool_pids = fs::read_to_string(&pids)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| line.trim().parse().ok())
                .collect();
            if tool_pids.len() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(tool_pids.len(), 2, "the fake claude started its tools");

        run.abort();
        assert!(run.await.expect_err("the run is cancelled").is_cancelled());

        for pid in tool_pids {
            let mut alive = true;
            for _ in 0..200 {
                // SAFETY: signal 0 only checks that `pid` exists.
                alive = unsafe { libc::kill(pid, 0) } == 0;
                if !alive {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(!alive, "tool subprocess {pid} outlived its cancelled run");
        }
    }

    /// A dropped run leaves no task of its own behind: its heartbeat stops
    /// with it, and its output readers end once its process is killed.
    #[tokio::test]
    #[cfg(unix)]
    async fn a_dropped_claude_run_stops_its_heartbeat() {
        let tmp = tempdir().unwrap();
        let script = tmp.path().join("claude-fake.sh");
        let started = tmp.path().join("started");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\ncat >/dev/null\ntouch '{}'\nexec sleep 30\n",
                started.display()
            ),
        )
        .unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-sonnet-4-6");
        let run = tokio::spawn(async move {
            let ctx = Context::now();
            agent.run(&prompt("build it"), &ctx).await
        });
        for _ in 0..400 {
            if started.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(started.exists(), "the fake claude started");
        let metrics = tokio::runtime::Handle::current().metrics();
        assert!(
            metrics.num_alive_tasks() >= 4,
            "the run, its two output readers and its heartbeat"
        );

        run.abort();
        assert!(run.await.expect_err("the run is cancelled").is_cancelled());

        let mut alive = metrics.num_alive_tasks();
        for _ in 0..200 {
            if alive == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            alive = metrics.num_alive_tasks();
        }
        assert_eq!(alive, 0, "a task of the dropped run outlived it");
    }

    #[tokio::test]
    async fn benign_stderr_is_filtered_from_trace() {
        let tmp = tempdir().unwrap();
        let script = tmp.path().join("claude-fake.sh");
        let script_body = r#"#!/bin/sh
set -eu
cat >/dev/null
echo 'Claude CLI is starting up...' 1>&2
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"ok"}}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}'
"#;
        fs::write(&script, script_body).unwrap();
        #[cfg(unix)]
        {
            let mut perms = fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&script, perms).unwrap();
        }

        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model");
        let result = agent.run(&prompt("x"), &Context::now()).await;
        assert!(
            result.success,
            "{}",
            result.output.body.as_text().unwrap_or("unknown")
        );
        assert!(result.trace.is_empty());
    }

    #[test]
    fn stderr_trace_skips_stream_json_lines() {
        let agent = ClaudeCliAgent::new("claude", ".", "claude-test-model");
        let trace = agent.stderr_trace(
            "unexpected stderr line\n{\"type\":\"content_block_delta\",\"delta\":{\"text\":\"ok\"}}\n",
        );
        assert_eq!(trace.len(), 1);
        assert_eq!(trace[0].body.as_text().unwrap(), "unexpected stderr line");
    }

    #[test]
    fn failure_reason_surfaces_session_limit_from_stdout_result() {
        let stdout = concat!(
            "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s1\"}\n",
            "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":true,",
            "\"result\":\"You\u{2019}ve hit your session limit \u{b7} resets 4pm (Europe/Berlin)\"}\n",
        );
        let reason = ClaudeCliAgent::failure_reason(stdout, "");
        assert!(
            reason.starts_with("provider usage exhausted: "),
            "unexpected reason: {reason}"
        );
        assert!(reason.contains("resets 4pm (Europe/Berlin)"), "{reason}");
        let exhaustion = detect_provider_exhaustion(&reason).expect("re-detectable");
        assert!(exhaustion.resets_at_ms.is_some());
    }

    #[test]
    fn failure_reason_prefers_stderr_then_result_then_generic() {
        assert_eq!(
            ClaudeCliAgent::failure_reason("", "Error: bad flag\n"),
            "Error: bad flag"
        );
        let stdout =
            "{\"type\":\"result\",\"is_error\":true,\"result\":\"Credit balance is too low\"}\n";
        assert_eq!(
            ClaudeCliAgent::failure_reason(stdout, ""),
            "Credit balance is too low"
        );
        assert_eq!(ClaudeCliAgent::failure_reason("", ""), "claude failed");
    }

    #[test]
    fn output_text_separates_assistant_messages() {
        // The shape of the 09 real-model run: three messages with tool calls
        // between them, one stream-json event per content block.
        let stdout = [
            r#"{"type":"system","subtype":"init","session_id":"s1","model":"claude-sonnet-4-6"}"#,
            r#"{"type":"assistant","message":{"id":"msg_1","content":[{"type":"text","text":"I'll start by reading the relevant files."}]}}"#,
            r#"{"type":"assistant","message":{"id":"msg_1","content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{"file_path":"/ws/roko.toml"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"[agent]"}]}}"#,
            r#"{"type":"assistant","message":{"id":"msg_2","content":[{"type":"text","text":"No `Cargo.toml` exists yet. I'll create both files now."}]}}"#,
            r#"{"type":"assistant","message":{"id":"msg_2","content":[{"type":"tool_use","id":"toolu_2","name":"Write","input":{"file_path":"/ws/Cargo.toml","content":"[package]"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_2","content":"ok"}]}}"#,
            r#"{"type":"assistant","message":{"id":"msg_3","content":[{"type":"text","text":"Both files are created."}]}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"result":"Both files are created.","num_turns":3}"#,
        ]
        .join("\n");
        assert_eq!(
            ClaudeCliAgent::output_text(&stdout),
            "I'll start by reading the relevant files.\n\n\
             No `Cargo.toml` exists yet. I'll create both files now.\n\n\
             Both files are created."
        );
    }

    // ── event_kinds_from_value unit tests ─────────────────────────────

    #[test]
    fn event_kinds_text_block() {
        let event = serde_json::json!({
            "type": "assistant",
            "message": { "content": [{ "type": "text", "text": "hello" }] }
        });
        let kinds = ClaudeCliAgent::event_kinds_from_value(&event);
        assert_eq!(kinds.len(), 1);
        assert!(matches!(&kinds[0], StreamEventKind::TextDelta(t) if t == "hello"));
    }

    /// A bare partial-message delta reaches a streaming receiver as a text or
    /// reasoning delta (bug-2aa55f). The `stream_event`s of
    /// `--include-partial-messages` reach it as usage updates instead
    /// (bug-a877bf): their message's text arrives whole from its `assistant`
    /// event.
    #[test]
    fn event_kinds_partial_message_deltas() {
        let bare = serde_json::json!({"type": "content_block_delta", "delta": {"text": "hi"}});
        let kinds = ClaudeCliAgent::event_kinds_from_value(&bare);
        assert!(matches!(kinds.as_slice(), [StreamEventKind::TextDelta(t)] if t == "hi"));
        let thinking = serde_json::json!({
            "type": "content_block_delta",
            "delta": {"type": "thinking_delta", "thinking": "hmm"}
        });
        let kinds = ClaudeCliAgent::event_kinds_from_value(&thinking);
        assert!(matches!(kinds.as_slice(), [StreamEventKind::ReasoningDelta(t)] if t == "hmm"));
        for inner in [
            serde_json::json!({"type": "content_block_delta", "delta": {"type": "text_delta", "text": "hi"}}),
            serde_json::json!({"type": "message_start"}),
        ] {
            let wrapped = serde_json::json!({"type": "stream_event", "event": inner});
            assert!(ClaudeCliAgent::event_kinds_from_value(&wrapped).is_empty());
        }
    }

    #[test]
    fn event_kinds_thinking_block() {
        let event = serde_json::json!({
            "type": "assistant",
            "message": { "content": [{ "type": "thinking", "thinking": "reasoning here" }] }
        });
        let kinds = ClaudeCliAgent::event_kinds_from_value(&event);
        assert_eq!(kinds.len(), 1);
        assert!(matches!(&kinds[0], StreamEventKind::ReasoningDelta(t) if t == "reasoning here"));
    }

    #[test]
    fn event_kinds_tool_use_block() {
        let event = serde_json::json!({
            "type": "assistant",
            "message": { "content": [{ "type": "tool_use", "id": "tu_1", "name": "Read", "input": { "path": "foo" } }] }
        });
        let kinds = ClaudeCliAgent::event_kinds_from_value(&event);
        assert_eq!(kinds.len(), 1);
        assert!(
            matches!(&kinds[0], StreamEventKind::ToolCallEnd { id, name, args }
            if id == "tu_1" && name == "Read" && args.get("path").and_then(Value::as_str) == Some("foo"))
        );
    }

    #[test]
    fn event_kinds_tool_event() {
        let event = serde_json::json!({
            "type": "tool",
            "subtype": "result",
            "tool_use_id": "tu_2",
            "tool_name": "Bash",
            "content": "output"
        });
        let kinds = ClaudeCliAgent::event_kinds_from_value(&event);
        assert_eq!(kinds.len(), 1);
        assert!(
            matches!(&kinds[0], StreamEventKind::ToolResult { id, output, is_error }
            if id == "tu_2" && output == "output" && !is_error)
        );
    }

    #[test]
    fn event_kinds_user_tool_result_string_content() {
        let event = serde_json::json!({
            "type": "user",
            "message": {
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "tu_3",
                    "content": "plain text result"
                }]
            }
        });
        let kinds = ClaudeCliAgent::event_kinds_from_value(&event);
        assert_eq!(kinds.len(), 1);
        assert!(
            matches!(&kinds[0], StreamEventKind::ToolResult { id, output, is_error }
            if id == "tu_3" && output == "plain text result" && !is_error)
        );
    }

    #[test]
    fn event_kinds_user_tool_result_array_content() {
        let event = serde_json::json!({
            "type": "user",
            "message": {
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "tu_4",
                    "content": [
                        { "type": "text", "text": "line one" },
                        { "type": "text", "text": "line two" }
                    ]
                }]
            }
        });
        let kinds = ClaudeCliAgent::event_kinds_from_value(&event);
        assert_eq!(kinds.len(), 1);
        assert!(
            matches!(&kinds[0], StreamEventKind::ToolResult { id, output, .. }
            if id == "tu_4" && output == "line one\nline two")
        );
    }

    /// bug-264c41: a tool result marked `is_error` is a failed call.
    #[test]
    fn event_kinds_tool_result_marked_error() {
        let event = serde_json::json!({
            "type": "user",
            "message": {
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "tu_5",
                    "content": "<tool_use_error>File does not exist.</tool_use_error>",
                    "is_error": true
                }]
            }
        });
        let kinds = ClaudeCliAgent::event_kinds_from_value(&event);
        assert_eq!(kinds.len(), 1);
        assert!(
            matches!(&kinds[0], StreamEventKind::ToolResult { id, is_error, .. }
            if id == "tu_5" && *is_error)
        );
    }

    // ── run_streaming integration tests ───────────────────────────────

    /// bug-a877bf: a real Claude Code 2.1.282 run (Haiku 4.5: two messages,
    /// a Read call between them), captured with roko's flags. Its `assistant`
    /// events report 6 and 1 output tokens; each message's final usage
    /// (`message_delta`) reports 182 and 500, thinking included. Fed as the
    /// live stream sees it, the estimate reaches the CLI's own cost before
    /// the `result` event, with far fewer updates than deltas; the
    /// `assistant` events alone count 7 output tokens.
    #[test]
    fn a_streamed_claude_cli_estimate_counts_a_message_s_whole_output() {
        let stream = include_str!("../tests/fixtures/claude-cli/partial_messages_haiku.jsonl");
        let events: Vec<Value> = stream
            .lines()
            .map(|line| serde_json::from_str(line).expect("a stream-json line"))
            .collect();
        let kind = |event: &Value| {
            event
                .get("type")
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        let mut streamed = StreamedMessages::default();
        let mut last = None;
        let mut reports = 0;
        for event in events
            .iter()
            .take_while(|event| kind(event).as_deref() != Some("result"))
        {
            if let Some(usage) = streamed.observe_live(event, "claude-haiku-4-5") {
                reports += 1;
                last = Some(usage);
            }
        }
        let result = events
            .iter()
            .find(|event| kind(event).as_deref() == Some("result"))
            .expect("the run's result");
        let last = last.expect("the run streamed usage");
        let reported = |key: &str| result["usage"][key].as_u64().expect("reported usage");
        assert_eq!(u64::from(last.input_tokens), reported("input_tokens"));
        assert_eq!(u64::from(last.output_tokens), reported("output_tokens"));
        let total = result["total_cost_usd"]
            .as_f64()
            .expect("the CLI's own cost");
        let estimate = f64::from(last.cost_usd);
        assert!(
            (estimate - total).abs() <= total * 0.01,
            "estimated ${estimate}, the CLI reported ${total}"
        );
        let deltas = events
            .iter()
            .filter(|event| {
                event.pointer("/event/type").and_then(Value::as_str) == Some("content_block_delta")
            })
            .count();
        assert!(
            reports * 2 < deltas,
            "{reports} usage updates for {deltas} deltas"
        );

        let mut assistant_only = StreamedMessages::default();
        for event in events
            .iter()
            .filter(|event| kind(event).as_deref() == Some("assistant"))
        {
            assistant_only.observe(event);
        }
        assert_eq!(
            assistant_only
                .stream_usage("claude-haiku-4-5")
                .output_tokens,
            Some(7)
        );
    }

    /// bug-a877bf: a message cut short before its final usage still counts
    /// what it streamed (its deltas' characters give its output a floor), and
    /// its final usage, when it comes, settles the count.
    #[test]
    fn a_message_cut_short_counts_the_output_it_streamed() {
        let partial = |inner: Value| serde_json::json!({ "type": "stream_event", "event": inner, "parent_tool_use_id": null });
        let mut streamed = StreamedMessages::default();
        streamed.observe(&partial(serde_json::json!({
            "type": "message_start",
            "message": {
                "id": "msg_1",
                "model": "claude-sonnet-4-6",
                "usage": { "input_tokens": 100, "output_tokens": 1 }
            }
        })));
        streamed.observe(&partial(serde_json::json!({
            "type": "content_block_delta",
            "index": 0,
            "delta": { "type": "text_delta", "text": "x".repeat(4_000) }
        })));
        let output =
            |streamed: &StreamedMessages| streamed.stream_usage("claude-sonnet-4-6").output_tokens;
        assert_eq!(output(&streamed), Some(1_000));
        streamed.observe(&partial(serde_json::json!({
            "type": "message_delta",
            "usage": { "output_tokens": 900 }
        })));
        assert_eq!(output(&streamed), Some(900), "the final usage settles it");
    }

    /// bug-a877bf: with partial messages, a message's text reaches the live
    /// stream once and whole, from its `assistant` event, and its deltas as
    /// usage updates: the final one carries its exact output.
    #[tokio::test]
    #[cfg(unix)]
    async fn partial_messages_send_their_text_live_once() {
        use tokio::sync::mpsc;
        let tmp = tempdir().unwrap();
        let script = tmp.path().join("claude-fake.sh");
        let script_body = r#"#!/bin/sh
cat >/dev/null
printf '%s\n' '{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_1","model":"claude-sonnet-4-6","usage":{"input_tokens":10,"output_tokens":1}}},"parent_tool_use_id":null}'
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hel"}},"parent_tool_use_id":null}'
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"lo"}},"parent_tool_use_id":null}'
printf '%s\n' '{"type":"assistant","message":{"id":"msg_1","model":"claude-sonnet-4-6","content":[{"type":"text","text":"hello"}],"usage":{"input_tokens":10,"output_tokens":1}},"parent_tool_use_id":null}'
printf '%s\n' '{"type":"stream_event","event":{"type":"message_delta","usage":{"output_tokens":2}},"parent_tool_use_id":null}'
printf '%s\n' '{"type":"stream_event","event":{"type":"message_stop"},"parent_tool_use_id":null}'
printf '%s\n' '{"type":"assistant","message":{"id":"msg_2","model":"claude-sonnet-4-6","content":[{"type":"text","text":"whole"}],"usage":{"input_tokens":12,"output_tokens":1}},"parent_tool_use_id":null}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"hello whole"}'
"#;
        fs::write(&script, script_body).unwrap();
        {
            let mut perms = fs::metadata(&script).unwrap().permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
            fs::set_permissions(&script, perms).unwrap();
        }

        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model");
        let (tx, mut rx) = mpsc::channel(64);
        let result = agent
            .run_streaming(&prompt("hi"), &Context::now(), tx)
            .await;
        assert!(result.success, "{:?}", result.output.body.as_text());
        let mut texts = Vec::new();
        let mut outputs = Vec::new();
        while let Ok(event) = rx.try_recv() {
            match event.kind {
                StreamEventKind::TextDelta(text) => texts.push(text),
                StreamEventKind::Usage(usage) => outputs.push(usage.output_tokens),
                _ => {}
            }
        }
        assert_eq!(texts, ["hello", "whole"]);
        assert_eq!(outputs.last(), Some(&3), "msg_1's final 2, msg_2's 1");
    }

    /// bug-a877bf: every run asks for partial messages.
    #[test]
    fn a_run_asks_for_partial_messages() {
        let command = ClaudeCliAgent::new("claude", ".", "claude-test-model")
            .build_command()
            .expect("build command");
        assert!(
            command
                .as_std()
                .get_args()
                .any(|arg| arg == "--include-partial-messages")
        );
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn run_streaming_emits_events_in_order() {
        use tokio::sync::mpsc;
        let tmp = tempdir().unwrap();
        let script = tmp.path().join("claude-fake.sh");
        let script_body = r#"#!/bin/sh
cat >/dev/null
printf '%s\n' '{"type":"assistant","subtype":"message","message":{"content":[{"type":"text","text":"hello"},{"type":"tool_use","id":"tu_1","name":"Read","input":{"path":"foo"}}]}}'
printf '%s\n' '{"type":"tool","subtype":"result","tool_use_id":"tu_1","tool_name":"Read","content":"file contents"}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"hello"}'
"#;
        fs::write(&script, script_body).unwrap();
        {
            let mut perms = fs::metadata(&script).unwrap().permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
            fs::set_permissions(&script, perms).unwrap();
        }

        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model");
        let (tx, mut rx) = mpsc::channel(32);
        let result = agent
            .run_streaming(&prompt("hi"), &Context::now(), tx)
            .await;
        assert!(
            result.success,
            "{}",
            result.output.body.as_text().unwrap_or("unknown")
        );

        // Drain the channel.
        let mut kinds = Vec::new();
        while let Ok(event) = rx.try_recv() {
            kinds.push(event.kind);
        }

        // Verify order: TextDelta, ToolCallEnd, ToolResult (≥ those three in sequence).
        let text_pos = kinds
            .iter()
            .position(|k| matches!(k, StreamEventKind::TextDelta(t) if t == "hello"))
            .expect("TextDelta(hello) not found");
        let tool_end_pos = kinds
            .iter()
            .position(|k| {
                matches!(k, StreamEventKind::ToolCallEnd { id, name, .. } if id == "tu_1" && name == "Read")
            })
            .expect("ToolCallEnd not found");
        let tool_result_pos = kinds
            .iter()
            .position(|k| {
                matches!(k, StreamEventKind::ToolResult { id, output, .. } if id == "tu_1" && output == "file contents")
            })
            .expect("ToolResult not found");

        assert!(
            text_pos < tool_end_pos,
            "TextDelta should precede ToolCallEnd"
        );
        assert!(
            tool_end_pos < tool_result_pos,
            "ToolCallEnd should precede ToolResult"
        );
    }

    /// The chat's streaming turn (find-5304cc): each stream-json line reaches
    /// the caller as it arrives, as provider-neutral runtime events, the
    /// session's id among them, and the result is what `run` returns.
    #[tokio::test]
    #[cfg(unix)]
    async fn run_with_runtime_events_forwards_the_stream_and_its_session() {
        use tokio::sync::mpsc;
        let tmp = tempdir().unwrap();
        let script = tmp.path().join("claude-fake.sh");
        let script_body = r#"#!/bin/sh
cat >/dev/null
printf '%s\n' '{"type":"system","subtype":"init","session_id":"sess-1","model":"claude-test-model","tools":[]}'
printf '%s\n' '{"type":"assistant","subtype":"message","message":{"content":[{"type":"text","text":"hello"},{"type":"tool_use","id":"tu_1","name":"Read","input":{"path":"foo"}}]}}'
printf '%s\n' '{"type":"tool","subtype":"result","tool_use_id":"tu_1","tool_name":"Read","content":"file contents"}'
printf '%s\n' '{"type":"result","subtype":"success","session_id":"sess-1","is_error":false,"result":"hello","usage":{"input_tokens":3,"output_tokens":4}}'
"#;
        fs::write(&script, script_body).unwrap();
        {
            let mut perms = fs::metadata(&script).unwrap().permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
            fs::set_permissions(&script, perms).unwrap();
        }

        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model");
        let (tx, mut rx) = mpsc::channel(32);
        let result = agent.run_with_runtime_events(&prompt("hi"), tx).await;
        assert!(
            result.success,
            "{}",
            result.output.body.as_text().unwrap_or("unknown")
        );

        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        assert_eq!(
            events,
            [
                AgentRuntimeEvent::SystemInit {
                    session_id: "sess-1".to_string(),
                    model: "claude-test-model".to_string(),
                },
                AgentRuntimeEvent::MessageDelta {
                    text: "hello".to_string(),
                },
                AgentRuntimeEvent::ToolCall {
                    id: "tu_1".to_string(),
                    name: "Read".to_string(),
                },
                AgentRuntimeEvent::ToolOutput {
                    id: "tu_1".to_string(),
                    output: "file contents".to_string(),
                },
                AgentRuntimeEvent::TurnCompleted {
                    session_id: Some("sess-1".to_string()),
                    total_cost_usd: None,
                    num_turns: None,
                    is_error: false,
                },
                AgentRuntimeEvent::TokenUsage {
                    input_tokens: 3,
                    output_tokens: 4,
                    cache_read_tokens: 0,
                    cache_write_tokens: 0,
                    reasoning_tokens: 0,
                },
            ]
        );
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn run_and_run_streaming_agree_on_result() {
        use tokio::sync::mpsc;
        let tmp = tempdir().unwrap();
        let script = tmp.path().join("claude-fake.sh");
        let script_body = r#"#!/bin/sh
cat >/dev/null
printf '%s\n' '{"type":"assistant","subtype":"message","message":{"content":[{"type":"text","text":"response text"}]}}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"response text","model":"claude-test-model","total_cost_usd":0.01,"usage":{"input_tokens":5,"output_tokens":3}}'
"#;
        fs::write(&script, script_body).unwrap();
        {
            let mut perms = fs::metadata(&script).unwrap().permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
            fs::set_permissions(&script, perms).unwrap();
        }

        let run_result = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model")
            .run(&prompt("hi"), &Context::now())
            .await;

        let (tx, _rx) = mpsc::channel(32);
        let streaming_result = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model")
            .run_streaming(&prompt("hi"), &Context::now(), tx)
            .await;

        assert_eq!(run_result.success, streaming_result.success);
        assert_eq!(
            run_result.output.body.as_text().unwrap().trim(),
            streaming_result.output.body.as_text().unwrap().trim()
        );
        assert_eq!(
            run_result.usage.input_tokens,
            streaming_result.usage.input_tokens
        );
        assert_eq!(
            run_result.usage.output_tokens,
            streaming_result.usage.output_tokens
        );
    }
}

#[cfg(all(test, unix))]
mod turn_cap_tests {
    use super::*;
    use crate::provider::error_classify::{
        TurnCapHit, detect_provider_exhaustion, detect_turn_cap,
    };
    use std::os::unix::fs::PermissionsExt;

    fn fake_claude(dir: &std::path::Path, result_line: &str, exit_code: i32) -> PathBuf {
        let script = dir.join("claude-fake.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' '{result_line}'\nexit {exit_code}\n"
            ),
        )
        .expect("write fake claude");
        let mut permissions = std::fs::metadata(&script).expect("metadata").permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&script, permissions).expect("make executable");
        script
    }

    fn prompt() -> Signal {
        Signal::builder(Kind::Prompt)
            .body(Body::text("do it"))
            .build()
    }

    #[tokio::test]
    async fn error_max_turns_is_a_turn_cap_hit_not_a_generic_failure() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let script = fake_claude(
            tmp.path(),
            r#"{"type":"result","subtype":"error_max_turns","is_error":true,"num_turns":2,"total_cost_usd":0.01}"#,
            1,
        );
        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model").with_max_turns(1);

        let result = agent.run(&prompt(), &Context::now()).await;
        assert!(!result.success);
        let text = result.output.body.as_text().expect("failure text");
        assert_eq!(
            detect_turn_cap(text),
            Some(TurnCapHit {
                num_turns: Some(2),
                cap: Some(1),
            }),
            "{text}"
        );
        assert!(detect_provider_exhaustion(text).is_none(), "{text}");
        assert_eq!(result.output.tag("num_turns"), Some("2"));
    }

    /// gap-e14344: a run the CLI stopped at `--max-budget-usd` (result
    /// subtype `error_max_budget_usd`) fails as budget-exhausted, at the cost
    /// the CLI reported, not as a provider failure.
    #[tokio::test]
    async fn error_max_budget_usd_is_a_budget_stop() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let script = fake_claude(
            tmp.path(),
            r#"{"type":"result","subtype":"error_max_budget_usd","is_error":true,"num_turns":4,"total_cost_usd":0.0612,"errors":["Reached maximum budget"]}"#,
            1,
        );
        let agent =
            ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model").with_max_budget_usd(0.05);

        let result = agent.run(&prompt(), &Context::now()).await;
        assert!(!result.success);
        assert_eq!(result.output.tag("stop_reason"), Some("budget_exhausted"));
        let text = result.output.body.as_text().expect("failure text");
        assert_eq!(
            text,
            "Budget exhausted: the Claude CLI stopped at its spend limit (--max-budget-usd \
             $0.0500) after $0.0612"
        );
        assert!(detect_provider_exhaustion(text).is_none(), "{text}");
        assert!((f64::from(result.usage.cost_usd) - 0.0612).abs() < 1e-6);
    }

    #[tokio::test]
    async fn successful_run_reports_the_cli_turn_count() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let script = fake_claude(
            tmp.path(),
            concat!(
                r#"{"type":"content_block_delta","delta":{"text":"done"}}"#,
                "\n",
                r#"{"type":"result","subtype":"success","is_error":false,"num_turns":3,"result":"done"}"#,
            ),
            0,
        );
        let agent = ClaudeCliAgent::new(&script, tmp.path(), "claude-test-model");

        let result = agent.run(&prompt(), &Context::now()).await;
        assert!(result.success, "{:?}", result.output.body.as_text());
        assert_eq!(result.output.tag("num_turns"), Some("3"));
    }
}
