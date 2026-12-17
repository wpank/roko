//! The F5 Logs view's Safety sub-tab: the immune controls in force in the
//! workspace, the ones `roko safety controls` lists.
//!
//! Two immune boundaries write them, each to its ledger under
//! `.roko/immune/`: the provider boundary isolates an agent whose result it
//! contained (`agent-controls.json`), and the tool-result boundary isolates
//! or rate-limits a tool whose result it withheld (`tool-controls.json`). A
//! control stays in force until it expires or a person releases it (`roko
//! safety release`). The rows are read through roko-agent's own readers
//! ([`roko_agent::list_agent_controls`], [`roko_agent::list_tool_controls`]),
//! so the tab and the command agree on what is in force.
//!
//! A reader takes the ledger's lock, so the tab reads a ledger only when it
//! exists and has changed (its length or modification time) since the last
//! read: it never creates `.roko/immune/` or a lock file in a workspace that
//! has none, and it does not contend with the boundaries on every frame.
//! Between reads, a row whose control ran out drops off by its `until_ms`.

use std::path::Path;

use super::TuiState;

/// One immune control in force, as the Safety sub-tab lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafetyIncident {
    /// When the control was issued, in Unix milliseconds; 0 for an agent
    /// control written before controls recorded the time.
    pub timestamp_ms: u64,
    /// What the control does: `agent isolated`, `tool isolated` or `tool
    /// rate-limited`; `ledger unreadable` for a ledger the readers refuse.
    pub event_type: String,
    /// `critical` for an isolation or an unreadable ledger, `warning` for a
    /// rate limit.
    pub severity: String,
    /// The agent or tool it denies, and why.
    pub description: String,
    /// When the control stops being in force, in Unix milliseconds; `None`
    /// for one that stays until a person releases it.
    pub until_ms: Option<u64>,
}

/// The length and modification time (Unix milliseconds) of each immune
/// ledger, the agent ledger's first; `None` for a ledger that does not exist.
pub(super) type ImmuneLedgerStamp = [Option<(u64, i64)>; 2];

impl SafetyIncident {
    /// The row of an agent's isolation control.
    fn agent(control: &roko_agent::AgentControlEntry) -> Self {
        let until = control.expires_at_ms.map_or_else(
            || "until released".to_string(),
            |ms| format!("until {}", time_label(ms)),
        );
        Self {
            timestamp_ms: control.isolated_at_ms.unwrap_or(0),
            event_type: "agent isolated".to_string(),
            severity: "critical".to_string(),
            description: format!(
                "agent {} denied before dispatch ({}), {until}",
                control.agent_id, control.reason
            ),
            until_ms: control.expires_at_ms,
        }
    }

    /// The row of a tool's control.
    fn tool(control: &roko_agent::ToolControl) -> Self {
        let (event_type, severity, until_ms) = match control.control {
            roko_agent::ToolControlState::Isolated => ("tool isolated", "critical", None),
            roko_agent::ToolControlState::RateLimited { until_ms } => (
                "tool rate-limited",
                "warning",
                Some(u64::try_from(until_ms).unwrap_or(0)),
            ),
        };
        let until = until_ms.map_or_else(
            || "until released".to_string(),
            |ms| format!("until {}", time_label(ms)),
        );
        Self {
            timestamp_ms: u64::try_from(control.issued_at_ms).unwrap_or(0),
            event_type: event_type.to_string(),
            severity: severity.to_string(),
            description: format!(
                "tool {} from {} refused after a withheld result, {until}",
                control.tool_name, control.source_scope
            ),
            until_ms,
        }
    }

    /// The row of a ledger the reader refused: the boundary that writes it
    /// fails closed on it too, so it is shown rather than left out.
    fn unreadable(ledger: &Path, error: &std::io::Error) -> Self {
        Self {
            timestamp_ms: 0,
            event_type: "ledger unreadable".to_string(),
            severity: "critical".to_string(),
            description: format!("{}: {error}", ledger.display()),
            until_ms: None,
        }
    }
}

impl TuiState {
    /// Bring the Safety sub-tab's rows up to date with the immune ledgers:
    /// read them again when one changed, else drop the rows whose control
    /// ran out.
    pub(super) fn sync_immune_controls(&mut self) {
        let ledgers = [
            roko_agent::agent_controls_path(&self.workdir),
            roko_agent::tool_controls_path(&self.workdir),
        ];
        let stamp: ImmuneLedgerStamp = [file_stamp(&ledgers[0]), file_stamp(&ledgers[1])];
        if stamp == self.immune_ledger_stamp {
            let now_ms = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0);
            self.safety_incidents
                .retain(|incident| incident.until_ms.is_none_or(|until| until > now_ms));
            return;
        }
        self.immune_ledger_stamp = stamp;
        let mut incidents = Vec::new();
        if stamp[0].is_some() {
            match roko_agent::list_agent_controls(&self.workdir) {
                Ok(controls) => incidents.extend(controls.iter().map(SafetyIncident::agent)),
                Err(error) => incidents.push(SafetyIncident::unreadable(&ledgers[0], &error)),
            }
        }
        if stamp[1].is_some() {
            match roko_agent::list_tool_controls(&self.workdir) {
                Ok(controls) => incidents.extend(controls.iter().map(SafetyIncident::tool)),
                Err(error) => incidents.push(SafetyIncident::unreadable(&ledgers[1], &error)),
            }
        }
        incidents.sort_by(|a, b| b.timestamp_ms.cmp(&a.timestamp_ms));
        self.safety_incidents = incidents;
    }
}

/// The length and modification time (Unix milliseconds) of the file at
/// `path`; `None` when there is no file.
fn file_stamp(path: &Path) -> Option<(u64, i64)> {
    let meta = std::fs::metadata(path)
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|mtime| mtime.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        });
    Some((meta.len(), mtime_ms))
}

/// A Unix time in milliseconds as `MM-DD HH:MM`, UTC.
fn time_label(at_ms: u64) -> String {
    i64::try_from(at_ms)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map_or_else(
            || format!("{at_ms}ms"),
            |at| at.format("%m-%d %H:%M").to_string(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_in(workdir: &Path) -> TuiState {
        TuiState {
            workdir: workdir.to_path_buf(),
            ..TuiState::default()
        }
    }

    /// find-112391: the tab lists the isolation controls the immune
    /// boundaries keep, read through the same reader as `roko safety
    /// controls`.
    #[test]
    fn the_safety_tab_lists_the_immune_controls_in_force() {
        let workdir = tempfile::tempdir().expect("tempdir");
        roko_agent::isolate_agent(workdir.path(), "live-a/cli", "operator_isolation")
            .expect("seed an isolation control");

        let mut state = state_in(workdir.path());
        state.sync_immune_controls();

        assert_eq!(
            state.safety_incidents.len(),
            1,
            "{:?}",
            state.safety_incidents
        );
        let row = &state.safety_incidents[0];
        assert_eq!(row.event_type, "agent isolated");
        assert_eq!(row.severity, "critical");
        assert!(
            row.description.contains("live-a/cli"),
            "{}",
            row.description
        );
        assert!(
            row.description.contains("operator_isolation"),
            "{}",
            row.description
        );
        assert!(row.timestamp_ms > 0);

        // Released, the control drops off at the next sync.
        roko_agent::release_agent_control(
            workdir.path(),
            "live-a/cli",
            "test",
            "reviewed",
            roko_agent::ReleaseOrigin {
                channel: roko_agent::ReleaseChannel::Cli,
                by_source: roko_agent::PrincipalSource::Flag,
                terminal: Some(false),
            },
        )
        .expect("release")
        .expect("a control to release");
        state.sync_immune_controls();
        assert!(
            state.safety_incidents.is_empty(),
            "{:?}",
            state.safety_incidents
        );
    }

    /// A workspace with no ledger shows no row, and the tab creates nothing
    /// in it: no `.roko/immune/`, no lock file.
    #[test]
    fn a_workspace_without_ledgers_is_left_untouched() {
        let workdir = tempfile::tempdir().expect("tempdir");
        let mut state = state_in(workdir.path());
        state.sync_immune_controls();
        assert!(state.safety_incidents.is_empty());
        let immune = roko_agent::agent_controls_path(workdir.path());
        let immune_dir = immune.parent().expect("the ledger's directory");
        assert!(!immune_dir.exists(), "{} was created", immune_dir.display());
    }

    /// A control that ran out drops off without another read of the ledger.
    #[test]
    fn a_control_that_ran_out_drops_off_between_reads() {
        let workdir = tempfile::tempdir().expect("tempdir");
        let mut state = state_in(workdir.path());
        state.safety_incidents = vec![
            SafetyIncident {
                timestamp_ms: 1,
                event_type: "tool rate-limited".to_string(),
                severity: "warning".to_string(),
                description: "tool lookup".to_string(),
                until_ms: Some(2),
            },
            SafetyIncident {
                timestamp_ms: 1,
                event_type: "tool isolated".to_string(),
                severity: "critical".to_string(),
                description: "tool fetch".to_string(),
                until_ms: None,
            },
        ];
        state.sync_immune_controls();
        assert_eq!(state.safety_incidents.len(), 1);
        assert_eq!(state.safety_incidents[0].event_type, "tool isolated");
    }
}
