//! Role-based tool profiles.
//!
//! A role profile names the tools a role may never run; a domain profile
//! names the tools a domain owns, which a task in another domain is not
//! offered. The task parser's role defaults, the Claude CLI tool menu and
//! graph dispatch read them. The names are the internal `snake_case` tool
//! identifiers from `roko-std`'s built-in registry.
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
    apply_patch, bash, edit_file, multi_edit, notebook_edit, run_tests, web_fetch, web_search,
    write_file,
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
    /// Evidence-gathering role. No file editors, no shell.
    Researcher,
    /// Diff-review role. No file editors.
    Reviewer,
    /// Planning role. No file editors, no shell, no tests.
    Strategist,
    /// Documentation role. Can read and write files but cannot execute commands.
    Scribe,
}

/// Canonical tool profile for a role archetype: the tools the role may
/// never run.
///
/// A profile names no tools a role may run: what is left is narrowed by the
/// role's contract, the task and `[agent.roles.<role>] tools`, which
/// roko-agent's tool policy puts together per call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoleToolProfile {
    /// The archetype this profile represents.
    pub kind: RoleToolProfileKind,
    /// Canonical tool names that should always be blocked.
    pub denied_tools: &'static [&'static str],
}

impl RoleToolProfile {
    /// Construct a profile that denies `denied_tools`.
    pub const fn deny(kind: RoleToolProfileKind, denied_tools: &'static [&'static str]) -> Self {
        Self { kind, denied_tools }
    }
}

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

/// Researcher: mutation and shell commands blocked.
pub const RESEARCHER_TOOL_PROFILE: RoleToolProfile =
    RoleToolProfile::deny(RoleToolProfileKind::Researcher, &RESEARCHER_DENIED_TOOLS);

/// Reviewer: the file editors blocked.
pub const REVIEWER_TOOL_PROFILE: RoleToolProfile =
    RoleToolProfile::deny(RoleToolProfileKind::Reviewer, &MUTATING_TOOLS);

/// Strategist: destructive ops blocked.
pub const STRATEGIST_TOOL_PROFILE: RoleToolProfile =
    RoleToolProfile::deny(RoleToolProfileKind::Strategist, &DESTRUCTIVE_TOOLS);

/// Scribe: shell execution blocked.
pub const SCRIBE_TOOL_PROFILE: RoleToolProfile =
    RoleToolProfile::deny(RoleToolProfileKind::Scribe, &EXEC_TOOLS);

/// All built-in profiles in declaration order.
pub const ROLE_TOOL_PROFILES: [RoleToolProfile; 5] = [
    IMPLEMENTER_TOOL_PROFILE,
    RESEARCHER_TOOL_PROFILE,
    REVIEWER_TOOL_PROFILE,
    STRATEGIST_TOOL_PROFILE,
    SCRIBE_TOOL_PROFILE,
];

// ─── Domain tool profiles ─────────────────────────────────────────────────

/// The tools a domain owns.
///
/// Graph dispatch offers them only to a task of that domain
/// ([`DomainToolProfile::offers`]); a tool no domain owns is offered to
/// every task. [`RoleToolProfile`] says what a role may not run, whatever
/// its task's domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DomainToolProfile {
    /// Human-readable domain name.
    pub domain: &'static str,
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

/// Coding domain: owns no tools.
pub const CODING_DOMAIN_PROFILE: DomainToolProfile = DomainToolProfile {
    domain: "coding",
    owned_tool_prefixes: &[],
};

/// Chain domain: owns the `chain.*` tools.
pub const CHAIN_DOMAIN_PROFILE: DomainToolProfile = DomainToolProfile {
    domain: "chain",
    owned_tool_prefixes: &[CHAIN_TOOL_PREFIX],
};

/// Research domain: owns no tools.
pub const RESEARCH_DOMAIN_PROFILE: DomainToolProfile = DomainToolProfile {
    domain: "research",
    owned_tool_prefixes: &[],
};

/// General domain: owns no tools.
pub const GENERAL_DOMAIN_PROFILE: DomainToolProfile = DomainToolProfile {
    domain: "general",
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
    fn each_profile_denies_its_roles_tools() {
        assert_eq!(
            RESEARCHER_TOOL_PROFILE.denied_tools,
            &RESEARCHER_DENIED_TOOLS
        );
        assert_eq!(REVIEWER_TOOL_PROFILE.denied_tools, &MUTATING_TOOLS);
        assert_eq!(STRATEGIST_TOOL_PROFILE.denied_tools, &DESTRUCTIVE_TOOLS);
        // A scribe may write files but not run commands.
        assert_eq!(SCRIBE_TOOL_PROFILE.denied_tools, &EXEC_TOOLS);
        let denied: HashSet<&str> = EXEC_TOOLS.iter().copied().collect();
        assert!(denied.contains(bash::NAME));
        assert!(denied.contains(run_tests::NAME));
        assert!(!denied.contains(write_file::NAME));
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
            assert!(profile.offers("read_file"), "{}", profile.domain);
            assert!(
                profile.offers("mcp__github__create_pr"),
                "{}",
                profile.domain
            );
        }
    }
}
