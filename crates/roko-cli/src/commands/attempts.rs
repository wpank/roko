//! Explicit cleanup for retained runner attempt worktrees and branches.

use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const ATTEMPT_BRANCH_PREFIX: &str = "roko/attempt/";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AttemptPruneDisposition {
    Eligible,
    PreservedDirty,
    PreservedUnmerged,
    PreservedUnmanagedPath,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AttemptPruneEntry {
    pub id: String,
    pub branch: String,
    /// Immutable tip inspected when this entry was classified. Apply uses it
    /// as a compare-and-delete guard so a concurrently advanced sibling tip
    /// is never deleted.
    pub expected_oid: String,
    pub worktree: Option<PathBuf>,
    pub disposition: AttemptPruneDisposition,
    pub detail: String,
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct AttemptPruneReport {
    pub dry_run: bool,
    pub entries: Vec<AttemptPruneEntry>,
    pub removed_worktrees: Vec<PathBuf>,
    pub deleted_branches: Vec<String>,
    pub errors: Vec<String>,
}

impl AttemptPruneReport {
    pub(crate) fn eligible_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.disposition == AttemptPruneDisposition::Eligible)
            .count()
    }

    pub(crate) fn preserved_count(&self) -> usize {
        self.entries.len().saturating_sub(self.eligible_count())
    }
}

/// Inspect and optionally remove runner-owned attempt worktrees and branches.
///
/// The caller must hold the workspace lock for the full call. Dirty worktrees
/// are never removed, and unmerged tips require the explicit
/// `include_unmerged` opt-in.
pub(crate) fn prune_attempts(
    workdir: &Path,
    apply: bool,
    include_unmerged: bool,
) -> Result<AttemptPruneReport> {
    let linked = linked_attempt_worktrees(workdir)?;
    let branches = attempt_branches(workdir)?;
    let managed_root_raw = workdir.join(".roko").join("worktrees");
    let managed_root = std::fs::canonicalize(&managed_root_raw).unwrap_or(managed_root_raw);
    let mut report = AttemptPruneReport {
        dry_run: !apply,
        ..AttemptPruneReport::default()
    };

    for (id, (branch, expected_oid)) in branches {
        let worktree = linked.get(&branch).cloned();
        let expected_path = managed_root.join(&id);
        let (disposition, detail) =
            if let Some(path) = worktree.as_ref().filter(|path| *path != &expected_path) {
                (
                    AttemptPruneDisposition::PreservedUnmanagedPath,
                    format!(
                        "linked checkout is outside its exact managed path {}",
                        path.display()
                    ),
                )
            } else if let Some(path) = worktree.as_ref() {
                let status = git_output(
                    workdir,
                    [
                        "-C",
                        &path.to_string_lossy(),
                        "status",
                        "--porcelain",
                        "--untracked-files=all",
                    ],
                )?;
                if !status.trim().is_empty() {
                    (
                        AttemptPruneDisposition::PreservedDirty,
                        format!(
                            "uncommitted evidence: {}",
                            status.lines().collect::<Vec<_>>().join("; ")
                        ),
                    )
                } else {
                    classify_tip(workdir, &expected_oid, include_unmerged)?
                }
            } else {
                classify_tip(workdir, &expected_oid, include_unmerged)?
            };

        report.entries.push(AttemptPruneEntry {
            id,
            branch,
            expected_oid,
            worktree,
            disposition,
            detail,
        });
    }

    if !apply {
        return Ok(report);
    }

    for entry in report
        .entries
        .iter()
        .filter(|entry| entry.disposition == AttemptPruneDisposition::Eligible)
    {
        if let Some(path) = entry.worktree.as_ref() {
            match git_status(
                workdir,
                ["worktree", "remove", "--", &path.to_string_lossy()],
            ) {
                Ok(()) => report.removed_worktrees.push(path.clone()),
                Err(error) => {
                    report.errors.push(format!(
                        "{}: could not remove worktree: {error:#}",
                        entry.id
                    ));
                    continue;
                }
            }
        }
        match delete_branch_if_unchanged(workdir, &entry.branch, &entry.expected_oid) {
            Ok(()) => report.deleted_branches.push(entry.branch.clone()),
            Err(error) => report
                .errors
                .push(format!("{}: could not delete branch: {error:#}", entry.id)),
        }
    }

    Ok(report)
}

fn classify_tip(
    workdir: &Path,
    expected_oid: &str,
    include_unmerged: bool,
) -> Result<(AttemptPruneDisposition, String)> {
    let merged = Command::new("git")
        .current_dir(workdir)
        .args(["merge-base", "--is-ancestor", expected_oid, "HEAD"])
        .status()
        .with_context(|| format!("check whether {expected_oid} is merged"))?;
    if merged.success() || include_unmerged {
        let detail = if merged.success() {
            "tip is reachable from HEAD".to_string()
        } else {
            "unmerged tip selected by --include-unmerged".to_string()
        };
        Ok((AttemptPruneDisposition::Eligible, detail))
    } else if merged.code() == Some(1) {
        Ok((
            AttemptPruneDisposition::PreservedUnmerged,
            "tip is not reachable from HEAD; pass --include-unmerged to select it".to_string(),
        ))
    } else {
        bail!("git merge-base failed while inspecting {expected_oid}")
    }
}

fn attempt_branches(workdir: &Path) -> Result<BTreeMap<String, (String, String)>> {
    let output = git_output(
        workdir,
        [
            "for-each-ref",
            "--format=%(refname:short)%00%(objectname)",
            "refs/heads/roko/attempt/",
        ],
    )?;
    let mut branches = BTreeMap::new();
    for line in output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let Some((branch, oid)) = line.split_once('\0') else {
            bail!("git returned an invalid attempt ref record")
        };
        let Some(id) = branch.strip_prefix(ATTEMPT_BRANCH_PREFIX) else {
            continue;
        };
        if id.starts_with("attempt-") {
            branches.insert(id.to_string(), (branch.to_string(), oid.to_string()));
        }
    }
    Ok(branches)
}

fn delete_branch_if_unchanged(workdir: &Path, branch: &str, expected_oid: &str) -> Result<()> {
    let full_ref = format!("refs/heads/{branch}");
    let output = Command::new("git")
        .current_dir(workdir)
        .args(["update-ref", "-d", &full_ref, expected_oid])
        .output()
        .context("run guarded git ref deletion")?;
    if output.status.success() {
        Ok(())
    } else {
        bail!(
            "branch tip changed after inspection; preserving it: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
    }
}

fn linked_attempt_worktrees(workdir: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let output = git_output(workdir, ["worktree", "list", "--porcelain"])?;
    let mut linked = BTreeMap::new();
    let mut path = None;
    for line in output.lines().chain(std::iter::once("")) {
        if let Some(value) = line.strip_prefix("worktree ") {
            path = Some(PathBuf::from(value));
        } else if let Some(value) = line.strip_prefix("branch refs/heads/") {
            if value.starts_with(ATTEMPT_BRANCH_PREFIX)
                && let Some(path) = path.take()
            {
                linked.insert(value.to_string(), path);
            }
        } else if line.is_empty() {
            path = None;
        }
    }
    Ok(linked)
}

fn git_output<const N: usize>(workdir: &Path, args: [&str; N]) -> Result<String> {
    let output = Command::new("git")
        .current_dir(workdir)
        .args(args)
        .output()
        .context("run git")?;
    if !output.status.success() {
        bail!(
            "git failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    String::from_utf8(output.stdout).context("git returned non-UTF-8 output")
}

fn git_status<const N: usize>(workdir: &Path, args: [&str; N]) -> Result<()> {
    let output = Command::new("git")
        .current_dir(workdir)
        .args(args)
        .output()
        .context("run git")?;
    if output.status.success() {
        Ok(())
    } else {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn prune_defaults_to_merged_clean_attempts_and_preserves_evidence() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        git(
            dir.path(),
            &["config", "user.email", "test@example.invalid"],
        );
        git(dir.path(), &["config", "user.name", "Roko Test"]);
        std::fs::write(dir.path().join("base"), "base\n").unwrap();
        git(dir.path(), &["add", "base"]);
        git(dir.path(), &["commit", "-qm", "base"]);

        let root = dir.path().join(".roko/worktrees");
        std::fs::create_dir_all(&root).unwrap();
        for id in ["attempt-merged", "attempt-unmerged", "attempt-dirty"] {
            git(
                dir.path(),
                &[
                    "worktree",
                    "add",
                    "-qb",
                    &format!("roko/attempt/{id}"),
                    root.join(id).to_str().unwrap(),
                ],
            );
        }
        let unmerged = root.join("attempt-unmerged");
        std::fs::write(unmerged.join("evidence"), "committed evidence\n").unwrap();
        git(&unmerged, &["add", "evidence"]);
        git(&unmerged, &["commit", "-qm", "unmerged evidence"]);
        std::fs::write(root.join("attempt-dirty").join("notes"), "dirty evidence\n").unwrap();

        let preview = prune_attempts(dir.path(), false, false).unwrap();
        assert!(preview.dry_run);
        assert_eq!(preview.eligible_count(), 1);
        assert_eq!(preview.preserved_count(), 2);
        assert!(preview.entries.iter().any(|entry| {
            entry.id == "attempt-unmerged"
                && entry.disposition == AttemptPruneDisposition::PreservedUnmerged
        }));
        assert!(preview.entries.iter().any(|entry| {
            entry.id == "attempt-dirty"
                && entry.disposition == AttemptPruneDisposition::PreservedDirty
        }));
        assert!(root.join("attempt-merged").is_dir());

        let applied = prune_attempts(dir.path(), true, false).unwrap();
        assert!(applied.errors.is_empty(), "{applied:?}");
        assert_eq!(applied.removed_worktrees.len(), 1);
        assert_eq!(applied.deleted_branches, ["roko/attempt/attempt-merged"]);
        assert!(!root.join("attempt-merged").exists());
        assert!(root.join("attempt-unmerged").is_dir());
        assert!(root.join("attempt-dirty").is_dir());

        let destructive_preview = prune_attempts(dir.path(), false, true).unwrap();
        assert!(destructive_preview.entries.iter().any(|entry| {
            entry.id == "attempt-unmerged" && entry.disposition == AttemptPruneDisposition::Eligible
        }));
        assert!(destructive_preview.entries.iter().any(|entry| {
            entry.id == "attempt-dirty"
                && entry.disposition == AttemptPruneDisposition::PreservedDirty
        }));
    }

    #[test]
    fn guarded_deletion_preserves_a_tip_advanced_after_classification() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        git(
            dir.path(),
            &["config", "user.email", "test@example.invalid"],
        );
        git(dir.path(), &["config", "user.name", "Roko Test"]);
        std::fs::write(dir.path().join("base"), "base\n").unwrap();
        git(dir.path(), &["add", "base"]);
        git(dir.path(), &["commit", "-qm", "base"]);
        let branch = "roko/attempt/attempt-race";
        git(dir.path(), &["branch", branch]);
        let inspected = git_output(dir.path(), ["rev-parse", branch])
            .unwrap()
            .trim()
            .to_string();

        std::fs::write(dir.path().join("sibling"), "integrated sibling\n").unwrap();
        git(dir.path(), &["add", "sibling"]);
        git(dir.path(), &["commit", "-qm", "integrate sibling"]);
        git(dir.path(), &["branch", "-f", branch, "HEAD"]);
        let advanced = git_output(dir.path(), ["rev-parse", branch])
            .unwrap()
            .trim()
            .to_string();
        assert_ne!(inspected, advanced);

        let error = delete_branch_if_unchanged(dir.path(), branch, &inspected).unwrap_err();
        assert!(
            error.to_string().contains("branch tip changed"),
            "{error:#}"
        );
        assert_eq!(
            git_output(dir.path(), ["rev-parse", branch])
                .unwrap()
                .trim(),
            advanced
        );
    }
}
