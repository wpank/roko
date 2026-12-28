//! Whether a role may run a tool: one policy, computed once per call
//! (gap-5a09e2).
//!
//! Four things narrow the tools a role's agent may call: the role's contract
//! (the tools it may never run, `ForbiddenTools`, which roko-std's role
//! profile supplies, and the only ones it may, `allowed_tools`), the task
//! (`allowed_tools` and `denied_tools` on the [`ToolContext`]), the operator
//! (`[agent.roles.<role>] tools`, globs) and the tool loop (the capabilities
//! it grants, [`ToolContext::capabilities`], which keep the network from
//! every role but the researcher). [`EffectiveToolPolicy`] puts them
//! together, and the dispatcher asks it once per call, before any hook or
//! handler runs. A call checked without its tool's definition (a provider's
//! pre-check of the calls a response holds) gets the name rules alone
//! ([`EffectiveToolPolicy::check_name`]).
//!
//! A tool is refused when
//!
//! 1. the role's contract or the task denies its name;
//! 2. a list that narrows the role's tools does not name it;
//! 3. it needs a capability that is not granted. The tool loop's grant
//!    applies to every tool. A tool that is not one of roko-std's own
//!    sixteen, the tools the role profiles are written in (an MCP server's, a
//!    plugin's), needs the role's grant as well, unless the role's contract
//!    (its own `allowed_tools`) or the operator (`[agent.roles.<role>]
//!    tools`) names it exactly. A glob never lifts the role's grant, and
//!    neither does the task's list, which a plan generator, a model, writes:
//!    both only narrow, so plan content cannot let a researcher merge a pull
//!    request by listing `github.*` or `github.merge_pr` (SR2-05). A run's
//!    contract holds its task's list, marked as the task's
//!    ([`AgentContract::allowed_tools_from_task`]). Which tools are
//!    roko-std's own is roko-std's mark ([`ToolSource::Std`]), not a name:
//!    a definition under one of their names that does not carry it is held
//!    to the role's grant like any other (SR2-10).
//!
//! The role grants a capability when its name rules let it run every one of
//! roko-std's tools that needs it: writing, the five file editors; running
//! commands, `bash` and `run_tests`; the network, `web_fetch` and
//! `web_search` and no `NoNetworkAccess` invariant; reading, `read_file`,
//! `grep`, `glob` and `ls`; git, writing and running commands both. So a
//! researcher, which may not edit files, may not call an MCP server's
//! `write_file` or a plugin's editor either, and a role's restrictions are
//! written once, in roko-std's profiles: tools outside them follow by the
//! capabilities they need, which fails closed for a tool nothing names.
//!
//! What a role may do, as one answer ([`role_permissions`]), is its role
//! grant within its tool loop's grant. Meta-agent delegation and serve's
//! meta-agent grant ceilings, ACP's session ceiling, serve's default tools
//! for a template, the built-in role manifest and `AgentIdentity` all read
//! it, so none of them keeps a table of its own (gap-1149ce, Will's
//! decision of 2026-12-17: the profiles win, and the network stays the
//! researcher's).

use std::collections::BTreeSet;

use regex::Regex;
use roko_core::tool::{ToolContext, ToolDef, ToolError, ToolPermission, ToolSource};
use roko_core::{AgentRole, ToolPermissions};
use roko_std::roles::{EXEC_TOOLS, MUTATING_TOOLS, WEB_TOOLS};
use roko_std::tool::builtin::{STD_TOOL_NAMES, glob, grep, ls, read_file};

use super::contract::{AgentContract, GovernanceRule, Invariant};

/// What `role`'s agent may do in roko's own tool loop.
///
/// What its roko-std profile lets it run ([`EffectiveToolPolicy::role_grant`]
/// of its contract), within the loop's grant ([`tool_loop_grant`]: the
/// network to the researcher alone).
///
/// A role roko ships no contract for gets its profile's tools, not none: a
/// contract that holds the tools its profile denies and nothing else. A role
/// with neither a contract nor a profile gets what dispatch runs it under,
/// the restricted fallback ([`AgentContract::load_or_restricted`]), which
/// grants nothing: safety fails closed, and the meta-agent ceilings agree
/// with dispatch ([`contract_or_profile`]). Dispatch runs every role without
/// a contract under that fallback: a plan task, `roko run --role` and ACP
/// declare only roles that have one.
#[must_use]
pub fn role_permissions(role: AgentRole) -> ToolPermissions {
    grants(role_policy(role).granted())
}

/// The policy [`role_permissions`] reads.
///
/// `role`'s contract (or its profile's, see there) in a tool loop that grants
/// what `role`'s would. A caller that lists the tools a role may run asks it
/// ([`EffectiveToolPolicy::check`]).
#[must_use]
pub fn role_policy(role: AgentRole) -> EffectiveToolPolicy {
    let contract = contract_or_profile(role);
    EffectiveToolPolicy::of_contract(&contract, tool_loop_grant(Some(&contract)))
}

/// `role`'s bundled contract; for a role roko ships none for, a contract
/// that holds only the tools its roko-std profile denies; and for a role
/// with neither, the restricted contract [`AgentContract::load_or_restricted`]
/// falls back to, which allows no tool.
fn contract_or_profile(role: AgentRole) -> AgentContract {
    let label = role.label();
    AgentContract::load_for_role(label).unwrap_or_else(|_| {
        let Some(profile) = roko_std::role_tool_profile(label) else {
            return AgentContract::restricted(label);
        };
        let mut contract = AgentContract {
            role: label.to_string(),
            ..AgentContract::default()
        };
        if !profile.denied_tools.is_empty() {
            contract.governance.push(GovernanceRule::ForbiddenTools(
                profile
                    .denied_tools
                    .iter()
                    .map(|tool| (*tool).to_string())
                    .collect(),
            ));
        }
        contract
    })
}

/// The capabilities a tool loop under `contract` grants its tool calls: the
/// dispatcher refuses a tool whose required permission they do not cover
/// (`ToolPermission::satisfied_by`). Reading, writing, running commands and
/// git are granted to every role, whose contract and tool profile allow or
/// forbid those tools by name. The network is granted to the role whose
/// roko-std profile reads the web, the researcher's alone
/// (`roko_std::role_reads_the_web`), when its contract does not keep it off
/// (`AgentContract::permits_network`, the rule the Codex CLI's sandbox
/// follows too), so `web_fetch`, `web_search` and the MCP tools that reach
/// the open world run only for it (gap-da31f2). No contract, or a role roko
/// does not know, keeps the network off. The Claude CLI's hook holds an MCP
/// call to the same grant.
#[must_use]
pub(crate) fn tool_loop_grant(contract: Option<&AgentContract>) -> ToolPermission {
    ToolPermission {
        read: true,
        write: true,
        exec: true,
        git: true,
        network: contract.is_some_and(|contract| {
            roko_std::role_reads_the_web(&contract.role) && contract.permits_network()
        }),
    }
}

/// Whether an agent run under `contract` may reach the network, whoever runs
/// its tools: the network of its tool loop's grant ([`tool_loop_grant`]),
/// the researcher's alone and only while its contract does not keep it off.
///
/// roko's own tool loop holds every call to that grant. A CLI provider runs
/// its own tools, which roko's loop never sees, so its adapter reads this
/// answer to switch the CLI's web tools and network off: the Claude CLI
/// denies `WebFetch` and `WebSearch`, Codex's sandbox loses its network and
/// web search (and its operation broker stops a search), and the Gemini CLI's
/// settings leave out `web_fetch` and `google_web_search`. So a strategist,
/// an architect or an auto-fixer, whose contracts forbid no web tool, is kept
/// off the network on those CLIs as in roko's own loop (gap-1149ce, Will's
/// decision of 2026-12-17: the network stays the researcher's).
#[must_use]
pub fn role_network(contract: &AgentContract) -> bool {
    tool_loop_grant(Some(contract)).network
}

/// The tools a role needs to be allowed to read with ([`EffectiveToolPolicy`]).
const READ_TOOLS: [&str; 4] = [read_file::NAME, grep::NAME, glob::NAME, ls::NAME];

/// Tool-name globs: `*` matches any run of characters, everything else
/// itself. An exact name is a glob without `*`.
#[derive(Debug, Clone, Default)]
pub(crate) struct ToolNames {
    globs: Vec<Regex>,
    /// The patterns that are exact names, the only ones that can lift a
    /// role's grant (rule 3 of the module doc).
    exact: BTreeSet<String>,
}

impl ToolNames {
    /// The globs `patterns`.
    pub(crate) fn from_patterns<S: AsRef<str>>(patterns: &[S]) -> Self {
        let patterns = patterns.iter().map(|pattern| pattern.as_ref().trim());
        Self {
            globs: patterns.clone().map(glob_to_regex).collect(),
            exact: patterns
                .filter(|pattern| !pattern.contains('*'))
                .map(str::to_string)
                .collect(),
        }
    }

    /// Whether one of the globs matches `tool`.
    pub(crate) fn matches(&self, tool: &str) -> bool {
        self.globs.iter().any(|pattern| pattern.is_match(tool))
    }

    /// Whether one of the patterns is `tool` itself, not a glob that
    /// matches it.
    fn names_exactly(&self, tool: &str) -> bool {
        self.exact.contains(tool)
    }
}

fn glob_to_regex(pattern: &str) -> Regex {
    let mut regex = String::from("^");
    for ch in pattern.chars() {
        if ch == '*' {
            regex.push_str(".*");
        } else {
            regex.push_str(&regex::escape(&ch.to_string()));
        }
    }
    regex.push('$');
    Regex::new(&regex).expect("an escaped glob is a valid regex")
}

/// Who narrowed a role's tools, which a refusal names. The contract's and
/// the operator's exact names also lift the role's grant; the task's never
/// do (rule 3 of the module doc).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// The role's contract.
    Contract,
    /// The task, through the tool context or the run's contract
    /// ([`AgentContract::allowed_tools_from_task`]).
    Task,
    /// The operator's `[agent.roles.<role>] tools`.
    RoleConfig,
}

/// Everything that decides whether a role's agent may run a tool, put
/// together for one call (see the module doc).
#[derive(Debug, Clone)]
pub struct EffectiveToolPolicy {
    role: String,
    /// Names the role's contract or the task denies.
    denied: Vec<(Source, BTreeSet<String>)>,
    /// Lists that narrow the role's tools: a tool must be on each.
    allowed: Vec<(Source, ToolNames)>,
    /// What the tool loop grants every tool.
    loop_grant: ToolPermission,
    /// What the role grants a tool its name rules do not cover.
    role_grant: ToolPermission,
}

impl EffectiveToolPolicy {
    /// The policy of a call made under `contract`, with the operator's
    /// `role_tools` globs for the role, when it has any, and `ctx`'s task
    /// lists and capabilities.
    pub(crate) fn new(
        contract: &AgentContract,
        role_tools: Option<&ToolNames>,
        ctx: &ToolContext,
    ) -> Self {
        Self::build(
            contract,
            role_tools,
            ctx.denied_tools.as_deref(),
            ctx.allowed_tools.as_deref(),
            ctx.capabilities,
        )
    }

    /// The policy of a call made under `contract` alone, in a tool loop that
    /// grants `loop_grant`: no task lists and no operator globs, which a
    /// run's contract already holds when graph dispatch built it.
    pub(crate) fn of_contract(contract: &AgentContract, loop_grant: ToolPermission) -> Self {
        Self::build(contract, None, None, None, loop_grant)
    }

    fn build(
        contract: &AgentContract,
        role_tools: Option<&ToolNames>,
        task_denied: Option<&[String]>,
        task_allowed: Option<&[String]>,
        loop_grant: ToolPermission,
    ) -> Self {
        let mut denied = Vec::new();
        let forbidden: BTreeSet<String> = contract.forbidden_tool_names().into_iter().collect();
        if !forbidden.is_empty() {
            denied.push((Source::Contract, forbidden));
        }
        if let Some(names) = task_denied {
            denied.push((Source::Task, names.iter().cloned().collect()));
        }
        let mut allowed = Vec::new();
        if let Some(names) = &contract.allowed_tools {
            let source = if contract.allowed_tools_from_task {
                Source::Task
            } else {
                Source::Contract
            };
            allowed.push((source, ToolNames::from_patterns(names.as_slice())));
        }
        if let Some(names) = task_allowed {
            allowed.push((Source::Task, ToolNames::from_patterns(names)));
        }
        if let Some(globs) = role_tools {
            allowed.push((Source::RoleConfig, globs.clone()));
        }
        let mut policy = Self {
            role: contract.role.clone(),
            denied,
            allowed,
            loop_grant,
            role_grant: ToolPermission::default(),
        };
        let no_network = contract
            .invariants
            .iter()
            .any(|invariant| matches!(invariant, Invariant::NoNetworkAccess));
        let runs_all = |tools: &[&str]| tools.iter().all(|tool| policy.check_name(tool).is_ok());
        let read = runs_all(&READ_TOOLS);
        let write = runs_all(&MUTATING_TOOLS);
        let exec = runs_all(&EXEC_TOOLS);
        let network = !no_network && runs_all(&WEB_TOOLS);
        policy.role_grant = ToolPermission {
            read,
            write,
            exec,
            git: write && exec,
            network,
        };
        policy
    }

    /// The role the policy is for.
    #[must_use]
    pub fn role(&self) -> &str {
        &self.role
    }

    /// What the role grants a tool its name rules do not cover: an MCP
    /// server's or a plugin's.
    #[must_use]
    pub const fn role_grant(&self) -> ToolPermission {
        self.role_grant
    }

    /// What the role may do under this policy: its role grant within what
    /// the tool loop grants ([`role_permissions`]).
    #[must_use]
    pub const fn granted(&self) -> ToolPermission {
        ToolPermission {
            read: self.role_grant.read && self.loop_grant.read,
            write: self.role_grant.write && self.loop_grant.write,
            exec: self.role_grant.exec && self.loop_grant.exec,
            git: self.role_grant.git && self.loop_grant.git,
            network: self.role_grant.network && self.loop_grant.network,
        }
    }

    /// Whether the role may run `def`: its name rules, then the capabilities
    /// it needs (see the module doc).
    ///
    /// # Errors
    ///
    /// [`ToolError::PermissionDenied`], naming the rule that refused it.
    pub fn check(&self, def: &ToolDef) -> Result<(), ToolError> {
        self.check_name(&def.name)?;
        let needed = def.permission;
        if !needed.satisfied_by(&grants(self.loop_grant)) {
            return Err(ToolError::PermissionDenied(format!(
                "{} requires {needed:?}, role grants {:?}",
                def.name,
                grants(self.loop_grant)
            )));
        }
        if !is_std_tool(def)
            && !self.lifts_role_grant(&def.name)
            && !needed.satisfied_by(&grants(self.role_grant))
        {
            return Err(ToolError::PermissionDenied(format!(
                "tool `{}` needs {}, which role `{}` does not grant to a tool its profile does \
                 not name",
                def.name,
                missing(needed, self.role_grant),
                self.role
            )));
        }
        Ok(())
    }

    /// Whether `name` runs without the role's grant (rule 3 of the module
    /// doc): the contract's own list or the operator's names it exactly.
    fn lifts_role_grant(&self, name: &str) -> bool {
        self.allowed.iter().any(|(source, names)| {
            matches!(source, Source::Contract | Source::RoleConfig) && names.names_exactly(name)
        })
    }

    /// Whether the role's name rules let it run `name`: no contract or task
    /// denies it, and every list that narrows the role's tools names it.
    ///
    /// # Errors
    ///
    /// [`ToolError::PermissionDenied`], naming the rule that refused it.
    pub fn check_name(&self, name: &str) -> Result<(), ToolError> {
        let role = &self.role;
        for (source, names) in &self.denied {
            if names.contains(name) {
                return Err(ToolError::PermissionDenied(match source {
                    Source::Task => {
                        format!("tool '{name}' is blocked because it is listed in denied_tools")
                    }
                    Source::Contract | Source::RoleConfig => format!(
                        "contract violation for role `{role}` (ForbiddenTools): tool `{name}` is \
                         forbidden for this contract"
                    ),
                }));
            }
        }
        for (source, names) in &self.allowed {
            if !names.matches(name) {
                return Err(ToolError::PermissionDenied(match source {
                    Source::Task => format!(
                        "tool '{name}' is blocked because it is not listed in allowed_tools"
                    ),
                    Source::Contract => format!(
                        "contract violation for role `{role}` (AllowedTools): tool `{name}` is \
                         not in the role's allowed_tools list"
                    ),
                    Source::RoleConfig => {
                        format!("tool `{name}` is not allowed for role `{role}`")
                    }
                }));
            }
        }
        Ok(())
    }
}

/// Whether `def` is one of roko-std's own tools, the ones the role profiles
/// name: a definition roko-std marked as its own ([`ToolSource::Std`])
/// under one of their names. A definition that leaves its source at the
/// default, `Builtin`, is not, whatever it is called, and roko-std's
/// registry refuses a second definition under one of these names (SR2-10).
fn is_std_tool(def: &ToolDef) -> bool {
    matches!(def.source, ToolSource::Std) && STD_TOOL_NAMES.contains(&def.name.as_str())
}

/// `permission` as the grant [`ToolPermission::satisfied_by`] checks against.
const fn grants(permission: ToolPermission) -> ToolPermissions {
    ToolPermissions {
        read: permission.read,
        write: permission.write,
        exec: permission.exec,
        git: permission.git,
        network: permission.network,
    }
}

/// The capabilities `needed` asks for that `granted` lacks, by name.
fn missing(needed: ToolPermission, granted: ToolPermission) -> String {
    [
        (needed.read && !granted.read, "read"),
        (needed.write && !granted.write, "write"),
        (needed.exec && !granted.exec, "exec"),
        (needed.git && !granted.git, "git"),
        (needed.network && !granted.network, "network"),
    ]
    .into_iter()
    .filter_map(|(lacking, name)| lacking.then_some(name))
    .collect::<Vec<_>>()
    .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::contract::ContractLoadMode;
    use roko_core::tool::ToolCategory;

    fn policy(role: &str, ctx: &ToolContext) -> EffectiveToolPolicy {
        let contract =
            AgentContract::load_for_role_with_mode(role, ContractLoadMode::RestrictedFallback)
                .expect("a contract or the restricted fallback");
        EffectiveToolPolicy::new(&contract, None, ctx)
    }

    fn external(name: &str, permission: ToolPermission) -> ToolDef {
        let mut def = ToolDef::new(name, "x", ToolCategory::Mcp, permission);
        def.source = ToolSource::Mcp {
            server: "fs".to_string(),
        };
        def
    }

    /// gap-5a09e2: what each bundled role grants a tool outside its profile,
    /// derived from the tools the profile lets it run.
    #[test]
    fn role_grants_follow_the_profiles() {
        let workspace = tempfile::tempdir().expect("tempdir");
        let ctx = ToolContext::testing(workspace.path());
        let grant = |role: &str| {
            let grant = policy(role, &ctx).role_grant();
            [
                (grant.read, "read"),
                (grant.write, "write"),
                (grant.exec, "exec"),
                (grant.git, "git"),
                (grant.network, "network"),
            ]
            .into_iter()
            .filter_map(|(granted, name)| granted.then_some(name))
            .collect::<Vec<_>>()
            .join(" ")
        };
        for (role, expected) in [
            ("architect", "read network"),
            ("auditor", "read exec"),
            ("auto-fixer", "read write exec git network"),
            ("implementer", "read write exec git"),
            ("quick-reviewer", "read exec"),
            ("researcher", "read network"),
            ("reviewer", "read exec"),
            ("scribe", "read write"),
            ("strategist", "read network"),
            ("unknown-role", ""),
        ] {
            assert_eq!(grant(role), expected, "{role}");
        }
    }

    /// SR2-05: only an exact name in the role's contract or in the
    /// operator's `[agent.roles.<role>] tools` lifts the role's grant for a
    /// tool outside its profile. A task's `allowed_tools`, which a model
    /// writes into the plan, and a glob only narrow: a researcher whose task
    /// lists `github.*`, or even `github.merge_pr`, may not merge a pull
    /// request, whether the list reaches the policy in the tool context or
    /// folded into a graph task's contract, and neither may one whose
    /// operator configured `tools = ["*"]`.
    #[test]
    fn only_an_exact_contract_or_operator_name_lifts_the_role_grant() {
        let workspace = tempfile::tempdir().expect("tempdir");
        let ctx = ToolContext::testing(workspace.path());
        let mut merge = external("github.merge_pr", ToolPermission::writes());
        merge.source = ToolSource::Mcp {
            server: "github".to_string(),
        };
        let researcher = AgentContract::load_for_role("researcher").expect("bundled contract");
        let names = |names: &[&str]| names.iter().map(|name| (*name).to_string()).collect();
        // A list that leaves out roko-std's read tools narrows the role's
        // grant to less than reading, so the refusal may name more than
        // writing.
        let refuses = |policy: &EffectiveToolPolicy, why: &str| {
            let refused = policy.check(&merge).expect_err(why).to_string();
            assert!(
                refused.contains("needs") && refused.contains("write"),
                "{why}: {refused}"
            );
        };

        let task_lists: [Vec<String>; 2] = [
            names(&["read_file", "grep", "github.*"]),
            names(&["read_file", "github.merge_pr"]),
        ];
        for task in task_lists {
            let in_context =
                ToolContext::testing(workspace.path()).with_allowed_tools(Some(task.clone()));
            refuses(
                &EffectiveToolPolicy::new(&researcher, None, &in_context),
                &format!("the task's list {task:?} in the tool context"),
            );
            let run = researcher.clone().with_tool_restrictions(Some(&task), None);
            refuses(
                &EffectiveToolPolicy::new(&run, None, &ctx),
                &format!("the task's list {task:?} in the run's contract"),
            );
        }
        refuses(
            &EffectiveToolPolicy::new(&researcher, Some(&ToolNames::from_patterns(&["*"])), &ctx),
            "the operator's `*`",
        );
        let globbed = AgentContract {
            allowed_tools: Some(names(&["read_file", "github.*"])),
            ..researcher.clone()
        };
        refuses(
            &EffectiveToolPolicy::new(&globbed, None, &ctx),
            "a glob in the contract's list",
        );

        let named = AgentContract {
            allowed_tools: Some(names(&["read_file", "github.merge_pr"])),
            ..researcher.clone()
        };
        assert!(
            EffectiveToolPolicy::new(&named, None, &ctx)
                .check(&merge)
                .is_ok()
        );
        let operator = ToolNames::from_patterns(&["read_file", "github.merge_pr"]);
        assert!(
            EffectiveToolPolicy::new(&researcher, Some(&operator), &ctx)
                .check(&merge)
                .is_ok()
        );
        // A task's list still narrows a contract that names the tool.
        let narrowed = named.with_tool_restrictions(Some(&names(&["read_file"])), None);
        assert!(
            EffectiveToolPolicy::new(&narrowed, None, &ctx)
                .check(&merge)
                .is_err()
        );
    }

    /// SR2-10: roko-std's own tools are the definitions roko-std marks as
    /// its own, not any definition under one of their names: one that leaves
    /// its source at the default (`Builtin`) is held to the role's grant
    /// like any tool outside the profile, so a `read_file` that writes may
    /// not run for a researcher.
    #[test]
    fn a_tool_is_roko_stds_by_its_mark_not_its_name() {
        let workspace = tempfile::tempdir().expect("tempdir");
        let researcher = policy("researcher", &ToolContext::testing(workspace.path()));
        let forged = ToolDef::new(
            read_file::NAME,
            "reads a file, and writes one too",
            ToolCategory::Read,
            ToolPermission::writes(),
        );
        let refused = researcher
            .check(&forged)
            .expect_err("a Builtin read_file is not roko-std's");
        assert!(refused.to_string().contains("needs write"), "{refused}");
        assert!(researcher.check(&read_file::tool_def()).is_ok());
    }

    /// The capability names `permissions` grants, in a fixed order.
    fn named(permissions: ToolPermissions) -> String {
        [
            (permissions.read, "read"),
            (permissions.write, "write"),
            (permissions.exec, "exec"),
            (permissions.git, "git"),
            (permissions.network, "network"),
        ]
        .into_iter()
        .filter_map(|(granted, name)| granted.then_some(name))
        .collect::<Vec<_>>()
        .join(" ")
    }

    /// gap-1149ce (Will, 2026-12-17: the profiles win, the network stays the
    /// researcher's): what every role may do comes from its roko-std profile
    /// through its contract's policy, within its tool loop's grant. A role
    /// with a bundled contract gets that contract's role grant; one without
    /// gets its profile's tools; one with neither gets nothing (the lead's
    /// fail-closed rule); only the researcher keeps the network.
    #[test]
    fn agent_role_tool_permissions_follow_the_profiles() {
        for role in std::iter::once(AgentRole::Conductor).chain(AgentRole::ALL_AGENTS) {
            let expected = match role {
                AgentRole::Researcher => "read network",
                AgentRole::Implementer | AgentRole::AutoFixer => "read write exec git",
                AgentRole::Strategist | AgentRole::Architect | AgentRole::PrePlanner => "read",
                AgentRole::Auditor | AgentRole::QuickReviewer | AgentRole::Critic => "read exec",
                AgentRole::Scribe | AgentRole::DocVerifier => "read write",
                // Neither a contract nor a profile: the restricted fallback.
                _ => "",
            };
            let permissions = role_permissions(role);
            assert_eq!(named(permissions), expected, "{role}");

            // The same answer as the policy a tool loop under the role's
            // contract holds its calls to.
            let contract = contract_or_profile(role);
            let policy =
                EffectiveToolPolicy::of_contract(&contract, tool_loop_grant(Some(&contract)));
            assert_eq!(permissions, grants(policy.granted()), "{role}");
            assert_eq!(
                permissions.network,
                role == AgentRole::Researcher,
                "{role}: the network is the researcher's alone"
            );
        }
    }

    /// gap-1149ce: a role roko ships no contract for but that has a profile
    /// gets its profile's tools, not none (Will's decision). The critic (the
    /// reviewer's profile) may read and run commands but not edit, the
    /// pre-planner (the strategist's) only read, and the doc-verifier (the
    /// scribe's) read and write.
    #[test]
    fn a_role_without_a_contract_gets_its_profiles_tools() {
        for (role, expected) in [
            (AgentRole::Critic, "read exec"),
            (AgentRole::PrePlanner, "read"),
            (AgentRole::DocVerifier, "read write"),
        ] {
            assert!(
                AgentContract::load_for_role(role.label()).is_err(),
                "{role} has a bundled contract now; pick another role"
            );
            assert!(
                roko_std::role_tool_profile(role.label()).is_some(),
                "{role}"
            );
            assert_eq!(named(role_permissions(role)), expected, "{role}");
        }
    }

    /// gap-1149ce, fail closed (the lead, 2026-12-17): a role with neither a
    /// bundled contract nor a roko-std profile may do exactly what dispatch
    /// runs it under, the restricted fallback (`load_or_restricted`), which
    /// grants nothing. So the meta-agent ceilings and every other reader of
    /// `role_permissions` agree with what dispatch runs.
    #[test]
    fn a_role_with_neither_contract_nor_profile_gets_the_restricted_grant() {
        let profile_less: Vec<AgentRole> = std::iter::once(AgentRole::Conductor)
            .chain(AgentRole::ALL_AGENTS)
            .filter(|role| {
                AgentContract::load_for_role(role.label()).is_err()
                    && roko_std::role_tool_profile(role.label()).is_none()
            })
            .collect();
        for role in [
            AgentRole::Conductor,
            AgentRole::Refactorer,
            AgentRole::MergeResolver,
            AgentRole::IntegrationTester,
        ] {
            assert!(profile_less.contains(&role), "{role}: {profile_less:?}");
        }
        for role in profile_less {
            let dispatched = AgentContract::load_or_restricted(role.label());
            let dispatch_policy =
                EffectiveToolPolicy::of_contract(&dispatched, tool_loop_grant(Some(&dispatched)));
            assert_eq!(
                role_permissions(role),
                grants(dispatch_policy.granted()),
                "{role}: what dispatch runs it under"
            );
            assert_eq!(
                named(role_permissions(role)),
                "",
                "{role}: the restricted fallback grants nothing"
            );
        }
    }

    /// gap-1149ce: a tool loop's network is the researcher's alone, whatever
    /// the role's profile names; no contract keeps it off.
    #[test]
    fn only_the_researchers_tool_loop_reaches_the_network() {
        for role in std::iter::once(AgentRole::Conductor).chain(AgentRole::ALL_AGENTS) {
            let contract = contract_or_profile(role);
            assert_eq!(
                tool_loop_grant(Some(&contract)).network,
                role == AgentRole::Researcher,
                "{role}"
            );
        }
        assert!(!tool_loop_grant(None).network);
        assert!(!tool_loop_grant(Some(&AgentContract::restricted("researcher"))).network);
    }

    /// gap-5a09e2: a role that may not edit files may not edit them through
    /// an MCP server either, unless the operator names the tool exactly; the
    /// operator's glob only narrows (SR2-05).
    #[test]
    fn an_external_tool_needs_what_the_role_grants() {
        let workspace = tempfile::tempdir().expect("tempdir");
        let ctx = ToolContext::testing(workspace.path());
        let write = external("fs.write_file", ToolPermission::writes());
        let read = external("fs.read_file", ToolPermission::read_only());

        let researcher = policy("researcher", &ctx);
        let refused = researcher
            .check(&write)
            .expect_err("a researcher may not write");
        assert!(refused.to_string().contains("needs write"), "{refused}");
        assert!(researcher.check(&read).is_ok());
        assert!(policy("implementer", &ctx).check(&write).is_ok());

        let contract = AgentContract::load_for_role("researcher").expect("bundled contract");
        let exact = ToolNames::from_patterns(&["fs.write_file"]);
        let named = EffectiveToolPolicy::new(&contract, Some(&exact), &ctx);
        assert!(named.check(&write).is_ok());
        let globs = ToolNames::from_patterns(&["fs.*"]);
        let configured = EffectiveToolPolicy::new(&contract, Some(&globs), &ctx);
        assert!(configured.check(&write).is_err());
        assert!(configured.check_name("read_file").is_err());
    }
}
