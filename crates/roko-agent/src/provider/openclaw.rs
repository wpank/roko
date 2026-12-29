//! Adapter for the OpenClaw harness, on its two transports.
//!
//! # A contract
//!
//! `openclaw infer model run` is one model call: no agent loop, no tool,
//! no MCP server, so every restriction of a contract holds for it as it is.
//! An ACP session runs the OpenClaw gateway's own agent loop, with the MCP
//! servers the gateway configures and the permission requests roko approves
//! wholesale (`require_confirmation` refuses them wholesale), so roko holds
//! it to no restriction: a contract that restricts the agent at all is
//! refused for it before OpenClaw starts
//! ([`crate::provider::contract_support`]), and failover moves the task to a
//! provider that can enforce it.

use crate::Agent;
use crate::openclaw::{
    OpenClawAcpAgent, OpenClawAcpConfig, OpenClawInferAgent, OpenClawInferConfig,
};
use crate::provider::contract_support::{ContractEnforcement, refuse_unenforced_contract};
use crate::provider::{
    AgentCreationError, AgentOptions, ProviderAdapter, TurnCapEnforcement,
    configured_resource_limits, provider_credential_scrub,
};
use roko_core::agent::ProviderKind;
use roko_core::config::schema::{ModelProfile, ProviderConfig, ProviderTransport};
use std::path::PathBuf;
use std::time::Duration;

/// Adapter for the OpenClaw harness (CLI infer or ACP).
///
/// Transport tier selection:
///
/// - `args` contains `"acp"` → Tier 3 [`OpenClawAcpAgent`] (ACP over stdio)
/// - Otherwise → Tier 2 [`OpenClawInferAgent`] (`openclaw infer ... --json`)
pub struct OpenClawProviderAdapter;

impl ProviderAdapter for OpenClawProviderAdapter {
    fn kind(&self) -> ProviderKind {
        ProviderKind::OpenClaw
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
        // An ACP session is held to no contract restriction (see the module
        // doc).
        refuse_unenforced_contract(self, provider, model, options)?;

        let timeout_ms = options.effective_timeout_ms(provider.timeout_ms);
        let timeout = Duration::from_millis(timeout_ms);

        let working_dir = options
            .working_dir
            .clone()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

        let resource_limits = configured_resource_limits(provider)?;
        let transport = provider.transport();

        match transport {
            ProviderTransport::Acp { ref command, .. } => {
                // Tier 3: ACP over stdio.
                let binary = command.trim();
                let binary = if binary.is_empty() {
                    "openclaw"
                } else {
                    binary
                };
                let config = OpenClawAcpConfig {
                    binary: binary.to_string(),
                    cwd: working_dir,
                    gateway_url: provider.base_url.clone(),
                    session_key: Some("agent:main:roko".to_string()),
                    timeout,
                    auto_approve_permissions: !provider.require_confirmation,
                    resource_limits,
                    system_prompt: options.system_prompt.clone(),
                    credential_scrub: provider_credential_scrub(provider, options),
                };
                let agent = OpenClawAcpAgent::new(config);
                Ok(Box::new(agent))
            }
            _ => {
                // Tier 2: CLI infer.
                let binary = match &transport {
                    ProviderTransport::Cli { command, .. } => {
                        let trimmed = command.trim();
                        if trimmed.is_empty() {
                            "openclaw"
                        } else {
                            trimmed
                        }
                    }
                    _ => "openclaw",
                };
                let mut config = OpenClawInferConfig {
                    binary: binary.into(),
                    timeout,
                    resource_limits,
                    system_prompt: options.system_prompt.clone(),
                    credential_scrub: provider_credential_scrub(provider, options),
                    ..Default::default()
                };
                if !model.slug.is_empty() {
                    config.model_override = Some(model.slug.clone());
                }
                let agent = OpenClawInferAgent::new(config)
                    .map_err(|e| AgentCreationError::MissingConfig(e.to_string()))?;
                Ok(Box::new(agent))
            }
        }
    }

    /// `openclaw infer model run` is one model call without tools. The ACP
    /// session runs the gateway's own agent loop and takes no turn limit.
    fn turn_cap_enforcement(&self, provider: &ProviderConfig) -> TurnCapEnforcement {
        if matches!(provider.transport(), ProviderTransport::Acp { .. }) {
            TurnCapEnforcement::Advisory
        } else {
            TurnCapEnforcement::SingleTurn
        }
    }

    /// An `infer` run calls no tool, so it holds every restriction; an ACP
    /// session holds none (see the module doc).
    fn contract_enforcement(&self, provider: &ProviderConfig) -> ContractEnforcement {
        if matches!(provider.transport(), ProviderTransport::Acp { .. }) {
            ContractEnforcement::NONE
        } else {
            ContractEnforcement::ALL
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openclaw_adapter_kind() {
        let adapter = OpenClawProviderAdapter;
        assert_eq!(adapter.kind(), ProviderKind::OpenClaw);
    }

    #[test]
    fn openclaw_adapter_selects_infer_by_default() {
        let provider = ProviderConfig {
            kind: ProviderKind::OpenClaw,
            base_url: None,
            api_key_env: None,
            command: Some("openclaw".to_string()),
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
            provider: "openclaw".to_string(),
            slug: "openai/gpt-5.5".to_string(),
            ..Default::default()
        };
        let options = AgentOptions {
            name: "openclaw-infer".to_string(),
            ..Default::default()
        };
        let agent = OpenClawProviderAdapter
            .create_agent(&provider, &model, &options)
            .expect("create openclaw infer agent");
        assert_eq!(agent.backend_id(), "openclaw-infer");
    }

    #[test]
    fn openclaw_adapter_selects_acp_when_args_contain_acp() {
        let provider = ProviderConfig {
            kind: ProviderKind::OpenClaw,
            base_url: None,
            api_key_env: None,
            command: Some("openclaw".to_string()),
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
            provider: "openclaw".to_string(),
            slug: "openai/gpt-5.5".to_string(),
            ..Default::default()
        };
        let options = AgentOptions {
            name: "openclaw-acp".to_string(),
            ..Default::default()
        };
        let agent = OpenClawProviderAdapter
            .create_agent(&provider, &model, &options)
            .expect("create openclaw ACP agent");
        assert_eq!(agent.backend_id(), "openclaw-acp");
    }

    #[test]
    fn openclaw_adapter_rejects_wrong_kind() {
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
        let result = OpenClawProviderAdapter.create_agent(&provider, &model, &options);
        assert!(result.is_err());
    }

    /// An ACP session runs the OpenClaw gateway's own agent loop, with the
    /// MCP servers the gateway configures and permission requests roko
    /// approves wholesale, so a contract that forbids tools or keeps its role
    /// off the network is refused for it, naming the restriction. A one-shot
    /// `openclaw infer model run` is one model call that calls no tool, so
    /// every contract holds for it as it is built.
    #[test]
    fn openclaw_adapter_refuses_a_contract_only_its_acp_session_cannot_enforce() {
        use crate::provider::ContractRestriction;
        use crate::safety::contract::AgentContract;

        let infer = ProviderConfig {
            kind: ProviderKind::OpenClaw,
            command: Some("openclaw".to_string()),
            timeout_ms: Some(5_000),
            ..ProviderConfig::default()
        };
        let acp = ProviderConfig {
            args: Some(vec!["acp".to_string()]),
            ..infer.clone()
        };
        let model = ModelProfile {
            provider: "openclaw".to_string(),
            slug: "openai/gpt-5.5".to_string(),
            ..Default::default()
        };
        let options = AgentOptions {
            agent_contract: Some(AgentContract::load_for_role("implementer").expect("contract")),
            ..Default::default()
        };
        let refused = OpenClawProviderAdapter.create_agent(&acp, &model, &options);
        assert!(
            matches!(
                &refused,
                Err(AgentCreationError::ContractUnenforceable {
                    provider: ProviderKind::OpenClaw,
                    restriction: ContractRestriction::ForbiddenTools(tools),
                    ..
                }) if tools == &["web_fetch", "web_search"]
            ),
            "{:?}",
            refused.err()
        );
        let built = OpenClawProviderAdapter
            .create_agent(&infer, &model, &options)
            .expect("an infer run calls no tool, so it holds every contract");
        assert_eq!(built.backend_id(), "openclaw-infer");
    }
}
