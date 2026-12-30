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
//! ([`ProviderAdapter::contract_enforcement`]). A model that searches the web
//! on its provider's side ([`searches_the_web`]: Perplexity's, and the same
//! kind of model on another provider) reaches the network whatever its
//! adapter tells it, so its agent is held to no network ban. A contract that
//! restricts the agent in a way it cannot be held to is refused before the
//! agent exists ([`refuse_unenforced_contract`]): by the agent factory
//! ([`super::create_agent_for_model`]) for every adapter, and by each adapter
//! whose agent may not be held to all three in its own `create_agent`, for a
//! caller that builds through it directly. Graph dispatch asks the same
//! question before it calls ([`unenforced_restriction`]), so failover moves
//! the task to a provider that can. A caller that holds a role to the
//! network alone, outside the factory, asks [`web_search_refusal`] (ACP's
//! chat bridge, gap-0bf6c2). Missing safety fails closed: a contract
//! that restricts nothing runs on any provider, and one that restricts what a
//! provider cannot enforce never runs there. Gemini's Google Search grounding
//! is a tool the Gemini adapter asks for, so it switches grounding off
//! instead ([`crate::gemini`]).

use std::fmt;

use roko_core::agent::{ProviderKind, ResolvedModel};
use roko_core::config::schema::{ModelProfile, ProviderConfig};

use super::{AgentCreationError, AgentOptions, ProviderAdapter, adapter_for_kind};
use crate::safety::contract::AgentContract;
use crate::safety::role_network;

/// Whether `provider`'s `model` searches the web on the provider's side,
/// beyond anything roko tells its agent, on every request:
///
/// - every model of Perplexity's API but an embedding one: its Sonar models
///   search before each answer, and deep research runs many searches;
/// - a profile that declares Sonar's web-grounded search (`supports_search`),
///   and a Sonar model on another provider (a `sonar…` slug, or OpenRouter's
///   `perplexity/…`);
/// - OpenAI's search models (`…-search-preview`, `…-search-api`), which
///   search on every chat completion;
/// - an OpenRouter `:online` model, which runs OpenRouter's web plugin on
///   every request.
///
/// Gemini's Google Search grounding is not among them: it is a tool roko
/// asks for, and the Gemini adapter asks only for a role that may reach the
/// network.
#[must_use]
pub fn searches_the_web(provider: &ProviderConfig, model: &ModelProfile) -> bool {
    if model.is_embedding_model {
        return false;
    }
    let slug = model.slug.trim().to_ascii_lowercase();
    let name = slug.rsplit('/').next().unwrap_or_default();
    provider.kind == ProviderKind::PerplexityApi
        || model.supports_search
        || slug.starts_with("perplexity/")
        || name.starts_with("sonar")
        || name.contains("-search-preview")
        || name.contains("-search-api")
        || slug.ends_with(":online")
}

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

/// A restriction of a contract that an agent cannot be held to
/// ([`unenforced_restriction`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unenforced {
    /// The restriction.
    pub restriction: ContractRestriction,
    /// The agent's model, when it breaks the restriction itself: a model that
    /// searches the web on the provider's side ([`searches_the_web`]) breaks
    /// the network ban.
    pub searching_model: Option<String>,
}

impl Unenforced {
    /// What a refusal says the agent cannot be held to, for a contract of
    /// `role`: "the `<role>` contract's <restriction>", and the model that
    /// breaks it, as the agent factory's refusal says it.
    #[must_use]
    pub fn describe(&self, role: &str) -> String {
        unenforced_text(role, &self.restriction, self.searching_model.as_deref())
    }
}

/// The first restriction of `contract` that an agent of `provider` for
/// `model` cannot be held to, or `None` when it is held to every one, as it
/// is to a contract that restricts nothing.
#[must_use]
pub fn unenforced_restriction(
    provider: &ProviderConfig,
    model: &ModelProfile,
    contract: &AgentContract,
) -> Option<Unenforced> {
    first_unenforced(adapter_for_kind(provider.kind), provider, model, contract)
}

/// The first restriction of `contract` that `adapter`'s agent for
/// `provider`'s `model` is not held to: one the adapter does not hold its
/// agent to, or the network ban for a model that searches the web on the
/// provider's side, which nothing the adapter tells it keeps off the network.
fn first_unenforced(
    adapter: &dyn ProviderAdapter,
    provider: &ProviderConfig,
    model: &ModelProfile,
    contract: &AgentContract,
) -> Option<Unenforced> {
    let enforcement = adapter.contract_enforcement(provider);
    let searches = searches_the_web(provider, model);
    ContractRestriction::of(contract)
        .into_iter()
        .find_map(|restriction| {
            let searched = searches && restriction == ContractRestriction::NoNetwork;
            (searched || !enforcement.holds(&restriction)).then(|| Unenforced {
                restriction,
                searching_model: searched.then(|| model.slug.clone()),
            })
        })
}

/// The refusal of `resolved`'s model for a run of `contract`'s role when the
/// model searches the web on its provider's side ([`searches_the_web`])
/// and the role may not reach the network ([`role_network`]): the agent
/// factory's own refusal, the network ban alone. A caller that holds a role
/// to the network but builds its agent outside the factory, or under no
/// contract, asks it before any request: ACP's chat bridge does for its tool
/// loops and its model call service's fallback models (gap-0bf6c2). A model
/// the config has no provider or profile for is judged by its provider kind
/// and slug. `None` for a model that searches nothing, and for a role that
/// may reach the network.
#[must_use]
pub fn web_search_refusal(
    resolved: &ResolvedModel,
    contract: &AgentContract,
) -> Option<AgentCreationError> {
    if role_network(contract) {
        return None;
    }
    let provider = resolved
        .provider_config
        .clone()
        .unwrap_or_else(|| ProviderConfig {
            kind: resolved.provider_kind,
            ..ProviderConfig::default()
        });
    let model = resolved.profile.clone().unwrap_or_else(|| ModelProfile {
        slug: resolved.slug.clone(),
        ..ModelProfile::default()
    });
    searches_the_web(&provider, &model).then(|| AgentCreationError::ContractUnenforceable {
        provider: provider.kind,
        role: contract.role.clone(),
        restriction: ContractRestriction::NoNetwork,
        searching_model: Some(model.slug),
    })
}

/// Refuse to build `adapter`'s agent for `provider`'s `model` under
/// `options`' contract when the agent cannot be held to one of its
/// restrictions ([`first_unenforced`]). No contract, or one the agent is
/// held to whole, passes.
///
/// # Errors
///
/// [`AgentCreationError::ContractUnenforceable`], naming the restriction.
pub(crate) fn refuse_unenforced_contract(
    adapter: &dyn ProviderAdapter,
    provider: &ProviderConfig,
    model: &ModelProfile,
    options: &AgentOptions,
) -> Result<(), AgentCreationError> {
    let Some(contract) = &options.agent_contract else {
        return Ok(());
    };
    match first_unenforced(adapter, provider, model, contract) {
        None => Ok(()),
        Some(unenforced) => Err(AgentCreationError::ContractUnenforceable {
            provider: adapter.kind(),
            role: contract.role.clone(),
            restriction: unenforced.restriction,
            searching_model: unenforced.searching_model,
        }),
    }
}

/// "the `<role>` contract's <restriction>", and the model that breaks it
/// when it searches the web on the provider's side: what a refusal says an
/// agent cannot be held to.
pub(crate) fn unenforced_text(
    role: &str,
    restriction: &ContractRestriction,
    searching_model: Option<&str>,
) -> String {
    let restriction = if role.trim().is_empty() {
        format!("the contract's {restriction}")
    } else {
        format!("the `{role}` contract's {restriction}")
    };
    match searching_model {
        Some(model) => format!(
            "{restriction}, which model `{model}` breaks by searching the web on the provider's \
             side"
        ),
        None => restriction,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::contract::GovernanceRule;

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
        let model = ModelProfile::default();
        assert_eq!(
            unenforced_restriction(&hermes, &model, &unrestricted()),
            None
        );
        assert_eq!(
            unenforced_restriction(&codex, &model, &unrestricted()),
            None
        );
        let unenforced = unenforced_restriction(&hermes, &model, &role("implementer"))
            .expect("Hermes cannot hold its agent to forbidden tools");
        assert_eq!(
            unenforced.describe("implementer"),
            "the `implementer` contract's forbidden tools (ForbiddenTools: web_fetch, web_search)"
        );
        // Codex holds its agent to forbidden tools and the network, not to
        // an allowlist.
        assert_eq!(
            unenforced_restriction(&codex, &model, &role("implementer")),
            None
        );
        let allowlist = AgentContract {
            allowed_tools: Some(vec!["read_file".to_string()]),
            governance: vec![GovernanceRule::ForbiddenTools(vec!["bash".to_string()])],
            ..unrestricted()
        };
        assert_eq!(
            unenforced_restriction(&codex, &model, &allowlist),
            Some(Unenforced {
                restriction: ContractRestriction::ToolAllowlist(vec!["read_file".to_string()]),
                searching_model: None,
            })
        );
    }

    /// Which models search the web on the provider's side: Perplexity's
    /// models but an embedding one, Sonar on any provider, OpenAI's search
    /// models and OpenRouter's `:online` variants. Their agents are held to
    /// no network ban whatever their adapter holds them to, so the network
    /// is the restriction a refusal names, with the model; the researcher
    /// takes them, and any other model takes any role (gap-1149ce).
    #[test]
    fn a_model_that_searches_the_web_is_held_to_no_network_ban() {
        let provider = |kind| ProviderConfig {
            kind,
            ..ProviderConfig::default()
        };
        let model = |slug: &str| ModelProfile {
            slug: slug.to_string(),
            ..ModelProfile::default()
        };
        let perplexity = provider(ProviderKind::PerplexityApi);
        let compat = provider(ProviderKind::OpenAiCompat);
        let searching = [
            (&perplexity, model("sonar")),
            (&perplexity, model("sonar-deep-research")),
            // Every Perplexity chat model searches, whatever its name.
            (&perplexity, model("r2-research")),
            (&compat, model("perplexity/sonar-pro")),
            (&compat, model("sonar-reasoning-pro")),
            (&compat, model("gpt-4o-mini-search-preview")),
            (&compat, model("openai/gpt-5-search-api")),
            (&compat, model("openai/gpt-5.4:online")),
            (
                &compat,
                ModelProfile {
                    supports_search: true,
                    ..model("web-model")
                },
            ),
        ];
        let plain = [
            (
                &perplexity,
                ModelProfile {
                    is_embedding_model: true,
                    ..model("sonar-embeddings")
                },
            ),
            (&compat, model("gpt-5.4-mini")),
            (&compat, model("deepseek/deepseek-v4")),
            // Grounding is the Gemini adapter's to switch off.
            (
                &provider(ProviderKind::GeminiApi),
                ModelProfile {
                    supports_grounding: true,
                    ..model("gemini-3-flash-preview")
                },
            ),
        ];
        for (provider, model) in &searching {
            assert!(searches_the_web(provider, model), "{}", model.slug);
            let unenforced = unenforced_restriction(provider, model, &role("auto-fixer"))
                .expect("a searching model is held to no network ban");
            assert_eq!(unenforced.restriction, ContractRestriction::NoNetwork);
            assert_eq!(
                unenforced.describe("auto-fixer"),
                format!(
                    "the `auto-fixer` contract's network ban (the network is the researcher's \
                     alone), which model `{}` breaks by searching the web on the provider's side",
                    model.slug
                )
            );
            assert_eq!(
                unenforced_restriction(provider, model, &role("researcher")),
                None,
                "{}",
                model.slug
            );
        }
        for (provider, model) in &plain {
            assert!(!searches_the_web(provider, model), "{}", model.slug);
            assert_eq!(
                unenforced_restriction(provider, model, &role("auto-fixer")),
                None,
                "{}",
                model.slug
            );
        }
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

    /// A model that searches the web on its provider's side puts whatever
    /// role it runs on the network, which is the researcher's alone
    /// (gap-1149ce). The factory refuses a Perplexity model, and Sonar on
    /// another provider, under a contract that keeps its role off the
    /// network, naming the role, the provider and the model; it builds both
    /// for the researcher.
    #[test]
    fn the_factory_refuses_a_model_that_searches_the_web_for_a_role_kept_off_the_network() {
        use roko_core::config::schema::{ModelProfile, RokoConfig};

        let workspace = tempfile::tempdir().expect("tempdir");
        let mut config = RokoConfig::default();
        config.providers.clear();
        config.models.clear();
        for (id, kind, base_url) in [
            (
                "perplexity",
                ProviderKind::PerplexityApi,
                "https://api.perplexity.ai",
            ),
            (
                "openrouter",
                ProviderKind::OpenAiCompat,
                "https://openrouter.ai/api/v1",
            ),
        ] {
            config.providers.insert(
                id.to_string(),
                ProviderConfig {
                    kind,
                    base_url: Some(base_url.to_string()),
                    // `PATH` is always set, standing in for the provider's key.
                    api_key_env: Some("PATH".to_string()),
                    ..ProviderConfig::default()
                },
            );
        }
        for (key, provider, slug) in [
            ("sonar-pro", "perplexity", "sonar-pro"),
            ("openrouter-sonar", "openrouter", "perplexity/sonar-pro"),
        ] {
            config.models.insert(
                key.to_string(),
                ModelProfile {
                    provider: provider.to_string(),
                    slug: slug.to_string(),
                    supports_tools: true,
                    ..ModelProfile::default()
                },
            );
        }
        let options = |contract: AgentContract| AgentOptions {
            name: "search-check".to_string(),
            immune_root: Some(workspace.path().to_path_buf()),
            agent_contract: Some(contract),
            ..AgentOptions::default()
        };
        for (model, kind, slug) in [
            ("sonar-pro", ProviderKind::PerplexityApi, "sonar-pro"),
            (
                "openrouter-sonar",
                ProviderKind::OpenAiCompat,
                "perplexity/sonar-pro",
            ),
        ] {
            for role_name in ["implementer", "strategist", "auto-fixer"] {
                let refused =
                    super::super::create_agent_for_model(&config, model, options(role(role_name)));
                let error = match refused {
                    Err(error @ AgentCreationError::ContractUnenforceable { .. }) => error,
                    other => panic!("{model} ran as {role_name}: {:?}", other.err()),
                };
                assert!(
                    matches!(
                        &error,
                        AgentCreationError::ContractUnenforceable {
                            provider,
                            role,
                            restriction: ContractRestriction::NoNetwork,
                            ..
                        } if *provider == kind && role == role_name
                    ),
                    "{error}"
                );
                let message = error.to_string();
                for named in [
                    format!("{kind:?}"),
                    format!("the `{role_name}` contract's network ban"),
                    format!("model `{slug}` breaks by searching the web on the provider's side"),
                ] {
                    assert!(message.contains(&named), "{message}");
                }
            }
            let built =
                super::super::create_agent_for_model(&config, model, options(role("researcher")));
            assert!(built.is_ok(), "{model}: {:?}", built.err());
        }
    }
}
