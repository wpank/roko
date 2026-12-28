//! Whether a provider's agent can be held to the run's contract.
//!
//! roko's own tool loop holds every tool call to the run's contract
//! ([`crate::safety::EffectiveToolPolicy`]). An agent that runs its own tools
//! (a CLI, an ACP agent, an agent runtime) is held to it only by what its
//! adapter tells it: the Claude CLI's `--tools`, `--disallowed-tools` and
//! PreToolUse hooks, Codex's sandbox and operation broker, the Gemini CLI's
//! settings. For such an agent a contract restricts three things
//! ([`ContractRestriction`]): the only tools the role may call, the tools it
//! may never call, and the network, which is the researcher's alone
//! ([`role_network`]). An MCP server's tools follow from them: a contract
//! that restricts none of the three leaves its role a grant that covers
//! every MCP tool.
//!
//! Each adapter says which of the three it holds its agent to
//! ([`ProviderAdapter::contract_enforcement`]). A contract that restricts the
//! agent in a way its adapter cannot hold it to is refused before the agent
//! exists ([`refuse_unenforced_contract`]): by the agent factory
//! ([`super::create_agent_for_model`]) for every adapter, and by each adapter
//! that cannot enforce all three in its own `create_agent`, for a caller that
//! builds through it directly. Graph dispatch asks the same question before
//! it calls ([`unenforced_restriction`]), so failover moves the task to a
//! provider that can. Missing safety fails closed: a contract that restricts
//! nothing runs on any provider, and one that restricts what a provider
//! cannot enforce never runs there.

use std::fmt;

use roko_core::config::schema::ProviderConfig;

use super::{AgentCreationError, AgentOptions, ProviderAdapter, adapter_for_kind};
use crate::safety::contract::AgentContract;
use crate::safety::role_network;

/// One way a contract restricts an agent that runs its own tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractRestriction {
    /// The contract names the only tools the role may call
    /// (`allowed_tools`); an empty list allows none.
    ToolAllowlist(Vec<String>),
    /// The contract forbids tools by name (`ForbiddenTools`: the role
    /// profile's and the task's).
    ForbiddenTools(Vec<String>),
    /// The role may not reach the network ([`role_network`]): every role
    /// but the researcher, and the researcher too when its contract keeps it
    /// off.
    NoNetwork,
}

impl ContractRestriction {
    /// What `contract` restricts, in this order: its allowlist, its
    /// forbidden tools, the network. Empty for a contract that restricts
    /// nothing: no allowlist, no forbidden tool, and a role that may reach
    /// the network.
    #[must_use]
    pub fn of(contract: &AgentContract) -> Vec<Self> {
        let mut restrictions = Vec::new();
        if let Some(allowed) = &contract.allowed_tools {
            restrictions.push(Self::ToolAllowlist(allowed.clone()));
        }
        let forbidden = contract.forbidden_tool_names();
        if !forbidden.is_empty() {
            restrictions.push(Self::ForbiddenTools(forbidden));
        }
        if !role_network(contract) {
            restrictions.push(Self::NoNetwork);
        }
        restrictions
    }
}

impl fmt::Display for ContractRestriction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ToolAllowlist(tools) if tools.is_empty() => {
                f.write_str("tool allowlist (allowed_tools names no tool, so it may call none)")
            }
            Self::ToolAllowlist(tools) => {
                write!(f, "tool allowlist (allowed_tools: {})", tools.join(", "))
            }
            Self::ForbiddenTools(tools) => {
                write!(f, "forbidden tools (ForbiddenTools: {})", tools.join(", "))
            }
            Self::NoNetwork => f.write_str("network ban (the network is the researcher's alone)"),
        }
    }
}

/// Which of a contract's restrictions ([`ContractRestriction`]) an adapter's
/// agent is held to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContractEnforcement {
    /// The agent calls only the tools an allowlist names.
    pub tool_allowlist: bool,
    /// The agent calls no tool the contract forbids.
    pub forbidden_tools: bool,
    /// The agent reaches the network only when its role may.
    pub network: bool,
}

impl ContractEnforcement {
    /// Held to every restriction: roko's own tool loop, or an agent that
    /// calls no tool at all.
    pub const ALL: Self = Self {
        tool_allowlist: true,
        forbidden_tools: true,
        network: true,
    };

    /// Held to none: an agent that runs its own tools and takes nothing from
    /// roko about them.
    pub const NONE: Self = Self {
        tool_allowlist: false,
        forbidden_tools: false,
        network: false,
    };

    /// Whether the agent is held to `restriction`.
    #[must_use]
    pub const fn holds(self, restriction: &ContractRestriction) -> bool {
        match restriction {
            ContractRestriction::ToolAllowlist(_) => self.tool_allowlist,
            ContractRestriction::ForbiddenTools(_) => self.forbidden_tools,
            ContractRestriction::NoNetwork => self.network,
        }
    }
}

/// The first restriction of `contract` that the adapter of `provider`'s kind
/// cannot hold its agent for `provider` to, or `None` when it holds every
/// one, as it does a contract that restricts nothing.
#[must_use]
pub fn unenforced_restriction(
    provider: &ProviderConfig,
    contract: &AgentContract,
) -> Option<ContractRestriction> {
    first_unenforced(
        adapter_for_kind(provider.kind).contract_enforcement(provider),
        contract,
    )
}

fn first_unenforced(
    enforcement: ContractEnforcement,
    contract: &AgentContract,
) -> Option<ContractRestriction> {
    ContractRestriction::of(contract)
        .into_iter()
        .find(|restriction| !enforcement.holds(restriction))
}

/// Refuse to build `adapter`'s agent for `provider` under `options`'
/// contract when the adapter cannot hold the agent to one of its
/// restrictions. No contract, or one the adapter enforces whole, passes.
///
/// # Errors
///
/// [`AgentCreationError::ContractUnenforceable`], naming the restriction.
pub(crate) fn refuse_unenforced_contract(
    adapter: &dyn ProviderAdapter,
    provider: &ProviderConfig,
    options: &AgentOptions,
) -> Result<(), AgentCreationError> {
    let Some(contract) = &options.agent_contract else {
        return Ok(());
    };
    match first_unenforced(adapter.contract_enforcement(provider), contract) {
        None => Ok(()),
        Some(restriction) => Err(AgentCreationError::ContractUnenforceable {
            provider: adapter.kind(),
            role: contract.role.clone(),
            restriction,
        }),
    }
}

/// "the `<role>` contract's <restriction>", for a refusal's message.
pub(crate) fn contract_restriction_text(role: &str, restriction: &ContractRestriction) -> String {
    if role.trim().is_empty() {
        format!("the contract's {restriction}")
    } else {
        format!("the `{role}` contract's {restriction}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::contract::GovernanceRule;
    use roko_core::agent::ProviderKind;

    fn role(name: &str) -> AgentContract {
        AgentContract::load_for_role(name).expect("bundled contract")
    }

    /// A contract that restricts nothing: the researcher's role, which may
    /// reach the network, with no allowlist and no forbidden tool.
    fn unrestricted() -> AgentContract {
        AgentContract {
            role: "researcher".to_string(),
            ..AgentContract::default()
        }
    }

    #[test]
    fn a_contract_names_each_thing_it_restricts() {
        assert_eq!(ContractRestriction::of(&unrestricted()), Vec::new());
        assert_eq!(
            ContractRestriction::of(&role("implementer")),
            vec![
                ContractRestriction::ForbiddenTools(vec![
                    "web_fetch".to_string(),
                    "web_search".to_string()
                ]),
                ContractRestriction::NoNetwork,
            ]
        );
        // The auto-fixer forbids nothing, but its role is kept off the
        // network; a role-less contract is too.
        assert_eq!(
            ContractRestriction::of(&role("auto-fixer")),
            vec![ContractRestriction::NoNetwork]
        );
        assert_eq!(
            ContractRestriction::of(&AgentContract::default()),
            vec![ContractRestriction::NoNetwork]
        );
        let restricted = ContractRestriction::of(&AgentContract::restricted("unknown-role"));
        assert_eq!(
            restricted[0],
            ContractRestriction::ToolAllowlist(Vec::new())
        );
        assert!(restricted.contains(&ContractRestriction::NoNetwork));
    }

    /// What each adapter holds its agent to: roko's own tool loop and the
    /// Claude and Gemini CLIs everything, Codex all but an allowlist, an
    /// OpenClaw `infer` run, which calls no tool, everything, and the agents
    /// that run their own tools and take nothing from roko about them none.
    #[test]
    fn each_adapter_says_what_it_holds_its_agent_to() {
        let provider = |kind, command: Option<&str>, args: Option<&[&str]>| ProviderConfig {
            kind,
            command: command.map(str::to_string),
            args: args.map(|args| args.iter().map(|arg| (*arg).to_string()).collect()),
            ..ProviderConfig::default()
        };
        let enforcement =
            |config: &ProviderConfig| adapter_for_kind(config.kind).contract_enforcement(config);
        for kind in [
            ProviderKind::AnthropicApi,
            ProviderKind::OpenAiCompat,
            ProviderKind::PerplexityApi,
            ProviderKind::GeminiApi,
            ProviderKind::CerebrasApi,
            ProviderKind::ClaudeCli,
            ProviderKind::GeminiCli,
        ] {
            assert_eq!(
                enforcement(&provider(kind, None, None)),
                ContractEnforcement::ALL,
                "{kind:?}"
            );
        }
        assert_eq!(
            enforcement(&provider(ProviderKind::CodexCli, None, None)),
            ContractEnforcement {
                tool_allowlist: false,
                ..ContractEnforcement::ALL
            }
        );
        assert_eq!(
            enforcement(&provider(ProviderKind::OpenClaw, Some("openclaw"), None)),
            ContractEnforcement::ALL
        );
        for config in [
            provider(ProviderKind::CursorCli, None, None),
            provider(ProviderKind::CursorAcp, None, None),
            provider(ProviderKind::Hermes, Some("hermes"), None),
            provider(ProviderKind::Hermes, Some("hermes"), Some(&["acp"])),
            ProviderConfig {
                base_url: Some("http://127.0.0.1:8642".to_string()),
                ..provider(ProviderKind::Hermes, None, None)
            },
            provider(ProviderKind::OpenClaw, Some("openclaw"), Some(&["acp"])),
        ] {
            assert_eq!(
                enforcement(&config),
                ContractEnforcement::NONE,
                "{config:?}"
            );
        }
    }

    /// The first restriction an adapter cannot hold its agent to is the
    /// one a refusal names; a contract that restricts nothing passes every
    /// adapter.
    #[test]
    fn a_refusal_names_the_first_restriction_the_adapter_cannot_enforce() {
        let hermes = ProviderConfig {
            kind: ProviderKind::Hermes,
            command: Some("hermes".to_string()),
            ..ProviderConfig::default()
        };
        let codex = ProviderConfig {
            kind: ProviderKind::CodexCli,
            ..ProviderConfig::default()
        };
        assert_eq!(unenforced_restriction(&hermes, &unrestricted()), None);
        assert_eq!(unenforced_restriction(&codex, &unrestricted()), None);
        let restriction = unenforced_restriction(&hermes, &role("implementer"))
            .expect("Hermes cannot hold its agent to forbidden tools");
        assert_eq!(
            contract_restriction_text("implementer", &restriction),
            "the `implementer` contract's forbidden tools (ForbiddenTools: web_fetch, web_search)"
        );
        // Codex holds its agent to forbidden tools and the network, not to
        // an allowlist.
        assert_eq!(unenforced_restriction(&codex, &role("implementer")), None);
        let allowlist = AgentContract {
            allowed_tools: Some(vec!["read_file".to_string()]),
            governance: vec![GovernanceRule::ForbiddenTools(vec!["bash".to_string()])],
            ..unrestricted()
        };
        assert_eq!(
            unenforced_restriction(&codex, &allowlist),
            Some(ContractRestriction::ToolAllowlist(vec![
                "read_file".to_string()
            ]))
        );
    }

    /// The agent factory, which every caller builds through, refuses a
    /// contract the provider cannot enforce: a Hermes or Cursor model under
    /// the implementer's contract is never built, and the same model under a
    /// contract that restricts nothing is.
    #[test]
    fn the_factory_refuses_a_contract_its_provider_cannot_enforce() {
        use roko_core::config::schema::{ModelProfile, RokoConfig};

        let workspace = tempfile::tempdir().expect("tempdir");
        let mut config = RokoConfig::default();
        config.providers.clear();
        config.models.clear();
        for (id, kind) in [
            ("hermes", ProviderKind::Hermes),
            ("cursor", ProviderKind::CursorCli),
        ] {
            config.providers.insert(
                id.to_string(),
                ProviderConfig {
                    kind,
                    command: Some(id.to_string()),
                    ..ProviderConfig::default()
                },
            );
            config.models.insert(
                format!("{id}-model"),
                ModelProfile {
                    provider: id.to_string(),
                    slug: format!("{id}-1"),
                    ..ModelProfile::default()
                },
            );
        }
        let options = |contract: AgentContract| AgentOptions {
            name: "contract-check".to_string(),
            immune_root: Some(workspace.path().to_path_buf()),
            agent_contract: Some(contract),
            ..AgentOptions::default()
        };
        for (model, kind) in [
            ("hermes-model", ProviderKind::Hermes),
            ("cursor-model", ProviderKind::CursorCli),
        ] {
            let refused =
                super::super::create_agent_for_model(&config, model, options(role("implementer")));
            assert!(
                matches!(
                    &refused,
                    Err(AgentCreationError::ContractUnenforceable { provider, .. })
                        if *provider == kind
                ),
                "{model}: {:?}",
                refused.err()
            );
            let built =
                super::super::create_agent_for_model(&config, model, options(unrestricted()));
            assert!(built.is_ok(), "{model}: {:?}", built.err());
        }
    }
}
