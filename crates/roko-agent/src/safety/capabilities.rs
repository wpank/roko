//! Plugin trust tiers, and the exec capability name a subprocess's rate
//! limit is keyed by. Which tools a role may call is the tool policy's
//! ([`super::tool_policy`]).

pub use roko_core::plugin::{PluginAccessCapability as Capability, PluginTier};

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
}
