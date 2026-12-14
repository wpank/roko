//! The role-transition policy: which role an agent may switch to from which.
//!
//! roko-serve's meta routes ask it before they let an agent take on a new
//! role (`role_transition_allowed`). A switch to the same role is always
//! allowed; any other must be in the matrix below.

use std::collections::HashMap;

use roko_core::AgentRole;

/// Whether the canonical role-transition policy permits a switch from `from`
/// to `to`.
#[must_use]
pub fn role_transition_allowed(from: AgentRole, to: AgentRole) -> bool {
    from == to
        || default_transition_matrix()
            .get(&from)
            .is_some_and(|roles| roles.contains(&to))
}

fn default_transition_matrix() -> HashMap<AgentRole, Vec<AgentRole>> {
    use AgentRole::{
        Architect, Auditor, Conductor, Critic, Implementer, QuickReviewer, Refactorer, Researcher,
        Strategist,
    };

    HashMap::from([
        (Implementer, vec![QuickReviewer, Auditor, Refactorer]),
        (QuickReviewer, vec![Auditor]),
        (Auditor, vec![Implementer, Critic]),
        (Strategist, vec![Implementer, Architect, Researcher]),
        (Researcher, vec![Strategist, Implementer, Auditor]),
        (Conductor, vec![Strategist, Implementer, Auditor]),
        (Refactorer, vec![Auditor, Implementer]),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_role_may_stay_itself_and_take_only_the_listed_roles() {
        assert!(role_transition_allowed(
            AgentRole::Implementer,
            AgentRole::Implementer
        ));
        assert!(role_transition_allowed(
            AgentRole::Implementer,
            AgentRole::Auditor
        ));
        assert!(!role_transition_allowed(
            AgentRole::Implementer,
            AgentRole::Strategist
        ));
        assert!(!role_transition_allowed(
            AgentRole::QuickReviewer,
            AgentRole::Implementer
        ));
    }
}
