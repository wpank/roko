//! The git tree of a checkout as it stands, hashed through a copy of its
//! index (gap-fefdf5, gap-56f761): what a try's tree was when its checks
//! judged it, kept so it can be put back.
//!
//! roko's own state is left out of it (bug-5c77d6).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// How long one git command of a snapshot may run.
const GIT_TIMEOUT: Duration = Duration::from_mins(1);

/// The pathspec that leaves roko's own state out of a snapshot: everything
/// under [`ROKO_DIR`](super::checkout_state::ROKO_DIR), `.roko/`. It is a
/// glob whose first character is a class, `[.]`, so that no literal prefix
/// of it names `.roko`: git refuses a pathspec that names a path
/// `.gitignore` ignores, exclusions included ("The following paths are
/// ignored by one of your .gitignore files"), and `roko init` ignores
/// `.roko/`. It needs pathspec magic, which [`git`] keeps on.
const ROKO_STATE_EXCLUDED: &str = ":(exclude,glob)[.]roko/**";

/// Tree id of `worktree`'s working tree as it is now; `None` outside a git
/// work tree, or when its index cannot be copied or git fails.
///
/// The tree holds the tracked files and the untracked ones `.gitignore` lets
/// in, hashed into the object store through a copy of the repository's
/// index, which is left untouched. The copy keeps the index's stat cache, so
/// `git add` rehashes only what changed: about 0.1 s on a C++ checkout whose
/// build trees `.gitignore` leaves out.
///
/// roko's own state, `.roko/`, is left out ([`ROKO_STATE_EXCLUDED`]), even
/// where `.gitignore` lets it in, as in a workspace that never ran
/// `roko init`: what the repository tracks there stays as its index has it,
/// and nothing else there is read. roko writes its state throughout a run,
/// replacing files through staging files, and `git add` dies on a file it
/// listed that is renamed away before it stats it. So a snapshot taken while
/// roko wrote its provider health or run status failed, the more often the
/// busier the machine, and with it the pre-verify screen's diff and the
/// changed files a red base's judgement reads (bug-5c77d6). Hashing it would
/// also copy roko's logs into the object store at every snapshot. No caller
/// wants it: a diff and a restore leave roko's state out, and a tree compared
/// with a check's tree must not change when roko records that check.
///
/// The copy also keeps the index file's modification time, because git reads
/// it to decide which of that cache to trust. Git, as it is usually built,
/// compares a file's times with its entry's to the second, so a file
/// rewritten with the same size in the second its entry was recorded looks
/// unchanged. Git rehashes every entry no older than the index file itself
/// ("racily clean") to catch such a rewrite. A copy stamped with the time it
/// was made, as `std::fs::copy` stamps it on Linux, makes those entries look
/// older than the index, and git keeps their old blobs: a try that rewrote
/// two files in the second of its checkout read as unchanged (bug-118d35).
pub async fn snapshot_tree(worktree: &Path) -> Option<String> {
    let index = git(worktree, &["rev-parse", "--git-path", "index"], None).await?;
    let scratch = scratch_index();
    let tree = async {
        copy_index(&worktree.join(index.trim()), &scratch)
            .await
            .ok()?;
        let add = ["add", "--all", "--", ".", ROKO_STATE_EXCLUDED];
        git(worktree, &add, Some(&scratch)).await?;
        git(worktree, &["write-tree"], Some(&scratch)).await
    }
    .await;
    let _ = tokio::fs::remove_file(&scratch).await;
    tree.map(|tree| tree.trim().to_string())
        .filter(|tree| !tree.is_empty())
}

/// Copy the index at `index` to `scratch` with the index's modification
/// time, which [`snapshot_tree`] says git needs. A repository without an
/// index yet has none to copy, and git starts from an empty one.
///
/// The time is read before the bytes: should git replace the index in
/// between, the copy is stamped older than its bytes, which only makes git
/// rehash more of its entries, never fewer.
async fn copy_index(index: &Path, scratch: &Path) -> std::io::Result<()> {
    let (index, scratch) = (index.to_path_buf(), scratch.to_path_buf());
    tokio::task::spawn_blocking(move || {
        let modified = match std::fs::metadata(&index) {
            Ok(metadata) => metadata.modified()?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        std::fs::copy(&index, &scratch)?;
        std::fs::File::options()
            .write(true)
            .open(&scratch)?
            .set_modified(modified)
    })
    .await
    .map_err(std::io::Error::other)?
}

/// Stdout of git run in `worktree`, against the index at `index` when
/// given; `None` when git cannot start, fails, or runs past
/// [`GIT_TIMEOUT`]. Pathspec magic stays on, which
/// [`ROKO_STATE_EXCLUDED`] needs, whatever `GIT_LITERAL_PATHSPECS` says.
async fn git(worktree: &Path, args: &[&str], index: Option<&Path>) -> Option<String> {
    let mut command = tokio::process::Command::new("git");
    command
        .current_dir(worktree)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_LITERAL_PATHSPECS")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let output = tokio::time::timeout(GIT_TIMEOUT, command.output())
        .await
        .ok()?
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// A fresh path for a scratch index in the system's temporary directory.
fn scratch_index() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("roko-tree-{}-{n}.index", std::process::id()))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::tool::builtin::checkout_state::ROKO_DIR;

    /// Stdout of git run in `repo`, which must succeed.
    fn git_in(repo: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .current_dir(repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// Set the modification time of the file at `path` to `at`.
    fn set_mtime(path: &Path, at: SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .expect("open")
            .set_modified(at)
            .expect("set the time");
    }

    /// The blob of `path` in `tree`, as text.
    fn blob(repo: &Path, tree: &str, path: &str) -> String {
        git_in(repo, &["cat-file", "blob", &format!("{tree}:{path}")])
    }

    /// bug-118d35: a tracked file rewritten in place with the same size, in
    /// the second its index entry was recorded, is in the snapshot. The entry
    /// is no older than the checkout's index, so git cannot trust its stat
    /// data ("racily clean") and rehashes the file. Git reads that from the
    /// index file's own time, so the scratch copy must keep it: a copy
    /// stamped with the time it was made, as `std::fs::copy` stamps it on
    /// Linux, kept `bone` here, and a try that repainted two files from
    /// `bone` to `rose` read as unchanged (CI run 50281447883).
    #[tokio::test]
    async fn a_racily_clean_rewrite_is_in_the_snapshot() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path();
        git_in(repo, &["init", "-q"]);
        // The rewrite below gives the file a new ctime, which a rewrite in
        // the same second would not: git compares the rest of the stat data.
        // A file monitor would report the rewrite whatever its stat data.
        git_in(repo, &["config", "core.trustctime", "false"]);
        git_in(repo, &["config", "core.fsmonitor", "false"]);
        let file = repo.join("look.txt");
        let index = repo.join(".git/index");
        // A whole second, well before the snapshot copies the index.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock")
            .as_secs();
        let second = UNIX_EPOCH + Duration::from_secs(now - 100);
        std::fs::write(&file, "bone\n").expect("write bone");
        set_mtime(&file, second);
        git_in(repo, &["add", "look.txt"]);
        git_in(repo, &["commit", "-qm", "bone"]);
        set_mtime(&index, second);
        // Same size, same inode, same time.
        std::fs::write(&file, "rose\n").expect("write rose");
        set_mtime(&file, second);
        let index_before = (
            std::fs::read(&index).expect("read the index"),
            std::fs::metadata(&index)
                .and_then(|metadata| metadata.modified())
                .expect("the index's time"),
        );

        // The race is real: an index file newer than the entry has git
        // trust the stale stat data and keep `bone`.
        let scratch = tempfile::tempdir().expect("scratch");
        let newer = scratch.path().join("newer.index");
        std::fs::write(&newer, &index_before.0).expect("copy the index");
        git(repo, &["add", "--all", "--", "."], Some(&newer))
            .await
            .expect("git add");
        let stale = git(repo, &["write-tree"], Some(&newer))
            .await
            .expect("git write-tree");
        assert_eq!(blob(repo, stale.trim(), "look.txt"), "bone\n");

        let tree = snapshot_tree(repo).await.expect("a snapshot");
        assert_eq!(blob(repo, &tree, "look.txt"), "rose\n");
        let index_after = (
            std::fs::read(&index).expect("read the index"),
            std::fs::metadata(&index)
                .and_then(|metadata| metadata.modified())
                .expect("the index's time"),
        );
        assert!(
            index_after == index_before,
            "the snapshot changed the index"
        );
    }

    /// bug-5c77d6: roko's own state never fails a snapshot, and is not
    /// hashed into it. roko writes `.roko/` throughout a run by atomic
    /// replacement, and `git add` dies on a file it listed that is renamed
    /// away before it stats it: under load, snapshots taken while roko wrote
    /// its provider health or run status failed (`unable to stat
    /// '.roko/learn/provider-health.json.tmp.…'`), and with them the
    /// pre-verify screen's diff. A staging file git can list but not stat,
    /// in a directory it may read but not search, forces that order here. A
    /// file the repository tracks there stays as its index has it. The same
    /// holds where `.gitignore` ignores `.roko/`, as `roko init` writes it,
    /// though git refuses a pathspec that names an ignored path.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_snapshot_leaves_roko_state_out() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path();
        let roko = repo.join(ROKO_DIR);
        git_in(repo, &["init", "-q"]);
        std::fs::write(repo.join("work.txt"), "committed\n").expect("write work.txt");
        std::fs::create_dir_all(&roko).expect("mkdir .roko");
        std::fs::write(roko.join("GAPS.md"), "tracked\n").expect("write GAPS.md");
        git_in(repo, &["add", "--all"]);
        git_in(repo, &["commit", "-qm", "seed"]);
        std::fs::write(repo.join("notes.md"), "untracked\n").expect("write notes.md");
        std::fs::write(roko.join("GAPS.md"), "rewritten\n").expect("rewrite GAPS.md");
        let state = roko.join("state");
        std::fs::create_dir_all(&state).expect("mkdir .roko/state");
        std::fs::write(state.join("status.json.tmp.1.1"), "{}\n").expect("a staging file");
        let mode = |mode| std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(&state, mode(0o600)).expect("chmod");

        let tree = snapshot_tree(repo).await;
        std::fs::set_permissions(&state, mode(0o700)).expect("chmod back");

        let tree = tree.expect("a snapshot, whatever roko's state holds");
        let files = git_in(repo, &["ls-tree", "-r", "--name-only", &tree]);
        assert_eq!(
            files.lines().collect::<Vec<_>>(),
            [".roko/GAPS.md", "notes.md", "work.txt"]
        );
        assert_eq!(blob(repo, &tree, ".roko/GAPS.md"), "tracked\n");

        std::fs::write(repo.join(".gitignore"), ".roko/\n").expect("ignore .roko");
        let tree = snapshot_tree(repo)
            .await
            .expect("a snapshot of a workspace that ignores roko's state");
        let files = git_in(repo, &["ls-tree", "-r", "--name-only", &tree]);
        assert_eq!(
            files.lines().collect::<Vec<_>>(),
            [".gitignore", ".roko/GAPS.md", "notes.md", "work.txt"]
        );
    }
}
