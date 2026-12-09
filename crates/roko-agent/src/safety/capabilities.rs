//! Plugin trust tiers, the tool-permission list policy, and the exec
//! capability name a subprocess's rate limit is keyed by.

pub use roko_core::plugin::{PluginAccessCapability as Capability, PluginTier};
use serde::{Deserialize, Serialize};

// ─── Plugin trust tiers ──────────────────────────────────────────────

/// Check whether a plugin at the given `tier` is allowed to invoke the
/// requested `capability`. Returns `Ok(())` on success; returns a
/// human-readable error on denial.
pub fn check_plugin_tier(tier: PluginTier, capability: &Capability) -> Result<(), String> {
    match capability {
        Capability::Network { .. } if !tier.allows_network() => Err(format!(
            "plugin tier {:?} does not permit network access",
            tier
        )),
        Capability::WritePath(_) if !tier.allows_writes() => Err(format!(
            "plugin tier {:?} does not permit filesystem writes",
            tier
        )),
        Capability::ReadPath(_) if matches!(tier, PluginTier::Untrusted) => Err(format!(
            "plugin tier {:?} does not permit filesystem reads",
            tier
        )),
        Capability::Exec(_) if matches!(tier, PluginTier::Untrusted | PluginTier::Sandboxed) => {
            Err(format!(
                "plugin tier {:?} does not permit subprocess execution",
                tier
            ))
        }
        _ => Ok(()),
    }
}

// ─── Tool permission policy (fail-closed default) ───────────────────────

/// Policy governing what happens when a tool is **not** explicitly listed
/// in the configured permission set.
///
/// The two variants encode opposite defaults:
///
/// - [`AllowExplicit`](Self::AllowExplicit) (fail-closed): only tools that
///   appear in the explicit allow list are permitted. Everything else is
///   denied. This is the recommended production default.
/// - [`DenyExplicit`](Self::DenyExplicit) (fail-open): all tools are
///   permitted unless they appear in the explicit deny list. Useful for
///   development or fully-trusted agent profiles where enumerating every
///   tool is impractical.
///
/// # Examples
///
/// ```
/// use roko_agent::safety::capabilities::{ToolPermissionPolicy, check_tool_permission};
///
/// // Fail-closed: only "read_file" and "grep" are allowed.
/// let allowed = vec!["read_file".to_string(), "grep".to_string()];
/// assert!(check_tool_permission("read_file", &ToolPermissionPolicy::AllowExplicit, &allowed));
/// assert!(!check_tool_permission("bash", &ToolPermissionPolicy::AllowExplicit, &allowed));
///
/// // Fail-open: everything except items in the list is allowed.
/// let denied = vec!["bash".to_string()];
/// assert!(check_tool_permission("read_file", &ToolPermissionPolicy::DenyExplicit, &denied));
/// assert!(!check_tool_permission("bash", &ToolPermissionPolicy::DenyExplicit, &denied));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolPermissionPolicy {
    /// Fail-closed: only tools in the explicit list are permitted.
    /// This is the default and recommended policy for production use.
    AllowExplicit,
    /// Fail-open: all tools are permitted unless explicitly listed.
    /// Suitable for development or fully-trusted agent profiles.
    DenyExplicit,
}

impl Default for ToolPermissionPolicy {
    /// The default policy is fail-closed ([`AllowExplicit`](Self::AllowExplicit)).
    fn default() -> Self {
        Self::AllowExplicit
    }
}

/// Check whether `tool_name` is permitted under the given `policy` and
/// configured tool list.
///
/// The semantics of `configured_tools` depend on the policy:
///
/// - [`AllowExplicit`](ToolPermissionPolicy::AllowExplicit): `configured_tools`
///   is the set of **allowed** tools. A tool must appear in the list (or the
///   list must contain the wildcard `"*"`) to be permitted.
/// - [`DenyExplicit`](ToolPermissionPolicy::DenyExplicit): `configured_tools`
///   is the set of **denied** tools. A tool is permitted unless it appears in
///   the list.
///
/// Special cases:
/// - An empty `configured_tools` list under `AllowExplicit` denies everything.
/// - An empty `configured_tools` list under `DenyExplicit` allows everything.
/// - The wildcard entry `"*"` in `configured_tools` under `AllowExplicit`
///   allows all tools.
#[must_use]
pub fn check_tool_permission(
    tool_name: &str,
    policy: &ToolPermissionPolicy,
    configured_tools: &[String],
) -> bool {
    match policy {
        ToolPermissionPolicy::AllowExplicit => {
            // Fail-closed: tool must be explicitly listed or wildcard present.
            configured_tools.iter().any(|t| t == "*" || t == tool_name)
        }
        ToolPermissionPolicy::DenyExplicit => {
            // Fail-open: tool is allowed unless explicitly denied.
            !configured_tools.iter().any(|t| t == tool_name)
        }
    }
}

/// Extract the first shell token for an exec capability requirement.
#[must_use]
pub fn exec_capability_from_command(command: &str) -> Option<Capability> {
    command
        .split_whitespace()
        .next()
        .filter(|token| !token.is_empty())
        .map(|token| Capability::Exec(token.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn plugin_tier_default_is_sandboxed() {
        assert_eq!(PluginTier::default(), PluginTier::Sandboxed);
    }

    #[test]
    fn plugin_tier_ordering_is_ascending() {
        assert!(PluginTier::Untrusted < PluginTier::Sandboxed);
        assert!(PluginTier::Sandboxed < PluginTier::Standard);
        assert!(PluginTier::Standard < PluginTier::Trusted);
        assert!(PluginTier::Trusted < PluginTier::Kernel);
    }

    #[test]
    fn untrusted_tier_blocks_everything() {
        let tier = PluginTier::Untrusted;
        assert!(!tier.allows_network());
        assert!(!tier.allows_secrets());
        assert!(!tier.allows_writes());
        assert!(check_plugin_tier(tier, &Capability::ReadPath(PathBuf::from("/tmp"))).is_err());
        assert!(check_plugin_tier(tier, &Capability::WritePath(PathBuf::from("/tmp"))).is_err());
        assert!(check_plugin_tier(tier, &Capability::Exec("ls".into())).is_err());
        assert!(
            check_plugin_tier(
                tier,
                &Capability::Network {
                    host: "example.com".into(),
                    port: 443
                }
            )
            .is_err()
        );
    }

    #[test]
    fn sandboxed_tier_allows_reads_only() {
        let tier = PluginTier::Sandboxed;
        assert!(!tier.allows_network());
        assert!(!tier.allows_secrets());
        assert!(!tier.allows_writes());
        assert!(check_plugin_tier(tier, &Capability::ReadPath(PathBuf::from("/tmp"))).is_ok());
        assert!(check_plugin_tier(tier, &Capability::WritePath(PathBuf::from("/tmp"))).is_err());
        assert!(check_plugin_tier(tier, &Capability::Exec("ls".into())).is_err());
    }

    #[test]
    fn standard_tier_allows_reads_writes_exec_no_network() {
        let tier = PluginTier::Standard;
        assert!(tier.allows_network());
        assert!(!tier.allows_secrets());
        assert!(tier.allows_writes());
        assert!(check_plugin_tier(tier, &Capability::ReadPath(PathBuf::from("/tmp"))).is_ok());
        assert!(check_plugin_tier(tier, &Capability::WritePath(PathBuf::from("/tmp"))).is_ok());
        assert!(check_plugin_tier(tier, &Capability::Exec("ls".into())).is_ok());
    }

    #[test]
    fn trusted_tier_allows_everything() {
        let tier = PluginTier::Trusted;
        assert!(tier.allows_network());
        assert!(tier.allows_secrets());
        assert!(tier.allows_writes());
        assert!(
            check_plugin_tier(
                tier,
                &Capability::Network {
                    host: "example.com".into(),
                    port: 443
                }
            )
            .is_ok()
        );
    }

    #[test]
    fn plugin_tier_round_trips_through_serde() {
        for tier in [
            PluginTier::Untrusted,
            PluginTier::Sandboxed,
            PluginTier::Standard,
            PluginTier::Trusted,
            PluginTier::Kernel,
        ] {
            let json = serde_json::to_string(&tier).unwrap();
            let decoded: PluginTier = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, tier);
        }
    }

    // ─── PluginTier::from_level / as_level tests ─────────────────────

    #[test]
    fn from_level_round_trips_all_tiers() {
        for level in 1..=5u8 {
            let tier = PluginTier::from_level(level);
            assert_eq!(tier.as_level(), level);
        }
    }

    #[test]
    fn from_level_clamps_zero_to_untrusted() {
        assert_eq!(PluginTier::from_level(0), PluginTier::Untrusted);
    }

    #[test]
    fn from_level_clamps_high_to_kernel() {
        assert_eq!(PluginTier::from_level(99), PluginTier::Kernel);
    }

    #[test]
    fn permission_policy_default_is_allow_explicit() {
        assert_eq!(
            ToolPermissionPolicy::default(),
            ToolPermissionPolicy::AllowExplicit
        );
    }

    #[test]
    fn permission_allow_explicit_permits_listed_tools() {
        let allowed = vec!["read_file".to_string(), "grep".to_string()];
        assert!(check_tool_permission(
            "read_file",
            &ToolPermissionPolicy::AllowExplicit,
            &allowed
        ));
        assert!(check_tool_permission(
            "grep",
            &ToolPermissionPolicy::AllowExplicit,
            &allowed
        ));
    }

    #[test]
    fn permission_allow_explicit_denies_unlisted_tools() {
        let allowed = vec!["read_file".to_string()];
        assert!(!check_tool_permission(
            "bash",
            &ToolPermissionPolicy::AllowExplicit,
            &allowed
        ));
        assert!(!check_tool_permission(
            "write_file",
            &ToolPermissionPolicy::AllowExplicit,
            &allowed
        ));
    }

    #[test]
    fn permission_allow_explicit_empty_list_denies_all() {
        let allowed: Vec<String> = vec![];
        assert!(!check_tool_permission(
            "read_file",
            &ToolPermissionPolicy::AllowExplicit,
            &allowed
        ));
        assert!(!check_tool_permission(
            "bash",
            &ToolPermissionPolicy::AllowExplicit,
            &allowed
        ));
    }

    #[test]
    fn permission_allow_explicit_wildcard_allows_all() {
        let allowed = vec!["*".to_string()];
        assert!(check_tool_permission(
            "read_file",
            &ToolPermissionPolicy::AllowExplicit,
            &allowed
        ));
        assert!(check_tool_permission(
            "bash",
            &ToolPermissionPolicy::AllowExplicit,
            &allowed
        ));
        assert!(check_tool_permission(
            "anything_at_all",
            &ToolPermissionPolicy::AllowExplicit,
            &allowed
        ));
    }

    #[test]
    fn permission_deny_explicit_denies_listed_tools() {
        let denied = vec!["bash".to_string(), "write_file".to_string()];
        assert!(!check_tool_permission(
            "bash",
            &ToolPermissionPolicy::DenyExplicit,
            &denied
        ));
        assert!(!check_tool_permission(
            "write_file",
            &ToolPermissionPolicy::DenyExplicit,
            &denied
        ));
    }

    #[test]
    fn permission_deny_explicit_allows_unlisted_tools() {
        let denied = vec!["bash".to_string()];
        assert!(check_tool_permission(
            "read_file",
            &ToolPermissionPolicy::DenyExplicit,
            &denied
        ));
        assert!(check_tool_permission(
            "grep",
            &ToolPermissionPolicy::DenyExplicit,
            &denied
        ));
    }

    #[test]
    fn permission_deny_explicit_empty_list_allows_all() {
        let denied: Vec<String> = vec![];
        assert!(check_tool_permission(
            "bash",
            &ToolPermissionPolicy::DenyExplicit,
            &denied
        ));
        assert!(check_tool_permission(
            "read_file",
            &ToolPermissionPolicy::DenyExplicit,
            &denied
        ));
    }

    #[test]
    fn permission_policy_serde_round_trip() {
        for policy in [
            ToolPermissionPolicy::AllowExplicit,
            ToolPermissionPolicy::DenyExplicit,
        ] {
            let json = serde_json::to_string(&policy).unwrap();
            let decoded: ToolPermissionPolicy = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, policy);
        }
    }

    #[test]
    fn permission_allow_explicit_case_sensitive() {
        let allowed = vec!["Read_File".to_string()];
        assert!(check_tool_permission(
            "Read_File",
            &ToolPermissionPolicy::AllowExplicit,
            &allowed
        ));
        assert!(!check_tool_permission(
            "read_file",
            &ToolPermissionPolicy::AllowExplicit,
            &allowed
        ));
    }

    #[test]
    fn permission_deny_explicit_case_sensitive() {
        let denied = vec!["Bash".to_string()];
        assert!(!check_tool_permission(
            "Bash",
            &ToolPermissionPolicy::DenyExplicit,
            &denied
        ));
        // Lowercase "bash" is not denied — case matters.
        assert!(check_tool_permission(
            "bash",
            &ToolPermissionPolicy::DenyExplicit,
            &denied
        ));
    }

    #[test]
    fn permission_allow_explicit_wildcard_among_others() {
        // Wildcard alongside named entries still grants universal access.
        let allowed = vec!["read_file".to_string(), "*".to_string(), "grep".to_string()];
        assert!(check_tool_permission(
            "bash",
            &ToolPermissionPolicy::AllowExplicit,
            &allowed
        ));
    }
}
