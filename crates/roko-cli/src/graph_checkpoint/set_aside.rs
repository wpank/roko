//! Setting a checkpoint aside (`<file>.bak.<ms>`) when a run starts fresh over it, and
//! putting it back (`roko resume <run>`).

use super::*;

/// Set `paths`' files aside under a `.bak.<unix ms>` suffix. Returns the
/// name the manifest went to, or the first file's when there was no
/// manifest, and `None` when there was nothing to set aside.
pub(super) fn archive_checkpoint_files(paths: &GraphCheckpointPaths) -> Result<Option<PathBuf>> {
    let files = [&paths.manifest, &paths.activities, &paths.costs];
    // Never over an earlier set-aside checkpoint, even within the same ms.
    let mut timestamp = unix_ms();
    while files
        .iter()
        .any(|path| set_aside_name(path, timestamp).exists())
    {
        timestamp += 1;
    }
    let mut first = None;
    for path in files {
        if path.exists() {
            let backup = set_aside_name(path, timestamp);
            std::fs::rename(path, &backup).with_context(|| {
                format!(
                    "archive Graph checkpoint {} to {}",
                    path.display(),
                    backup.display()
                )
            })?;
            first.get_or_insert(backup);
        }
    }
    Ok(first)
}

/// The name checkpoint file `path` is set aside under at `timestamp`:
/// `checkpoint.json` goes to `checkpoint.json.bak.<timestamp>`.
pub(super) fn set_aside_name(path: &Path, timestamp: u128) -> PathBuf {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("state");
    path.with_extension(format!("{extension}.bak.{timestamp}"))
}

impl SetAsideCheckpoint {
    /// Whose progress went aside, where, and how to bring it back, with
    /// paths relative to `workdir`.
    #[must_use]
    pub fn describe(&self, workdir: &Path) -> String {
        let manifest = self
            .manifest
            .strip_prefix(workdir)
            .unwrap_or(&self.manifest)
            .display();
        let Some(run_id) = &self.run_id else {
            return format!("set aside an unreadable checkpoint as {manifest}");
        };
        let short = short_run_id(run_id);
        let mut facts: Vec<String> = self
            .status
            .map(|status| status.as_str().to_string())
            .into_iter()
            .collect();
        if !self.passed_tasks.is_empty() {
            facts.push(format!("passed {}", self.passed_tasks.join(", ")));
        }
        if !self.tasks_left.is_empty() {
            facts.push(format!("left {}", self.tasks_left.join(", ")));
        }
        let facts = if facts.is_empty() {
            String::new()
        } else {
            format!(" ({})", facts.join("; "))
        };
        format!("set aside run {short}{facts} as {manifest}; `roko resume {short}` puts it back")
    }
}

/// The run the manifest at `path` records, or `None` when it cannot be read.
pub(super) fn manifest_run(path: &Path) -> Option<ManifestRun> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Set the checkpoint at `paths` aside ([`archive_checkpoint_files`]) and
/// say what it was: the run its manifest recorded and, from `preview` when it
/// could have resumed, the tasks it passed and left (bug-cbdb6b).
pub(super) fn set_aside_checkpoint(
    paths: &GraphCheckpointPaths,
    preview: Option<&ResumePreview>,
) -> Result<Option<SetAsideCheckpoint>> {
    let recorded = manifest_run(&paths.manifest);
    let Some(manifest) = archive_checkpoint_files(paths)? else {
        return Ok(None);
    };
    let resumable = preview.filter(|preview| preview.action == ResumeAction::Resume);
    let set_aside = SetAsideCheckpoint {
        run_id: recorded.as_ref().map(|recorded| recorded.run_id.clone()),
        status: recorded.map(|recorded| recorded.status),
        passed_tasks: resumable.map_or_else(Vec::new, |preview| preview.restored_tasks.clone()),
        tasks_left: resumable.map_or_else(Vec::new, |preview| preview.tasks_to_run.clone()),
        manifest,
    };
    tracing::info!(
        run_id = set_aside.run_id.as_deref().unwrap_or("unknown"),
        manifest = %set_aside.manifest.display(),
        "set aside a Graph checkpoint to start the plan over"
    );
    Ok(Some(set_aside))
}

/// Put back the checkpoint of run `run_id` (its id, or at least its first 8
/// characters) that a run starting `plan` over set aside, so that the next
/// resume continues it (bug-cbdb6b). The plan's current checkpoint, another
/// run's, is set aside in its place. Nothing moves when the current
/// checkpoint is the run's already. The caller holds the runner lock.
///
/// # Errors
///
/// When no set-aside checkpoint of the plan records the run, or more than
/// one run matches; when the run accepted work onto its plan branch and the
/// branch has moved on to another run's, so a resume could not build on it;
/// when the checkpoint no longer fits the plan (it stays set aside); or when
/// its files cannot be moved.
pub fn restore_set_aside_checkpoint(
    workdir: &Path,
    plan: &Plan,
    run_id: &str,
) -> Result<RestoredRun> {
    let run_id = run_id.trim();
    if run_id.len() < 8 {
        bail!("name the run by its id or at least its first 8 characters, not '{run_id}'");
    }
    let paths = resolve_checkpoint_paths(workdir, None, &plan.id, 1)?;
    let options = ResumeOptions {
        force_resume: true,
        ..ResumeOptions::default()
    };
    let current = preview_plan_resume(workdir, plan, 1, &options)?;
    if current
        .run_id
        .as_deref()
        .is_some_and(|current| names_run(current, run_id))
    {
        return Ok(RestoredRun {
            restored: current,
            set_aside: None,
        });
    }
    // Oldest first, so the last match is the newest.
    let set_aside = set_aside_checkpoints(&paths, &plan.id);
    let matching: Vec<&(u128, ManifestRun)> = set_aside
        .iter()
        .filter(|(_, recorded)| names_run(&recorded.run_id, run_id))
        .collect();
    let runs: BTreeSet<&str> = matching
        .iter()
        .map(|(_, recorded)| recorded.run_id.as_str())
        .collect();
    if runs.len() > 1 {
        bail!(
            "'{run_id}' names more than one run of plan '{}': {}",
            plan.id,
            runs.into_iter().collect::<Vec<_>>().join(", ")
        );
    }
    let Some((stamp, recorded)) = matching.last() else {
        let known: Vec<String> = set_aside
            .iter()
            .map(|(_, recorded)| {
                format!(
                    "{} ({})",
                    short_run_id(&recorded.run_id),
                    recorded.status.as_str()
                )
            })
            .collect();
        let known = if known.is_empty() {
            "it has none".to_string()
        } else {
            format!("it has {}", known.join(", "))
        };
        bail!(
            "plan '{}' has no set-aside checkpoint of run {run_id}; {known}",
            plan.id
        );
    };
    refuse_lost_plan_branch(
        workdir,
        &set_aside_name(&paths.activities, *stamp),
        recorded,
    )?;

    let replaced = set_aside_checkpoint(&paths, Some(&current))?;
    put_back_checkpoint(&paths, *stamp)?;
    let restored = preview_plan_resume(workdir, plan, 1, &options)?;
    if restored.action != ResumeAction::Resume {
        // Undo the swap: the run's checkpoint goes aside again, and the one
        // it replaced comes back.
        archive_checkpoint_files(&paths)?;
        if let Some(stamp) = replaced
            .as_ref()
            .and_then(|replaced| set_aside_stamp(&replaced.manifest))
        {
            put_back_checkpoint(&paths, stamp)?;
        }
        bail!(
            "run {}'s checkpoint no longer fits plan '{}'{}, so it stays set aside",
            short_run_id(&recorded.run_id),
            plan.id,
            restored
                .reason
                .as_deref()
                .map(|reason| {
                    let reason = reason
                        .strip_prefix("--force-resume archives it, ")
                        .unwrap_or(reason);
                    format!(" ({reason})")
                })
                .unwrap_or_default()
        );
    }
    Ok(RestoredRun {
        restored,
        set_aside: replaced,
    })
}

/// The plan whose Graph checkpoint in `workdir`, current or set aside,
/// records run `run_id` (its id, or at least its first 8 characters), for
/// `roko resume <run>` (bug-cbdb6b). `None` when no plan's does, or when
/// the prefix names runs of more than one plan.
#[must_use]
pub fn plan_of_run(workdir: &Path, run_id: &str) -> Option<String> {
    let run_id = run_id.trim();
    if run_id.len() < 8 {
        return None;
    }
    let root = view::canonical_root(workdir);
    let plans: BTreeSet<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|plan| std::fs::read_dir(plan.path()).ok())
        .flatten()
        .flatten()
        .filter_map(|file| {
            let path = file.path();
            let name = path.file_name()?.to_str()?;
            (name == "checkpoint.json" || name.starts_with("checkpoint.json.bak.")).then_some(())?;
            manifest_run(&path)
        })
        .filter(|recorded| names_run(&recorded.run_id, run_id))
        .map(|recorded| recorded.plan_id)
        .collect();
    let mut plans = plans.into_iter();
    match (plans.next(), plans.next()) {
        (Some(plan), None) => Some(plan),
        _ => None,
    }
}

/// The checkpoints of plan `plan_id` set aside beside `paths`' manifest, with
/// the time each was set aside, oldest first.
pub(super) fn set_aside_checkpoints(
    paths: &GraphCheckpointPaths,
    plan_id: &str,
) -> Vec<(u128, ManifestRun)> {
    let Some(directory) = paths.manifest.parent() else {
        return Vec::new();
    };
    let mut found: Vec<(u128, ManifestRun)> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let stamp = set_aside_stamp(&path)?;
            (set_aside_name(&paths.manifest, stamp) == path).then_some(())?;
            let recorded = manifest_run(&path)?;
            (recorded.plan_id == plan_id).then_some((stamp, recorded))
        })
        .collect();
    found.sort_by_key(|(stamp, _)| *stamp);
    found
}

/// When a set-aside checkpoint file `path` was set aside: the `<unix ms>`
/// of its `.bak.<unix ms>` suffix.
pub(super) fn set_aside_stamp(path: &Path) -> Option<u128> {
    let name = path.file_name()?.to_str()?;
    let (_, stamp) = name.rsplit_once(".bak.")?;
    stamp.parse().ok()
}

/// Move the checkpoint files `paths` set aside at `stamp` back to their names.
pub(super) fn put_back_checkpoint(paths: &GraphCheckpointPaths, stamp: u128) -> Result<()> {
    for path in [&paths.manifest, &paths.activities, &paths.costs] {
        let backup = set_aside_name(path, stamp);
        if !backup.exists() {
            continue;
        }
        if path.exists() {
            bail!(
                "cannot put back {}: {} is in the way",
                backup.display(),
                path.display()
            );
        }
        std::fs::rename(&backup, path).with_context(|| {
            format!(
                "put back Graph checkpoint {} as {}",
                backup.display(),
                path.display()
            )
        })?;
    }
    Ok(())
}

/// Refuse to put back the checkpoint of `recorded`'s run when the run
/// accepted work onto its plan branch (its set-aside Activity log at
/// `activities` names the commits) and the branch's tip is now another
/// run's: a resume continues a plan branch only from its own run's tip, so
/// it would replay the passed tasks without the changes they made.
pub(super) fn refuse_lost_plan_branch(
    workdir: &Path,
    activities: &Path,
    recorded: &ManifestRun,
) -> Result<()> {
    let log = std::fs::read(activities).unwrap_or_default();
    let branch = activity_records(&log, &recorded.plan_id, &recorded.run_id)
        .filter_map(std::result::Result::ok)
        .filter_map(|record| TaskAttempt::from_signals(&record.entry.signals).ok())
        .find_map(|attempt| attempt.accepted.map(|accepted| accepted.plan_branch));
    let Some(branch) = branch else {
        return Ok(());
    };
    let tip = std::process::Command::new("git")
        .arg("-C")
        .arg(workdir)
        .args(["cat-file", "commit", &format!("refs/heads/{branch}")])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned());
    let tip_run = tip.as_deref().and_then(|body| {
        body.lines()
            .rev()
            .find_map(|line| line.strip_prefix("Roko-Run: "))
            .map(str::trim)
    });
    if tip_run == Some(recorded.run_id.as_str()) {
        return Ok(());
    }
    let now = tip_run.map_or_else(
        || "is gone".to_string(),
        |run| format!("now holds run {}'s work", short_run_id(run)),
    );
    bail!(
        "run {} accepted its passed tasks' work onto {branch}, which {now}, so a resume could \
         not build on it; start the plan over instead",
        short_run_id(&recorded.run_id)
    )
}

/// Newest timestamp [`archive_checkpoint_files`] gave any of `paths`' files.
pub(super) fn latest_archive_ms(paths: &GraphCheckpointPaths) -> Option<u128> {
    let prefixes: Vec<String> = [&paths.manifest, &paths.activities, &paths.costs]
        .into_iter()
        .filter_map(|path| {
            path.file_name()?
                .to_str()
                .map(|name| format!("{name}.bak."))
        })
        .collect();
    std::fs::read_dir(paths.manifest.parent()?)
        .ok()?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|name| {
            prefixes
                .iter()
                .find_map(|prefix| name.strip_prefix(prefix.as_str())?.parse::<u128>().ok())
        })
        .max()
}
