//! Adapter for the Hermes agent runtime, on its three transports.
//!
//! # A contract
//!
//! Hermes runs its own agent loop and tools (its terminal, file, web and
//! browser toolsets, its skills and memory, the MCP servers of its own
//! configuration) on every transport. Its HTTP gateway and an ACP session
//! take their toolsets from Hermes' own configuration, never from the
//! client, and the one-shot CLI's `--toolsets`, which could narrow them, is
//! not mapped. So roko holds a Hermes agent to no contract restriction, and
//! a contract that restricts the agent at all is refused before Hermes
//! starts ([`crate::provider::contract_support`]); failover moves the task
//! to a provider that can enforce it. Only the plugin tools roko serves an
//! ACP session (`local_tool_mcp_servers`) are held to the contract, by
//! roko's own bridge.

use crate::Agent;
use crate::hermes::{HermesAcpAgent, HermesAcpConfig, HermesConfig, HermesHttpAgent};
use crate::hermes::{HermesFlavor, HermesOneShotAgent, HermesOneShotConfig};
use crate::provider::contract_support::refuse_unenforced_contract;
use crate::provider::{
    AgentCreationError, AgentOptions, ProviderAdapter, TurnCapEnforcement,
    configured_resource_limits, provider_credential_scrub,
};
use roko_core::agent::ProviderKind;
use roko_core::config::schema::{ModelProfile, ProviderConfig, ProviderTransport};
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

/// Adapter for the Hermes harness (HTTP, one-shot CLI, or ACP).
///
/// Transport tier selection:
///
/// - `base_url` present → Tier 1 [`HermesHttpAgent`] (OpenAI-compatible HTTP)
/// - `args` contains `"acp"` → Tier 3 [`HermesAcpAgent`] (ACP over stdio)
/// - Otherwise → Tier 2 [`HermesOneShotAgent`] (one-shot CLI)
pub struct HermesProviderAdapter;

impl ProviderAdapter for HermesProviderAdapter {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Hermes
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
        // No transport is held to a contract restriction (see the module
        // doc).
        refuse_unenforced_contract(self, provider, model, options)?;

        let timeout_ms = options.effective_timeout_ms(provider.timeout_ms);
        let timeout = Duration::from_millis(timeout_ms);

        let working_dir = options
            .working_dir
            .clone()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let resource_limits = configured_resource_limits(provider)?;

        // Tier selection via typed transport.
        let transport = provider.transport();
        match transport {
            ProviderTransport::Http { .. } => {
                // Tier 1: HTTP via HermesHttpAgent.
                let mut config = HermesConfig::from_provider_config(provider);
                config.timeout = timeout;
                if !model.slug.is_empty() {
                    config.model = Some(model.slug.clone());
                }
                let mut agent = HermesHttpAgent::new(config);
                if let Some(prompt) = &options.system_prompt {
                    agent = agent.with_system_prompt(prompt.clone());
                }
                Ok(Box::new(agent))
            }
            ProviderTransport::Acp { ref command, .. } => {
                // Tier 3: ACP over stdio.
                let binary = command.trim();
                let binary = if binary.is_empty() { "hermes" } else { binary };
                let config = HermesAcpConfig {
                    binary: binary.to_string(),
                    cwd: working_dir,
                    session_key: None,
                    model_hint: if model.slug.is_empty() {
                        None
                    } else {
                        Some(model.slug.clone())
                    },
                    timeout,
                    mcp_servers: options.local_tool_mcp_servers.as_ref().map(|servers| {
                        Value::Array(servers.iter().map(|server| server.to_acp_json()).collect())
                    }),
                    resource_limits,
                    system_prompt: options.system_prompt.clone(),
                    credential_scrub: provider_credential_scrub(provider, options),
                };
                let agent = HermesAcpAgent::new(config);
                Ok(Box::new(agent))
            }
            ProviderTransport::Cli { .. } | ProviderTransport::Local => {
                // Tier 2: One-shot CLI.
                let binary = match &transport {
                    ProviderTransport::Cli { command, .. } => {
                        let trimmed = command.trim();
                        if trimmed.is_empty() {
                            "hermes"
                        } else {
                            trimmed
                        }
                    }
                    _ => "hermes",
                };
                let config = HermesOneShotConfig {
                    binary: binary.to_string(),
                    // Hermes' tools act where the CLI starts: the run's
                    // directory, as the ACP session's (bug-cc24e9).
                    cwd: working_dir,
                    flavor: HermesFlavor::ChatQuiet,
                    model_override: if model.slug.is_empty() {
                        None
                    } else {
                        Some(model.slug.clone())
                    },
                    max_turns: options.max_turns,
                    timeout,
                    resource_limits,
                    system_prompt: options.system_prompt.clone(),
                    credential_scrub: provider_credential_scrub(provider, options),
                    ..Default::default()
                };
                let agent = HermesOneShotAgent::new(config);
                Ok(Box::new(agent))
            }
        }
    }

    fn supports_per_call_local_mcp(&self, provider: &ProviderConfig) -> bool {
        matches!(provider.transport(), ProviderTransport::Acp { .. })
    }

    /// The one-shot CLI takes `--max-turns`. The HTTP gateway and the ACP
    /// session run Hermes' own loop and take no turn limit from roko.
    fn turn_cap_enforcement(&self, provider: &ProviderConfig) -> TurnCapEnforcement {
        match provider.transport() {
            ProviderTransport::Cli { .. } | ProviderTransport::Local => TurnCapEnforcement::Native,
            ProviderTransport::Http { .. } | ProviderTransport::Acp { .. } => {
                TurnCapEnforcement::Advisory
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hermes_adapter_kind() {
        let adapter = HermesProviderAdapter;
        assert_eq!(adapter.kind(), ProviderKind::Hermes);
    }

    #[test]
    fn hermes_adapter_selects_http_when_base_url_present() {
        let provider = ProviderConfig {
            kind: ProviderKind::Hermes,
            base_url: Some("http://localhost:8642".to_string()),
            api_key_env: None,
            command: None,
            args: None,
            timeout_ms: Some(5_000),
            ttft_timeout_ms: None,
            connect_timeout_ms: None,
            extra_headers: None,
            max_concurrent: None,
            limits: None,
            require_confirmation: false,
            stream_usage: None,
            billing: None,
        };
        let model = ModelProfile {
            provider: "hermes".to_string(),
            slug: "hermes-3-llama-70b".to_string(),
            ..Default::default()
        };
        let options = AgentOptions {
            name: "hermes-http".to_string(),
            ..Default::default()
        };
        let agent = HermesProviderAdapter
            .create_agent(&provider, &model, &options)
            .expect("create hermes HTTP agent");
        assert_eq!(agent.backend_id(), "hermes-http");
    }

    #[test]
    fn hermes_adapter_selects_oneshot_by_default() {
        let provider = ProviderConfig {
            kind: ProviderKind::Hermes,
            base_url: None,
            api_key_env: None,
            command: Some("hermes".to_string()),
            args: None,
            timeout_ms: Some(5_000),
            ttft_timeout_ms: None,
            connect_timeout_ms: None,
            extra_headers: None,
            max_concurrent: None,
            limits: None,
            require_confirmation: false,
            stream_usage: None,
            billing: None,
        };
        let model = ModelProfile {
            provider: "hermes".to_string(),
            slug: "hermes-3-llama-70b".to_string(),
            ..Default::default()
        };
        let options = AgentOptions {
            name: "hermes-oneshot".to_string(),
            ..Default::default()
        };
        let agent = HermesProviderAdapter
            .create_agent(&provider, &model, &options)
            .expect("create hermes oneshot agent");
        assert_eq!(agent.backend_id(), "hermes-oneshot");
    }

    /// bug-cc24e9: Hermes runs its own terminal and file tools wherever its
    /// one-shot CLI starts, so the CLI starts in the attempt's working
    /// directory, not roko's. A stand-in `hermes`, never the real one,
    /// prints where it runs.
    #[cfg(unix)]
    #[tokio::test]
    async fn hermes_oneshot_runs_in_the_attempts_working_dir() {
        use std::os::unix::fs::PermissionsExt;

        let bin = tempfile::tempdir().expect("tempdir");
        let script = bin.path().join("hermes");
        std::fs::write(&script, "#!/bin/sh\ncat >/dev/null\npwd -P\n").expect("write stand-in");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("chmod stand-in");
        let attempt = tempfile::tempdir().expect("tempdir");
        let provider = ProviderConfig {
            kind: ProviderKind::Hermes,
            command: Some(script.to_string_lossy().into_owned()),
            timeout_ms: Some(10_000),
            ..ProviderConfig::default()
        };
        let model = ModelProfile {
            provider: "hermes".to_string(),
            slug: "hermes-3-llama-70b".to_string(),
            ..Default::default()
        };
        let options = AgentOptions {
            working_dir: Some(attempt.path().to_path_buf()),
            ..Default::default()
        };
        let agent = HermesProviderAdapter
            .create_agent(&provider, &model, &options)
            .expect("create hermes oneshot agent");
        assert_eq!(agent.backend_id(), "hermes-oneshot");

        let input = roko_core::Signal::builder(roko_core::Kind::Prompt)
            .body(roko_core::Body::text("where are you?"))
            .build();
        let result = agent.run(&input, &roko_core::Context::now()).await;

        let output = result.output.body.as_text().unwrap_or_default().trim();
        assert!(result.success, "{output}");
        let attempt_dir = std::fs::canonicalize(attempt.path()).expect("canonical attempt dir");
        assert_eq!(std::path::Path::new(output), attempt_dir, "{output}");
    }

    /// TQ-10: Hermes runs its terminal and file tools itself, outside roko's
    /// shell policy (`safety/shell_policy_tests.rs`), so what holds a
    /// one-shot run is how roko starts it: in the attempt's directory
    /// (`hermes_oneshot_runs_in_the_attempts_working_dir`), with the prompt
    /// on stdin, under roko's source tag, with none of the user's Hermes
    /// configuration (`--ignore-user-config`), and with the model and the
    /// turn cap, and nothing more: no `--toolsets`, no `--yolo`. A contract
    /// that restricts its tools is refused before it starts
    /// (`hermes_adapter_refuses_a_contract_it_cannot_enforce`). A stand-in
    /// `hermes`, never the real one, prints its arguments.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_hermes_cli_run_starts_with_roko_s_flags_alone() {
        use std::os::unix::fs::PermissionsExt;

        let bin = tempfile::tempdir().expect("tempdir");
        let script = bin.path().join("hermes");
        std::fs::write(
            &script,
            "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' \"$@\"\n",
        )
        .expect("write stand-in");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("chmod stand-in");
        let provider = ProviderConfig {
            kind: ProviderKind::Hermes,
            command: Some(script.to_string_lossy().into_owned()),
            timeout_ms: Some(10_000),
            ..ProviderConfig::default()
        };
        let model = ModelProfile {
            provider: "hermes".to_string(),
            slug: "hermes-3-llama-70b".to_string(),
            ..Default::default()
        };
        let options = AgentOptions {
            max_turns: Some(7),
            ..Default::default()
        };
        let agent = HermesProviderAdapter
            .create_agent(&provider, &model, &options)
            .expect("create hermes oneshot agent");

        let input = roko_core::Signal::builder(roko_core::Kind::Prompt)
            .body(roko_core::Body::text("what do you run with?"))
            .build();
        let result = agent.run(&input, &roko_core::Context::now()).await;

        let output = result.output.body.as_text().unwrap_or_default();
        assert!(result.success, "{output}");
        assert_eq!(
            output.lines().collect::<Vec<_>>(),
            [
                "chat",
                "--query-file",
                "-",
                "-Q",
                "--source",
                "roko",
                "--ignore-user-config",
                "--model",
                "hermes-3-llama-70b",
                "--max-turns",
                "7",
            ],
            "{output}"
        );
    }

    #[test]
    fn hermes_adapter_selects_acp_when_args_contain_acp() {
        let provider = ProviderConfig {
            kind: ProviderKind::Hermes,
            base_url: None,
            api_key_env: None,
            command: Some("hermes".to_string()),
            args: Some(vec!["acp".to_string()]),
            timeout_ms: Some(5_000),
            ttft_timeout_ms: None,
            connect_timeout_ms: None,
            extra_headers: None,
            max_concurrent: None,
            limits: None,
            require_confirmation: false,
            stream_usage: None,
            billing: None,
        };
        let model = ModelProfile {
            provider: "hermes".to_string(),
            slug: "hermes-3-llama-70b".to_string(),
            ..Default::default()
        };
        let options = AgentOptions {
            name: "hermes-acp".to_string(),
            ..Default::default()
        };
        let agent = HermesProviderAdapter
            .create_agent(&provider, &model, &options)
            .expect("create hermes ACP agent");
        assert_eq!(agent.backend_id(), "hermes-acp");
    }

    #[test]
    fn hermes_adapter_rejects_wrong_kind() {
        let provider = ProviderConfig {
            kind: ProviderKind::OpenAiCompat,
            base_url: None,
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
        };
        let model = ModelProfile::default();
        let options = AgentOptions::default();
        let result = HermesProviderAdapter.create_agent(&provider, &model, &options);
        assert!(result.is_err());
    }

    /// Hermes runs its own agent loop and tools on every transport: the HTTP
    /// gateway and an ACP session take their toolsets from Hermes' own
    /// configuration, and the one-shot CLI is given none by roko. So under a
    /// contract that forbids tools or keeps its role off the network each
    /// transport is refused, naming the restriction, and a contract that
    /// restricts nothing is built as before.
    #[test]
    fn hermes_adapter_refuses_a_contract_it_cannot_enforce() {
        use crate::provider::ContractRestriction;
        use crate::safety::contract::AgentContract;

        let hermes = ProviderConfig {
            kind: ProviderKind::Hermes,
            command: Some("hermes".to_string()),
            timeout_ms: Some(5_000),
            ..ProviderConfig::default()
        };
        let transports = [
            ProviderConfig {
                command: None,
                base_url: Some("http://localhost:8642".to_string()),
                ..hermes.clone()
            },
            ProviderConfig {
                args: Some(vec!["acp".to_string()]),
                ..hermes.clone()
            },
            hermes,
        ];
        let model = ModelProfile {
            provider: "hermes".to_string(),
            slug: "hermes-3-llama-70b".to_string(),
            ..Default::default()
        };
        let options = |contract: AgentContract| AgentOptions {
            agent_contract: Some(contract),
            ..Default::default()
        };
        let implementer = AgentContract::load_for_role("implementer").expect("contract");
        let auto_fixer = AgentContract::load_for_role("auto-fixer").expect("contract");
        let researcher = AgentContract {
            role: "researcher".to_string(),
            ..AgentContract::default()
        };
        for provider in &transports {
            let refused =
                HermesProviderAdapter.create_agent(provider, &model, &options(implementer.clone()));
            assert!(
                matches!(
                    &refused,
                    Err(AgentCreationError::ContractUnenforceable {
                        provider: ProviderKind::Hermes,
                        restriction: ContractRestriction::ForbiddenTools(tools),
                        ..
                    }) if tools == &["web_fetch", "web_search"]
                ),
                "{provider:?}: {:?}",
                refused.err()
            );
            let refused =
                HermesProviderAdapter.create_agent(provider, &model, &options(auto_fixer.clone()));
            assert!(
                matches!(
                    &refused,
                    Err(AgentCreationError::ContractUnenforceable {
                        restriction: ContractRestriction::NoNetwork,
                        ..
                    })
                ),
                "{provider:?}: {:?}",
                refused.err()
            );
            let built =
                HermesProviderAdapter.create_agent(provider, &model, &options(researcher.clone()));
            assert!(built.is_ok(), "{provider:?}: {:?}", built.err());
        }
    }
}
