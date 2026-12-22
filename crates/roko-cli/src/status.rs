//! A lightweight session snapshot of a workspace: its daemon, signal and
//! episode counts, read from `.roko/` without opening the substrate. `roko
//! serve`'s session-status answer is built from it (`serve_runtime.rs`).
//!
//! What `roko status` prints is `status_view` (the summary) and the binary's
//! `commands/status.rs` (`--details`); this module also holds the two pieces
//! they share: [`StatusDiagnostic`] and [`unpriced_calls_summary`].

use std::path::{Path, PathBuf};

use crate::daemon::DaemonInfo;
use roko_learn::episode_logger::Episode;

/// A non-fatal diagnostic collected during status gathering.
#[derive(Debug, Clone, serde::Serialize)]
pub struct StatusDiagnostic {
    /// Subsystem that produced the diagnostic (e.g. "costs").
    pub source: String,
    /// Human-readable description of the issue.
    pub message: String,
}

/// Information about a session's current state.
#[derive(Debug, Clone)]
pub struct SessionStatus {
    /// Session identifier (if known).
    pub session_id: Option<String>,
    /// Working directory.
    pub workdir: PathBuf,
    /// Whether a daemon is running for this session.
    pub daemon_running: bool,
    /// Number of signals in the substrate.
    pub signal_count: Option<usize>,
    /// Number of episodes recorded.
    pub episode_count: Option<usize>,
    /// Last episode outcome (if any).
    pub last_episode_passed: Option<bool>,
}

impl SessionStatus {
    /// Create a status for a directory with no active daemon.
    #[must_use]
    pub const fn offline(workdir: PathBuf) -> Self {
        Self {
            session_id: None,
            workdir,
            daemon_running: false,
            signal_count: None,
            episode_count: None,
            last_episode_passed: None,
        }
    }
}

/// `calls` recorded calls with an unknown cost, as `roko status` words them
/// beside the total they are left out of (backlog 2109).
#[must_use]
pub fn unpriced_calls_summary(calls: usize) -> String {
    let noun = if calls == 1 { "call" } else { "calls" };
    format!("{calls} {noun}, whose cost is unknown and not in the total")
}

/// Collect a lightweight status snapshot from on-disk workspace state.
#[must_use]
pub fn collect_session_status(workdir: &Path) -> SessionStatus {
    let daemon_info = read_daemon_info(workdir);
    let (episode_count, last_episode_passed) = read_episode_summary(workdir);
    SessionStatus {
        session_id: daemon_info.as_ref().map(|info| info.session_id.clone()),
        workdir: workdir.to_path_buf(),
        daemon_running: daemon_info
            .as_ref()
            .is_some_and(|info| process_is_alive(info.pid)),
        // The log roko writes, the legacy one only when that is missing
        // (bug-a615fd).
        signal_count: Some(count_non_empty_lines(
            &roko_fs::RokoLayout::for_project(&workdir).signals_path_with_fallback(),
        )),
        episode_count: Some(episode_count),
        last_episode_passed,
    }
}

fn read_daemon_info(workdir: &Path) -> Option<DaemonInfo> {
    let path = roko_fs::RokoLayout::for_project(&workdir).daemon_info_path();
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Check if a process with the given PID is alive using a zero-cost signal
/// probe instead of enumerating all system processes via sysinfo.
#[allow(unsafe_code)]
fn process_is_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: kill(pid, 0) is a well-defined POSIX operation that checks
        // process existence without sending a signal. No memory safety concern.
        unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

fn count_non_empty_lines(path: &Path) -> usize {
    std::fs::read_to_string(path)
        .ok()
        .map(|text| text.lines().filter(|line| !line.trim().is_empty()).count())
        .unwrap_or(0)
}

fn read_episode_summary(workdir: &Path) -> (usize, Option<bool>) {
    let path = roko_learn::runtime_feedback::resolve_project_episode_path(workdir);
    let Ok(text) = std::fs::read_to_string(path) else {
        return (0, None);
    };

    let mut count = 0;
    let mut last_episode = None;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        count += 1;
        last_episode = serde_json::from_str::<Episode>(line).ok().or(last_episode);
    }

    (count, last_episode.map(|episode| episode.success))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_status_defaults() {
        let status = SessionStatus::offline(PathBuf::from("/project"));
        assert!(status.session_id.is_none());
        assert!(!status.daemon_running);
        assert!(status.signal_count.is_none());
    }

    #[test]
    fn collect_session_status_reads_signal_and_episode_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let roko = tmp.path().join(".roko");
        std::fs::create_dir_all(&roko).unwrap();
        std::fs::write(roko.join("engrams.jsonl"), "a\nb\n").unwrap();
        std::fs::write(
            roko.join("episodes.jsonl"),
            "{\"success\":false}\n{\"success\":true}\n",
        )
        .unwrap();

        let status = collect_session_status(tmp.path());
        assert_eq!(status.signal_count, Some(2));
        assert_eq!(status.episode_count, Some(2));
        assert_eq!(status.last_episode_passed, Some(true));
        assert!(!status.daemon_running);
    }

    /// bug-f7f3bb: `roko serve` outlives its runs, so the process that wrote a
    /// finished run's status.json is still alive. The run's terminal phase
    /// decides: the status file reads the run finished, not live.
    #[tokio::test]
    async fn a_finished_run_is_not_active_under_serve() {
        use crate::runner::status_file::{GraphStatusWriter, read_runner_status};

        let tmp = tempfile::tempdir().expect("tempdir");
        let state_dir = tmp.path().join(".roko").join("state");
        let hub = crate::state_hub::shared_state_hub();
        // This process plays the server: it writes the run's status and
        // keeps running after the run.
        let writer = GraphStatusWriter::spawn(&hub, state_dir.clone(), "serve-run".to_string());
        let running = read_runner_status(&state_dir);
        assert!(running.is_live(), "{running:?}");

        writer.finish("succeeded").await;

        let read = read_runner_status(&state_dir);
        assert!(read.is_finished(), "{read:?}");
        assert!(!read.is_live());
        assert_eq!(
            read.status().map(|status| status.pid),
            Some(std::process::id())
        );
        assert_eq!(
            read.status().map(|status| status.phase.as_str()),
            Some("completed")
        );
    }
}
