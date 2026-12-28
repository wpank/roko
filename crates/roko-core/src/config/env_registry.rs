//! The environment variables roko's crates read, for `roko config env list [--json]`.
//!
//! Each variable roko reads by name has an [`EnvVarSpec`] here: its purpose, default,
//! precedence and stability, and whether it is secret. The list never prints a value; for a
//! secret it says only whether it is set. A name ending in `*` is a family
//! (`ROKO__<SECTION>__<KEY>`, `ROKO_SECRET_<CATEGORY>_<PROVIDER>`).
//!
//! Two tests keep the list true. `registry_covers_every_variable_roko_reads` scans the
//! production source under `crates/` for names read with `env::var("…")`,
//! `env::var_os("…")`, `env!("…")`, `option_env!("…")` or clap's `env = "…"`, for
//! `"ROKO_…"` names held anywhere (constants, the variables roko sets on the processes it
//! starts) and for names a `const …_ENV: &str` holds, and fails on one that is not
//! registered. Names cargo sets at build time are its only exceptions. A name read from
//! config at run time (a provider's `api_key_env`) is out of its reach.
//! `every_registered_variable_is_read_somewhere` goes the other way: it fails on a
//! registered name that no production code holds as a string (a `Stability::TestOnly` name:
//! no test), so an entry goes with its last reader instead of staying in `roko config env`.
//!
//! ## Adding a new env var
//!
//! Add an `EnvVarSpec` to the category function it belongs to, with `Sensitivity::Secret`
//! for a key, token or password: exactly the names roko's one secret-name rule calls a
//! credential's (`child_env::is_secret_env_name`), which the log scrubber applies too; the
//! test `secret_marks_follow_the_secret_name_rule` holds the two together. A variable roko
//! sets on a process it starts and reads there is `Stability::Internal`.

use serde::Serialize;
use std::fmt;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// How the variable's value should be treated in output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Sensitivity {
    /// Safe to display.
    Public,
    /// Must be redacted in output — show set/unset only.
    Secret,
}

/// Lifecycle stability.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stability {
    /// Supported, documented, semver-protected.
    Stable,
    /// Works but may change or be removed.
    Unstable,
    /// Superseded by a canonical name; emits a warning when read.
    Deprecated,
    /// Only meaningful during `cargo build` / `build.rs`.
    BuildTime,
    /// Only read inside `#[cfg(test)]` or integration-test binaries.
    TestOnly,
    /// Demo/example binaries only.
    DemoOnly,
    /// Set by roko on a process it starts (a CLI agent, a gate's command, a tool) and read
    /// there; never set it yourself.
    Internal,
    /// Standard system / third-party convention (HOME, PATH, CI, NO_COLOR, ...).
    System,
}

/// What kind of value the variable expects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ValueType {
    /// Strict boolean: `1/true/yes/on` or `0/false/no/off`.
    Bool,
    /// Presence-only (any value activates).
    Presence,
    /// Unsigned integer.
    Uint,
    /// Floating-point number.
    Float,
    /// Free-form string.
    String,
    /// URL.
    Url,
    /// Duration in seconds.
    DurationSecs,
    /// Enum with a known set of values.
    Enum,
    /// File-system path.
    Path,
    /// Base64-encoded blob.
    Base64,
}

/// Functional scope of the variable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scope {
    /// Affects the CLI process.
    Cli,
    /// Affects the HTTP server (`roko serve`).
    Server,
    /// Affects agent dispatch / LLM providers.
    Agent,
    /// Affects the gate pipeline (compile, test, clippy).
    Gate,
    /// Affects the runner / plan execution.
    Runner,
    /// Affects the TUI.
    Tui,
    /// Affects ACP sessions.
    Acp,
    /// Affects MCP servers.
    Mcp,
    /// Affects deployment / worker.
    Deploy,
    /// Build-time only.
    Build,
    /// Standard system convention.
    System,
    /// Global / cross-cutting.
    Global,
}

/// One registered environment variable.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct EnvVarSpec {
    /// Canonical variable name (e.g. `ROKO_MODEL`).
    pub(crate) name: &'static str,
    /// Owning subsystem (for grouping in output).
    pub(crate) owner: &'static str,
    /// Short description.
    pub(crate) purpose: &'static str,
    /// Expected value shape.
    pub(crate) value_type: ValueType,
    /// Human-readable default (empty string if required / no default).
    pub(crate) default: &'static str,
    /// Precedence note (e.g. "CLI --model flag > env > config").
    pub(crate) precedence: &'static str,
    /// Functional scope.
    pub(crate) scope: Scope,
    /// Whether the value is secret.
    pub(crate) sensitivity: Sensitivity,
    /// Lifecycle stability.
    pub(crate) stability: Stability,
    /// If deprecated, the canonical replacement name.
    pub(crate) replacement: Option<&'static str>,
}

impl fmt::Display for EnvVarSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:<42} ", self.name)?;
        match self.sensitivity {
            Sensitivity::Secret => write!(f, "[SECRET] ")?,
            Sensitivity::Public => {}
        }
        if self.stability == Stability::Deprecated {
            if let Some(repl) = self.replacement {
                write!(f, "[DEPRECATED -> {}] ", repl)?;
            } else {
                write!(f, "[DEPRECATED] ")?;
            }
        }
        write!(f, "{}", self.purpose)
    }
}

// ---------------------------------------------------------------------------
// Registry construction
// ---------------------------------------------------------------------------

/// Return the full ordered registry of all known environment variables.
///
/// The order is deterministic: grouped by owner/category, alphabetical within.
#[must_use]
pub(crate) fn env_registry() -> Vec<EnvVarSpec> {
    let mut specs = Vec::with_capacity(128);
    specs.extend(cli_overrides());
    specs.extend(logging_diagnostics());
    specs.extend(terminal_color());
    specs.extend(tui_accessibility());
    specs.extend(config_system());
    specs.extend(config_schema_env());
    specs.extend(provider_keys());
    specs.extend(github_integration());
    specs.extend(slack_integration());
    specs.extend(server_deploy());
    specs.extend(runner_gate());
    specs.extend(agent_dispatch());
    specs.extend(acp_vars());
    specs.extend(extension_registry());
    specs.extend(fast_mode());
    specs.extend(loop_audit());
    specs.extend(bench());
    specs.extend(secrets_store());
    specs.extend(child_process_protocol());
    specs.extend(build_time());
    specs.extend(system_standard());
    specs.extend(demo_only());
    specs.extend(test_only());
    specs
}

/// Print the registry as a formatted table to stdout.
pub fn print_env_list(json: bool) {
    let registry = env_registry();
    if json {
        // serde_json is already a dependency of roko-core.
        println!(
            "{}",
            serde_json::to_string_pretty(&registry).unwrap_or_else(|_| "[]".into())
        );
        return;
    }

    let mut current_owner = "";
    for spec in &registry {
        if spec.owner != current_owner {
            if !current_owner.is_empty() {
                println!();
            }
            println!("── {} ──", spec.owner);
            current_owner = spec.owner;
        }
        // For secrets: show set/unset status, never values. A family is set when any
        // variable of it is.
        let set = match spec.name.strip_suffix('*') {
            Some(prefix) => std::env::vars_os()
                .any(|(name, _)| name.to_str().is_some_and(|name| name.starts_with(prefix))),
            None => std::env::var_os(spec.name).is_some(),
        };
        let status = match spec.sensitivity {
            Sensitivity::Secret if set => " (set)",
            Sensitivity::Secret => " (unset)",
            Sensitivity::Public => "",
        };
        let stability_tag = match spec.stability {
            Stability::Deprecated => {
                if let Some(repl) = spec.replacement {
                    format!(" [deprecated -> {repl}]")
                } else {
                    " [deprecated]".to_string()
                }
            }
            Stability::Unstable => " [unstable]".to_string(),
            Stability::TestOnly => " [test-only]".to_string(),
            Stability::DemoOnly => " [demo-only]".to_string(),
            Stability::Internal => " [internal]".to_string(),
            Stability::BuildTime => " [build-time]".to_string(),
            Stability::System => " [system]".to_string(),
            Stability::Stable => String::new(),
        };
        println!(
            "  {:<42} {}{status}{stability_tag}",
            spec.name, spec.purpose,
        );
        if !spec.default.is_empty() {
            println!("    default: {}", spec.default);
        }
        if !spec.precedence.is_empty() {
            println!("    precedence: {}", spec.precedence);
        }
    }
    println!();
    // Summary line.
    let total = registry.len();
    let secret_count = registry
        .iter()
        .filter(|s| s.sensitivity == Sensitivity::Secret)
        .count();
    let deprecated_count = registry
        .iter()
        .filter(|s| s.stability == Stability::Deprecated)
        .count();
    println!("{total} registered variables ({secret_count} secret, {deprecated_count} deprecated)");
}

// ---------------------------------------------------------------------------
// Category builders (private)
// ---------------------------------------------------------------------------

fn cli_overrides() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "ROKO_MODEL",
            owner: "CLI overrides",
            purpose: "Override default model name",
            value_type: ValueType::String,
            default: "",
            precedence: "CLI --model > env > config agent.default_model",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_EFFORT",
            owner: "CLI overrides",
            purpose: "Override default effort level",
            value_type: ValueType::String,
            default: "",
            precedence: "CLI --effort > env > config agent.default_effort",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_ROLE",
            owner: "CLI overrides",
            purpose: "Override default agent role",
            value_type: ValueType::String,
            default: "",
            precedence: "CLI --role > env > config",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_QUIET",
            owner: "CLI overrides",
            purpose: "Suppress non-essential output",
            value_type: ValueType::Bool,
            default: "false",
            precedence: "CLI --quiet > env",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_LOG_FORMAT",
            owner: "CLI overrides",
            purpose: "Log output format: json or text",
            value_type: ValueType::Enum,
            default: "text",
            precedence: "CLI --log-format > env",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_WORKDIR",
            owner: "CLI overrides",
            purpose: "Workspace whose .roko/ gets crash-report.json when roko panics before it has \
                      parsed its arguments",
            value_type: ValueType::Path,
            default: "current directory",
            precedence: "parsed --workdir > env > current directory",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
    ]
}

fn logging_diagnostics() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "ROKO_LOG",
            owner: "Logging",
            purpose: "Application log verbosity / tracing filter",
            value_type: ValueType::String,
            default: "roko=info",
            precedence: "ROKO_LOG > RUST_LOG > default",
            scope: Scope::Global,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "RUST_LOG",
            owner: "Logging",
            purpose: "Compatibility fallback for log verbosity",
            value_type: ValueType::String,
            default: "roko=info",
            precedence: "ROKO_LOG > RUST_LOG > default",
            scope: Scope::Global,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_TIMING",
            owner: "Logging",
            purpose: "Enable per-operation timing output",
            value_type: ValueType::Bool,
            default: "false",
            precedence: "CLI --timing > env",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_LOG_RAW",
            owner: "Logging",
            purpose: "Disable secret redaction in log output",
            value_type: ValueType::Bool,
            default: "false",
            precedence: "env only",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_VERBOSE",
            owner: "Logging",
            purpose: "Print model selection details to stderr",
            value_type: ValueType::Bool,
            default: "false",
            precedence: "env only",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Public,
            stability: Stability::Deprecated,
            replacement: Some("ROKO_LOG=debug"),
        },
        EnvVarSpec {
            name: "ROKO_DEBUG",
            owner: "Logging",
            purpose: "Extra debug logging for Claude CLI agent",
            value_type: ValueType::Bool,
            default: "false",
            precedence: "env only",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::Deprecated,
            replacement: Some("ROKO_LOG=debug"),
        },
    ]
}

fn terminal_color() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "NO_COLOR",
            owner: "Terminal",
            purpose: "Disable ANSI color output (standard convention)",
            value_type: ValueType::Presence,
            default: "",
            precedence: "NO_COLOR > CLICOLOR_FORCE > CLICOLOR",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "CLICOLOR_FORCE",
            owner: "Terminal",
            purpose: "Force color output even when not a TTY",
            value_type: ValueType::String,
            default: "",
            precedence: "NO_COLOR > CLICOLOR_FORCE > CLICOLOR",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "CLICOLOR",
            owner: "Terminal",
            purpose: "Disable color when set to 0",
            value_type: ValueType::String,
            default: "",
            precedence: "NO_COLOR > CLICOLOR_FORCE > CLICOLOR",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "COLORTERM",
            owner: "Terminal",
            purpose: "Terminal color depth (`truecolor`, `24bit`): the TUI picks its palette from \
                      it",
            value_type: ValueType::String,
            default: "",
            precedence: "COLORTERM > TERM",
            scope: Scope::Tui,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "TERM",
            owner: "Terminal",
            purpose: "Terminal type: the TUI picks its palette from it when COLORTERM says nothing",
            value_type: ValueType::String,
            default: "",
            precedence: "COLORTERM > TERM",
            scope: Scope::Tui,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
    ]
}

fn tui_accessibility() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "ROKO_REDUCED_MOTION",
            owner: "TUI accessibility",
            purpose: "Disable all TUI animations",
            value_type: ValueType::Presence,
            default: "",
            precedence: "env only",
            scope: Scope::Tui,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_HIGH_CONTRAST",
            owner: "TUI accessibility",
            purpose: "Enable high-contrast TUI palette",
            value_type: ValueType::Presence,
            default: "",
            precedence: "env only",
            scope: Scope::Tui,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_VIEWPORT_HEIGHT",
            owner: "TUI accessibility",
            purpose: "Override terminal viewport height",
            value_type: ValueType::Uint,
            default: "auto-detected",
            precedence: "env > terminal detection",
            scope: Scope::Tui,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_NO_MOUSE",
            owner: "TUI accessibility",
            purpose: "Leave the terminal's mouse alone: `roko dashboard` does not capture it",
            value_type: ValueType::Presence,
            default: "",
            precedence: "env only",
            scope: Scope::Tui,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
    ]
}

fn config_system() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "ROKO_AUDIT_HOME",
            owner: "Audit",
            purpose: "Root of the audit vault (hidden tests, audit keys, the audit ledger), \
                      outside every workdir",
            value_type: ValueType::Path,
            default: "~/.roko/audit",
            precedence: "env > [audit] home > default",
            scope: Scope::Gate,
            sensitivity: Sensitivity::Public,
            stability: Stability::Unstable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_CONFIG",
            owner: "Configuration",
            purpose: "Explicit path to roko.toml config file",
            value_type: ValueType::Path,
            default: "ancestor-walk discovery",
            precedence: "CLI --config > env > ancestor-walk",
            scope: Scope::Global,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO__*",
            owner: "Configuration",
            purpose: "Hierarchical config override (ROKO__section__key = value)",
            value_type: ValueType::String,
            default: "",
            precedence: "CLI > named env > ROKO__* > config file > default",
            scope: Scope::Global,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
    ]
}

fn config_schema_env() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "ROKO_PROVIDER",
            owner: "Config schema overrides",
            purpose: "Override default provider name",
            value_type: ValueType::String,
            default: "",
            precedence: "env > config",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_MODEL_SLUG",
            owner: "Config schema overrides",
            purpose: "Override default model slug",
            value_type: ValueType::String,
            default: "",
            precedence: "env > config",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_BACKEND",
            owner: "Config schema overrides",
            purpose: "Override default agent backend",
            value_type: ValueType::String,
            default: "",
            precedence: "env > config agent.default_backend",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_CONTEXT_LIMIT_K",
            owner: "Config schema overrides",
            purpose: "Override agent context window limit (thousands)",
            value_type: ValueType::Uint,
            default: "200",
            precedence: "CLI --context-limit-k > env > config",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_MAX_AGENTS",
            owner: "Config schema overrides",
            purpose: "Maximum concurrent agents",
            value_type: ValueType::Uint,
            default: "5",
            precedence: "CLI --max-agents > env > config conductor.max_agents",
            scope: Scope::Runner,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_BUDGET_USD",
            owner: "Config schema overrides",
            purpose: "Maximum plan budget in USD",
            value_type: ValueType::Float,
            default: "50.0",
            precedence: "CLI --budget > env > config budget.max_plan_usd",
            scope: Scope::Runner,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_PARALLEL",
            owner: "Config schema overrides",
            purpose: "Enable parallel task execution",
            value_type: ValueType::Bool,
            default: "true",
            precedence: "env > config conductor.parallel_enabled",
            scope: Scope::Runner,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_EXPRESS",
            owner: "Config schema overrides",
            purpose: "Enable express mode (skip non-essential steps)",
            value_type: ValueType::Bool,
            default: "false",
            precedence: "env > config conductor.express_mode",
            scope: Scope::Runner,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_SKIP_TESTS",
            owner: "Config schema overrides",
            purpose: "Skip test gates",
            value_type: ValueType::Bool,
            default: "false",
            precedence: "env > config gates.skip_tests",
            scope: Scope::Gate,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_CLIPPY",
            owner: "Config schema overrides",
            purpose: "Enable clippy gate",
            value_type: ValueType::Bool,
            default: "true",
            precedence: "env > config gates.clippy_enabled",
            scope: Scope::Gate,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_GATE_MODE",
            owner: "Config schema overrides",
            purpose: "Gate breadth: none, structural, focused, full",
            value_type: ValueType::Enum,
            default: "full",
            precedence: "env > config gates.mode",
            scope: Scope::Gate,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_COMPILE_CONCURRENCY",
            owner: "Config schema overrides",
            purpose: "Cargo compile concurrency (positive integer)",
            value_type: ValueType::Uint,
            default: "1",
            precedence: "env > config gates.compile_concurrency",
            scope: Scope::Gate,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
    ]
}

fn provider_keys() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "ANTHROPIC_API_KEY",
            owner: "Provider API keys",
            purpose: "Anthropic API key",
            value_type: ValueType::String,
            default: "",
            precedence: "env > config providers.*.api_key_env",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "OPENAI_API_KEY",
            owner: "Provider API keys",
            purpose: "OpenAI API key",
            value_type: ValueType::String,
            default: "",
            precedence: "env > config providers.*.api_key_env",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "OPENAI_API_BASE",
            owner: "Provider API keys",
            purpose: "Custom OpenAI-compatible API base URL",
            value_type: ValueType::Url,
            default: "https://api.openai.com/v1",
            precedence: "OPENAI_API_BASE > OPENAI_BASE_URL > default",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "OPENAI_BASE_URL",
            owner: "Provider API keys",
            purpose: "Fallback for OPENAI_API_BASE",
            value_type: ValueType::Url,
            default: "https://api.openai.com/v1",
            precedence: "OPENAI_API_BASE > OPENAI_BASE_URL > default",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "GEMINI_API_KEY",
            owner: "Provider API keys",
            purpose: "Google Gemini API key",
            value_type: ValueType::String,
            default: "",
            precedence: "env > config",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "PERPLEXITY_API_KEY",
            owner: "Provider API keys",
            purpose: "Perplexity API key (research/search)",
            value_type: ValueType::String,
            default: "",
            precedence: "env > config",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "DEEPSEEK_API_KEY",
            owner: "Provider API keys",
            purpose: "DeepSeek API key",
            value_type: ValueType::String,
            default: "",
            precedence: "env > config",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "XAI_API_KEY",
            owner: "Provider API keys",
            purpose: "xAI API key",
            value_type: ValueType::String,
            default: "",
            precedence: "env > config",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "CEREBRAS_API_KEY",
            owner: "Provider API keys",
            purpose: "Cerebras API key",
            value_type: ValueType::String,
            default: "",
            precedence: "env > config",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "OPENROUTER_API_KEY",
            owner: "Provider API keys",
            purpose: "OpenRouter API key",
            value_type: ValueType::String,
            default: "",
            precedence: "env > config",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "FIREWORKS_API_KEY",
            owner: "Provider API keys",
            purpose: "Fireworks AI API key",
            value_type: ValueType::String,
            default: "",
            precedence: "env > config",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "TOGETHER_API_KEY",
            owner: "Provider API keys",
            purpose: "Together AI API key",
            value_type: ValueType::String,
            default: "",
            precedence: "env > config",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "MOONSHOT_API_KEY",
            owner: "Provider API keys",
            purpose: "Moonshot API key",
            value_type: ValueType::String,
            default: "",
            precedence: "env > config",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ZAI_API_KEY",
            owner: "Provider API keys",
            purpose: "Zhipu/GLM API key",
            value_type: ValueType::String,
            default: "",
            precedence: "env > config",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ZAI_MODEL",
            owner: "Provider API keys",
            purpose: "Zhipu/GLM model name override",
            value_type: ValueType::String,
            default: "glm-5.1",
            precedence: "env > default",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
    ]
}

fn github_integration() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "GITHUB_TOKEN",
            owner: "GitHub",
            purpose: "GitHub personal access token",
            value_type: ValueType::String,
            default: "",
            precedence: "GITHUB_TOKEN > GH_TOKEN",
            scope: Scope::Global,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "GH_TOKEN",
            owner: "GitHub",
            purpose: "Fallback GitHub token (gh CLI convention)",
            value_type: ValueType::String,
            default: "",
            precedence: "GITHUB_TOKEN > GH_TOKEN",
            scope: Scope::Global,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
    ]
}

fn slack_integration() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "SLACK_BOT_TOKEN",
            owner: "Slack",
            purpose: "Slack bot OAuth token",
            value_type: ValueType::String,
            default: "",
            precedence: "SLACK_BOT_TOKEN > SLACK_TOKEN",
            scope: Scope::Server,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "SLACK_TOKEN",
            owner: "Slack",
            purpose: "Fallback Slack token",
            value_type: ValueType::String,
            default: "",
            precedence: "SLACK_BOT_TOKEN > SLACK_TOKEN",
            scope: Scope::Server,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "SLACK_SIGNING_SECRET",
            owner: "Slack",
            purpose: "Slack request signing secret (webhooks)",
            value_type: ValueType::String,
            default: "",
            precedence: "env only; required for webhook verification",
            scope: Scope::Server,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
    ]
}

fn server_deploy() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "PORT",
            owner: "Server / deploy",
            purpose: "roko serve's listen port (ServerConfig::listen_port); roko serve --detach \
                      starts its serve with --port and without PORT",
            value_type: ValueType::Uint,
            default: "6677",
            precedence: "CLI --port > env > config server.port > 6677",
            scope: Scope::Server,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_SERVER_AUTH_TOKEN",
            owner: "Server / deploy",
            purpose: "Bearer token for serve auth middleware",
            value_type: ValueType::String,
            default: "",
            precedence: "env > config serve.auth.auth_token_env",
            scope: Scope::Server,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_SHOWCASE_PASSPHRASE_HASH",
            owner: "Server / deploy",
            purpose: "Argon2id PHC string of the showcase passphrase; required in showcase mode",
            value_type: ValueType::String,
            default: "",
            precedence: "env only (a deploy secret, never a roko.toml key)",
            scope: Scope::Server,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Unstable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_SERVE_URL",
            owner: "Server / deploy",
            purpose: "URL of the roko serve instance",
            value_type: ValueType::Url,
            default: "http://localhost:6677",
            precedence: "env > default",
            scope: Scope::Global,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_API_KEY",
            owner: "Server / deploy",
            purpose: "API key for authenticated serve requests",
            value_type: ValueType::String,
            default: "",
            precedence: "CLI flag > env > config serve.auth.api_key > stored credential",
            scope: Scope::Server,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_SPA_DIR",
            owner: "Server / deploy",
            purpose: "Path to SPA frontend assets",
            value_type: ValueType::Path,
            default: "embedded assets",
            precedence: "env > compile-time path",
            scope: Scope::Server,
            sensitivity: Sensitivity::Public,
            stability: Stability::Unstable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_TEMPLATE_JSON",
            owner: "Server / deploy",
            purpose: "Base64-encoded template for worker execution",
            value_type: ValueType::Base64,
            default: "",
            precedence: "env only; required for worker mode",
            scope: Scope::Deploy,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_CONTROL_PLANE_URL",
            owner: "Server / deploy",
            purpose: "Control plane URL for worker callback",
            value_type: ValueType::Url,
            default: "",
            precedence: "env only",
            scope: Scope::Deploy,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_DEPLOYMENT_ID",
            owner: "Server / deploy",
            purpose: "Deployment identifier for worker registration",
            value_type: ValueType::String,
            default: "",
            precedence: "env only",
            scope: Scope::Deploy,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_WORKER_CALLBACK_TOKEN",
            owner: "Server / deploy",
            purpose: "Hashed token verifier for worker callbacks",
            value_type: ValueType::String,
            default: "",
            precedence: "env only",
            scope: Scope::Deploy,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_WORKER_TOKEN",
            owner: "Server / deploy",
            purpose: "The task token roko worker's POST /task and GET /status need as a bearer \
                      token; off loopback the worker does not start without one. roko deploy \
                      mints one per worker",
            value_type: ValueType::String,
            default: "",
            precedence: "env only",
            scope: Scope::Deploy,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_WORKER_WORKSPACE_DIR",
            owner: "Server / deploy",
            purpose: "Where a cloud worker clones a code-implementer task's repository",
            value_type: ValueType::Path,
            default: "/tmp/roko-workspace",
            precedence: "env only",
            scope: Scope::Deploy,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_WORKER_GITHUB_MCP_COMMAND",
            owner: "Server / deploy",
            purpose: "The command a cloud worker runs as the GitHub MCP server it opens pull \
                      requests through",
            value_type: ValueType::String,
            default: "roko-mcp-github",
            precedence: "env only",
            scope: Scope::Deploy,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_WORKER_GITHUB_MCP_ARGS",
            owner: "Server / deploy",
            purpose: "That GitHub MCP server's arguments, separated by whitespace",
            value_type: ValueType::String,
            default: "",
            precedence: "env only",
            scope: Scope::Deploy,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_WORKER_GITHUB_TOKEN",
            owner: "Server / deploy",
            purpose: "A cloud worker's own GitHub token, for a task that carries no \
                      github_token; unset, such a task is refused (the worker never falls back \
                      to GITHUB_TOKEN)",
            value_type: ValueType::String,
            default: "",
            precedence: "env only",
            scope: Scope::Deploy,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_WORKER_GIT_AUTHOR_NAME",
            owner: "Server / deploy",
            purpose: "Git author/committer name for a cloud worker's own commits (decision 9305)",
            value_type: ValueType::String,
            default: "roko",
            precedence: "env only",
            scope: Scope::Deploy,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_WORKER_GIT_AUTHOR_EMAIL",
            owner: "Server / deploy",
            purpose: "Git author/committer email for a cloud worker's own commits (decision 9305, \
                      a neutral default)",
            value_type: ValueType::String,
            default: "roko@users.noreply.github.com",
            precedence: "env only",
            scope: Scope::Deploy,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "RAILWAY_PUBLIC_DOMAIN",
            owner: "Server / deploy",
            purpose: "Railway platform public domain",
            value_type: ValueType::String,
            default: "",
            precedence: "RAILWAY_PUBLIC_DOMAIN > FLY_APP_NAME > localhost",
            scope: Scope::Deploy,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "FLY_APP_NAME",
            owner: "Server / deploy",
            purpose: "Fly.io application name",
            value_type: ValueType::String,
            default: "",
            precedence: "RAILWAY_PUBLIC_DOMAIN > FLY_APP_NAME > localhost",
            scope: Scope::Deploy,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_MIRAGE_URL",
            owner: "Server / deploy",
            purpose: "Mirage devnet RPC URL",
            value_type: ValueType::Url,
            default: "http://127.0.0.1:8545",
            precedence: "env > config > default",
            scope: Scope::Server,
            sensitivity: Sensitivity::Public,
            stability: Stability::Unstable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_AGENT_RELAY_URL",
            owner: "Server / deploy",
            purpose: "Agent relay service URL",
            value_type: ValueType::Url,
            default: "",
            precedence: "env > config relay.url",
            scope: Scope::Server,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "NUNCHI_DASHBOARD_URL",
            owner: "Server / deploy",
            purpose: "Dashboard URL for roko login browser auth",
            value_type: ValueType::Url,
            default: "http://localhost:5173",
            precedence: "clap env > default",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
    ]
}

fn runner_gate() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "ROKO_ACP_PROGRESS",
            owner: "ACP",
            purpose: "Set to `1` by the ACP bridge on a slash command's `roko` subprocess: a Graph \
                      run then prints each task's start and end on stdout as `ROKO_PROGRESS: \
                      <json>` lines. Only the exact value `1` turns them on",
            value_type: ValueType::Enum,
            default: "unset",
            precedence: "env only",
            scope: Scope::Acp,
            sensitivity: Sensitivity::Public,
            stability: Stability::Unstable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_EVIDENCE_RUN_ID",
            owner: "Runner / gate",
            purpose: "The run id scripts/run_evidence.py records a Graph run under: the run's \
                      records and status.json carry it",
            value_type: ValueType::String,
            default: "a new graph-<uuid>",
            precedence: "env > the caller's run id > a new id",
            scope: Scope::Runner,
            sensitivity: Sensitivity::Public,
            stability: Stability::Unstable,
            replacement: None,
        },
        EnvVarSpec {
            name: "CARGO_BUILD_JOBS",
            owner: "Runner / gate",
            purpose: "Cargo's own job count; a plan run logs it beside the job cap it gives gate \
                      commands",
            value_type: ValueType::Uint,
            default: "",
            precedence: "[gates] cargo_jobs caps gate commands whatever this says",
            scope: Scope::Gate,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
    ]
}

fn agent_dispatch() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "ROKO_OPENAI_RESPONSES",
            owner: "Agent dispatch",
            purpose: "0 calls every OpenAI model through chat completions, never the Responses \
                      API, whatever its [models.*] api says (gap-1ba0ac)",
            value_type: ValueType::Bool,
            default: "true",
            precedence: "env > [models.*] api",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_MCP_CONFIG",
            owner: "Agent dispatch",
            purpose: "Explicit path to .mcp.json configuration",
            value_type: ValueType::Path,
            default: "walk-up .mcp.json discovery",
            precedence: "env > walk-up discovery",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_WORKSPACE_ROOT",
            owner: "Agent dispatch",
            purpose: "Override workspace root for code intelligence MCP",
            value_type: ValueType::Path,
            default: "current directory",
            precedence: "env > cwd",
            scope: Scope::Mcp,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_DISPATCHER",
            owner: "Agent dispatch",
            purpose: "Override agent dispatcher (mock-<fixture> for testing)",
            value_type: ValueType::String,
            default: "",
            precedence: "env only",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::Unstable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_MOCK_STATE_PATH",
            owner: "Agent dispatch",
            purpose: "Path for mock agent state file",
            value_type: ValueType::Path,
            default: "",
            precedence: "env only",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::Unstable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_DEMO_CACHE",
            owner: "Agent dispatch",
            purpose: "Enable file caching for demo scenarios",
            value_type: ValueType::Bool,
            default: "false",
            precedence: "env only",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::Unstable,
            replacement: None,
        },
        EnvVarSpec {
            name: "GEMINI_CLI_SYSTEM_SETTINGS_PATH",
            owner: "Agent dispatch",
            purpose: "The Gemini CLI's system settings file: roko reads the one set here and \
                      points the CLI at a copy that also caps its turns",
            value_type: ValueType::Path,
            default: "",
            precedence: "an agent's [agent] env > env",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
    ]
}

fn acp_vars() -> Vec<EnvVarSpec> {
    vec![EnvVarSpec {
        name: "ROKO_ACP_CASCADE_SELECT",
        owner: "ACP",
        purpose: "Enable cascade model selection in ACP sessions",
        value_type: ValueType::Bool,
        default: "false",
        precedence: "env only",
        scope: Scope::Acp,
        sensitivity: Sensitivity::Public,
        stability: Stability::Unstable,
        replacement: None,
    }]
}

fn extension_registry() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "ROKO_EXTENSION_REGISTRY_URL",
            owner: "Extensions",
            purpose: "Extension registry URL",
            value_type: ValueType::Url,
            default: "",
            precedence: "env > config relay.url",
            scope: Scope::Server,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_EXTENSION_REGISTRY_PUBLISH_TOKEN",
            owner: "Extensions",
            purpose: "Auth token for extension publishing",
            value_type: ValueType::String,
            default: "",
            precedence: "env only; required for publish",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_EXTENSION_REGISTRY_SIGNING_KEY",
            owner: "Extensions",
            purpose: "Signing key for extension packages",
            value_type: ValueType::String,
            default: "",
            precedence: "env only; required for publish",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Secret,
            stability: Stability::Stable,
            replacement: None,
        },
    ]
}

fn fast_mode() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "ROKO_FAST_MODE",
            owner: "FAST mode",
            purpose: "Enable FAST self-development mode",
            value_type: ValueType::Bool,
            default: "false",
            precedence: "env only (set by dev.sh fast)",
            scope: Scope::Runner,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_FAST_MAX_AGENT_TURNS",
            owner: "FAST mode",
            purpose: "Maximum agent turns per task in FAST mode",
            value_type: ValueType::Uint,
            default: "6",
            precedence: "env > default",
            scope: Scope::Runner,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_FAST_PLAN_DEADLINE_SECS",
            owner: "FAST mode",
            purpose: "Plan-level time budget in FAST mode (seconds)",
            value_type: ValueType::DurationSecs,
            default: "300",
            precedence: "env > default",
            scope: Scope::Runner,
            sensitivity: Sensitivity::Public,
            stability: Stability::Stable,
            replacement: None,
        },
    ]
}

fn loop_audit() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "ROKO_FAULTS",
            owner: "Loop audit",
            purpose: "`1` turns on the loop audit's fault flags, which break a learning loop on \
                      purpose (a build with roko-learn's fault-injection feature)",
            value_type: ValueType::Enum,
            default: "unset",
            precedence: "env only",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Public,
            stability: Stability::Unstable,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_HARNESS_SHA",
            owner: "Loop audit",
            purpose: "The harness commit the loop census judges declared findings against",
            value_type: ValueType::String,
            default: "git rev-parse HEAD",
            precedence: "env > git rev-parse HEAD",
            scope: Scope::Cli,
            sensitivity: Sensitivity::Public,
            stability: Stability::Unstable,
            replacement: None,
        },
    ]
}

fn bench() -> Vec<EnvVarSpec> {
    vec![EnvVarSpec {
        name: "VB_PYTHON",
        owner: "Bench",
        purpose: "The Python interpreter `roko bench viability` runs its harness with",
        value_type: ValueType::Path,
        default: "python3 on PATH",
        precedence: "env > python3",
        scope: Scope::Cli,
        sensitivity: Sensitivity::Public,
        stability: Stability::Unstable,
        replacement: None,
    }]
}

fn secrets_store() -> Vec<EnvVarSpec> {
    vec![EnvVarSpec {
        name: "ROKO_SECRET_*",
        owner: "Secrets",
        purpose: "A secret for the environment secret store, named \
                      ROKO_SECRET_<CATEGORY>_<PROVIDER>",
        value_type: ValueType::String,
        default: "",
        precedence: "env store lookup",
        scope: Scope::Global,
        sensitivity: Sensitivity::Secret,
        stability: Stability::Stable,
        replacement: None,
    }]
}

fn child_process_protocol() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "ROKO_AGENT_ID",
            owner: "Set by roko on processes it starts",
            purpose: "On every CLI agent roko spawns and every command an agent's tool runs, the \
                      agent's id; `roko safety release` refuses to run under it",
            value_type: ValueType::String,
            default: "",
            precedence: "set by roko",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::Internal,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_CELL_INPUT",
            owner: "Set by roko on processes it starts",
            purpose: "On a graph shell cell's command, the JSON file of the node's input signals",
            value_type: ValueType::Path,
            default: "",
            precedence: "set by roko",
            scope: Scope::Runner,
            sensitivity: Sensitivity::Public,
            stability: Stability::Internal,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_EFFECT_FILE",
            owner: "Set by roko on processes it starts",
            purpose: "On an applied effect's receipt rungs, the file holding the effect and its \
                      result as JSON",
            value_type: ValueType::Path,
            default: "",
            precedence: "set by roko",
            scope: Scope::Gate,
            sensitivity: Sensitivity::Public,
            stability: Stability::Internal,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_GATE_PLAN_ID",
            owner: "Set by roko on processes it starts",
            purpose: "On a rung's commands, the plan's id",
            value_type: ValueType::String,
            default: "",
            precedence: "set by roko",
            scope: Scope::Gate,
            sensitivity: Sensitivity::Public,
            stability: Stability::Internal,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_GATE_TASK_ID",
            owner: "Set by roko on processes it starts",
            purpose: "On a rung's commands, the task's id",
            value_type: ValueType::String,
            default: "",
            precedence: "set by roko",
            scope: Scope::Gate,
            sensitivity: Sensitivity::Public,
            stability: Stability::Internal,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_GATE_RUNG",
            owner: "Set by roko on processes it starts",
            purpose: "On a rung's commands, the rung's name",
            value_type: ValueType::String,
            default: "",
            precedence: "set by roko",
            scope: Scope::Gate,
            sensitivity: Sensitivity::Public,
            stability: Stability::Internal,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_GATE_ATTEMPT_SENTINEL",
            owner: "Set by roko on processes it starts",
            purpose: "On a rung's commands, the attempt's sentinel file",
            value_type: ValueType::Path,
            default: "",
            precedence: "set by roko",
            scope: Scope::Gate,
            sensitivity: Sensitivity::Public,
            stability: Stability::Internal,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_SESSION_ID",
            owner: "Set by roko on processes it starts",
            purpose: "On a serve terminal's shell, its session id; on an agent, the session \
                      `--resume` continues",
            value_type: ValueType::String,
            default: "",
            precedence: "set by roko",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::Internal,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_TOOL_ARGS",
            owner: "Set by roko on processes it starts",
            purpose: "On a declarative tool's command, the call's JSON arguments",
            value_type: ValueType::String,
            default: "",
            precedence: "set by roko",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::Internal,
            replacement: None,
        },
    ]
}

fn build_time() -> Vec<EnvVarSpec> {
    vec![EnvVarSpec {
        name: "ROKO_REQUIRE_EMBEDDED_UI",
        owner: "Build",
        purpose: "Fail the roko-serve build rather than embed a UI fallback page",
        value_type: ValueType::Bool,
        default: "false",
        precedence: "env only (build.rs)",
        scope: Scope::Build,
        sensitivity: Sensitivity::Public,
        stability: Stability::BuildTime,
        replacement: None,
    }]
}

fn system_standard() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "HOME",
            owner: "System",
            purpose: "User home directory",
            value_type: ValueType::Path,
            default: "",
            precedence: "HOME > USERPROFILE (Windows)",
            scope: Scope::System,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "PATH",
            owner: "System",
            purpose: "Binary lookup path",
            value_type: ValueType::String,
            default: "",
            precedence: "system",
            scope: Scope::System,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "EDITOR",
            owner: "System",
            purpose: "Default text editor for roko config edit",
            value_type: ValueType::String,
            default: "vi",
            precedence: "env > vi",
            scope: Scope::System,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "CI",
            owner: "System",
            purpose: "CI environment detection (timeout scaling, test skipping)",
            value_type: ValueType::Presence,
            default: "",
            precedence: "env only",
            scope: Scope::System,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "SHELL",
            owner: "System",
            purpose: "Shell for terminal sessions",
            value_type: ValueType::Path,
            default: "/bin/zsh",
            precedence: "env > /bin/zsh",
            scope: Scope::System,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "XDG_CONFIG_HOME",
            owner: "System",
            purpose: "XDG config directory (legacy config path fallback)",
            value_type: ValueType::Path,
            default: "~/.config/",
            precedence: "env > ~/.config/",
            scope: Scope::System,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "HF_HUB_CACHE",
            owner: "System",
            purpose: "HuggingFace Hub cache directory (tokenizer lookup)",
            value_type: ValueType::Path,
            default: "~/.cache/huggingface/hub",
            precedence: "HF_HUB_CACHE > HUGGINGFACE_HUB_CACHE > HF_HOME/hub > default",
            scope: Scope::System,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "HUGGINGFACE_HUB_CACHE",
            owner: "System",
            purpose: "Fallback HuggingFace cache directory",
            value_type: ValueType::Path,
            default: "",
            precedence: "HF_HUB_CACHE > HUGGINGFACE_HUB_CACHE > HF_HOME/hub > default",
            scope: Scope::System,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "HF_HOME",
            owner: "System",
            purpose: "HuggingFace home directory",
            value_type: ValueType::Path,
            default: "~/.cache/huggingface",
            precedence: "HF_HUB_CACHE > HUGGINGFACE_HUB_CACHE > HF_HOME/hub > default",
            scope: Scope::System,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "USER",
            owner: "System",
            purpose: "Login name: who approved an effect, released a control or fired a trigger",
            value_type: ValueType::String,
            default: "unknown",
            precedence: "USER > USERNAME",
            scope: Scope::System,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "USERNAME",
            owner: "System",
            purpose: "Login name where USER is unset (Windows)",
            value_type: ValueType::String,
            default: "unknown",
            precedence: "USER > USERNAME",
            scope: Scope::System,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
        EnvVarSpec {
            name: "USERPROFILE",
            owner: "System",
            purpose: "User home directory on Windows, where HOME is unset",
            value_type: ValueType::Path,
            default: "",
            precedence: "HOME > USERPROFILE",
            scope: Scope::System,
            sensitivity: Sensitivity::Public,
            stability: Stability::System,
            replacement: None,
        },
    ]
}

fn demo_only() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "ANTHROPIC_MODEL",
            owner: "Demo",
            purpose: "Override Anthropic model name in demo scenarios",
            value_type: ValueType::String,
            default: "claude-sonnet-4-20250514",
            precedence: "env > default",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::DemoOnly,
            replacement: None,
        },
        EnvVarSpec {
            name: "OLLAMA_MODEL",
            owner: "Demo",
            purpose: "Override Ollama model name in demo scenarios",
            value_type: ValueType::String,
            default: "gemma3:7b",
            precedence: "env > default",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::DemoOnly,
            replacement: None,
        },
        EnvVarSpec {
            name: "OLLAMA_URL",
            owner: "Demo",
            purpose: "Override Ollama URL in demo scenarios",
            value_type: ValueType::Url,
            default: "http://localhost:11434",
            precedence: "env > default",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::DemoOnly,
            replacement: None,
        },
    ]
}

fn test_only() -> Vec<EnvVarSpec> {
    vec![
        EnvVarSpec {
            name: "ROKO_TEST_REPO_ROOT",
            owner: "Test",
            purpose: "Worktree lock integration test repo root",
            value_type: ValueType::Path,
            default: "",
            precedence: "test-only injection",
            scope: Scope::System,
            sensitivity: Sensitivity::Public,
            stability: Stability::TestOnly,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_TEST_OLLAMA",
            owner: "Test",
            purpose: "Gate ollama integration tests",
            value_type: ValueType::Presence,
            default: "",
            precedence: "test-only injection",
            scope: Scope::System,
            sensitivity: Sensitivity::Public,
            stability: Stability::TestOnly,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_TEST_RPC_URL",
            owner: "Test",
            purpose: "Chain integration test RPC URL",
            value_type: ValueType::Url,
            default: "",
            precedence: "test-only injection",
            scope: Scope::System,
            sensitivity: Sensitivity::Public,
            stability: Stability::TestOnly,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_EXEC_STDOUT",
            owner: "Test",
            purpose: "What roko-agent's parity-test harness (src/testutil.rs) has a fake exec \
                      agent print on stdout",
            value_type: ValueType::String,
            default: "",
            precedence: "set by the harness",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::TestOnly,
            replacement: None,
        },
        EnvVarSpec {
            name: "ROKO_EXEC_STDERR",
            owner: "Test",
            purpose: "What roko-agent's parity-test harness (src/testutil.rs) has a fake exec \
                      agent print on stderr",
            value_type: ValueType::String,
            default: "",
            precedence: "set by the harness",
            scope: Scope::Agent,
            sensitivity: Sensitivity::Public,
            stability: Stability::TestOnly,
            replacement: None,
        },
    ]
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet, HashSet};
    use std::path::{Path, PathBuf};

    #[test]
    fn registry_has_no_duplicate_names() {
        let registry = env_registry();
        let mut seen = HashSet::new();
        for spec in &registry {
            assert!(
                seen.insert(spec.name),
                "duplicate env var name: {}",
                spec.name
            );
        }
    }

    #[test]
    fn registry_is_nonempty() {
        assert!(
            env_registry().len() >= 80,
            "expected at least 80 registered env vars"
        );
    }

    #[test]
    fn secret_vars_are_marked() {
        let registry = env_registry();
        let secret_names: Vec<&str> = registry
            .iter()
            .filter(|s| s.sensitivity == Sensitivity::Secret)
            .map(|s| s.name)
            .collect();
        // At minimum these must be secret.
        for required in &[
            "ANTHROPIC_API_KEY",
            "OPENAI_API_KEY",
            "GITHUB_TOKEN",
            "ROKO_API_KEY",
            "ROKO_SERVER_AUTH_TOKEN",
            "SLACK_SIGNING_SECRET",
            "ROKO_SECRET_*",
        ] {
            assert!(
                secret_names.contains(required),
                "{required} must be marked as secret"
            );
        }
    }

    /// bug-6fe6ff: a variable is marked secret exactly when roko's one
    /// secret-name rule calls its name a credential's, the rule the log
    /// scrubber and the child-environment policies apply.
    #[test]
    fn secret_marks_follow_the_secret_name_rule() {
        for spec in env_registry() {
            let name = spec.name.trim_end_matches('*');
            assert_eq!(
                spec.sensitivity == Sensitivity::Secret,
                crate::child_env::is_secret_env_name(name),
                "{}",
                spec.name
            );
        }
    }

    #[test]
    fn deprecated_vars_have_documentation() {
        let registry = env_registry();
        for spec in &registry {
            if spec.stability == Stability::Deprecated {
                assert!(
                    !spec.purpose.is_empty(),
                    "deprecated var {} needs a purpose",
                    spec.name
                );
            }
        }
    }

    #[test]
    fn all_specs_have_owner_and_purpose() {
        for spec in env_registry() {
            assert!(!spec.owner.is_empty(), "{} missing owner", spec.name);
            assert!(!spec.purpose.is_empty(), "{} missing purpose", spec.name);
        }
    }

    #[test]
    fn print_env_list_does_not_panic() {
        // Just verify the formatting path doesn't panic.
        print_env_list(false);
        print_env_list(true);
    }

    #[test]
    fn json_output_is_valid() {
        let registry = env_registry();
        let json = serde_json::to_string_pretty(&registry).expect("serialize to JSON");
        let parsed: Vec<serde_json::Value> = serde_json::from_str(&json).expect("parse JSON back");
        assert_eq!(parsed.len(), registry.len());
    }

    /// find-4172b5: the one on/off switch parser turns a switch on for `1`,
    /// `true`, `yes` and `on`, in any case and with spaces around it, and
    /// leaves it off for anything else, or when it is unset.
    #[test]
    fn bool_env_consistency() {
        use crate::config::schema::{env_flag, parse_bool_env};
        for truthy in &[
            "1", "true", "yes", "on", "TRUE", "Yes", "ON", " yes ", "\ton\n",
        ] {
            assert!(parse_bool_env(truthy), "{truthy} should be truthy");
        }
        for falsy in &[
            "0", "false", "no", "off", "FALSE", "No", "OFF", "", "2", "enabled",
        ] {
            assert!(!parse_bool_env(falsy), "{falsy} should be falsy");
        }
        assert!(!env_flag("ROKO_TEST_SWITCH_NOBODY_SETS_4172B5"));
    }

    #[test]
    fn precedence_documented_for_stable_vars() {
        let registry = env_registry();
        for spec in &registry {
            if spec.stability == Stability::Stable {
                assert!(
                    !spec.precedence.is_empty(),
                    "stable var {} must document precedence",
                    spec.name
                );
            }
        }
    }

    // ── Deprecated aliases ───────────────────────────────────────────

    #[test]
    fn deprecated_aliases_name_their_replacement() {
        let registry = env_registry();
        for (alias, replacement) in [
            ("ROKO_VERBOSE", "ROKO_LOG=debug"),
            ("ROKO_DEBUG", "ROKO_LOG=debug"),
        ] {
            let spec = registry
                .iter()
                .find(|spec| spec.name == alias)
                .unwrap_or_else(|| panic!("{alias} is registered"));
            assert_eq!(spec.stability, Stability::Deprecated, "{alias}");
            assert_eq!(spec.replacement, Some(replacement), "{alias}");
        }
    }

    // ── Every variable roko reads is registered ──────────────────────

    /// Names production code reads that nobody sets at run time: cargo sets them for a build
    /// script, or for `env!` when it compiles a crate. A build script's own
    /// `cargo:rustc-env=NAME=…` outputs are found by [`build_script_outputs`].
    const SET_BY_CARGO: &[&str] = &[
        "CARGO_MANIFEST_DIR",
        "CARGO_PKG_VERSION",
        "PROFILE",
        "TARGET",
    ];

    /// Every `.rs` file under `dir`.
    fn rust_files(dir: &Path, files: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_files(&path, files);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }

    /// Whether `line`, with its indentation, compiles what follows only for tests:
    /// `#[cfg(test)]`, `#[cfg(all(test, …))]` or `#[cfg(any(test, …))]`.
    fn is_test_cfg(line: &str) -> bool {
        let line = line.trim_start_matches([' ', '\t']);
        ["#[cfg(test)]", "#[cfg(all(test", "#[cfg(any(test"]
            .iter()
            .any(|start| line.starts_with(start))
    }

    /// Whether `text` compiles only for tests as a whole: an inner `#![cfg(test)]` (or
    /// `all(test, …)`, `any(test, …)`).
    fn is_test_file(text: &str) -> bool {
        text.lines().any(|line| {
            line.trim_start()
                .strip_prefix("#!")
                .is_some_and(|attribute| is_test_cfg(&format!("#{attribute}")))
        })
    }

    /// The out-of-line modules `file` declares for tests only (`#[cfg(test)] mod tests;`,
    /// with or without `#[path = "…"]`), each as its file or its path without `.rs`.
    fn test_modules(file: &Path, text: &str) -> Vec<PathBuf> {
        let parent = file.parent().unwrap_or(Path::new("."));
        let stem = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("");
        let module_dir = if matches!(stem, "mod" | "lib" | "main") {
            parent.to_path_buf()
        } else {
            parent.join(stem)
        };
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        let mut modules = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            if !is_test_cfg(line) {
                continue;
            }
            let mut explicit = None;
            for next in &lines[index + 1..] {
                if let Some(path) = next.strip_prefix("#[path = \"") {
                    explicit = path.strip_suffix("\"]").map(|path| parent.join(path));
                    continue;
                }
                if next.starts_with("#[") || next.starts_with("//") {
                    continue;
                }
                let declaration = next
                    .trim_start_matches("pub(crate) ")
                    .trim_start_matches("pub(super) ")
                    .trim_start_matches("pub ");
                if let Some(name) = declaration
                    .strip_prefix("mod ")
                    .and_then(|rest| rest.strip_suffix(';'))
                {
                    let module = explicit.take().unwrap_or_else(|| module_dir.join(name));
                    modules.push(module.canonicalize().unwrap_or(module));
                }
                break;
            }
        }
        modules
    }

    /// Whether `file` is one of the test `modules` or lies under one: `x` (or `x.rs`) stands
    /// for `x.rs`, `x/mod.rs` and everything else in `x/`.
    fn in_test_module(file: &Path, modules: &[PathBuf]) -> bool {
        modules.iter().any(|module| {
            let base = module.with_extension("");
            file == base.with_extension("rs") || file.starts_with(&base)
        })
    }

    /// Whether `c` can be part of an identifier.
    fn is_ident(c: char) -> bool {
        c.is_alphanumeric() || c == '_'
    }

    /// The end of the token at `index` and whether it is code: a comment (not code), a
    /// string, raw string or char literal (one token), or a single character.
    fn token(chars: &[char], index: usize) -> (usize, bool) {
        let at = |i: usize| chars.get(i).copied();
        let line_end = |from: usize| (from..chars.len()).find(|&i| chars[i] == '\n');
        match chars[index] {
            '/' if at(index + 1) == Some('/') => (line_end(index).unwrap_or(chars.len()), false),
            '/' if at(index + 1) == Some('*') => {
                let (mut depth, mut i) = (0usize, index);
                while i + 1 < chars.len() {
                    match (chars[i], chars[i + 1]) {
                        ('/', '*') => {
                            depth += 1;
                            i += 2;
                        }
                        ('*', '/') => {
                            depth -= 1;
                            i += 2;
                            if depth == 0 {
                                return (i, false);
                            }
                        }
                        _ => i += 1,
                    }
                }
                (chars.len(), false)
            }
            '"' => {
                let mut i = index + 1;
                while i < chars.len() && chars[i] != '"' {
                    i += if chars[i] == '\\' { 2 } else { 1 };
                }
                ((i + 1).min(chars.len()), true)
            }
            'r' | 'b' if index == 0 || !is_ident(chars[index - 1]) => {
                let r = if chars[index] == 'b' {
                    index + 1
                } else {
                    index
                };
                let hashes = (r + 1..chars.len())
                    .take_while(|&i| chars[i] == '#')
                    .count();
                if at(r) != Some('r') || at(r + 1 + hashes) != Some('"') {
                    return (index + 1, true);
                }
                let closes = |i: usize| (1..=hashes).all(|h| at(i + h) == Some('#'));
                let end = (r + hashes + 2..chars.len()).find(|&i| chars[i] == '"' && closes(i));
                end.map_or((chars.len(), true), |i| (i + 1 + hashes, true))
            }
            '\'' if at(index + 1) == Some('\\') => {
                let end = (index + 3..chars.len()).find(|&i| chars[i] == '\'');
                end.map_or((chars.len(), true), |i| (i + 1, true))
            }
            '\'' if at(index + 2) == Some('\'') => (index + 3, true),
            _ => (index + 1, true),
        }
    }

    /// Where the item starting at `start` (its attributes first) ends: after the `;` or `,`
    /// outside any bracket that closes it, or after the `}` that closes its body.
    fn item_end(chars: &[char], start: usize) -> usize {
        let mut depth = 0usize;
        let mut index = start;
        while index < chars.len() {
            let (end, _) = token(chars, index);
            if end == index + 1 {
                match chars[index] {
                    '(' | '[' | '{' => depth += 1,
                    ')' | ']' => depth = depth.saturating_sub(1),
                    '}' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            return end;
                        }
                    }
                    ';' | ',' if depth == 0 => return end,
                    _ => {}
                }
            }
            index = end;
        }
        chars.len()
    }

    /// `source` without its comments and without the items only tests compile
    /// ([`is_test_cfg`]): each is dropped from its attribute to its [`item_end`].
    fn production_text(source: &str) -> String {
        code_text(source, false)
    }

    /// `source` without its comments, and without the items only tests compile unless
    /// `keep_test_items`.
    fn code_text(source: &str, keep_test_items: bool) -> String {
        let chars: Vec<char> = source.chars().collect();
        let mut out = String::with_capacity(source.len());
        let (mut index, mut line_start) = (0, true);
        while index < chars.len() {
            if line_start && !keep_test_items {
                let line: String = chars[index..].iter().take_while(|&&c| c != '\n').collect();
                if is_test_cfg(&line) {
                    index = item_end(&chars, index);
                    line_start = false;
                    continue;
                }
            }
            let (end, code) = token(&chars, index);
            if code {
                out.extend(&chars[index..end]);
            } else {
                out.push(' ');
            }
            line_start = chars[end - 1] == '\n';
            index = end;
        }
        out
    }

    /// What [`env_names`] matches: a name in `env::var("…")`, `env::var_os("…")`,
    /// `env!("…")` or `option_env!("…")`, in clap's `env = "…"`, a string that is a whole
    /// `ROKO_…` name, and the string a `const …_ENV: &str` holds.
    fn env_name_patterns() -> Vec<regex::Regex> {
        [
            r#"(?:env::var|env::var_os|env!|option_env!)\(\s*"([A-Za-z_][A-Za-z0-9_]*)""#,
            r#"\benv\s*=\s*"([A-Z_][A-Z0-9_]*)""#,
            r#""(ROKO_[A-Z0-9_]*[A-Z0-9])""#,
            r#"const [A-Z0-9_]*_ENV\s*:\s*&(?:'static\s+)?str\s*=\s*"([A-Za-z_][A-Za-z0-9_]*)""#,
        ]
        .iter()
        .map(|pattern| regex::Regex::new(pattern).expect("pattern"))
        .collect()
    }

    /// The variable names `source`'s production code reads or holds.
    fn env_names(patterns: &[regex::Regex], source: &str) -> BTreeSet<String> {
        let text = production_text(source);
        patterns
            .iter()
            .flat_map(|pattern| {
                pattern
                    .captures_iter(&text)
                    .map(|found| found[1].to_string())
            })
            .collect()
    }

    /// The names build scripts set for `env!` with `cargo:rustc-env=NAME=…`.
    fn build_script_outputs(build_scripts: &[(PathBuf, String)]) -> BTreeSet<String> {
        let pattern = regex::Regex::new(r"cargo:rustc-env=([A-Z0-9_]+)=").expect("pattern");
        build_scripts
            .iter()
            .flat_map(|(_, text)| {
                pattern
                    .captures_iter(text)
                    .map(|found| found[1].to_string())
            })
            .collect()
    }

    /// What the scans read: every `.rs` file under each crate's `src/` with its text, each
    /// crate's `build.rs`, and the test modules those files declare ([`test_modules`]).
    struct Sources {
        crates: PathBuf,
        files: Vec<(PathBuf, String)>,
        build_scripts: Vec<(PathBuf, String)>,
        test_files: Vec<PathBuf>,
    }

    fn workspace_sources() -> Sources {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .canonicalize()
            .expect("crates/");
        let mut paths = Vec::new();
        let mut build_scripts = Vec::new();
        for entry in std::fs::read_dir(&crates).expect("crates/").flatten() {
            rust_files(&entry.path().join("src"), &mut paths);
            let build = entry.path().join("build.rs");
            if let Ok(text) = std::fs::read_to_string(&build) {
                build_scripts.push((build, text));
            }
        }
        let files: Vec<(PathBuf, String)> = paths
            .into_iter()
            .filter_map(|file| std::fs::read_to_string(&file).ok().map(|text| (file, text)))
            .collect();
        assert!(files.len() > 500, "read the workspace's sources");
        let test_files = files
            .iter()
            .flat_map(|(file, text)| test_modules(file, text))
            .collect();
        Sources {
            crates,
            files,
            build_scripts,
            test_files,
        }
    }

    /// Every variable roko's production code reads by name, or holds as a `ROKO_…` name, is
    /// registered, so `roko config env` lists it and marks the secrets among them. A new read
    /// of an unregistered name fails here (the scan is the one the module doc describes).
    #[test]
    fn registry_covers_every_variable_roko_reads() {
        let Sources {
            crates,
            files: sources,
            build_scripts,
            test_files,
        } = workspace_sources();

        let registry = env_registry();
        let families: Vec<&str> = registry
            .iter()
            .filter_map(|spec| spec.name.strip_suffix('*'))
            .collect();
        let compiled_in = build_script_outputs(&build_scripts);
        let covered = |name: &str| {
            registry.iter().any(|spec| spec.name == name)
                || families
                    .iter()
                    .any(|family| name.starts_with(family) || family.trim_end_matches('_') == name)
                || SET_BY_CARGO.contains(&name)
                || compiled_in.contains(name)
        };

        let patterns = env_name_patterns();
        let hints = [
            "env::var",
            "env!",
            "option_env!",
            "env =",
            "\"ROKO_",
            "_ENV",
        ];
        let mut missing: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (file, text) in sources.iter().chain(&build_scripts) {
            if in_test_module(file, &test_files)
                || is_test_file(text)
                || !hints.iter().any(|hint| text.contains(hint))
            {
                continue;
            }
            for name in env_names(&patterns, text) {
                if !covered(&name) {
                    let shown = file
                        .strip_prefix(&crates)
                        .unwrap_or(file)
                        .display()
                        .to_string();
                    missing.entry(name).or_default().insert(shown);
                }
            }
        }
        assert!(
            missing.is_empty(),
            "variables read but not registered in env_registry.rs (add an EnvVarSpec for \
             each): {missing:#?}"
        );
    }

    /// Every registered variable is still read (find-3c51bd): production code outside this
    /// file holds its name as a string, comments and test-only items left out, and a
    /// `Stability::TestOnly` name is held by a test (a crate's `tests/` or a test module). A
    /// family (`NAME_*`) is matched by prefix where it is read, so it is left out. When the
    /// last reader of a variable goes, its entry goes too, rather than `roko config env`
    /// listing a variable that does nothing.
    #[test]
    fn every_registered_variable_is_read_somewhere() {
        let sources = workspace_sources();
        let this_file = sources.crates.join("roko-core/src/config/env_registry.rs");
        let mut production = String::new();
        let mut tests = String::new();
        for (file, text) in sources.files.iter().chain(&sources.build_scripts) {
            if *file == this_file {
                continue;
            }
            if !in_test_module(file, &sources.test_files) && !is_test_file(text) {
                production.push_str(&production_text(text));
            }
            tests.push_str(&code_text(text, true));
        }
        let mut integration = Vec::new();
        for entry in std::fs::read_dir(&sources.crates)
            .expect("crates/")
            .flatten()
        {
            rust_files(&entry.path().join("tests"), &mut integration);
        }
        for file in integration {
            if let Ok(text) = std::fs::read_to_string(&file) {
                tests.push_str(&code_text(&text, true));
            }
        }

        let unread: Vec<&str> = env_registry()
            .iter()
            .filter(|spec| !spec.name.ends_with('*'))
            .filter(|spec| {
                let code = if spec.stability == Stability::TestOnly {
                    &tests
                } else {
                    &production
                };
                !code.contains(&format!("\"{}\"", spec.name))
            })
            .map(|spec| spec.name)
            .collect();
        assert!(
            unread.is_empty(),
            "registered in env_registry.rs but read nowhere (delete each EnvVarSpec with its \
             last reader): {unread:?}"
        );
    }

    /// The scan reads production code and leaves out comments and what only tests compile.
    #[test]
    fn the_scan_reads_production_code_only() {
        let source = "fn live() { std::env::var(\"ROKO_LIVE\"); } // \"ROKO_COMMENT\"\n\
                      #[cfg(test)]\nmod tests {\n    const BRACE: char = '}';\n    \
                      fn t() { let _ = r#\"}\"#; std::env::var(\"ROKO_TEST_ONLY\"); }\n}\n\
                      #[cfg(all(test, unix))]\nmod probe;\n\
                      const X_ENV: &str = \"OTHER_VAR\";\nfn after() { env!(\"ROKO_AFTER\"); }\n";
        let names: Vec<String> = env_names(&env_name_patterns(), source)
            .into_iter()
            .collect();
        assert_eq!(names, ["OTHER_VAR", "ROKO_AFTER", "ROKO_LIVE"]);

        let lib = Path::new("/w/crates/x/src/lib.rs");
        let modules = test_modules(lib, source);
        assert_eq!(modules, [PathBuf::from("/w/crates/x/src/probe")]);
        assert!(in_test_module(
            Path::new("/w/crates/x/src/probe.rs"),
            &modules
        ));
        assert!(in_test_module(
            Path::new("/w/crates/x/src/probe/deep.rs"),
            &modules
        ));
        assert!(!in_test_module(
            Path::new("/w/crates/x/src/probes.rs"),
            &modules
        ));

        assert!(!is_test_file(source));
        assert!(is_test_file(
            "//! Tests.\n\n#![cfg(test)]\n\nuse super::*;\n"
        ));
    }
}
