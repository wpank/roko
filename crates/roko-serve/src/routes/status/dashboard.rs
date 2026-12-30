//! Dashboard, session status, operation status, and truth map endpoints.

use std::path::Path;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as AxumPath, State};
use serde_json::{Value, json};

use crate::error::ApiError;
use crate::routes::blocking::blocking_io;
use crate::state::AppState;
use roko_runtime::process::{ProcessSessionLedger, default_process_session_ledger_path};

/// `GET /api/dashboard` — dashboard scaffold as JSON.
///
/// The runtime renders it from the workspace's files, on the blocking pool.
pub async fn dashboard(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let (runtime, workdir) = (Arc::clone(&state.runtime), state.workdir.clone());
    let info = blocking_io(move || Ok(runtime.dashboard_scaffold(&workdir))).await?;
    Ok(Json(json!({ "rendered": info.rendered })))
}

/// `GET /api/status` — session status overview.
///
/// The session counts, the process ledger and the branch are read from
/// files, on the blocking pool.
pub async fn session_status(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let supervised_processes = state.supervisor.snapshots().await;
    let process_ledger_path = default_process_session_ledger_path(&state.workdir);
    let (runtime, workdir, ledger_path) = (
        Arc::clone(&state.runtime),
        state.workdir.clone(),
        process_ledger_path.clone(),
    );
    let (ss, process_sessions, branch) = blocking_io(move || {
        let ss = runtime.session_status(workdir.clone());
        let ledger = ProcessSessionLedger::load(&ledger_path).map_err(|err| {
            ApiError::internal(format!(
                "load process session ledger {}: {err}",
                ledger_path.display()
            ))
        })?;
        // load() returns a default (empty) ledger when the file does not exist,
        // so we always have a valid summary — no separate existence check needed.
        let process_sessions = Some(ledger.state_summary(Some(24 * 60 * 60 * 1_000), unix_ms()));
        Ok((ss, process_sessions, git_branch(&workdir)))
    })
    .await?;
    Ok(Json(json!({
        "session_id": ss.session_id,
        "workdir": ss.workdir,
        "git_branch": branch,
        "daemon_running": ss.daemon_running,
        "signal_count": ss.signal_count,
        "episode_count": ss.episode_count,
        "last_episode_passed": ss.last_episode_passed,
        "supervised_processes": supervised_processes,
        "process_session_ledger": process_ledger_path,
        "process_sessions": process_sessions,
    })))
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis().min(u128::from(u64::MAX))).unwrap_or(u64::MAX)
        })
}

/// Read the current git branch from `<workdir>/.git/HEAD` without spawning a process.
///
/// Returns `Some(name)` when HEAD contains `ref: refs/heads/<name>`.
/// Returns `None` for:
/// - a detached HEAD (bare commit hash),
/// - a missing `.git` entry,
/// - a worktree whose `.git` is a file (linked worktrees created by `git worktree add`).
fn git_branch(workdir: &Path) -> Option<String> {
    let git_dir = workdir.join(".git");
    // Linked worktrees have `.git` as a file, not a directory.
    // In that case the actual gitdir is elsewhere and we can't reliably locate HEAD
    // without parsing the file, so we report null instead.
    if !git_dir.is_dir() {
        return None;
    }
    let content = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    // Symbolic ref format: "ref: refs/heads/<name>\n"
    content
        .trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn git_branch_normal_head() {
        let dir = tempfile::tempdir().unwrap();
        let git_dir = dir.path().join(".git");
        fs::create_dir_all(&git_dir).unwrap();
        fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();

        assert_eq!(git_branch(dir.path()), Some("main".to_owned()));
    }

    #[test]
    fn git_branch_feature_branch() {
        let dir = tempfile::tempdir().unwrap();
        let git_dir = dir.path().join(".git");
        fs::create_dir_all(&git_dir).unwrap();
        fs::write(git_dir.join("HEAD"), "ref: refs/heads/wip/portal-backend\n").unwrap();

        assert_eq!(
            git_branch(dir.path()),
            Some("wip/portal-backend".to_owned())
        );
    }

    #[test]
    fn git_branch_detached_head() {
        let dir = tempfile::tempdir().unwrap();
        let git_dir = dir.path().join(".git");
        fs::create_dir_all(&git_dir).unwrap();
        // Detached HEAD: content is a bare commit hash.
        fs::write(
            git_dir.join("HEAD"),
            "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2\n",
        )
        .unwrap();

        assert_eq!(git_branch(dir.path()), None);
    }

    #[test]
    fn git_branch_no_repository() {
        let dir = tempfile::tempdir().unwrap();
        // No .git directory at all.
        assert_eq!(git_branch(dir.path()), None);
    }

    #[test]
    fn git_branch_git_is_file_linked_worktree() {
        let dir = tempfile::tempdir().unwrap();
        // In a linked worktree, .git is a file, not a directory.
        fs::write(
            dir.path().join(".git"),
            "gitdir: /some/other/path/.git/worktrees/wt\n",
        )
        .unwrap();

        assert_eq!(git_branch(dir.path()), None);
    }
}

/// `GET /api/operations/:id` — look up a background operation by ID.
///
/// Returns `{ "id", "kind", "status": "running"|"completed"|"failed",
/// "result"?, "error"?, "elapsed_secs"?, "progress"? }` (section 6, P-2 of
/// the portal contract). `result` is parsed from the stored JSON string back
/// into an object so the portal can read its fields without a second parse
/// step. A running operation says how long it has run (`elapsed_secs`), and
/// one whose producer reports progress carries its latest report
/// (`progress`), and keeps it once it ends (gap-11d870). A finished one is
/// read from the kept record of finished operations once its handle is
/// gone (bug-a0f01e).
pub async fn operation_status(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    use crate::operations::{finished_operation, latest_progress, status_json};

    let held = state.runs.read().await.operation(&id).map(|handle| {
        let run_state = handle.state();
        let elapsed_secs = (!run_state.is_terminal()).then(|| handle.started.elapsed().as_secs());
        status_json(
            &id,
            &handle.kind,
            run_state,
            &handle.status,
            elapsed_secs,
            latest_progress(handle),
        )
    });
    let response = match held {
        Some(response) => response,
        // Its handle was collected a minute after it ended, or a restart lost
        // it: the kept record says how it ended (bug-a0f01e).
        None => finished_operation(&state, &id)
            .await
            .map(|finished| {
                status_json(
                    &id,
                    &finished.kind,
                    finished.status.state,
                    &finished.status,
                    None,
                    finished.progress,
                )
            })
            .ok_or_else(|| ApiError::not_found("operation not found"))?,
    };
    Ok(Json(response))
}

/// `GET /api/truth_map` — return the entity truth-source registry.
pub async fn truth_map_handler() -> Json<Value> {
    Json(serde_json::to_value(crate::truth_map::truth_map()).unwrap_or_default())
}
