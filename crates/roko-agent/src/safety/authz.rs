//! Authorization evidence: why a tool call was allowed.
//!
//! [`AuthorizationEvidence`] records the authority behind a decision, such as
//! the person's one-shot approval of a staged effect that `roko effects
//! approve` writes into the effect's record (crates/roko-cli/src/effects_apply.rs).
//! Its serialized form is part of that on-disk record. The decisions
//! themselves are made by [`crate::safety::SafetyLayer`]'s checks.

use serde::{Deserialize, Serialize};

/// Durable explanation for why an authorization decision was reached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorizationSource {
    /// Standing role-based grant.
    RoleGrant,
    /// Session-scoped approval or warrant.
    SessionApproval,
    /// One-off approval tied to a single action.
    OneShotApproval,
    /// Result of an escalation workflow.
    Escalation,
}

/// Evidence attached to an authorization decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizationEvidence {
    /// The source of authority that justified the decision.
    pub source: AuthorizationSource,
    /// Human-readable scope or explanation.
    pub detail: String,
}

impl AuthorizationEvidence {
    /// Create evidence describing a standing role grant.
    #[must_use]
    pub fn role_grant(detail: impl Into<String>) -> Self {
        Self {
            source: AuthorizationSource::RoleGrant,
            detail: detail.into(),
        }
    }

    /// Create evidence describing session-scoped approval.
    #[must_use]
    pub fn session_approval(detail: impl Into<String>) -> Self {
        Self {
            source: AuthorizationSource::SessionApproval,
            detail: detail.into(),
        }
    }

    /// Create evidence describing a one-shot human approval.
    #[must_use]
    pub fn one_shot_approval(detail: impl Into<String>) -> Self {
        Self {
            source: AuthorizationSource::OneShotApproval,
            detail: detail.into(),
        }
    }

    /// Create evidence describing an escalation decision.
    #[must_use]
    pub fn escalation(detail: impl Into<String>) -> Self {
        Self {
            source: AuthorizationSource::Escalation,
            detail: detail.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_shot_approval_evidence_round_trips() {
        let evidence = AuthorizationEvidence::one_shot_approval("user clicked yes");
        let json = serde_json::to_string(&evidence).unwrap();
        let decoded: AuthorizationEvidence = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.source, AuthorizationSource::OneShotApproval);
    }
}
