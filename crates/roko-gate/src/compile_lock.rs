//! The per-repository compile lock: what a check that runs cargo holds while
//! it builds, so builds in one repository take turns instead of timing each
//! other out on cargo's own lock.
//!
//! Two levels, taken in this order ([`acquire_compile_ownership`]):
//!
//! 1. This process's compile semaphore for the repository, with
//!    `[gates] compile_concurrency` permits; every workdir of one repository
//!    (its worktrees) shares it, keyed by the repository's git common dir.
//! 2. One of as many build slots, lock files in `roko-build-slots/` of that
//!    git common dir, which the roko processes building in the repository
//!    share (gap-c89b40): a plan run, another plan run, an editor (ACP)
//!    session.
//!
//! A plan's verify steps and gate rungs (roko-cli) and an editor session's
//! check phase (roko-acp, gap-4eece8) take it before a cargo check's timeout
//! starts; it lives here, beside the shell gate they run those checks with,
//! because roko-cli depends on roko-acp and not the other way round.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use tokio::process::Command;
use tokio::sync::Semaphore;
use tokio::time::timeout;
use tracing::{info, warn};

/// Whether `command`, a shell command line, runs cargo: a word of it,
/// split at whitespace and at the shell's `&|;({`, is `cargo`. Only such a
/// check takes the compile lock.
#[must_use]
pub fn command_runs_cargo(command: &str) -> bool {
    command
        .split(|c: char| c.is_whitespace() || "&|;({".contains(c))
        .any(|word| word == "cargo")
}

#[derive(Default)]
struct CompileCoordinatorRegistry {
    repositories: HashMap<PathBuf, Weak<Semaphore>>,
    workdir_keys: HashMap<PathBuf, PathBuf>,
}

type CompileCoordinators = Mutex<CompileCoordinatorRegistry>;

/// This process's compile semaphore for `workdir`'s repository, and the key
/// of that repository: its canonical git common dir, or `workdir` itself
/// outside git.
async fn compile_coordinator(workdir: &Path, permits: usize) -> (Arc<Semaphore>, PathBuf) {
    static COORDINATORS: OnceLock<CompileCoordinators> = OnceLock::new();
    let coordinators =
        COORDINATORS.get_or_init(|| Mutex::new(CompileCoordinatorRegistry::default()));
    let workdir_key = workdir.to_path_buf();
    {
        let coordinators = coordinators
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if let Some(repository) = coordinators.workdir_keys.get(&workdir_key)
            && let Some(existing) = coordinators
                .repositories
                .get(repository)
                .and_then(Weak::upgrade)
        {
            return (existing, repository.clone());
        }
    }

    let common_dir = timeout(
        Duration::from_secs(2),
        Command::new("git")
            .args(["rev-parse", "--git-common-dir"])
            .current_dir(workdir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .filter(|output| output.status.success())
    .and_then(|output| String::from_utf8(output.stdout).ok())
    .map(|path| {
        let path = PathBuf::from(path.trim());
        if path.is_absolute() {
            path
        } else {
            workdir.join(path)
        }
    })
    .unwrap_or_else(|| workdir.to_path_buf());
    let repository = tokio::fs::canonicalize(&common_dir)
        .await
        .unwrap_or(common_dir);

    let mut coordinators = coordinators
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    coordinators
        .workdir_keys
        .insert(workdir_key, repository.clone());
    if let Some(existing) = coordinators
        .repositories
        .get(&repository)
        .and_then(Weak::upgrade)
    {
        return (existing, repository);
    }
    coordinators
        .repositories
        .retain(|_, coordinator| coordinator.strong_count() > 0);
    let coordinator = Arc::new(Semaphore::new(permits.max(1)));
    coordinators
        .repositories
        .insert(repository.clone(), Arc::downgrade(&coordinator));
    (coordinator, repository)
}

/// What a cargo command holds while it runs.
///
/// That is this process's compile permit and, in a git repository whose slot
/// files could be opened, one of the build slots the repository shares with
/// other roko processes. Dropping it releases the slot, then the permit.
#[derive(Debug)]
pub struct CompileOwnership {
    _slot: Option<BuildSlot>,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

/// One cross-process build slot: an exclusive advisory lock on a lock file
/// in [`build_slot_dir`], held until dropped (gap-c89b40).
#[derive(Debug)]
struct BuildSlot {
    _lock: std::fs::File,
}

/// Where the roko processes that build in one repository take turns, like
/// the in-process permits per repository: `roko-build-slots/` in its git
/// common dir (`repository`), which all its worktrees share and no `git
/// status` lists. `None` outside a git repository.
fn build_slot_dir(repository: &Path) -> Option<PathBuf> {
    (repository.join("HEAD").is_file() && repository.join("objects").is_dir())
        .then(|| repository.join("roko-build-slots"))
}

/// Take one of `slots` build slots in `dir`, waiting up to `max_wait` for one
/// to free up. `Ok(None)` when the slot files can't be opened or locked at
/// all: the build then runs on this process's compile permit alone.
async fn acquire_build_slot(
    dir: &Path,
    slots: usize,
    max_wait: Duration,
) -> Result<Option<BuildSlot>, String> {
    use fs2::FileExt as _;
    let unavailable = |error: std::io::Error| {
        warn!(
            dir = %dir.display(),
            %error,
            "build slots unavailable; using this process's compile permit alone"
        );
        Ok(None)
    };
    if let Err(error) = std::fs::create_dir_all(dir) {
        return unavailable(error);
    }
    let started = Instant::now();
    let mut pause = Duration::from_millis(25);
    loop {
        for slot in 0..slots.max(1) {
            let lock = match std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(dir.join(format!("slot-{slot}.lock")))
            {
                Ok(lock) => lock,
                Err(error) => return unavailable(error),
            };
            match lock.try_lock_exclusive() {
                Ok(()) => return Ok(Some(BuildSlot { _lock: lock })),
                Err(error) if error.kind() == fs2::lock_contended_error().kind() => {}
                Err(error) => return unavailable(error),
            }
        }
        let waited = started.elapsed();
        if waited >= max_wait {
            return Err(format!(
                "no build slot in {} freed up within {}s",
                dir.display(),
                max_wait.as_secs()
            ));
        }
        tokio::time::sleep(pause.min(max_wait.saturating_sub(waited))).await;
        pause = (pause * 2).min(Duration::from_secs(1));
    }
}

/// Take the compile lock of `workdir`'s repository for `command`.
///
/// First this process's permit (`permits` of them per repository), then a
/// build slot shared with the other roko processes, waiting up to `max_wait`
/// in all. `plan_id` and `task_id` name the check in the log.
///
/// # Errors
///
/// The wait ran out: the error names `command`.
pub async fn acquire_compile_ownership(
    workdir: &Path,
    permits: usize,
    max_wait: Duration,
    plan_id: &str,
    task_id: &str,
    command: &str,
) -> Result<CompileOwnership, String> {
    let started = Instant::now();
    let (coordinator, repository) = compile_coordinator(workdir, permits).await;
    let permit = timeout(max_wait, coordinator.acquire_owned())
        .await
        .map_err(|_| format!("compile ownership timed out for `{command}`"))?
        .map_err(|_| "compile ownership semaphore closed".to_string())?;
    // Then a slot shared with the other roko processes that build in this
    // repository, in what is left of the wait (gap-c89b40).
    let build_slot = match build_slot_dir(&repository) {
        Some(dir) => acquire_build_slot(&dir, permits, max_wait.saturating_sub(started.elapsed()))
            .await
            .map_err(|error| format!("compile ownership timed out for `{command}`: {error}"))?,
        None => None,
    };
    info!(
        plan_id,
        task_id,
        command,
        wait_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        compile_concurrency = permits.max(1),
        build_slot = build_slot.is_some(),
        "compile ownership acquired"
    );
    Ok(CompileOwnership {
        _slot: build_slot,
        _permit: permit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// gap-c89b40: processes that build in one repository take turns through
    /// its build slots. A second holder of the only slot waits for it, a second
    /// slot is free, and a released slot can be taken again.
    #[tokio::test]
    async fn build_slots_are_shared_through_lock_files() {
        let tempdir = tempfile::tempdir().expect("tempdir should be created");
        let dir = tempdir.path().join(".roko-build-slots");
        let first = acquire_build_slot(&dir, 1, Duration::from_secs(5))
            .await
            .expect("the first slot")
            .expect("slot files open");
        let error = acquire_build_slot(&dir, 1, Duration::from_millis(50))
            .await
            .expect_err("the only slot is held");
        assert!(error.contains("no build slot"), "{error}");
        let second = acquire_build_slot(&dir, 2, Duration::from_millis(50))
            .await
            .expect("the second slot")
            .expect("slot files open");

        drop(first);
        drop(second);
        let again = acquire_build_slot(&dir, 1, Duration::from_millis(50))
            .await
            .expect("the released slot");
        assert!(again.is_some());
    }

    /// gap-c89b40: a repository's build slots live in its git common dir, which
    /// every worktree shares and `git status` never lists; outside git there
    /// are none.
    #[test]
    fn build_slots_live_in_the_git_common_dir() {
        let repo = tempfile::tempdir().expect("tempdir should be created");
        let output = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(repo.path())
            .output()
            .expect("run git init");
        assert!(output.status.success(), "git init failed");
        let common_dir = repo.path().join(".git");
        assert_eq!(
            build_slot_dir(&common_dir),
            Some(common_dir.join("roko-build-slots"))
        );
        let plain = tempfile::tempdir().expect("tempdir should be created");
        assert_eq!(build_slot_dir(plain.path()), None);
    }

    /// A check runs cargo when a word of its command line is `cargo`, also
    /// after a shell operator; a word that only contains it does not count.
    #[test]
    fn a_command_runs_cargo_when_a_word_of_it_is_cargo() {
        assert!(command_runs_cargo("cargo test -p roko-gate"));
        assert!(command_runs_cargo("cd crates && cargo build"));
        assert!(command_runs_cargo("(cargo fmt --check)"));
        assert!(!command_runs_cargo("npm test"));
        assert!(!command_runs_cargo("./cargo-wrapper.sh"));
    }
}
