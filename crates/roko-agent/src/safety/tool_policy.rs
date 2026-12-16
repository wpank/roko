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
//!    plugin's), needs the role's grant as well, unless a list in 2 names it.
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

use std::collections::BTreeSet;

use regex::Regex;
use roko_core::ToolPermissions;
use roko_core::tool::{ToolContext, ToolDef, ToolError, ToolPermission, ToolSource};
use roko_std::roles::{EXEC_TOOLS, MUTATING_TOOLS, WEB_TOOLS};
use roko_std::tool::builtin::{STD_TOOL_NAMES, glob, grep, ls, read_file};

use super::contract::{AgentContract, Invariant};

/// The tools a role needs to be allowed to read with ([`EffectiveToolPolicy`]).
const READ_TOOLS: [&str; 4] = [read_file::NAME, grep::NAME, glob::NAME, ls::NAME];

/// Tool-name globs: `*` matches any run of characters, everything else
/// itself. An exact name is a glob without `*`.
#[derive(Debug, Clone, Default)]
pub(crate) struct ToolNames(Vec<Regex>);

impl ToolNames {
    /// The globs `patterns`.
    pub(crate) fn from_patterns<S: AsRef<str>>(patterns: &[S]) -> Self {
        Self(
            patterns
                .iter()
                .map(|pattern| glob_to_regex(pattern.as_ref().trim()))
                .collect(),
        )
    }

    /// Whether one of the globs matches `tool`.
    pub(crate) fn matches(&self, tool: &str) -> bool {
        self.0.iter().any(|pattern| pattern.is_match(tool))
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

/// Who narrowed a role's tools, which a refusal names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// The role's contract.
    Contract,
    /// The task, through the tool context.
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
            allowed.push((Source::Contract, ToolNames::from_patterns(names.as_slice())));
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
        let named = !self.allowed.is_empty();
        if !is_std_tool(def) && !named && !needed.satisfied_by(&grants(self.role_grant)) {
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
/// name.
fn is_std_tool(def: &ToolDef) -> bool {
    matches!(def.source, ToolSource::Builtin) && STD_TOOL_NAMES.contains(&def.name.as_str())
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

    /// gap-5a09e2: a role that may not edit files may not edit them through
    /// an MCP server either, and a list that names a tool grants it.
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

        let named = ToolContext::testing(workspace.path())
            .with_allowed_tools(Some(vec!["fs.write_file".to_string()]));
        assert!(policy("researcher", &named).check(&write).is_ok());
        let globs = ToolNames::from_patterns(&["fs.*"]);
        let contract = AgentContract::load_for_role("researcher").expect("bundled contract");
        let configured = EffectiveToolPolicy::new(&contract, Some(&globs), &ctx);
        assert!(configured.check(&write).is_ok());
        assert!(configured.check_name("read_file").is_err());
    }
}
