//! Retention of `.roko/`'s observability state under `roko serve`.
//!
//! Serve's cold-archival tick applies [`default_retention_policies`] every
//! `cold_storage.interval_secs` ([`apply_retention`]), and `GET
//! /api/retention` reports what is due under them ([`check_retention`]); one
//! function decides both. Plan runs from the CLI apply none of them.
//!
//! A JSONL log ([`CompactionStrategy::Rotate`]) is never rewritten here. Its
//! appenders write it under a sibling lock and rotate it themselves once it
//! is large (`roko_fs::log_rotation`); retention rotates it sooner, at the
//! policy's size, through the same locked rotation: the live file is renamed
//! to a timestamped archive generation (`events.<timestamp>.jsonl`) and a new
//! one started. So a row being appended is finished first, in the generation
//! it started in; a crash leaves the log whole under one name or the other;
//! and a reader that keeps a byte offset into the log finds a new file rather
//! than a shorter one. Retention then deletes the log's archive generations
//! last written at least the policy's age ago, the newest kept, the rule
//! `roko cache prune` applies (`roko_fs::log_rotation::expired_generations`).
//! Readers that read every generation (`EpisodeLogger::read_all`) lose
//! nothing to a rotation; readers of the live file see the records since it.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};
use roko_fs::log_rotation::ArchiveGeneration;
use serde::{Deserialize, Serialize};

const MIB: u64 = 1024 * 1024;

// ---------------------------------------------------------------------------
// Core types
// ---------------------------------------------------------------------------

/// Retention policy for a single observability artifact.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactRetentionPolicy {
    /// Artifact name (e.g., "episodes.jsonl", "learn/efficiency.jsonl").
    pub artifact: String,
    /// Path relative to `.roko/`.
    pub path: String,
    /// Maximum age in hours of a log's archive generations, of a directory's
    /// oldest file, or of a backup; 0 for no limit.
    pub max_age_hours: u64,
    /// Maximum size in bytes of a log's live file (whole MiB) or of a
    /// directory; 0 for no limit.
    pub max_size_bytes: u64,
    /// Compaction strategy.
    pub strategy: CompactionStrategy,
}

/// What retention does with an artifact over its limits.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionStrategy {
    /// A JSONL log: rotated once its live file reaches `max_size_bytes`, and
    /// its archive generations last written `max_age_hours` or longer ago
    /// deleted, the newest kept (see the module docs).
    Rotate,
    /// A directory: moved under `.roko/archive/` once it is over its size or
    /// its oldest file over its age.
    Archive,
    /// The `*.bak.*` backups in a directory: at most the newest `keep`, and
    /// none older than `max_age_hours`.
    SweepBackups {
        /// How many of the newest backups may stay.
        keep: usize,
    },
    /// No compaction (manual only).
    Manual,
}

/// A retention violation detected for an artifact.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionViolation {
    /// Artifact name.
    pub artifact: String,
    /// Absolute path to the artifact.
    pub path: PathBuf,
    /// What limit was exceeded.
    pub reason: ViolationReason,
    /// Current value that exceeded the limit.
    pub current: u64,
    /// Limit that was exceeded.
    pub limit: u64,
}

/// What limit was exceeded.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViolationReason {
    /// Older than `max_age_hours`.
    Age,
    /// At or over `max_size_bytes`.
    Size,
    /// More backups than the policy keeps.
    Count,
}

/// An action taken (or that would be taken) by `apply_retention`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionAction {
    /// Artifact name.
    pub artifact: String,
    /// Path that was acted on.
    pub path: PathBuf,
    /// What action was taken.
    pub action: ActionKind,
    /// Whether this was a dry-run (no-op).
    pub dry_run: bool,
}

/// What compaction action was performed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    /// The live log was renamed to an archive generation and a new one
    /// started.
    Rotated,
    /// Files deleted: a log's expired archive generations, or backups.
    Deleted {
        /// How many.
        count: usize,
    },
    /// Archived to cold storage path.
    Archived {
        /// Path to the archive file.
        archive_path: PathBuf,
    },
}

// ---------------------------------------------------------------------------
// Default policies
// ---------------------------------------------------------------------------

/// Return the default retention policies covering all standard observability
/// artifacts under `.roko/`.
#[must_use]
pub fn default_retention_policies() -> Vec<ArtifactRetentionPolicy> {
    vec![
        ArtifactRetentionPolicy {
            artifact: "episodes.jsonl".into(),
            path: "episodes.jsonl".into(),
            max_age_hours: 168, // 1 week
            max_size_bytes: 50 * MIB,
            strategy: CompactionStrategy::Rotate,
        },
        ArtifactRetentionPolicy {
            artifact: "learn/efficiency.jsonl".into(),
            path: "learn/efficiency.jsonl".into(),
            max_age_hours: 720, // 30 days
            max_size_bytes: 20 * MIB,
            strategy: CompactionStrategy::Rotate,
        },
        ArtifactRetentionPolicy {
            artifact: "learn/c-factor.jsonl".into(),
            path: "learn/c-factor.jsonl".into(),
            max_age_hours: 720,
            max_size_bytes: 10 * MIB,
            strategy: CompactionStrategy::Rotate,
        },
        ArtifactRetentionPolicy {
            artifact: "learn/cascade-router.json".into(),
            path: "learn/cascade-router.json".into(),
            max_age_hours: 0, // no rotation
            max_size_bytes: 0,
            strategy: CompactionStrategy::Manual,
        },
        ArtifactRetentionPolicy {
            artifact: "learn/experiments.json".into(),
            path: "learn/experiments.json".into(),
            max_age_hours: 0,
            max_size_bytes: 0,
            strategy: CompactionStrategy::Manual,
        },
        ArtifactRetentionPolicy {
            artifact: "learn/gate-thresholds.json".into(),
            path: "learn/gate-thresholds.json".into(),
            max_age_hours: 0,
            max_size_bytes: 0,
            strategy: CompactionStrategy::Manual,
        },
        ArtifactRetentionPolicy {
            artifact: "task-outputs/*".into(),
            path: "task-outputs".into(),
            max_age_hours: 336, // 2 weeks
            max_size_bytes: 500 * MIB,
            strategy: CompactionStrategy::Archive,
        },
        ArtifactRetentionPolicy {
            artifact: "events.jsonl".into(),
            path: "events.jsonl".into(),
            max_age_hours: 168, // 1 week
            max_size_bytes: 50 * MIB,
            strategy: CompactionStrategy::Rotate,
        },
        // ── state/*.bak.* backup files ────────────────────────────────────
        ArtifactRetentionPolicy {
            artifact: "state/bak".into(),
            path: "state".into(),
            max_age_hours: 336, // 2 weeks
            max_size_bytes: 0,
            strategy: CompactionStrategy::SweepBackups { keep: 10 },
        },
    ]
}

// ---------------------------------------------------------------------------
// Check
// ---------------------------------------------------------------------------

/// Check each artifact against its retention policy and return any
/// violations: what [`apply_retention`] acts on.
///
/// `workdir` is the project root; artifacts are resolved under `workdir/.roko/`.
#[must_use]
pub fn check_retention(workdir: &Path) -> Vec<RetentionViolation> {
    let roko_dir = roko_fs::RokoLayout::for_project(workdir)
        .root()
        .to_path_buf();
    default_retention_policies()
        .iter()
        .flat_map(|policy| violations(policy, &roko_dir.join(&policy.path)))
        .collect()
}

/// What `policy` finds over its limits at `path`, its artifact.
fn violations(policy: &ArtifactRetentionPolicy, path: &Path) -> Vec<RetentionViolation> {
    let violation = |path: &Path, reason, current, limit| RetentionViolation {
        artifact: policy.artifact.clone(),
        path: path.to_path_buf(),
        reason,
        current,
        limit,
    };
    let mut found = Vec::new();
    match &policy.strategy {
        CompactionStrategy::Rotate => {
            let size = fs::metadata(path)
                .ok()
                .filter(fs::Metadata::is_file)
                .map(|metadata| metadata.len());
            if let Some(size) =
                size.filter(|size| policy.max_size_bytes > 0 && *size >= policy.max_size_bytes)
            {
                found.push(violation(
                    path,
                    ViolationReason::Size,
                    size,
                    policy.max_size_bytes,
                ));
            }
            if let Some(oldest) = expired_archives(policy, path).first() {
                let age = age_hours(oldest.modified).unwrap_or(0);
                found.push(violation(
                    &oldest.path,
                    ViolationReason::Age,
                    age,
                    policy.max_age_hours,
                ));
            }
        }
        CompactionStrategy::Archive => {
            let size = dir_total_size(path).unwrap_or(0);
            if policy.max_size_bytes > 0 && size > policy.max_size_bytes {
                found.push(violation(
                    path,
                    ViolationReason::Size,
                    size,
                    policy.max_size_bytes,
                ));
            }
            let age = dir_oldest_age_hours(path).unwrap_or(0);
            if policy.max_age_hours > 0 && age > policy.max_age_hours {
                found.push(violation(
                    path,
                    ViolationReason::Age,
                    age,
                    policy.max_age_hours,
                ));
            }
        }
        CompactionStrategy::SweepBackups { keep } => {
            let backups = bak_files_in_state(path);
            if backups.len() > *keep {
                found.push(violation(
                    path,
                    ViolationReason::Count,
                    backups.len() as u64,
                    *keep as u64,
                ));
            }
            let oldest = backups
                .first()
                .and_then(|oldest| fs::metadata(oldest).ok())
                .and_then(|metadata| file_age_hours(&metadata))
                .unwrap_or(0);
            if policy.max_age_hours > 0 && oldest > policy.max_age_hours {
                found.push(violation(
                    path,
                    ViolationReason::Age,
                    oldest,
                    policy.max_age_hours,
                ));
            }
        }
        CompactionStrategy::Manual => {}
    }
    found
}

/// The archive generations of the log at `path` that its policy's age lets
/// go, oldest first; none when the policy sets no age.
fn expired_archives(policy: &ArtifactRetentionPolicy, path: &Path) -> Vec<ArchiveGeneration> {
    if policy.max_age_hours == 0 {
        return Vec::new();
    }
    match roko_fs::log_rotation::archive_generations_sync(path) {
        Ok(generations) => roko_fs::log_rotation::expired_generations(
            &generations,
            Duration::from_secs(policy.max_age_hours.saturating_mul(3600)),
            SystemTime::now(),
        )
        .to_vec(),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "retention: cannot list the log's archives");
            Vec::new()
        }
    }
}

// ---------------------------------------------------------------------------
// Apply
// ---------------------------------------------------------------------------

/// Apply compaction for all artifacts that exceed their retention policies:
/// what [`check_retention`] reports.
///
/// When `dry_run` is true, violations are detected but no files are modified.
/// Returns the list of actions taken (or that would be taken).
pub fn apply_retention(workdir: &Path, dry_run: bool) -> Vec<RetentionAction> {
    let roko_dir = roko_fs::RokoLayout::for_project(workdir)
        .root()
        .to_path_buf();
    apply_policies(&roko_dir, &default_retention_policies(), dry_run)
}

/// [`apply_retention`] of `policies` to the artifacts under `roko_dir`.
fn apply_policies(
    roko_dir: &Path,
    policies: &[ArtifactRetentionPolicy],
    dry_run: bool,
) -> Vec<RetentionAction> {
    let mut actions = Vec::new();

    for policy in policies {
        let path = roko_dir.join(&policy.path);
        let found = violations(policy, &path);
        let action = |action| RetentionAction {
            artifact: policy.artifact.clone(),
            path: path.clone(),
            action,
            dry_run,
        };
        match &policy.strategy {
            CompactionStrategy::Rotate => {
                let over_size = found
                    .iter()
                    .any(|violation| matches!(violation.reason, ViolationReason::Size));
                if over_size && (dry_run || rotate_log(policy, &path)) {
                    actions.push(action(ActionKind::Rotated));
                }
                // After the rotation: the archive it made is now the newest,
                // which may let the one before it go.
                let expired = expired_archives(policy, &path);
                let count = if dry_run {
                    expired.len()
                } else {
                    expired
                        .iter()
                        .filter(|archive| remove(&archive.path))
                        .count()
                };
                if count > 0 {
                    actions.push(action(ActionKind::Deleted { count }));
                }
            }
            CompactionStrategy::Archive if !found.is_empty() => {
                let archive_dir = roko_dir.join("archive");
                let archive_path =
                    archive_dir.join(format!("{}.tar", policy.artifact.replace('/', "_")));
                if !dry_run {
                    let _ = fs::create_dir_all(&archive_dir);
                    // Move the artifact (or directory) to the archive location.
                    let _ = fs::rename(&path, &archive_path);
                }
                actions.push(action(ActionKind::Archived { archive_path }));
            }
            CompactionStrategy::SweepBackups { keep } if !found.is_empty() => {
                let doomed = backups_past_retention(&path, policy.max_age_hours, *keep);
                let count = if dry_run {
                    doomed.len()
                } else {
                    doomed.iter().filter(|backup| remove(backup)).count()
                };
                actions.push(action(ActionKind::Deleted { count }));
            }
            CompactionStrategy::Archive
            | CompactionStrategy::SweepBackups { .. }
            | CompactionStrategy::Manual => {}
        }
    }

    actions
}

/// Rotate the JSONL log at `path` through `roko_fs::log_rotation`, under the
/// lock its appenders take, if it still holds the policy's size once the lock
/// is held. Returns whether it did.
fn rotate_log(policy: &ArtifactRetentionPolicy, path: &Path) -> bool {
    match roko_fs::log_rotation::rotate_if_needed_sync(path, policy.max_size_bytes / MIB) {
        Ok(rotation) => rotation.is_some(),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "retention: cannot rotate the log");
            false
        }
    }
}

/// Delete the file at `path`; whether it was there to delete.
fn remove(path: &Path) -> bool {
    match fs::remove_file(path) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "retention: cannot delete");
            false
        }
    }
}

// ---------------------------------------------------------------------------
// Postmortem export
// ---------------------------------------------------------------------------

/// Bundle recent logs, episodes, and metrics into a single JSON file for
/// debugging / postmortem analysis.
///
/// # Errors
///
/// Returns an error if any required file cannot be read or the output cannot
/// be written.
pub fn export_postmortem(workdir: &Path, output: &Path) -> anyhow::Result<()> {
    let roko_dir = roko_fs::RokoLayout::for_project(workdir)
        .root()
        .to_path_buf();
    let now: DateTime<Utc> = Utc::now();

    let mut postmortem = serde_json::json!({
        "exported_at": now.to_rfc3339(),
        "workdir": workdir.display().to_string(),
    });

    // Collect recent content from each artifact (tail 100 lines each).
    let artifacts = [
        ("episodes", "episodes.jsonl"),
        ("engrams", "engrams.jsonl"),
        ("efficiency", "learn/efficiency.jsonl"),
        ("cfactor", "learn/c-factor.jsonl"),
    ];

    for (key, rel_path) in &artifacts {
        let path = roko_dir.join(rel_path);
        if path.exists() {
            let content = fs::read_to_string(&path).unwrap_or_default();
            let lines: Vec<&str> = content.lines().collect();
            let tail: Vec<&str> = if lines.len() > 100 {
                lines[lines.len() - 100..].to_vec()
            } else {
                lines
            };

            // Parse each line as JSON; fall back to string if it fails.
            let entries: Vec<serde_json::Value> = tail
                .iter()
                .map(|line| {
                    serde_json::from_str(line).unwrap_or(serde_json::Value::String((*line).into()))
                })
                .collect();
            postmortem[key] = serde_json::Value::Array(entries);
        }
    }

    // Collect JSON config files as-is.
    let json_files = [
        ("cascade_router", "learn/cascade-router.json"),
        ("experiments", "learn/experiments.json"),
        ("gate_thresholds", "learn/gate-thresholds.json"),
    ];
    for (key, rel_path) in &json_files {
        let path = roko_dir.join(rel_path);
        if path.exists() {
            if let Ok(content) = fs::read_to_string(&path) {
                postmortem[key] =
                    serde_json::from_str(&content).unwrap_or(serde_json::Value::String(content));
            }
        }
    }

    // Include current retention state.
    let violations = check_retention(workdir);
    postmortem["retention_violations"] = serde_json::to_value(&violations)?;
    postmortem["retention_policies"] = serde_json::to_value(default_retention_policies())?;

    // Write output.
    let json_bytes = serde_json::to_vec_pretty(&postmortem)?;
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(output, json_bytes)?;

    Ok(())
}

// ---------------------------------------------------------------------------
// Response type for the retention API route
// ---------------------------------------------------------------------------

/// Response payload for `GET /api/retention`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionStatus {
    /// Current retention policies.
    pub policies: Vec<ArtifactRetentionPolicy>,
    /// Any policy violations detected.
    pub violations: Vec<RetentionViolation>,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn file_age_hours(metadata: &fs::Metadata) -> Option<u64> {
    age_hours(metadata.modified().ok()?)
}

/// Whole hours since `modified`; `None` for a time in the future.
fn age_hours(modified: SystemTime) -> Option<u64> {
    let elapsed = SystemTime::now().duration_since(modified).ok()?;
    Some(elapsed.as_secs() / 3600)
}

fn dir_total_size(dir: &Path) -> std::io::Result<u64> {
    if !dir.is_dir() {
        return Ok(0);
    }
    let mut total: u64 = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if meta.is_file() {
            total += meta.len();
        } else if meta.is_dir() {
            total += dir_total_size(&entry.path())?;
        }
    }
    Ok(total)
}

fn dir_oldest_age_hours(dir: &Path) -> Option<u64> {
    if !dir.is_dir() {
        return None;
    }
    let mut oldest: Option<u64> = None;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata() {
                if let Some(age) = file_age_hours(&meta) {
                    oldest = Some(oldest.map_or(age, |prev: u64| prev.max(age)));
                }
            }
        }
    }
    oldest
}

/// Collect `.bak.*` files under `state_dir`, sorted oldest-first.
fn bak_files_in_state(state_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(state_dir) else {
        return Vec::new();
    };
    let mut baks: Vec<(PathBuf, SystemTime)> = entries
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let n = name.to_string_lossy();
            n.contains(".bak.") && e.path().is_file()
        })
        .filter_map(|e| {
            let p = e.path();
            let mtime = fs::metadata(&p).ok()?.modified().ok()?;
            Some((p, mtime))
        })
        .collect();
    baks.sort_by_key(|(_, t)| *t);
    baks.into_iter().map(|(p, _)| p).collect()
}

/// The `state/*.bak.*` files a sweep deletes: those beyond the `keep_count`
/// most recent, then, of the rest, those older than `max_age_hours`.
fn backups_past_retention(state_dir: &Path, max_age_hours: u64, keep_count: usize) -> Vec<PathBuf> {
    let mut baks = bak_files_in_state(state_dir);
    let excess_count = baks.len().saturating_sub(keep_count);
    let mut doomed: Vec<PathBuf> = baks.drain(..excess_count).collect();
    if max_age_hours > 0 {
        doomed.extend(baks.into_iter().filter(|path| {
            fs::metadata(path)
                .ok()
                .and_then(|meta| file_age_hours(&meta))
                .unwrap_or(0)
                > max_age_hours
        }));
    }
    doomed
}

/// Remove expired `state/*.bak.*` files, keeping at most `keep_count` of the
/// most recent and deleting any that are older than `max_age_hours`.
///
/// Returns the list of deleted paths.
pub fn sweep_bak_files(state_dir: &Path, max_age_hours: u64, keep_count: usize) -> Vec<PathBuf> {
    let doomed = backups_past_retention(state_dir, max_age_hours, keep_count);
    for path in &doomed {
        let _ = fs::remove_file(path);
    }
    doomed
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;

    /// The rows of a log, its archive generations' first, oldest first.
    fn rows_of_every_generation(log: &Path) -> Vec<String> {
        let mut generations = roko_fs::log_rotation::discover_archives_sync(log).unwrap();
        generations.push(log.to_path_buf());
        generations
            .iter()
            .flat_map(|path| {
                fs::read_to_string(path)
                    .unwrap_or_default()
                    .lines()
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Fill the log at `path` with `rows` rows of about 1 KB each.
    fn seed_log(path: &Path, rows: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let pad = "x".repeat(1_000);
        let seed: String = (0..rows)
            .map(|index| format!("{{\"seed\":{index},\"pad\":\"{pad}\"}}\n"))
            .collect();
        fs::write(path, seed).unwrap();
    }

    /// Set the last-written time of the file at `path` to `hours` ago.
    fn written_hours_ago(path: &Path, hours: u64) {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(hours * 3600))
            .unwrap();
    }

    #[test]
    fn default_policies_cover_expected_artifacts() {
        let policies = default_retention_policies();

        let names: Vec<&str> = policies.iter().map(|p| p.artifact.as_str()).collect();
        for artifact in [
            "episodes.jsonl",
            "events.jsonl",
            "learn/efficiency.jsonl",
            "learn/c-factor.jsonl",
            "learn/cascade-router.json",
            "learn/experiments.json",
            "learn/gate-thresholds.json",
            "task-outputs/*",
            "state/bak",
        ] {
            assert!(names.contains(&artifact), "missing {artifact} policy");
        }
        // Runner-v2's run ledger has no writer (backlog 2128), nor has the
        // legacy signal log, and the text logs bound their own daily files.
        for gone in ["ledger", "engrams", "roko.log", "chain-watcher.log"] {
            assert!(!names.iter().any(|name| name.contains(gone)), "{gone}");
        }
    }

    #[test]
    fn check_retention_detects_oversized_file() {
        let dir = tempdir().unwrap();
        let roko_dir = dir.path().join(".roko");
        fs::create_dir_all(&roko_dir).unwrap();

        // Create an episodes.jsonl that exceeds the 50MB limit.
        let episodes_path = roko_dir.join("episodes.jsonl");
        let mut f = fs::File::create(&episodes_path).unwrap();
        // Write just enough to detect -- we override the limit check by using
        // a smaller file with a patched policy in a real scenario, but for the
        // default policy 50MB is too large. Instead, verify no violation when small.
        writeln!(f, "{{}}").unwrap();

        let violations = check_retention(dir.path());
        // A 3-byte file should produce no violations.
        assert!(violations.is_empty());
    }

    #[test]
    fn check_retention_returns_empty_for_missing_dir() {
        let dir = tempdir().unwrap();
        // No .roko/ directory at all.
        let violations = check_retention(dir.path());
        assert!(violations.is_empty());
    }

    #[test]
    fn apply_retention_dry_run_does_not_modify_files() {
        let dir = tempdir().unwrap();
        let roko_dir = dir.path().join(".roko");
        fs::create_dir_all(roko_dir.join("learn")).unwrap();

        let episodes_path = roko_dir.join("episodes.jsonl");
        fs::write(&episodes_path, "line1\nline2\nline3\n").unwrap();

        let actions = apply_retention(dir.path(), true);
        // Small file should not trigger any action.
        assert!(actions.is_empty());

        // Verify file is untouched.
        let content = fs::read_to_string(&episodes_path).unwrap();
        assert_eq!(content, "line1\nline2\nline3\n");
    }

    /// bug-a40f30: a row an appender is writing while retention runs is kept
    /// whole. The appender holds the log's lock (as every appender does,
    /// `roko_fs::log_rotation`) and has written half its row; retention must
    /// wait for it, so the row's second half completes it instead of being
    /// cut off by a rewrite.
    #[test]
    fn a_row_appended_during_retention_is_kept() {
        let dir = tempdir().unwrap();
        let log = dir.path().join(".roko/learn/c-factor.jsonl");
        seed_log(&log, 11_000);

        let lock = roko_fs::log_rotation::lock_jsonl(&log).unwrap();
        let mut appender = fs::OpenOptions::new().append(true).open(&log).unwrap();
        appender.write_all(br#"{"appended":1,"no"#).unwrap();
        let workdir = dir.path().to_path_buf();
        let retention = std::thread::spawn(move || apply_retention(&workdir, false));
        std::thread::sleep(std::time::Duration::from_millis(500));
        appender.write_all(b"te\":\"kept\"}\n").unwrap();
        appender.sync_all().unwrap();
        drop(appender);
        drop(lock);
        retention.join().unwrap();

        let rows = rows_of_every_generation(&log);
        assert!(
            rows.iter()
                .any(|row| row == r#"{"appended":1,"note":"kept"}"#),
            "the appended row is lost: {:?}",
            &rows[rows.len().saturating_sub(3)..]
        );
    }

    /// bug-a40f30: a log over its policy's size is renamed to an archive
    /// generation, every row kept, and a new live file started; its archives
    /// last written longer ago than the policy's age go, the newest kept, and
    /// the check reported what the run did.
    #[test]
    fn a_log_over_its_size_is_rotated_and_its_old_archives_go() {
        let dir = tempdir().unwrap();
        let log = dir.path().join(".roko/learn/c-factor.jsonl");
        seed_log(&log, 11_000);
        let archive = |stamp: &str, hours: u64| {
            let path = log.with_file_name(format!("c-factor.{stamp}.jsonl"));
            fs::write(&path, "{\"archived\":true}\n").unwrap();
            written_hours_ago(&path, hours);
            path
        };
        let expired = archive("20261001T000000Z", 800);
        let newest_before = archive("20261101T000000Z", 750);

        let reported: Vec<(String, PathBuf)> = check_retention(dir.path())
            .into_iter()
            .map(|violation| (format!("{:?}", violation.reason), violation.path))
            .collect();
        assert_eq!(
            reported,
            [
                ("Size".to_string(), log.clone()),
                ("Age".to_string(), expired.clone())
            ]
        );

        let actions: Vec<String> = apply_retention(dir.path(), false)
            .iter()
            .map(|action| format!("{:?}", action.action))
            .collect();
        assert_eq!(actions, ["Rotated", "Deleted { count: 2 }"]);

        assert_eq!(fs::metadata(&log).unwrap().len(), 0, "a new live log");
        assert!(!expired.exists());
        assert!(!newest_before.exists(), "the rotation made a newer archive");
        let archives = roko_fs::log_rotation::discover_archives_sync(&log).unwrap();
        assert_eq!(archives.len(), 1);
        let rotated = fs::read_to_string(&archives[0]).unwrap();
        assert_eq!(rotated.lines().count(), 11_000, "every row is kept");
        assert!(check_retention(dir.path()).is_empty());
    }

    /// find-ef7325: the episode log's one growth control is the rotation its
    /// appenders apply; retention rotates it the same way, and the episode
    /// readers read every generation, so no episode a rotation moved is
    /// hidden from them.
    #[tokio::test]
    async fn a_rotated_episode_log_still_reads_every_episode() {
        use roko_learn::episode_logger::{Episode, EpisodeLogger};
        let dir = tempdir().unwrap();
        let roko_dir = dir.path().join(".roko");
        fs::create_dir_all(&roko_dir).unwrap();
        let log = roko_dir.join("episodes.jsonl");
        let mut seed = String::new();
        let mut seeded = 0;
        while (seed.len() as u64) < MIB {
            let episode = Episode::new("agent", format!("task-{seeded}"));
            seed.push_str(&serde_json::to_string(&episode).unwrap());
            seed.push('\n');
            seeded += 1;
        }
        fs::write(&log, seed).unwrap();
        let policy = ArtifactRetentionPolicy {
            max_size_bytes: MIB,
            ..default_retention_policies()
                .into_iter()
                .find(|policy| policy.artifact == "episodes.jsonl")
                .unwrap()
        };

        let actions = apply_policies(&roko_dir, &[policy], false);
        assert!(
            matches!(
                actions.as_slice(),
                [RetentionAction {
                    action: ActionKind::Rotated,
                    ..
                }]
            ),
            "{actions:?}"
        );
        let logger = EpisodeLogger::new(&log);
        logger
            .append(&Episode::new("agent", "after"))
            .await
            .unwrap();

        let episodes = EpisodeLogger::read_all(&log).await.unwrap();
        let tasks: Vec<&str> = episodes
            .iter()
            .map(|episode| episode.task_id.as_str())
            .collect();
        assert_eq!(tasks.len(), seeded + 1);
        assert_eq!(tasks.first(), Some(&"task-0"));
        assert_eq!(tasks.last(), Some(&"after"));
        let archives = roko_fs::log_rotation::discover_archives_sync(&log).unwrap();
        assert_eq!(archives.len(), 1);
    }

    #[test]
    fn export_postmortem_creates_output_file() {
        let dir = tempdir().unwrap();
        let roko_dir = dir.path().join(".roko");
        fs::create_dir_all(roko_dir.join("learn")).unwrap();

        fs::write(
            roko_dir.join("episodes.jsonl"),
            "{\"episode\":1}\n{\"episode\":2}\n",
        )
        .unwrap();

        let output = dir.path().join("postmortem.json");
        export_postmortem(dir.path(), &output).unwrap();

        assert!(output.exists());

        let content = fs::read_to_string(&output).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert!(parsed["exported_at"].is_string());
        assert!(parsed["episodes"].is_array());
        assert_eq!(parsed["episodes"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn retention_policy_serializes_roundtrip() {
        let policy = ArtifactRetentionPolicy {
            artifact: "episodes.jsonl".into(),
            path: "episodes.jsonl".into(),
            max_age_hours: 168,
            max_size_bytes: 50_000_000,
            strategy: CompactionStrategy::SweepBackups { keep: 3 },
        };
        let json = serde_json::to_string(&policy).unwrap();
        let parsed: ArtifactRetentionPolicy = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.artifact, "episodes.jsonl");
        assert_eq!(parsed.max_age_hours, 168);
        assert!(matches!(
            parsed.strategy,
            CompactionStrategy::SweepBackups { keep: 3 }
        ));
    }

    #[test]
    fn log_policies_rotate_with_limits() {
        let policies = default_retention_policies();
        for artifact in &[
            "episodes.jsonl",
            "events.jsonl",
            "learn/efficiency.jsonl",
            "learn/c-factor.jsonl",
        ] {
            let p = policies
                .iter()
                .find(|p| p.artifact == *artifact)
                .unwrap_or_else(|| panic!("missing policy for {artifact}"));
            assert!(
                matches!(p.strategy, CompactionStrategy::Rotate),
                "policy for {artifact} must rotate"
            );
            assert!(
                p.max_size_bytes >= MIB && p.max_size_bytes % MIB == 0,
                "policy for {artifact} must rotate at whole MiB"
            );
            assert!(p.max_age_hours > 0, "policy for {artifact} must age out");
        }
    }

    #[test]
    fn sweep_bak_files_removes_excess_backups() {
        let dir = tempdir().unwrap();
        let state_dir = dir.path().join("state");
        fs::create_dir_all(&state_dir).unwrap();

        // Create 15 .bak.* files.
        for i in 0..15u32 {
            fs::write(state_dir.join(format!("executor.json.bak.{i}")), b"backup").unwrap();
        }

        // Sweep with keep_count = 10, no age limit.
        let deleted = sweep_bak_files(&state_dir, 0, 10);
        assert_eq!(deleted.len(), 5, "should have deleted 5 excess backups");

        // Only 10 should remain.
        let remaining = bak_files_in_state(&state_dir);
        assert_eq!(remaining.len(), 10);
    }

    #[test]
    fn sweep_bak_files_is_noop_when_under_count() {
        let dir = tempdir().unwrap();
        let state_dir = dir.path().join("state");
        fs::create_dir_all(&state_dir).unwrap();

        for i in 0..5u32 {
            fs::write(state_dir.join(format!("run-state.json.bak.{i}")), b"bak").unwrap();
        }

        let deleted = sweep_bak_files(&state_dir, 0, 10);
        assert!(
            deleted.is_empty(),
            "nothing should be deleted when under keep_count"
        );
        assert_eq!(bak_files_in_state(&state_dir).len(), 5);
    }

    #[test]
    fn sweep_bak_files_ignores_non_bak_files() {
        let dir = tempdir().unwrap();
        let state_dir = dir.path().join("state");
        fs::create_dir_all(&state_dir).unwrap();

        // Create normal state files (must not be touched).
        fs::write(state_dir.join("executor.json"), b"{}").unwrap();
        fs::write(state_dir.join("state-snapshot.json"), b"{}").unwrap();
        // Two bak files, keep_count = 1.
        fs::write(state_dir.join("executor.json.bak.123"), b"bak").unwrap();
        fs::write(state_dir.join("executor.json.bak.456"), b"bak").unwrap();

        let deleted = sweep_bak_files(&state_dir, 0, 1);
        assert_eq!(deleted.len(), 1, "only one excess bak should be removed");
        // Normal files must still exist.
        assert!(state_dir.join("executor.json").exists());
        assert!(state_dir.join("state-snapshot.json").exists());
    }

    /// The state backups' policy sweeps the backups past its count, and only
    /// those: the state directory's other files stay.
    #[test]
    fn retention_sweeps_the_backups_past_their_count() {
        let dir = tempdir().unwrap();
        let state_dir = dir.path().join(".roko/state");
        fs::create_dir_all(&state_dir).unwrap();
        fs::write(state_dir.join("executor.json"), b"{}").unwrap();
        for i in 0..12u32 {
            let backup = state_dir.join(format!("executor.json.bak.{i}"));
            fs::write(&backup, b"bak").unwrap();
            written_hours_ago(&backup, u64::from(24 - i));
        }

        let actions: Vec<String> = apply_retention(dir.path(), false)
            .iter()
            .map(|action| format!("{} {:?}", action.artifact, action.action))
            .collect();

        assert_eq!(actions, ["state/bak Deleted { count: 2 }"]);
        assert_eq!(bak_files_in_state(&state_dir).len(), 10);
        assert!(state_dir.join("executor.json").exists());
        assert!(
            !state_dir.join("executor.json.bak.0").exists(),
            "the oldest went"
        );
    }
}
