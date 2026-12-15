//! CLI providers as the resolver classifies them: which configured providers
//! are CLI agents (Claude, Codex, Gemini, or an OpenAI-compatible provider
//! whose command is a Codex binary), with their command, extra arguments and
//! resource limits ([`CliProviderConfig`]).
//!
//! Classification is all that happens here: roko-agent's adapters build and
//! run every CLI agent. Failover reads a CLI provider's kind from its
//! descriptor, and [`CliPluginMcpConfig`] is the per-call MCP endpoint through
//! which the plugin bridge (`super::plugin_mcp`) offers local tools to an agent
//! that can consume one.

use std::path::{Path, PathBuf};

use roko_agent::process::ResourceLimits;
use roko_core::agent::ProviderKind;
use roko_core::config::schema::ProviderConfig;
use serde::{Deserialize, Serialize};

use super::provider::ProviderDispatchError;

/// Wire protocol emitted by a supported CLI provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliProtocol {
    /// Anthropic Claude CLI `--output-format stream-json`.
    ClaudeStreamJson,
    /// OpenAI Codex CLI `codex exec --json`.
    CodexExecJson,
    /// Google Gemini CLI `--output-format stream-json`.
    GeminiStreamJson,
}

impl CliProtocol {
    /// Provider kind used by config/model resolution.
    pub const fn provider_kind(self) -> ProviderKind {
        match self {
            Self::ClaudeStreamJson => ProviderKind::ClaudeCli,
            Self::CodexExecJson => ProviderKind::CodexCli,
            Self::GeminiStreamJson => ProviderKind::GeminiCli,
        }
    }
}

/// Human-readable CLI provider metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliProviderDescriptor {
    /// Provider registry id, for example `claude_cli`.
    pub provider_id: String,
    /// Config protocol family.
    pub provider_kind: ProviderKind,
    /// CLI wire protocol.
    pub protocol: CliProtocol,
}

impl CliProviderDescriptor {
    fn new(provider_id: impl Into<String>, protocol: CliProtocol) -> Self {
        Self {
            provider_id: provider_id.into(),
            provider_kind: protocol.provider_kind(),
            protocol,
        }
    }
}

/// Configured CLI provider plus its executable and static args.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliProviderConfig {
    /// Static provider metadata.
    pub descriptor: CliProviderDescriptor,
    /// Program to execute.
    pub command: PathBuf,
    /// Provider-level extra args from `roko.toml`.
    pub provider_args: Vec<String>,
    /// OS resource limits applied to each CLI subprocess.
    pub resource_limits: Option<ResourceLimits>,
}

/// Per-agent authority for the loopback MCP server that exposes in-process
/// declarative-plugin handlers to an opaque CLI provider.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliPluginMcpConfig {
    /// Stable MCP server name used in provider tool namespaces.
    pub server_name: String,
    /// Loopback Streamable HTTP endpoint.
    pub url: String,
    /// HMAC-signed task authority. Never serialize it into persisted dispatch
    /// plans or print it through `Debug`.
    #[serde(default, skip_serializing)]
    pub bearer_token: String,
    /// Raw MCP tool names permitted by the effective task contract.
    pub tool_names: Vec<String>,
}

impl std::fmt::Debug for CliPluginMcpConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CliPluginMcpConfig")
            .field("server_name", &self.server_name)
            .field("url", &self.url)
            .field("bearer_token", &"[REDACTED]")
            .field("tool_names", &self.tool_names)
            .finish()
    }
}

impl CliProviderConfig {
    /// Build a Claude CLI provider.
    pub fn claude(provider_id: impl Into<String>, command: impl Into<PathBuf>) -> Self {
        Self {
            descriptor: CliProviderDescriptor::new(provider_id, CliProtocol::ClaudeStreamJson),
            command: command.into(),
            provider_args: Vec::new(),
            resource_limits: None,
        }
    }

    /// Build a Codex CLI provider. Codex runs only through roko-agent's
    /// `CodexCliAdapter`, whose operation broker stops a denied operation
    /// (gap-baab0a).
    pub fn codex(provider_id: impl Into<String>, command: impl Into<PathBuf>) -> Self {
        Self {
            descriptor: CliProviderDescriptor::new(provider_id, CliProtocol::CodexExecJson),
            command: command.into(),
            provider_args: Vec::new(),
            resource_limits: None,
        }
    }

    /// Build a Gemini CLI provider.
    pub fn gemini(provider_id: impl Into<String>, command: impl Into<PathBuf>) -> Self {
        Self {
            descriptor: CliProviderDescriptor::new(provider_id, CliProtocol::GeminiStreamJson),
            command: command.into(),
            provider_args: Vec::new(),
            resource_limits: None,
        }
    }

    /// Resolve a CLI provider from an explicit provider registry entry.
    ///
    /// API-backed providers are not errors here because they are handled by the
    /// `AgentResultBridge` runtime, not a subprocess-json runtime.
    pub fn from_provider_config(
        provider_id: impl Into<String>,
        provider: &ProviderConfig,
    ) -> Result<Self, ProviderDispatchError> {
        let provider_id = provider_id.into();
        match provider.kind {
            ProviderKind::ClaudeCli => {
                let command = required_command(&provider_id, provider)?;
                let mut config = Self::claude(provider_id, command);
                config.provider_args = provider.args.clone().unwrap_or_default();
                config.resource_limits = configured_cli_resource_limits(provider)?;
                Ok(config)
            }
            ProviderKind::CodexCli => {
                let command = provider
                    .command
                    .as_deref()
                    .map(str::trim)
                    .filter(|command| !command.is_empty())
                    .unwrap_or("codex");
                let mut config = Self::codex(provider_id, command);
                config.provider_args = provider.args.clone().unwrap_or_default();
                config.resource_limits = configured_cli_resource_limits(provider)?;
                Ok(config)
            }
            ProviderKind::OpenAiCompat => {
                let command = required_command(&provider_id, provider)?;
                // Legacy backward compat: an OpenAiCompat provider whose
                // command is a codex binary is dispatched as codex protocol.
                if executable_name(&command).contains("codex") {
                    let mut config = Self::codex(provider_id, command);
                    config.provider_args = provider.args.clone().unwrap_or_default();
                    config.resource_limits = configured_cli_resource_limits(provider)?;
                    Ok(config)
                } else {
                    Err(ProviderDispatchError::UnsupportedCommand {
                        provider_id,
                        command: command.display().to_string(),
                    })
                }
            }
            ProviderKind::GeminiCli => {
                let command = provider
                    .command
                    .as_deref()
                    .map(str::trim)
                    .filter(|command| !command.is_empty())
                    .unwrap_or("gemini");
                let mut config = Self::gemini(provider_id, command);
                config.provider_args = provider.args.clone().unwrap_or_default();
                config.resource_limits = configured_cli_resource_limits(provider)?;
                Ok(config)
            }
            // API-backed and ACP providers are dispatched via AgentResultBridge,
            // not as CLI subprocesses.
            kind @ (ProviderKind::AnthropicApi
            | ProviderKind::CursorAcp
            | ProviderKind::CursorCli
            | ProviderKind::PerplexityApi
            | ProviderKind::GeminiApi
            | ProviderKind::CerebrasApi
            | ProviderKind::Hermes
            | ProviderKind::OpenClaw) => {
                Err(ProviderDispatchError::UnsupportedCliProvider { provider_id, kind })
            }
        }
    }
}

fn configured_cli_resource_limits(
    provider: &ProviderConfig,
) -> Result<Option<ResourceLimits>, ProviderDispatchError> {
    let limits = ResourceLimits::from_provider_config(provider);
    if let Some(limits) = &limits {
        limits.validate_for_current_platform().map_err(|error| {
            ProviderDispatchError::ResourceLimitEnforcement {
                provider_id: provider.kind.label().to_string(),
                message: error.to_string(),
            }
        })?;
    }
    Ok(limits)
}

fn required_command(
    provider_id: &str,
    provider: &ProviderConfig,
) -> Result<PathBuf, ProviderDispatchError> {
    provider
        .command
        .as_deref()
        .map(str::trim)
        .filter(|command| !command.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| ProviderDispatchError::MissingCommand {
            provider_id: provider_id.to_string(),
            kind: provider.kind,
        })
}

fn executable_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}
