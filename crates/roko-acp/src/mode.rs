//! The interaction mode of an ACP session.
//!
//! `session/new` advertises the modes (`availableModes`) and an editor
//! switches between them with `session/set_mode`, naming one by its id:
//! `code`, `plan` or `research`. The ids are editor protocol, and a persisted
//! session (`.roko/sessions/<id>.json`) keeps its mode's id, so they stay as
//! they are.
//!
//! The server reads an id once, into [`AcpMode`], and everything a mode
//! decides follows from the agent role it maps to ([`AcpMode::role`]): the
//! identity in the session's system prompt, the `AgentContract` that gates
//! its tools ([`AcpMode::contract_role`]), its tool ceiling and its routing
//! context. An id that names no mode is refused with an error, never read as
//! `code`.

use roko_core::agent::AgentRole;
use serde::{Deserialize, Serialize};

/// An ACP session's interaction mode. It serializes as its id.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AcpMode {
    /// Implement and edit code: the implementer.
    #[default]
    Code,
    /// Plan before executing: the strategist.
    Plan,
    /// Gather context and analyze options: the researcher.
    Research,
}

impl AcpMode {
    /// Every mode, in the order `session/new` lists them.
    pub const ALL: [Self; 3] = [Self::Code, Self::Plan, Self::Research];

    /// The mode an editor names by `id`, or `None` when `id` names none.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "code" => Some(Self::Code),
            "plan" => Some(Self::Plan),
            "research" => Some(Self::Research),
            _ => None,
        }
    }

    /// The mode's id on the wire.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::Plan => "plan",
            Self::Research => "research",
        }
    }

    /// The agent role a session in this mode works as.
    #[must_use]
    pub const fn role(self) -> AgentRole {
        match self {
            Self::Code => AgentRole::Implementer,
            Self::Plan => AgentRole::Strategist,
            Self::Research => AgentRole::Researcher,
        }
    }

    /// The role whose bundled `AgentContract` gates the session's tools and
    /// its pre- and post-dispatch checks. Contracts are named after roles, not
    /// modes: `code` is `implementer`, `plan` is `strategist` and `research`
    /// is `researcher`.
    #[must_use]
    pub const fn contract_role(self) -> &'static str {
        self.role().label()
    }

    /// The mode's name in the editor's mode picker.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Code => "Code",
            Self::Plan => "Plan",
            Self::Research => "Research",
        }
    }

    /// What the mode is for, as the editor's mode picker shows it.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::Code => "Implement and edit code directly.",
            Self::Plan => "Focus on planning before execution.",
            Self::Research => "Gather context and analyze options.",
        }
    }
}

impl std::fmt::Display for AcpMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each mode's id reads back as the mode, on its own and through serde,
    /// so a persisted session keeps the id it had.
    #[test]
    fn mode_ids_round_trip() {
        for mode in AcpMode::ALL {
            assert_eq!(AcpMode::from_id(mode.id()), Some(mode));
            let json = serde_json::to_value(mode).expect("serialize");
            assert_eq!(json, serde_json::json!(mode.id()));
            let read: AcpMode = serde_json::from_value(json).expect("deserialize");
            assert_eq!(read, mode);
        }
    }

    /// An id that names no mode is no mode: not `code`.
    #[test]
    fn unknown_mode_ids_name_no_mode() {
        for id in ["", "architect", "Code", " plan", "plan "] {
            assert_eq!(AcpMode::from_id(id), None, "{id:?}");
        }
        assert!(serde_json::from_value::<AcpMode>(serde_json::json!("architect")).is_err());
    }

    #[test]
    fn modes_map_to_their_contract_roles() {
        assert_eq!(AcpMode::Code.contract_role(), "implementer");
        assert_eq!(AcpMode::Plan.contract_role(), "strategist");
        assert_eq!(AcpMode::Research.contract_role(), "researcher");
    }
}
