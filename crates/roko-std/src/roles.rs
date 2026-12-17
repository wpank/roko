//! Role-based tool profiles.
//!
//! These profiles define the canonical tool-name allow/deny sets used by
//! higher-level orchestration code when constructing per-role tool menus
//! (the task parser's role defaults, the Claude CLI tool menu, graph
//! dispatch). The names are the internal `snake_case` tool identifiers from
//! `roko-std`'s built-in registry.
//!
//! These profiles are the one place a role's tool restrictions are written.
//! roko-agent's bundled role contracts (`safety/contracts/<role>.yaml`) name
//! no tools: a contract takes its role's denied tools from here when it
//! loads, and roko-agent's tool policy enforces them for in-process tool
//! loops, so a role is restricted alike whichever provider runs it. The same
//! policy holds a tool these names do not cover (an MCP server's, a
//! plugin's) to the capabilities the role's profile lets it use: a role that
//! may not run the file editors may not write through any other tool either.

use crate::tool::builtin::{
    apply_patch, bash, edit_file, exit_plan_mode, glob, grep, multi_edit, notebook_edit, read_file,
    run_tests, task_agent, todo_write, web_fetch, web_search, write_file,
};

/// Tools that change files, denied to every role that must not edit.
pub const MUTATING_TOOLS: [&str; 5] = [
    write_file::NAME,
    edit_file::NAME,
    multi_edit::NAME,
    apply_patch::NAME,
    notebook_edit::NAME,
];

/// What a researcher may not run: the file mutators and the shell.
pub const RESEARCHER_DENIED_TOOLS: [&str; 6] = [
    write_file::NAME,
    edit_file::NAME,
    multi_edit::NAME,
    apply_patch::NAME,
    notebook_edit::NAME,
    bash::NAME,
];

/// Execution-only tools denied to the Scribe role.
///
/// Scribes can write documentation files but cannot execute shell commands
/// or run tests — they are limited to read + write tools.
pub const EXEC_TOOLS: [&str; 2] = [bash::NAME, run_tests::NAME];

/// Named tool-profile archetypes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RoleToolProfileKind {
    /// Code-producing role. Every tool except the web tools.
    Implementer,
    /// Evidence-gathering role. Read-only tools only.
    Researcher,
    /// Diff-review role. Read tools plus comment/note tools.
    Reviewer,
    /// Planning role. Read tools plus plan-management tools.
    Strategist,
    /// Documentation role. Can read and write files but cannot execute commands.
    Scribe,
}

/// Canonical tool profile for a role archetype.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoleToolProfile {
    /// The archetype this profile represents.
    pub kind: RoleToolProfileKind,
    /// Optional allowlist of canonical tool names.
    ///
    /// `None` means the profile does not impose an allowlist.
    pub allowed_tools: Option<&'static [&'static str]>,
    /// Canonical tool names that should always be blocked.
    pub denied_tools: &'static [&'static str],
}

impl RoleToolProfile {
    /// Construct a profile with no allowlist and an explicit denylist.
    pub const fn deny(kind: RoleToolProfileKind, denied_tools: &'static [&'static str]) -> Self {
        Self {
            kind,
            allowed_tools: None,
            denied_tools,
        }
    }

    /// Construct a profile with an explicit allowlist and denylist.
    pub const fn allow_deny(
        kind: RoleToolProfileKind,
        allowed_tools: &'static [&'static str],
        denied_tools: &'static [&'static str],
    ) -> Self {
        Self {
            kind,
            allowed_tools: Some(allowed_tools),
            denied_tools,
        }
    }
}

/// Read-only tools shared by research, review, and planning profiles.
pub const READ_TOOLS: [&str; 5] = [
    read_file::NAME,
    grep::NAME,
    glob::NAME,
    web_search::NAME,
    web_fetch::NAME,
];

/// Comment / note-taking tools for reviewer-style profiles.
pub const COMMENT_TOOLS: [&str; 1] = [todo_write::NAME];

/// Plan-management tools for strategist-style profiles.
pub const PLAN_TOOLS: [&str; 3] = [todo_write::NAME, exit_plan_mode::NAME, task_agent::NAME];

/// Canonical reviewer allowlist.
pub const REVIEWER_TOOLS: [&str; 6] = [
    read_file::NAME,
    grep::NAME,
    glob::NAME,
    web_search::NAME,
    web_fetch::NAME,
    todo_write::NAME,
];

/// Canonical strategist allowlist.
pub const STRATEGIST_TOOLS: [&str; 8] = [
    read_file::NAME,
    grep::NAME,
    glob::NAME,
    web_search::NAME,
    web_fetch::NAME,
    todo_write::NAME,
    exit_plan_mode::NAME,
    task_agent::NAME,
];

/// Tools that mutate code or execute potentially destructive commands.
pub const DESTRUCTIVE_TOOLS: [&str; 7] = [
    write_file::NAME,
    edit_file::NAME,
    multi_edit::NAME,
    apply_patch::NAME,
    notebook_edit::NAME,
    bash::NAME,
    run_tests::NAME,
];

/// The web tools, which an implementer may not run: it works from the
/// checkout and the task's prompt, and the researcher is the role that reads
/// the web (q-d5b61d, Will's decision of 2026-12-11).
pub const WEB_TOOLS: [&str; 2] = [web_fetch::NAME, web_search::NAME];

/// Implementer: every tool except the web tools.
pub const IMPLEMENTER_TOOL_PROFILE: RoleToolProfile =
    RoleToolProfile::deny(RoleToolProfileKind::Implementer, &WEB_TOOLS);

/// Researcher: read-only tools only, with mutation and shell commands blocked.
pub const RESEARCHER_TOOL_PROFILE: RoleToolProfile = RoleToolProfile::allow_deny(
    RoleToolProfileKind::Researcher,
    &READ_TOOLS,
    &RESEARCHER_DENIED_TOOLS,
);

/// Reviewer: read tools plus lightweight comment/note tooling.
pub const REVIEWER_TOOL_PROFILE: RoleToolProfile = RoleToolProfile::allow_deny(
    RoleToolProfileKind::Reviewer,
    &REVIEWER_TOOLS,
    &MUTATING_TOOLS,
);

/// Strategist: read tools plus plan-management tooling, with destructive ops denied.
pub const STRATEGIST_TOOL_PROFILE: RoleToolProfile = RoleToolProfile::allow_deny(
    RoleToolProfileKind::Strategist,
    &STRATEGIST_TOOLS,
    &DESTRUCTIVE_TOOLS,
);

/// Canonical scribe allowlist — read tools plus write tools (no exec).
pub const SCRIBE_TOOLS: [&str; 10] = [
    read_file::NAME,
    grep::NAME,
    glob::NAME,
    web_search::NAME,
    web_fetch::NAME,
    write_file::NAME,
    edit_file::NAME,
    multi_edit::NAME,
    apply_patch::NAME,
    todo_write::NAME,
];

/// Scribe: read + write tools, but no shell execution.
pub const SCRIBE_TOOL_PROFILE: RoleToolProfile =
    RoleToolProfile::allow_deny(RoleToolProfileKind::Scribe, &SCRIBE_TOOLS, &EXEC_TOOLS);

/// All built-in profiles in declaration order.
pub const ROLE_TOOL_PROFILES: [RoleToolProfile; 5] = [
    IMPLEMENTER_TOOL_PROFILE,
    RESEARCHER_TOOL_PROFILE,
    REVIEWER_TOOL_PROFILE,
    STRATEGIST_TOOL_PROFILE,
    SCRIBE_TOOL_PROFILE,
];

// ─── Domain tool profiles ─────────────────────────────────────────────────

/// Domain-specific tool profile defining extra and excluded tools for a domain.
///
/// While [`RoleToolProfile`] controls what an agent *can* do (based on its role),
/// `DomainToolProfile` controls what tools are *relevant* for the domain the
/// agent operates in. The effective profile is the intersection of both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DomainToolProfile {
    /// Human-readable domain name.
    pub domain: &'static str,
    /// Additional tools activated for this domain (beyond the role set).
    pub extra_tools: &'static [&'static str],
    /// Tools removed for this domain (even if the role allows them).
    pub excluded_tools: &'static [&'static str],
    /// Name prefixes of the tools that belong to this domain, such as
    /// [`CHAIN_TOOL_PREFIX`]. Tasks in other domains are not offered them
    /// unless they name them; see [`DomainToolProfile::offers`].
    pub owned_tool_prefixes: &'static [&'static str],
}

/// Name prefix of the chain domain's own tools (`chain.transfer`,
/// `chain.swap`, `chain.wallet_create` and the rest), which roko-std
/// advertises when built with its `chain` feature.
pub const CHAIN_TOOL_PREFIX: &str = "chain.";

impl DomainToolProfile {
    /// Whether `tool` belongs to this domain: its name starts with one of
    /// [`Self::owned_tool_prefixes`].
    #[must_use]
    pub fn owns(&self, tool: &str) -> bool {
        self.owned_tool_prefixes
            .iter()
            .any(|prefix| tool.starts_with(prefix))
    }

    /// Whether a task in this domain is offered `tool` without naming it in
    /// its own `allowed_tools`: every tool except those that belong to
    /// another domain. A coding task is offered no `chain.*` tool, so no
    /// `chain.transfer` or `chain.swap`; a chain task is offered all of them.
    #[must_use]
    pub fn offers(&self, tool: &str) -> bool {
        self.owns(tool)
            || !DOMAIN_TOOL_PROFILES
                .iter()
                .any(|profile| profile.owns(tool))
    }
}

/// Coding domain: all 16 builtins enabled, no exclusions.
pub const CODING_DOMAIN_PROFILE: DomainToolProfile = DomainToolProfile {
    domain: "coding",
    extra_tools: &[
        read_file::NAME,
        write_file::NAME,
        edit_file::NAME,
        multi_edit::NAME,
        apply_patch::NAME,
        notebook_edit::NAME,
        bash::NAME,
        run_tests::NAME,
        grep::NAME,
        glob::NAME,
        todo_write::NAME,
        exit_plan_mode::NAME,
        task_agent::NAME,
        web_search::NAME,
        web_fetch::NAME,
    ],
    excluded_tools: &[],
    owned_tool_prefixes: &[],
};

/// Chain domain: read-only file tools + web tools for on-chain data.
/// Excludes direct code mutation tools — chain agents interact through
/// transactions, not file edits.
pub const CHAIN_DOMAIN_PROFILE: DomainToolProfile = DomainToolProfile {
    domain: "chain",
    extra_tools: &[
        read_file::NAME,
        grep::NAME,
        glob::NAME,
        bash::NAME,
        web_fetch::NAME,
        web_search::NAME,
    ],
    excluded_tools: &[
        write_file::NAME,
        edit_file::NAME,
        multi_edit::NAME,
        apply_patch::NAME,
        notebook_edit::NAME,
    ],
    owned_tool_prefixes: &[CHAIN_TOOL_PREFIX],
};

/// Research domain: read-only tools plus web tools. No code mutation, no exec.
pub const RESEARCH_DOMAIN_PROFILE: DomainToolProfile = DomainToolProfile {
    domain: "research",
    extra_tools: &[
        read_file::NAME,
        grep::NAME,
        glob::NAME,
        web_search::NAME,
        web_fetch::NAME,
        todo_write::NAME,
    ],
    excluded_tools: &[
        write_file::NAME,
        edit_file::NAME,
        multi_edit::NAME,
        apply_patch::NAME,
        notebook_edit::NAME,
        bash::NAME,
        run_tests::NAME,
    ],
    owned_tool_prefixes: &[],
};

/// General domain: no extra restrictions or additions beyond the role profile.
pub const GENERAL_DOMAIN_PROFILE: DomainToolProfile = DomainToolProfile {
    domain: "general",
    extra_tools: &[],
    excluded_tools: &[],
    owned_tool_prefixes: &[],
};

/// All built-in domain profiles in declaration order.
pub const DOMAIN_TOOL_PROFILES: [DomainToolProfile; 4] = [
    CODING_DOMAIN_PROFILE,
    CHAIN_DOMAIN_PROFILE,
    RESEARCH_DOMAIN_PROFILE,
    GENERAL_DOMAIN_PROFILE,
];

/// Look up a domain tool profile by domain name string.
pub fn domain_profile(domain: &str) -> &'static DomainToolProfile {
    match domain.to_ascii_lowercase().as_str() {
        "coding" | "code" => &CODING_DOMAIN_PROFILE,
        "chain" | "defi" | "onchain" => &CHAIN_DOMAIN_PROFILE,
        "research" => &RESEARCH_DOMAIN_PROFILE,
        _ => &GENERAL_DOMAIN_PROFILE,
    }
}

/// Custom tool overrides from config or CLI flags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolOverrides {
    /// Explicit tool allowlist (if set, only these tools are permitted).
    pub allow: Option<Vec<String>>,
    /// Explicit tool denylist (these tools are always blocked).
    pub deny: Vec<String>,
}

/// Effective profile computed from role, domain, and config overrides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveProfile {
    /// Tools the agent is allowed to use.
    pub allowed_tools: Vec<String>,
    /// Tools the agent is explicitly denied.
    pub denied_tools: Vec<String>,
}

/// Compose an effective tool profile by intersecting role, domain, and overrides.
///
/// The composition rule is:
///   effective = (role_allowed ∪ domain_extra) \ (role_denied ∪ domain_excluded ∪ override_deny)
///
/// If `overrides.allow` is set, it further restricts to only those tools.
pub fn compose_profile(
    role: &RoleToolProfile,
    domain: &DomainToolProfile,
    overrides: &ToolOverrides,
) -> EffectiveProfile {
    use std::collections::HashSet;

    // Start with the role's denied + domain's excluded + override deny.
    let mut denied: HashSet<&str> = role.denied_tools.iter().copied().collect();
    for tool in domain.excluded_tools {
        denied.insert(tool);
    }
    for tool in &overrides.deny {
        denied.insert(tool.as_str());
    }

    // Build the allowed set.
    let mut allowed: HashSet<&str> = HashSet::new();

    // Add role-allowed tools (if role has an allowlist, use it; otherwise all tools).
    if let Some(role_allowed) = role.allowed_tools {
        for tool in role_allowed {
            allowed.insert(tool);
        }
    }

    // Add domain extras.
    for tool in domain.extra_tools {
        allowed.insert(tool);
    }

    // Remove denied tools from allowed.
    for tool in &denied {
        allowed.remove(tool);
    }

    // Apply config override allowlist as a further restriction.
    if let Some(ref override_allow) = overrides.allow {
        let override_set: HashSet<&str> = override_allow.iter().map(String::as_str).collect();
        allowed.retain(|tool| override_set.contains(tool));
    }

    EffectiveProfile {
        allowed_tools: allowed.into_iter().map(String::from).collect(),
        denied_tools: denied.into_iter().map(String::from).collect(),
    }
}

/// The tool profile of the role a kebab-case label (as in `tasks.toml`)
/// names.
///
/// The single authoritative mapping from roles to profiles. `None` for a
/// role no profile covers (`"auto-fixer"`, `"refactorer"` and every other
/// role not listed here), which has no profile-level denials, and for a
/// label that names no role. What such a role may do then comes from its
/// contract alone; roko-agent gives a role with neither a contract nor a
/// profile nothing (`role_permissions`, failing closed).
#[must_use]
pub fn role_tool_profile(role: &str) -> Option<&'static RoleToolProfile> {
    match role.to_ascii_lowercase().as_str() {
        "implementer" => Some(&IMPLEMENTER_TOOL_PROFILE),
        "researcher" => Some(&RESEARCHER_TOOL_PROFILE),
        "reviewer" | "auditor" | "quick-reviewer" | "critic" => Some(&REVIEWER_TOOL_PROFILE),
        "strategist" | "architect" | "pre-planner" => Some(&STRATEGIST_TOOL_PROFILE),
        "scribe" | "doc-verifier" => Some(&SCRIBE_TOOL_PROFILE),
        _ => None,
    }
}

/// Look up role-based denied tools by role label string.
///
/// The denied-tool list of the role's [`role_tool_profile`]. Returns `None`
/// for roles that have no profile-level denied tools (e.g. `"auto-fixer"`)
/// or for unknown role strings. The task parser's `apply_role_tool_defaults`
/// and roko-agent's role contracts read it.
pub fn denied_tools_for_role(role: &str) -> Option<&'static [&'static str]> {
    role_tool_profile(role)
        .map(|profile| profile.denied_tools)
        .filter(|denied| !denied.is_empty())
}

/// Whether the role a label names reads the web from roko's own tool loop.
///
/// The researcher's profile alone does (q-d5b61d, gap-da31f2). Other
/// profiles may name the web tools, but their loops are not granted the
/// network.
#[must_use]
pub fn role_reads_the_web(role: &str) -> bool {
    role_tool_profile(role).is_some_and(|profile| profile.kind == RoleToolProfileKind::Researcher)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn researcher_profile_is_read_only_plus_blocked_tools() {
        assert_eq!(RESEARCHER_TOOL_PROFILE.allowed_tools, Some(&READ_TOOLS[..]));
        assert_eq!(
            RESEARCHER_TOOL_PROFILE.denied_tools,
            &RESEARCHER_DENIED_TOOLS
        );
    }

    #[test]
    fn reviewer_profile_allows_read_and_comment_tools_only() {
        assert_eq!(
            REVIEWER_TOOL_PROFILE.allowed_tools,
            Some(&REVIEWER_TOOLS[..])
        );
        assert_eq!(REVIEWER_TOOL_PROFILE.denied_tools, &MUTATING_TOOLS);
    }

    #[test]
    fn strategist_profile_allows_read_and_plan_tools_only() {
        assert_eq!(
            STRATEGIST_TOOL_PROFILE.allowed_tools,
            Some(&STRATEGIST_TOOLS[..])
        );
        assert_eq!(STRATEGIST_TOOL_PROFILE.denied_tools, &DESTRUCTIVE_TOOLS);
    }

    #[test]
    fn scribe_profile_allows_read_and_write_but_not_exec() {
        assert_eq!(SCRIBE_TOOL_PROFILE.allowed_tools, Some(&SCRIBE_TOOLS[..]));
        assert_eq!(SCRIBE_TOOL_PROFILE.denied_tools, &EXEC_TOOLS);
        // Scribe can write files...
        let allowed: HashSet<&str> = SCRIBE_TOOLS.iter().copied().collect();
        assert!(allowed.contains(write_file::NAME));
        assert!(allowed.contains(edit_file::NAME));
        // ...but cannot execute commands.
        let denied: HashSet<&str> = EXEC_TOOLS.iter().copied().collect();
        assert!(denied.contains(bash::NAME));
        assert!(denied.contains(run_tests::NAME));
    }

    #[test]
    fn profiles_have_unique_kinds() {
        let mut seen = HashSet::new();
        for profile in ROLE_TOOL_PROFILES {
            assert!(seen.insert(profile.kind));
        }
        assert_eq!(seen.len(), ROLE_TOOL_PROFILES.len());
    }

    #[test]
    fn denied_tools_for_role_returns_correct_profiles() {
        // Researcher denies write + edit + bash.
        let denied = denied_tools_for_role("researcher").unwrap();
        assert!(denied.contains(&write_file::NAME));
        assert!(denied.contains(&edit_file::NAME));
        assert!(denied.contains(&bash::NAME));

        // Reviewer/auditor deny write + edit.
        let denied = denied_tools_for_role("reviewer").unwrap();
        assert!(denied.contains(&write_file::NAME));
        assert!(denied.contains(&edit_file::NAME));
        assert!(!denied.contains(&bash::NAME));

        let denied = denied_tools_for_role("auditor").unwrap();
        assert_eq!(denied, denied_tools_for_role("reviewer").unwrap());

        // Strategist denies all destructive tools.
        let denied = denied_tools_for_role("strategist").unwrap();
        assert_eq!(denied, &DESTRUCTIVE_TOOLS[..]);

        // Scribe denies exec tools.
        let denied = denied_tools_for_role("scribe").unwrap();
        assert!(denied.contains(&bash::NAME));
        assert!(denied.contains(&run_tests::NAME));
        assert!(!denied.contains(&write_file::NAME));

        // Implementer denies the web tools (q-d5b61d), and nothing else.
        assert_eq!(denied_tools_for_role("implementer"), Some(&WEB_TOOLS[..]));
        assert!(denied_tools_for_role("auto-fixer").is_none());
        // Unknown role has no denials.
        assert!(denied_tools_for_role("unknown-role").is_none());
    }

    /// gap-1149ce: of the profiles, the researcher's alone reads the web.
    #[test]
    fn only_the_researcher_reads_the_web() {
        assert!(role_reads_the_web("researcher"));
        assert!(role_reads_the_web("Researcher"));
        for role in [
            "implementer",
            "strategist",
            "architect",
            "auto-fixer",
            "scribe",
            "auditor",
            "unknown-role",
        ] {
            assert!(!role_reads_the_web(role), "{role}");
        }
    }

    #[test]
    fn denied_tools_for_role_is_case_insensitive() {
        assert_eq!(
            denied_tools_for_role("Researcher"),
            denied_tools_for_role("researcher")
        );
        assert_eq!(
            denied_tools_for_role("SCRIBE"),
            denied_tools_for_role("scribe")
        );
    }

    // ─── Domain profile tests ────────────────────────────────────────────

    #[test]
    fn coding_domain_has_no_exclusions() {
        assert!(CODING_DOMAIN_PROFILE.excluded_tools.is_empty());
        assert!(!CODING_DOMAIN_PROFILE.extra_tools.is_empty());
    }

    #[test]
    fn chain_domain_excludes_mutation_tools() {
        let excluded: HashSet<&str> = CHAIN_DOMAIN_PROFILE
            .excluded_tools
            .iter()
            .copied()
            .collect();
        assert!(excluded.contains(write_file::NAME));
        assert!(excluded.contains(edit_file::NAME));
        assert!(excluded.contains(multi_edit::NAME));
    }

    #[test]
    fn research_domain_excludes_exec_and_mutation() {
        let excluded: HashSet<&str> = RESEARCH_DOMAIN_PROFILE
            .excluded_tools
            .iter()
            .copied()
            .collect();
        assert!(excluded.contains(bash::NAME));
        assert!(excluded.contains(run_tests::NAME));
        assert!(excluded.contains(write_file::NAME));
    }

    #[test]
    fn domain_profiles_have_unique_domains() {
        let mut seen = HashSet::new();
        for profile in DOMAIN_TOOL_PROFILES {
            assert!(seen.insert(profile.domain));
        }
    }

    #[test]
    fn domain_profile_lookup() {
        assert_eq!(domain_profile("coding").domain, "coding");
        assert_eq!(domain_profile("chain").domain, "chain");
        assert_eq!(domain_profile("defi").domain, "chain");
        assert_eq!(domain_profile("research").domain, "research");
        assert_eq!(domain_profile("unknown").domain, "general");
    }

    #[test]
    fn compose_profile_researcher_plus_research_domain() {
        let effective = compose_profile(
            &RESEARCHER_TOOL_PROFILE,
            &RESEARCH_DOMAIN_PROFILE,
            &ToolOverrides::default(),
        );
        // Researcher + research domain: should have read/web tools, deny mutation + exec.
        assert!(
            effective
                .denied_tools
                .contains(&write_file::NAME.to_string())
        );
        assert!(effective.denied_tools.contains(&bash::NAME.to_string()));
        assert!(
            effective
                .allowed_tools
                .contains(&read_file::NAME.to_string())
        );
        assert!(
            effective
                .allowed_tools
                .contains(&web_search::NAME.to_string())
        );
    }

    #[test]
    fn compose_profile_implementer_plus_coding_domain() {
        let effective = compose_profile(
            &IMPLEMENTER_TOOL_PROFILE,
            &CODING_DOMAIN_PROFILE,
            &ToolOverrides::default(),
        );
        // Implementer + coding (no exclusions): everything but the web tools.
        let denied: HashSet<&str> = effective.denied_tools.iter().map(String::as_str).collect();
        assert_eq!(denied, WEB_TOOLS.into_iter().collect());
        assert!(
            effective
                .allowed_tools
                .contains(&write_file::NAME.to_string())
        );
        assert!(
            !effective
                .allowed_tools
                .contains(&web_fetch::NAME.to_string())
        );
    }

    #[test]
    fn compose_profile_override_deny_takes_precedence() {
        let overrides = ToolOverrides {
            allow: None,
            deny: vec![bash::NAME.to_string()],
        };
        let effective = compose_profile(
            &IMPLEMENTER_TOOL_PROFILE,
            &CODING_DOMAIN_PROFILE,
            &overrides,
        );
        assert!(effective.denied_tools.contains(&bash::NAME.to_string()));
        assert!(!effective.allowed_tools.contains(&bash::NAME.to_string()));
    }

    #[test]
    fn compose_profile_override_allow_restricts() {
        let overrides = ToolOverrides {
            allow: Some(vec![read_file::NAME.to_string(), grep::NAME.to_string()]),
            deny: vec![],
        };
        let effective = compose_profile(
            &IMPLEMENTER_TOOL_PROFILE,
            &CODING_DOMAIN_PROFILE,
            &overrides,
        );
        // Only read_file and grep should be allowed.
        assert_eq!(effective.allowed_tools.len(), 2);
        assert!(
            effective
                .allowed_tools
                .contains(&read_file::NAME.to_string())
        );
        assert!(effective.allowed_tools.contains(&grep::NAME.to_string()));
    }

    #[test]
    fn chain_tools_are_offered_only_to_the_chain_domain() {
        for tool in ["chain.transfer", "chain.swap", "chain.balance"] {
            for domain in ["chain", "defi", "onchain"] {
                assert!(domain_profile(domain).offers(tool), "{domain}: {tool}");
            }
            for domain in ["coding", "code", "research", "docs", "general"] {
                assert!(!domain_profile(domain).offers(tool), "{domain}: {tool}");
            }
        }
        for profile in &DOMAIN_TOOL_PROFILES {
            assert!(profile.offers(read_file::NAME), "{}", profile.domain);
            assert!(
                profile.offers("mcp__github__create_pr"),
                "{}",
                profile.domain
            );
        }
    }
}
