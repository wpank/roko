//! The retention table: how long each growing store under `.roko/` keeps
//! what it holds, and the one place that applies it.
//!
//! [`retention_policies`] is the table, one [`ArtifactRetentionPolicy`] per
//! store with its rule ([`CompactionStrategy`]). Two callers apply it with
//! [`apply_retention`]: `roko serve`'s retention tick, every
//! `cold_storage.interval_secs`, and `roko cache prune --apply`, so a served
//! workspace is bounded unasked and one used only from the CLI has a command
//! that bounds it. [`check_retention`] reports what is due (`GET
//! /api/retention`), and a dry run lists what an apply would do (`roko cache
//! status`, `roko cache prune`); the same rules decide all three.
//!
//! # Each window is its readers'
//!
//! A store keeps what its readers read, so retention never changes what a
//! view shows of what it keeps:
//!
//! - A JSONL log ([`CompactionStrategy::Rotate`]) is never rewritten here.
//!   Its appenders write it under a sibling lock and rotate it themselves
//!   once it is large (`crate::log_rotation`); retention rotates four logs
//!   sooner, at their policy's size, through the same locked rotation: the
//!   live file is renamed to a timestamped archive generation
//!   (`events.<timestamp>.jsonl`) and a new one started. So a row being
//!   appended is finished first, in the generation it started in; a crash
//!   leaves the log whole under one name or the other; and a reader that
//!   keeps a byte offset into the log finds a new file rather than a shorter
//!   one. Retention then deletes the log's archive generations last written
//!   at least the policy's age ago, the newest kept
//!   ([`crate::log_rotation::expired_generations`]). Two readers read
//!   archives: the episode readers read every generation
//!   (`EpisodeLogger::read_all`), and the cost log's day readers read the
//!   archives rotated in the days they sum, 31 for `roko status`, so the
//!   cost log's archives keep 35 days. Every other reader reads the live
//!   file.
//! - A run's event history ([`CompactionStrategy::RunHistory`]), its
//!   indexes beside `events.jsonl` and `runtime-events.jsonl`
//!   (`crate::run_index`), goes as a whole once the run has ended, has not
//!   been written for `[retention] run_history_days` and is not one of the
//!   newest `run_history_keep`. A run whose manifest
//!   (`runs/<run>/manifest.json`) is not closed, or does not read, keeps it:
//!   it is in progress, or stopped where serve has not yet settled it. So
//!   does a run a plan's checkpoint names, current or set aside
//!   (`checkpoint.json` or `checkpoint.json.bak.<ms>` in
//!   `state/graph/<plan>/`): the plan's last run, which `roko plan status`,
//!   `roko status` and `roko diagnose` show and a resume continues, or one
//!   `roko resume <run>` can put back. When a checkpoint does not read, no
//!   history goes. The run's own records in `runs/<run>/` stay: the learning
//!   readers (the self-model's fit, `roko learn sizing` and `rungs`, the
//!   loop census, plan estimates) read every run's.
//! - A file no code writes or reads any more ([`ORPHAN_FILES`]) is deleted
//!   once `roko doctor` has listed it for a release.
//!
//! Retention never follows a link: a log's archives are regular files in its
//! real directory, a run index is a regular file in a real index directory,
//! and an orphan is a regular file.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use roko_core::config::retention::RetentionConfig;
use serde::{Deserialize, Serialize};

use crate::RokoLayout;
use crate::log_rotation::ArchiveGeneration;

const MIB: u64 = 1024 * 1024;
const DAY_HOURS: u64 = 24;

/// The global logs whose per-run indexes make up a run's event history,
/// relative to `.roko/`.
const RUN_INDEXED_LOGS: [&str; 2] = ["events.jsonl", "runtime-events.jsonl"];

// ---------------------------------------------------------------------------
// Core types
// ---------------------------------------------------------------------------

/// Retention policy for one store under `.roko/`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactRetentionPolicy {
    /// Store name (e.g. "episodes.jsonl", "learn/*.jsonl").
    pub artifact: String,
    /// Path relative to `.roko/`.
    pub path: String,
    /// Maximum age in hours of a log's archive generations, of a directory's
    /// oldest file, of a backup or of a finished run's event history; 0 for
    /// no limit.
    pub max_age_hours: u64,
    /// Size in bytes at which a log's live file is rotated (whole MiB) or a
    /// directory archived; 0 for no limit.
    pub max_size_bytes: u64,
    /// Compaction strategy.
    pub strategy: CompactionStrategy,
}

/// What retention does with a store over its limits.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionStrategy {
    /// A JSONL log: rotated once its live file reaches `max_size_bytes`, and
    /// its archive generations last written `max_age_hours` or longer ago
    /// deleted, the newest kept (see the module docs).
    Rotate,
    /// Each live JSONL log in the directory at `path` that
    /// `crate::log_rotation::rotatable_jsonl_paths` finds and no other entry
    /// names, as [`Self::Rotate`].
    RotateEach,
    /// A directory: moved under `.roko/archive/` once it is over its size or
    /// its oldest file over its age.
    Archive,
    /// The `*.bak.*` backups in a directory: at most the newest `keep`, and
    /// none older than `max_age_hours`.
    SweepBackups {
        /// How many of the newest backups may stay.
        keep: usize,
    },
    /// The event histories of finished runs, which go once older than
    /// `max_age_hours`, except the newest `keep` and those of runs in
    /// progress or named by a checkpoint (see the module docs).
    RunHistory {
        /// How many of the newest runs keep their histories whatever their
        /// age.
        keep: usize,
    },
    /// A file no code writes or reads any more ([`ORPHAN_FILES`]): deleted.
    /// `path`'s last component may hold one `*`.
    Orphan,
    /// No compaction (manual only).
    Manual,
}

/// A retention violation detected for a store.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionViolation {
    /// Store name.
    pub artifact: String,
    /// Absolute path of what is over the limit.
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
    /// A file no code writes or reads any more; `current` is its size.
    Orphan,
}

/// An action taken (or that would be taken) by [`apply_retention`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetentionAction {
    /// Store name.
    pub artifact: String,
    /// Path that was acted on.
    pub path: PathBuf,
    /// What action was taken.
    pub action: ActionKind,
    /// Whether this was a dry-run (no-op).
    pub dry_run: bool,
}

/// What compaction action was performed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    /// The live log was renamed to an archive generation and a new one
    /// started.
    Rotated,
    /// Files deleted: a log's expired archive generations, backups, finished
    /// runs' event histories or orphans.
    Deleted {
        /// How many.
        count: usize,
        /// Their size in bytes.
        bytes: u64,
    },
    /// Archived to cold storage path.
    Archived {
        /// Path to the archive file.
        archive_path: PathBuf,
    },
}

/// Response payload for `GET /api/retention`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionStatus {
    /// Current retention policies.
    pub policies: Vec<ArtifactRetentionPolicy>,
    /// Any policy violations detected.
    pub violations: Vec<RetentionViolation>,
}

/// A file under `.roko/` that no code writes or reads any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrphanFile {
    /// Where, relative to `.roko/`; the last component may hold one `*`.
    pub path: &'static str,
    /// Whether retention deletes it: `roko doctor` has listed it for a
    /// release. One it has listed for less is listed only.
    pub deleted: bool,
}

/// The files under `.roko/` that no code writes or reads any more.
///
/// `roko doctor` lists them (backlog 2128): Runner-v2's run ledger and gate
/// verdict log, the tool metrics and Lens samples nothing read (backlog
/// 2123, 2124), the per-run taint graphs under `custody/`, and the `.old`
/// copies roko serve's retention once renamed logs to (bug-77381a).
/// Retention deletes the ones doctor has listed since fa2e992bb
/// (2026-10-02), a release ago; the `.old` copies, listed since 2026-12-30,
/// are listed only.
pub const ORPHAN_FILES: &[OrphanFile] = &[
    OrphanFile {
        path: "state/run-ledger.jsonl",
        deleted: true,
    },
    OrphanFile {
        path: "gate-verdicts.jsonl",
        deleted: true,
    },
    OrphanFile {
        path: "learn/compounding.jsonl",
        deleted: true,
    },
    OrphanFile {
        path: "metrics/tool_metrics.jsonl",
        deleted: true,
    },
    OrphanFile {
        path: "metrics/telemetry-observations.jsonl",
        deleted: true,
    },
    OrphanFile {
        path: "metrics/prometheus.txt",
        deleted: true,
    },
    OrphanFile {
        path: "metrics/registry_snapshot.json",
        deleted: true,
    },
    OrphanFile {
        path: "custody/taint-graph-run-*.json",
        deleted: true,
    },
    OrphanFile {
        path: "roko.old",
        deleted: false,
    },
    OrphanFile {
        path: "chain-watcher.old",
        deleted: false,
    },
    OrphanFile {
        path: "engrams.old",
        deleted: false,
    },
];

// ---------------------------------------------------------------------------
// The table
// ---------------------------------------------------------------------------

/// The retention table under `config`'s settings (see the module docs).
///
/// Each log's archive age is the longer of the ages roko serve's retention
/// and `roko cache prune` applied before they shared this table, so neither
/// deletes sooner than it did; the cost log's is what `roko status` reads.
#[must_use]
pub fn retention_policies(config: &RetentionConfig) -> Vec<ArtifactRetentionPolicy> {
    let log = |path: &str, max_size_bytes: u64, days: u64| ArtifactRetentionPolicy {
        artifact: path.into(),
        path: path.into(),
        max_age_hours: days * DAY_HOURS,
        max_size_bytes,
        strategy: CompactionStrategy::Rotate,
    };
    let manual = |path: &str| ArtifactRetentionPolicy {
        artifact: path.into(),
        path: path.into(),
        max_age_hours: 0,
        max_size_bytes: 0,
        strategy: CompactionStrategy::Manual,
    };
    let mut policies = vec![
        log("episodes.jsonl", 50 * MIB, 14),
        log("events.jsonl", 50 * MIB, 14),
        log("learn/efficiency.jsonl", 20 * MIB, 30),
        log("learn/c-factor.jsonl", 10 * MIB, 30),
        // `roko status` sums the spend of the last 31 days from the log and
        // the archives rotated in them (roko-learn's `CostsLog`).
        log("learn/costs.jsonl", 0, 35),
        log("signals.jsonl", 0, 14),
        ArtifactRetentionPolicy {
            artifact: "learn/*.jsonl".into(),
            path: "learn".into(),
            max_age_hours: 14 * DAY_HOURS,
            max_size_bytes: 0,
            strategy: CompactionStrategy::RotateEach,
        },
        manual("learn/cascade-router.json"),
        manual("learn/experiments.json"),
        manual("learn/gate-thresholds.json"),
        ArtifactRetentionPolicy {
            artifact: "task-outputs/*".into(),
            path: "task-outputs".into(),
            max_age_hours: 14 * DAY_HOURS,
            max_size_bytes: 500 * MIB,
            strategy: CompactionStrategy::Archive,
        },
        ArtifactRetentionPolicy {
            artifact: "state/bak".into(),
            path: "state".into(),
            max_age_hours: 14 * DAY_HOURS,
            max_size_bytes: 0,
            strategy: CompactionStrategy::SweepBackups { keep: 10 },
        },
        ArtifactRetentionPolicy {
            artifact: "events-by-run/*, runtime-events-by-run/*".into(),
            path: "events-by-run".into(),
            max_age_hours: u64::from(config.run_history_days) * DAY_HOURS,
            max_size_bytes: 0,
            strategy: CompactionStrategy::RunHistory {
                keep: usize::try_from(config.run_history_keep).unwrap_or(usize::MAX),
            },
        },
    ];
    policies.extend(
        ORPHAN_FILES
            .iter()
            .filter(|orphan| orphan.deleted)
            .map(|orphan| ArtifactRetentionPolicy {
                artifact: orphan.path.into(),
                path: orphan.path.into(),
                max_age_hours: 0,
                max_size_bytes: 0,
                strategy: CompactionStrategy::Orphan,
            }),
    );
    policies
}

/// The table under the default `[retention]` settings.
#[must_use]
pub fn default_retention_policies() -> Vec<ArtifactRetentionPolicy> {
    retention_policies(&RetentionConfig::default())
}

// ---------------------------------------------------------------------------
// Check
// ---------------------------------------------------------------------------

/// Check each store against its retention policy and return any violations:
/// what [`apply_retention`] acts on.
///
/// `workdir` is the project root; stores are resolved under `workdir/.roko/`.
#[must_use]
pub fn check_retention(workdir: &Path, config: &RetentionConfig) -> Vec<RetentionViolation> {
    let roko_dir = RokoLayout::for_project(workdir).root().to_path_buf();
    let policies = retention_policies(config);
    let now = SystemTime::now();
    policies
        .iter()
        .flat_map(|policy| violations(&roko_dir, &policies, policy, now))
        .collect()
}

/// The table under `config` and what is due under it, as `GET
/// /api/retention` reports them.
#[must_use]
pub fn retention_status(workdir: &Path, config: &RetentionConfig) -> RetentionStatus {
    RetentionStatus {
        policies: retention_policies(config),
        violations: check_retention(workdir, config),
    }
}

/// A violation of `policy` at `path`.
fn violation(
    policy: &ArtifactRetentionPolicy,
    path: &Path,
    reason: ViolationReason,
    current: u64,
    limit: u64,
) -> RetentionViolation {
    RetentionViolation {
        artifact: policy.artifact.clone(),
        path: path.to_path_buf(),
        reason,
        current,
        limit,
    }
}

/// What `policy` finds over its limits under `roko_dir`, in a table of
/// `policies`.
fn violations(
    roko_dir: &Path,
    policies: &[ArtifactRetentionPolicy],
    policy: &ArtifactRetentionPolicy,
    now: SystemTime,
) -> Vec<RetentionViolation> {
    let path = roko_dir.join(&policy.path);
    let mut found = Vec::new();
    match &policy.strategy {
        CompactionStrategy::Rotate => found.extend(log_violations(policy, &path, now)),
        CompactionStrategy::RotateEach => {
            for log in logs_each(roko_dir, policies, policy) {
                found.extend(log_violations(policy, &log, now));
            }
        }
        CompactionStrategy::Archive => {
            let size = dir_total_size(&path).unwrap_or(0);
            if policy.max_size_bytes > 0 && size > policy.max_size_bytes {
                found.push(violation(
                    policy,
                    &path,
                    ViolationReason::Size,
                    size,
                    policy.max_size_bytes,
                ));
            }
            let age = dir_oldest_age_hours(&path).unwrap_or(0);
            if policy.max_age_hours > 0 && age > policy.max_age_hours {
                found.push(violation(
                    policy,
                    &path,
                    ViolationReason::Age,
                    age,
                    policy.max_age_hours,
                ));
            }
        }
        CompactionStrategy::SweepBackups { keep } => {
            let backups = bak_files_in_state(&path);
            if backups.len() > *keep {
                found.push(violation(
                    policy,
                    &path,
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
                    policy,
                    &path,
                    ViolationReason::Age,
                    oldest,
                    policy.max_age_hours,
                ));
            }
        }
        CompactionStrategy::RunHistory { keep } => {
            let expired = expired_histories(roko_dir, policy.max_age_hours, *keep, now);
            if let Some((oldest, file)) = expired
                .first()
                .and_then(|oldest| Some((oldest, oldest.files.first()?)))
            {
                found.push(violation(
                    policy,
                    &file.path,
                    ViolationReason::Age,
                    hours_between(oldest.written, now),
                    policy.max_age_hours,
                ));
            }
        }
        CompactionStrategy::Orphan => {
            for orphan in matching_files(roko_dir, &policy.path) {
                found.push(violation(
                    policy,
                    &orphan.path,
                    ViolationReason::Orphan,
                    orphan.size,
                    0,
                ));
            }
        }
        CompactionStrategy::Manual => {}
    }
    found
}

/// What the log at `path`'s policy finds over its limits: its live file at
/// its size, and its oldest archive past its age.
fn log_violations(
    policy: &ArtifactRetentionPolicy,
    path: &Path,
    now: SystemTime,
) -> Vec<RetentionViolation> {
    let mut found = Vec::new();
    let size = fs::metadata(path)
        .ok()
        .filter(fs::Metadata::is_file)
        .map(|metadata| metadata.len());
    if let Some(size) =
        size.filter(|size| policy.max_size_bytes > 0 && *size >= policy.max_size_bytes)
    {
        found.push(violation(
            policy,
            path,
            ViolationReason::Size,
            size,
            policy.max_size_bytes,
        ));
    }
    if let Some(oldest) = expired_archives(policy, path, now).first() {
        found.push(violation(
            policy,
            &oldest.path,
            ViolationReason::Age,
            hours_between(oldest.modified, now),
            policy.max_age_hours,
        ));
    }
    found
}

/// The live logs a [`CompactionStrategy::RotateEach`] policy covers: those
/// in its directory that no other entry of `policies` names.
fn logs_each(
    roko_dir: &Path,
    policies: &[ArtifactRetentionPolicy],
    policy: &ArtifactRetentionPolicy,
) -> Vec<PathBuf> {
    let directory = roko_dir.join(&policy.path);
    let named: BTreeSet<PathBuf> = policies
        .iter()
        .filter(|other| matches!(other.strategy, CompactionStrategy::Rotate))
        .map(|other| roko_dir.join(&other.path))
        .collect();
    crate::log_rotation::rotatable_jsonl_paths(&RokoLayout::new(roko_dir))
        .into_iter()
        .filter(|log| log.parent() == Some(directory.as_path()) && !named.contains(log))
        .collect()
}

/// The archive generations of the log at `path` that its policy's age lets
/// go, oldest first; none when the policy sets no age.
fn expired_archives(
    policy: &ArtifactRetentionPolicy,
    path: &Path,
    now: SystemTime,
) -> Vec<ArchiveGeneration> {
    if policy.max_age_hours == 0 {
        return Vec::new();
    }
    match crate::log_rotation::archive_generations_sync(path) {
        Ok(generations) => crate::log_rotation::expired_generations(
            &generations,
            Duration::from_secs(policy.max_age_hours.saturating_mul(3600)),
            now,
        )
        .to_vec(),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "retention: cannot list the log's archives");
            Vec::new()
        }
    }
}

/// The combined size of the archive generations of every log in
/// `policies`, under `roko_dir`.
#[must_use]
pub fn log_archive_bytes(roko_dir: &Path, policies: &[ArtifactRetentionPolicy]) -> u64 {
    policies
        .iter()
        .flat_map(|policy| match policy.strategy {
            CompactionStrategy::Rotate => vec![roko_dir.join(&policy.path)],
            CompactionStrategy::RotateEach => logs_each(roko_dir, policies, policy),
            _ => Vec::new(),
        })
        .flat_map(|log| crate::log_rotation::archive_generations_sync(&log).unwrap_or_default())
        .map(|generation| generation.size)
        .sum()
}

// ---------------------------------------------------------------------------
// Apply
// ---------------------------------------------------------------------------

/// Apply compaction for all stores that exceed their retention policies:
/// what [`check_retention`] reports.
///
/// When `dry_run` is true, violations are detected but no files are modified.
/// Returns the list of actions taken (or that would be taken).
pub fn apply_retention(
    workdir: &Path,
    config: &RetentionConfig,
    dry_run: bool,
) -> Vec<RetentionAction> {
    let roko_dir = RokoLayout::for_project(workdir).root().to_path_buf();
    apply_policies(&roko_dir, &retention_policies(config), dry_run)
}

/// [`apply_retention`] of `policies` to the stores under `roko_dir`.
pub fn apply_policies(
    roko_dir: &Path,
    policies: &[ArtifactRetentionPolicy],
    dry_run: bool,
) -> Vec<RetentionAction> {
    let now = SystemTime::now();
    let mut actions = Vec::new();

    for policy in policies {
        let path = roko_dir.join(&policy.path);
        let action = |path: &Path, action| RetentionAction {
            artifact: policy.artifact.clone(),
            path: path.to_path_buf(),
            action,
            dry_run,
        };
        match &policy.strategy {
            CompactionStrategy::Rotate => {
                actions.extend(apply_log(policy, &path, dry_run, now));
            }
            CompactionStrategy::RotateEach => {
                for log in logs_each(roko_dir, policies, policy) {
                    actions.extend(apply_log(policy, &log, dry_run, now));
                }
            }
            CompactionStrategy::Archive => {
                if violations(roko_dir, policies, policy, now).is_empty() {
                    continue;
                }
                let archive_dir = roko_dir.join("archive");
                let archive_path =
                    archive_dir.join(format!("{}.tar", policy.artifact.replace('/', "_")));
                if !dry_run {
                    let _ = fs::create_dir_all(&archive_dir);
                    // Move the artifact (or directory) to the archive location.
                    let _ = fs::rename(&path, &archive_path);
                }
                actions.push(action(&path, ActionKind::Archived { archive_path }));
            }
            CompactionStrategy::SweepBackups { keep } => {
                if violations(roko_dir, policies, policy, now).is_empty() {
                    continue;
                }
                let doomed = backups_past_retention(&path, policy.max_age_hours, *keep);
                let (count, bytes) = delete_files(
                    doomed.iter().map(|backup| {
                        let size = fs::metadata(backup).map_or(0, |metadata| metadata.len());
                        (backup.as_path(), size)
                    }),
                    dry_run,
                );
                actions.push(action(&path, ActionKind::Deleted { count, bytes }));
            }
            CompactionStrategy::RunHistory { keep } => {
                let expired = expired_histories(roko_dir, policy.max_age_hours, *keep, now);
                let (count, bytes) = delete_files(
                    expired
                        .iter()
                        .flat_map(|history| &history.files)
                        .map(|file| (file.path.as_path(), file.size)),
                    dry_run,
                );
                if count > 0 {
                    actions.push(action(&path, ActionKind::Deleted { count, bytes }));
                }
            }
            CompactionStrategy::Orphan => {
                let orphans = matching_files(roko_dir, &policy.path);
                let (count, bytes) = delete_files(
                    orphans
                        .iter()
                        .map(|orphan| (orphan.path.as_path(), orphan.size)),
                    dry_run,
                );
                if count > 0 {
                    actions.push(action(&path, ActionKind::Deleted { count, bytes }));
                }
            }
            CompactionStrategy::Manual => {}
        }
    }

    actions
}

/// Apply `policy` to the log at `path`: rotate it once it holds the policy's
/// size, then delete its archives past the policy's age.
fn apply_log(
    policy: &ArtifactRetentionPolicy,
    path: &Path,
    dry_run: bool,
    now: SystemTime,
) -> Vec<RetentionAction> {
    let action = |action| RetentionAction {
        artifact: policy.artifact.clone(),
        path: path.to_path_buf(),
        action,
        dry_run,
    };
    let mut actions = Vec::new();
    let over_size = log_violations(policy, path, now)
        .iter()
        .any(|violation| matches!(violation.reason, ViolationReason::Size));
    if over_size && (dry_run || rotate_log(policy, path)) {
        actions.push(action(ActionKind::Rotated));
    }
    // After the rotation: the archive it made is now the newest, which may
    // let the one before it go.
    let expired = expired_archives(policy, path, now);
    let (count, bytes) = delete_files(
        expired
            .iter()
            .map(|archive| (archive.path.as_path(), archive.size)),
        dry_run,
    );
    if count > 0 {
        actions.push(action(ActionKind::Deleted { count, bytes }));
    }
    actions
}

/// Rotate the JSONL log at `path` through `crate::log_rotation`, under the
/// lock its appenders take, if it still holds the policy's size once the lock
/// is held. Returns whether it did.
fn rotate_log(policy: &ArtifactRetentionPolicy, path: &Path) -> bool {
    match crate::log_rotation::rotate_if_needed_sync(path, policy.max_size_bytes / MIB) {
        Ok(rotation) => rotation.is_some(),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "retention: cannot rotate the log");
            false
        }
    }
}

/// Delete `files` (path and size), or count them on a dry run: how many went
/// and their bytes. Only a regular file is deleted, never what a link points
/// to.
fn delete_files<'a>(
    files: impl IntoIterator<Item = (&'a Path, u64)>,
    dry_run: bool,
) -> (usize, u64) {
    files
        .into_iter()
        .filter(|(path, _)| dry_run || remove(path))
        .fold((0, 0), |(count, bytes), (_, size)| {
            (count + 1, bytes + size)
        })
}

/// Delete the regular file at `path`; whether it was there to delete.
fn remove(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return false,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "retention: cannot read");
            return false;
        }
    }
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
// Run histories
// ---------------------------------------------------------------------------

/// One file retention may delete, with its size and last write.
#[derive(Debug, Clone)]
struct StoredFile {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
}

/// One run's event history: its index files, under both indexed logs.
#[derive(Debug)]
struct RunHistory {
    files: Vec<StoredFile>,
    /// Its last write: its newest index file's, or its manifest's.
    written: SystemTime,
    /// Whether the run is in progress or named by a checkpoint, so its
    /// history stays whatever its age.
    held: bool,
}

/// The run histories under `roko_dir` that a policy of `max_age_hours` and
/// `keep` lets go at `now`, oldest first. None when the policy sets no age,
/// or when a checkpoint does not read, since the run it names cannot be
/// told apart.
fn expired_histories(
    roko_dir: &Path,
    max_age_hours: u64,
    keep: usize,
    now: SystemTime,
) -> Vec<RunHistory> {
    if max_age_hours == 0 {
        return Vec::new();
    }
    let Some(mut histories) = run_histories(roko_dir) else {
        return Vec::new();
    };
    let max_age = Duration::from_secs(max_age_hours.saturating_mul(3600));
    histories.sort_by_key(|history| std::cmp::Reverse(history.written));
    let mut expired: Vec<RunHistory> = histories
        .into_iter()
        .skip(keep)
        .filter(|history| {
            !history.held
                && now
                    .duration_since(history.written)
                    .is_ok_and(|age| age >= max_age)
        })
        .collect();
    expired.reverse();
    expired
}

/// Every run history under `roko_dir`: the index files a run's manifest
/// names grouped as its run's, and each other index file as a run of its
/// own. `None` when a checkpoint does not read.
fn run_histories(roko_dir: &Path) -> Option<Vec<RunHistory>> {
    let layout = RokoLayout::new(roko_dir);
    let named = checkpoint_index_names(&layout)?;
    let mut indexes: BTreeMap<String, Vec<StoredFile>> = BTreeMap::new();
    for log in RUN_INDEXED_LOGS {
        let Ok(directory) = crate::run_index::run_index_dir(&roko_dir.join(log)) else {
            continue;
        };
        for file in regular_files(&directory) {
            if let Some(name) = file
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| is_index_name(name))
            {
                indexes.entry(name.to_string()).or_default().push(file);
            }
        }
    }

    let mut histories = Vec::new();
    for run in run_manifests(&layout) {
        let files: Vec<StoredFile> = run
            .index_names
            .iter()
            .filter_map(|name| indexes.remove(name))
            .flatten()
            .collect();
        if files.is_empty() {
            continue;
        }
        let written = files
            .iter()
            .map(|file| file.modified)
            .chain(run.modified)
            .max()
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let held = !run.closed || run.index_names.iter().any(|name| named.contains(name));
        histories.push(RunHistory {
            files,
            written,
            held,
        });
    }
    for (name, files) in indexes {
        let written = files
            .iter()
            .map(|file| file.modified)
            .max()
            .unwrap_or(SystemTime::UNIX_EPOCH);
        histories.push(RunHistory {
            files,
            written,
            held: named.contains(&name),
        });
    }
    Some(histories)
}

/// Whether `name` is a run index's: `<sha256 of the run id>.jsonl`, so
/// what else sits in an index directory, such as a repair's staging file,
/// is never taken for one.
fn is_index_name(name: &str) -> bool {
    name.strip_suffix(".jsonl").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// The name of run `run_id`'s index file, the same beside every indexed
/// log; `None` for an id no index can have.
fn index_name(run_id: &str) -> Option<String> {
    let path = crate::run_index::run_index_path(Path::new(RUN_INDEXED_LOGS[0]), run_id).ok()?;
    Some(path.file_name()?.to_str()?.to_string())
}

/// One run's manifest, as retention reads it.
struct RunManifest {
    /// The names of its index files: under its own id and each
    /// invocation's.
    index_names: BTreeSet<String>,
    /// Whether the run has closed.
    closed: bool,
    /// The manifest's last write.
    modified: Option<SystemTime>,
}

/// The manifests under `runs/`. A run directory whose manifest does not
/// read counts as a run that has not closed, under its directory's name.
fn run_manifests(layout: &RokoLayout) -> Vec<RunManifest> {
    #[derive(Deserialize)]
    struct Invocation {
        #[serde(default)]
        index_run_id: Option<String>,
    }
    #[derive(Deserialize)]
    struct Manifest {
        #[serde(default)]
        run_id: Option<String>,
        #[serde(default)]
        invocations: Vec<Invocation>,
        #[serde(default)]
        closed: Option<serde_json::Value>,
    }

    let mut manifests = Vec::new();
    for run_dir in real_dirs(&layout.runs_dir()) {
        let path = run_dir.join("manifest.json");
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        let dir_name = run_dir
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_string();
        let manifest = metadata
            .is_file()
            .then(|| fs::read(&path).ok())
            .flatten()
            .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).ok());
        let mut ids = vec![dir_name];
        let closed = match manifest {
            Some(manifest) => {
                ids.extend(manifest.run_id);
                ids.extend(
                    manifest
                        .invocations
                        .into_iter()
                        .filter_map(|invocation| invocation.index_run_id),
                );
                manifest.closed.is_some_and(|closed| !closed.is_null())
            }
            None => false,
        };
        manifests.push(RunManifest {
            index_names: ids.iter().filter_map(|id| index_name(id)).collect(),
            closed,
            modified: metadata.modified().ok(),
        });
    }
    manifests
}

/// The index names of the runs the checkpoints under `state/graph/` name,
/// current (`checkpoint.json`) or set aside (`checkpoint.json.bak.<ms>`).
/// `None` when one does not read, or the directory cannot be listed.
fn checkpoint_index_names(layout: &RokoLayout) -> Option<BTreeSet<String>> {
    #[derive(Deserialize)]
    struct Checkpoint {
        #[serde(default)]
        run_id: Option<String>,
    }

    let root = layout.graph_root();
    let mut names = BTreeSet::new();
    let plan_dirs = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(names),
        Err(error) => {
            tracing::warn!(%error, path = %root.display(), "retention: cannot list the checkpoints");
            return None;
        }
    };
    for plan_dir in plan_dirs {
        let plan_dir = plan_dir.ok()?.path();
        if !plan_dir.is_dir() {
            continue;
        }
        let files = fs::read_dir(&plan_dir).ok()?;
        for file in files {
            let file = file.ok()?.path();
            let is_checkpoint =
                file.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        let current = roko_core::layout::GRAPH_CHECKPOINT_FILE;
                        name == current
                            || name
                                .strip_prefix(current)
                                .is_some_and(|rest| rest.starts_with(".bak."))
                    });
            if !is_checkpoint || !file.is_file() {
                continue;
            }
            let Some(checkpoint) = fs::read(&file)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Checkpoint>(&bytes).ok())
            else {
                tracing::warn!(path = %file.display(), "retention: a checkpoint does not read; no run history goes");
                return None;
            };
            names.extend(checkpoint.run_id.as_deref().and_then(index_name));
        }
    }
    Some(names)
}

// ---------------------------------------------------------------------------
// Orphans
// ---------------------------------------------------------------------------

/// An orphan file under `.roko/`, as `roko doctor` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundOrphan {
    /// Its [`OrphanFile::path`] (a pattern for the files it matches).
    pub path: &'static str,
    /// How many files it matches: one for a plain path.
    pub files: usize,
    /// Their size in bytes.
    pub bytes: u64,
    /// Whether retention deletes them ([`OrphanFile::deleted`]).
    pub deleted: bool,
}

/// The [`ORPHAN_FILES`] under `roko_dir` that are there.
#[must_use]
pub fn orphan_files(roko_dir: &Path) -> Vec<FoundOrphan> {
    ORPHAN_FILES
        .iter()
        .filter_map(|orphan| {
            let found = matching_files(roko_dir, orphan.path);
            (!found.is_empty()).then(|| FoundOrphan {
                path: orphan.path,
                files: found.len(),
                bytes: found.iter().map(|file| file.size).sum(),
                deleted: orphan.deleted,
            })
        })
        .collect()
}

/// The regular files under `roko_dir` at `pattern`, whose last component may
/// hold one `*`.
fn matching_files(roko_dir: &Path, pattern: &str) -> Vec<StoredFile> {
    let path = roko_dir.join(pattern);
    let (Some(directory), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
    else {
        return Vec::new();
    };
    match name.split_once('*') {
        Some((prefix, suffix)) => regular_files(directory)
            .into_iter()
            .filter(|file| {
                file.path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.len() >= prefix.len() + suffix.len()
                            && name.starts_with(prefix)
                            && name.ends_with(suffix)
                    })
            })
            .collect(),
        None => stored_file(&path).into_iter().collect(),
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// The file at `path` when it is a regular file, never a link.
fn stored_file(path: &Path) -> Option<StoredFile> {
    let metadata = fs::symlink_metadata(path).ok()?;
    metadata.is_file().then(|| StoredFile {
        path: path.to_path_buf(),
        size: metadata.len(),
        modified: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
    })
}

/// The regular files in `directory`, which must be a real directory: none
/// when it is a link or missing.
fn regular_files(directory: &Path) -> Vec<StoredFile> {
    if !fs::symlink_metadata(directory).is_ok_and(|metadata| metadata.is_dir()) {
        return Vec::new();
    }
    fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| stored_file(&entry.path()))
        .collect()
}

/// The real directories in `directory`, never a link.
fn real_dirs(directory: &Path) -> Vec<PathBuf> {
    fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir()))
        .collect()
}

/// Whole hours from `then` to `now`; 0 for a time after `now`.
fn hours_between(then: SystemTime, now: SystemTime) -> u64 {
    now.duration_since(then)
        .map_or(0, |elapsed| elapsed.as_secs() / 3600)
}

fn file_age_hours(metadata: &fs::Metadata) -> Option<u64> {
    let elapsed = SystemTime::now()
        .duration_since(metadata.modified().ok()?)
        .ok()?;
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
            if let Ok(meta) = entry.metadata()
                && let Some(age) = file_age_hours(&meta)
            {
                oldest = Some(oldest.map_or(age, |prev: u64| prev.max(age)));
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
        let mut generations = crate::log_rotation::discover_archives_sync(log).unwrap();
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

    /// Write `contents` to `path`, its directories made, last written `days`
    /// ago.
    fn file_written_days_ago(path: &Path, contents: &str, days: u64) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
        written_hours_ago(path, days * DAY_HOURS);
        path.to_path_buf()
    }

    /// The actions an apply took, as `<artifact> <action>` lines.
    fn applied(actions: &[RetentionAction]) -> Vec<String> {
        actions
            .iter()
            .map(|action| format!("{} {:?}", action.artifact, action.action))
            .collect()
    }

    #[test]
    fn default_policies_cover_expected_artifacts() {
        let policies = default_retention_policies();

        let names: Vec<&str> = policies.iter().map(|p| p.artifact.as_str()).collect();
        for artifact in [
            "episodes.jsonl",
            "events.jsonl",
            "signals.jsonl",
            "learn/efficiency.jsonl",
            "learn/c-factor.jsonl",
            "learn/costs.jsonl",
            "learn/*.jsonl",
            "learn/cascade-router.json",
            "learn/experiments.json",
            "learn/gate-thresholds.json",
            "task-outputs/*",
            "state/bak",
            "events-by-run/*, runtime-events-by-run/*",
            "state/run-ledger.jsonl",
            "custody/taint-graph-run-*.json",
        ] {
            assert!(names.contains(&artifact), "missing {artifact} policy");
        }
        // No log the table rotates is one nothing writes: Runner-v2's run
        // ledger is an orphan to delete, the legacy signal log is read
        // only, and the text logs bound their own daily files.
        for policy in &policies {
            if matches!(policy.strategy, CompactionStrategy::Rotate) {
                for gone in ["ledger", "engrams", "roko.log", "chain-watcher.log"] {
                    assert!(!policy.path.contains(gone), "{gone}");
                }
            }
        }
        // The orphans doctor has not listed for a release stay.
        for listed_only in ["roko.old", "chain-watcher.old", "engrams.old"] {
            assert!(!names.contains(&listed_only), "{listed_only}");
        }
    }

    /// gap-e35f2b: each log's archives keep at least the window its readers
    /// read, and no less than roko serve's retention or `roko cache prune`
    /// kept them before they shared this table: two weeks, and the 31 days
    /// of spend `roko status` sums for the cost log.
    #[test]
    fn every_log_keeps_its_archives_as_long_as_its_readers_read_them() {
        let policies = default_retention_policies();
        let age_of = |artifact: &str| {
            policies
                .iter()
                .find(|policy| policy.artifact == artifact)
                .map(|policy| policy.max_age_hours)
                .unwrap_or_else(|| panic!("missing {artifact}"))
        };
        for policy in &policies {
            if matches!(
                policy.strategy,
                CompactionStrategy::Rotate | CompactionStrategy::RotateEach
            ) {
                assert!(
                    policy.max_age_hours >= 14 * DAY_HOURS,
                    "{}",
                    policy.artifact
                );
            }
        }
        assert!(age_of("learn/costs.jsonl") >= 32 * DAY_HOURS);
        assert!(age_of("learn/efficiency.jsonl") >= 30 * DAY_HOURS);
        assert!(age_of("learn/c-factor.jsonl") >= 30 * DAY_HOURS);
    }

    #[test]
    fn check_retention_detects_oversized_file() {
        let dir = tempdir().unwrap();
        let roko_dir = dir.path().join(".roko");
        fs::create_dir_all(&roko_dir).unwrap();

        // An episodes.jsonl far below the 50 MiB limit: no violation.
        let episodes_path = roko_dir.join("episodes.jsonl");
        let mut f = fs::File::create(&episodes_path).unwrap();
        writeln!(f, "{{}}").unwrap();

        let violations = check_retention(dir.path(), &RetentionConfig::default());
        assert!(violations.is_empty());
    }

    #[test]
    fn check_retention_returns_empty_for_missing_dir() {
        let dir = tempdir().unwrap();
        // No .roko/ directory at all.
        let violations = check_retention(dir.path(), &RetentionConfig::default());
        assert!(violations.is_empty());
    }

    #[test]
    fn apply_retention_dry_run_does_not_modify_files() {
        let dir = tempdir().unwrap();
        let roko_dir = dir.path().join(".roko");
        fs::create_dir_all(roko_dir.join("learn")).unwrap();

        let episodes_path = roko_dir.join("episodes.jsonl");
        fs::write(&episodes_path, "line1\nline2\nline3\n").unwrap();

        let actions = apply_retention(dir.path(), &RetentionConfig::default(), true);
        // Small file should not trigger any action.
        assert!(actions.is_empty());

        // Verify file is untouched.
        let content = fs::read_to_string(&episodes_path).unwrap();
        assert_eq!(content, "line1\nline2\nline3\n");
    }

    /// bug-a40f30: a row an appender is writing while retention runs is kept
    /// whole. The appender holds the log's lock (as every appender does,
    /// `crate::log_rotation`) and has written half its row; retention must
    /// wait for it, so the row's second half completes it instead of being
    /// cut off by a rewrite.
    #[test]
    fn a_row_appended_during_retention_is_kept() {
        let dir = tempdir().unwrap();
        let log = dir.path().join(".roko/learn/c-factor.jsonl");
        seed_log(&log, 11_000);

        let lock = crate::log_rotation::lock_jsonl(&log).unwrap();
        let mut appender = fs::OpenOptions::new().append(true).open(&log).unwrap();
        appender.write_all(br#"{"appended":1,"no"#).unwrap();
        let workdir = dir.path().to_path_buf();
        let retention = std::thread::spawn(move || {
            apply_retention(&workdir, &RetentionConfig::default(), false)
        });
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

        let reported: Vec<(String, PathBuf)> =
            check_retention(dir.path(), &RetentionConfig::default())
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

        let actions: Vec<String> = apply_retention(dir.path(), &RetentionConfig::default(), false)
            .iter()
            .map(|action| format!("{:?}", action.action))
            .collect();
        assert_eq!(actions, ["Rotated", "Deleted { count: 2, bytes: 36 }"]);

        assert_eq!(fs::metadata(&log).unwrap().len(), 0, "a new live log");
        assert!(!expired.exists());
        assert!(!newest_before.exists(), "the rotation made a newer archive");
        let archives = crate::log_rotation::discover_archives_sync(&log).unwrap();
        assert_eq!(archives.len(), 1);
        let rotated = fs::read_to_string(&archives[0]).unwrap();
        assert_eq!(rotated.lines().count(), 11_000, "every row is kept");
        assert!(check_retention(dir.path(), &RetentionConfig::default()).is_empty());
    }

    /// gap-e35f2b: the learn logs no entry names keep their archives two
    /// weeks, the newest whatever its age, and the cost log keeps the month
    /// `roko status` sums; neither is rotated sooner than its appenders do.
    #[test]
    fn learn_logs_expire_their_archives_by_their_readers_windows() {
        let dir = tempdir().unwrap();
        let learn = dir.path().join(".roko/learn");
        let archive = |log: &str, stamp: &str, days: u64| {
            file_written_days_ago(
                &learn.join(format!("{log}.{stamp}.jsonl")),
                "{\"archived\":true}\n",
                days,
            )
        };
        fs::create_dir_all(&learn).unwrap();
        fs::write(learn.join("run-metrics.jsonl"), "{}\n").unwrap();
        fs::write(learn.join("costs.jsonl"), "{}\n").unwrap();
        let metrics_old = archive("run-metrics", "20261101T000000Z", 40);
        let metrics_last_month = archive("run-metrics", "20261201T000000Z", 20);
        let metrics_newest = archive("run-metrics", "20261228T000000Z", 2);
        let costs_last_month = archive("costs", "20261201T000000Z", 20);
        let costs_newest = archive("costs", "20261228T000000Z", 2);
        let costs_old = archive("costs", "20261101T000000Z", 40);

        let actions = applied(&apply_retention(
            dir.path(),
            &RetentionConfig::default(),
            false,
        ));

        assert_eq!(
            actions,
            [
                "learn/costs.jsonl Deleted { count: 1, bytes: 18 }",
                "learn/*.jsonl Deleted { count: 2, bytes: 36 }",
            ]
        );
        assert!(!metrics_old.exists() && !metrics_last_month.exists());
        assert!(metrics_newest.exists());
        assert!(!costs_old.exists());
        assert!(costs_last_month.exists(), "roko status still sums it");
        assert!(costs_newest.exists());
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
    fn backups_past_retention_are_the_excess_backups() {
        let dir = tempdir().unwrap();
        let state_dir = dir.path().join("state");
        fs::create_dir_all(&state_dir).unwrap();

        // Create 15 .bak.* files.
        for i in 0..15u32 {
            fs::write(state_dir.join(format!("executor.json.bak.{i}")), b"backup").unwrap();
        }

        // keep_count = 10, no age limit.
        let doomed = backups_past_retention(&state_dir, 0, 10);
        assert_eq!(doomed.len(), 5, "the 5 excess backups go");
    }

    #[test]
    fn backups_past_retention_are_none_when_under_count() {
        let dir = tempdir().unwrap();
        let state_dir = dir.path().join("state");
        fs::create_dir_all(&state_dir).unwrap();

        for i in 0..5u32 {
            fs::write(state_dir.join(format!("run-state.json.bak.{i}")), b"bak").unwrap();
        }

        assert!(
            backups_past_retention(&state_dir, 0, 10).is_empty(),
            "nothing goes under keep_count"
        );
        assert_eq!(bak_files_in_state(&state_dir).len(), 5);
    }

    #[test]
    fn backups_past_retention_ignore_non_bak_files() {
        let dir = tempdir().unwrap();
        let state_dir = dir.path().join("state");
        fs::create_dir_all(&state_dir).unwrap();

        // Normal state files (must not be touched).
        fs::write(state_dir.join("executor.json"), b"{}").unwrap();
        fs::write(state_dir.join("state-snapshot.json"), b"{}").unwrap();
        // Two bak files, keep_count = 1.
        fs::write(state_dir.join("executor.json.bak.123"), b"bak").unwrap();
        fs::write(state_dir.join("executor.json.bak.456"), b"bak").unwrap();

        let doomed = backups_past_retention(&state_dir, 0, 1);
        assert_eq!(doomed.len(), 1, "only one excess bak goes");
        assert!(
            doomed
                .iter()
                .all(|path| path.to_string_lossy().contains(".bak."))
        );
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

        let actions = applied(&apply_retention(
            dir.path(),
            &RetentionConfig::default(),
            false,
        ));

        assert_eq!(actions, ["state/bak Deleted { count: 2, bytes: 6 }"]);
        assert_eq!(bak_files_in_state(&state_dir).len(), 10);
        assert!(state_dir.join("executor.json").exists());
        assert!(
            !state_dir.join("executor.json.bak.0").exists(),
            "the oldest went"
        );
    }

    // -- Run histories -------------------------------------------------------

    /// A workspace's `.roko/`, with runs, checkpoints and run indexes.
    struct Workspace {
        _dir: tempfile::TempDir,
        root: PathBuf,
    }

    impl Workspace {
        fn new() -> Self {
            let dir = tempdir().unwrap();
            let root = dir.path().to_path_buf();
            fs::create_dir_all(root.join(".roko")).unwrap();
            Self { _dir: dir, root }
        }

        fn roko(&self) -> PathBuf {
            RokoLayout::for_project(&self.root).root().to_path_buf()
        }

        /// Run `run_id`'s index beside `log`, last written `days` ago.
        fn index(&self, log: &str, run_id: &str, days: u64) -> PathBuf {
            let path = crate::run_index::run_index_path(&self.roko().join(log), run_id).unwrap();
            file_written_days_ago(&path, INDEX_ROW, days)
        }

        /// Run `run_id`'s manifest, closed or not, with its invocations'
        /// index ids, last written `days` ago.
        fn manifest(&self, run_id: &str, closed: bool, index_ids: &[&str], days: u64) {
            let invocations: Vec<serde_json::Value> = index_ids
                .iter()
                .map(|id| serde_json::json!({ "index_run_id": id }))
                .collect();
            let closed = closed.then(|| serde_json::json!({ "status": "succeeded" }));
            let manifest = serde_json::json!({
                "run_id": run_id,
                "invocations": invocations,
                "closed": closed,
            });
            file_written_days_ago(&self.manifest_path(run_id), &manifest.to_string(), days);
        }

        fn manifest_path(&self, run_id: &str) -> PathBuf {
            RokoLayout::new(self.roko())
                .run_dir(run_id)
                .join("manifest.json")
        }

        /// Plan `plan`'s checkpoint naming run `run_id` at `status`, under
        /// `file` (`checkpoint.json`, or a set-aside name).
        fn checkpoint(&self, plan: &str, file: &str, run_id: &str, status: &str) -> PathBuf {
            let path = RokoLayout::new(self.roko()).graph_plan_dir(plan).join(file);
            let manifest = serde_json::json!({
                "run_id": run_id,
                "plan_id": plan,
                "status": status,
            });
            file_written_days_ago(&path, &manifest.to_string(), 90)
        }

        /// What an apply under `config` did to the run histories.
        fn apply(&self, config: &RetentionConfig) -> Vec<String> {
            applied(&apply_retention(&self.root, config, false))
                .into_iter()
                .filter(|line| line.starts_with("events-by-run"))
                .collect()
        }
    }

    /// What each index file of these tests holds.
    const INDEX_ROW: &str = "{\"type\":\"run_started\"}\n";

    /// A window of `days` that keeps no run for being among the newest.
    fn window(days: u32) -> RetentionConfig {
        RetentionConfig {
            run_history_days: days,
            run_history_keep: 0,
        }
    }

    /// gap-e35f2b: a finished run's event history goes, both its indexes,
    /// once older than the window, as does an index no run's manifest names;
    /// a run in progress keeps its history however old, as do the run a
    /// plan's checkpoint names (resumable, and its plan's last run) and the
    /// run a set-aside checkpoint names (which `roko resume` puts back). The
    /// runs' own records stay.
    #[test]
    fn a_finished_runs_history_goes_and_a_running_or_resumable_ones_stays() {
        let workspace = Workspace::new();
        let finished = [
            workspace.index("events.jsonl", "run-finished", 60),
            workspace.index("runtime-events.jsonl", "run-finished", 60),
        ];
        workspace.manifest("run-finished", true, &[], 60);
        let running = workspace.index("events.jsonl", "run-running", 60);
        workspace.manifest("run-running", false, &[], 60);
        let resumable = workspace.index("events.jsonl", "run-resumable", 60);
        workspace.manifest("run-resumable", true, &[], 60);
        workspace.checkpoint("plan-a", "checkpoint.json", "run-resumable", "interrupted");
        let set_aside = workspace.index("events.jsonl", "run-set-aside", 60);
        workspace.manifest("run-set-aside", true, &[], 60);
        workspace.checkpoint(
            "plan-b",
            "checkpoint.json.bak.1767000000000",
            "run-set-aside",
            "failed",
        );
        let recent = workspace.index("events.jsonl", "run-recent", 2);
        workspace.manifest("run-recent", true, &[], 2);
        let unnamed_old = workspace.index("events.jsonl", "chat-old", 60);
        let unnamed_new = workspace.index("events.jsonl", "chat-new", 1);

        let due: Vec<RetentionViolation> = check_retention(&workspace.root, &window(30))
            .into_iter()
            .filter(|violation| violation.artifact.starts_with("events-by-run"))
            .collect();
        assert_eq!(due.len(), 1, "{due:?}");

        let actions = workspace.apply(&window(30));

        assert_eq!(
            actions,
            [format!(
                "events-by-run/*, runtime-events-by-run/* Deleted {{ count: 3, bytes: {} }}",
                3 * INDEX_ROW.len()
            )]
        );
        assert!(finished.iter().all(|index| !index.exists()));
        assert!(!unnamed_old.exists());
        for kept in [&running, &resumable, &set_aside, &recent, &unnamed_new] {
            assert!(kept.exists(), "{}", kept.display());
        }
        assert!(
            workspace.manifest_path("run-finished").exists(),
            "its records stay"
        );
    }

    /// The newest runs keep their histories whatever their age, and a
    /// window of 0 days keeps every run's.
    #[test]
    fn the_newest_run_histories_stay_and_a_zero_window_keeps_all() {
        let workspace = Workspace::new();
        let oldest = workspace.index("events.jsonl", "run-1", 90);
        let older = workspace.index("events.jsonl", "run-2", 80);
        let newer = workspace.index("events.jsonl", "run-3", 70);
        for (run, days) in [("run-1", 90), ("run-2", 80), ("run-3", 70)] {
            workspace.manifest(run, true, &[], days);
        }

        assert!(workspace.apply(&window(0)).is_empty());
        assert!(oldest.exists() && older.exists() && newer.exists());

        let keep_two = RetentionConfig {
            run_history_days: 30,
            run_history_keep: 2,
        };
        assert_eq!(workspace.apply(&keep_two).len(), 1);
        assert!(!oldest.exists());
        assert!(older.exists() && newer.exists());
    }

    /// A resumed run's history, one index per part, goes or stays whole: a
    /// part written recently keeps the earlier part's index too.
    #[test]
    fn a_resumed_runs_history_goes_or_stays_whole() {
        let workspace = Workspace::new();
        let first_part = workspace.index("events.jsonl", "run-resumed", 60);
        let second_part = workspace.index("events.jsonl", "graph-resume-1", 3);
        workspace.manifest("run-resumed", true, &["run-resumed", "graph-resume-1"], 60);

        assert!(workspace.apply(&window(30)).is_empty());
        assert!(first_part.exists() && second_part.exists());

        written_hours_ago(&second_part, 50 * DAY_HOURS);
        assert_eq!(workspace.apply(&window(30)).len(), 1);
        assert!(!first_part.exists() && !second_part.exists());
    }

    /// A checkpoint that does not read could name any run, so no history
    /// goes; a run directory whose manifest does not read keeps its run's.
    #[test]
    fn an_unreadable_checkpoint_or_manifest_keeps_the_histories() {
        let workspace = Workspace::new();
        let old = workspace.index("events.jsonl", "run-old", 60);
        workspace.manifest("run-old", true, &[], 60);
        let garbled = workspace.index("events.jsonl", "run-garbled", 60);
        file_written_days_ago(&workspace.manifest_path("run-garbled"), "{not json", 60);
        let checkpoint = workspace.checkpoint("plan-a", "checkpoint.json", "run-x", "running");
        fs::write(&checkpoint, "{torn").unwrap();

        assert!(workspace.apply(&window(30)).is_empty());
        assert!(old.exists() && garbled.exists());

        fs::remove_file(&checkpoint).unwrap();
        assert_eq!(workspace.apply(&window(30)).len(), 1);
        assert!(!old.exists());
        assert!(garbled.exists(), "its manifest does not say it ended");
    }

    /// Retention deletes nothing through a link: a link named like an index
    /// keeps what it points at, and an index directory that is a link is
    /// not read; and a file in an index directory not named like an index is
    /// not one.
    #[cfg(unix)]
    #[test]
    fn run_history_retention_follows_no_link() {
        let workspace = Workspace::new();
        let outside = tempdir().unwrap();
        let target = file_written_days_ago(&outside.path().join("kept.jsonl"), "{}\n", 60);
        let linked_index =
            crate::run_index::run_index_path(&workspace.roko().join("events.jsonl"), "run-linked")
                .unwrap();
        fs::create_dir_all(linked_index.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&target, &linked_index).unwrap();
        let staging = file_written_days_ago(
            &linked_index.with_file_name(".x.jsonl.repair-1-2.tmp"),
            "{}\n",
            60,
        );
        let outside_index = file_written_days_ago(
            &outside.path().join(format!("{}.jsonl", "a".repeat(64))),
            "{}\n",
            60,
        );
        std::os::unix::fs::symlink(
            outside.path(),
            workspace.roko().join("runtime-events-by-run"),
        )
        .unwrap();

        assert!(workspace.apply(&window(30)).is_empty());
        assert!(target.exists() && linked_index.exists() && staging.exists());
        assert!(outside_index.exists());
    }

    // -- Orphans -------------------------------------------------------------

    /// gap-e35f2b: the files `roko doctor` has listed as orphans for a
    /// release go, every match of a pattern with them; one it has listed for
    /// less, and a file no pattern matches, stay.
    #[test]
    fn orphans_listed_for_a_release_are_deleted() {
        let workspace = Workspace::new();
        let roko = workspace.roko();
        let ledger = file_written_days_ago(&roko.join("state/run-ledger.jsonl"), "{}\n", 1);
        let graphs = [
            file_written_days_ago(&roko.join("custody/taint-graph-run-1.json"), "{}", 1),
            file_written_days_ago(&roko.join("custody/taint-graph-run-2.json"), "{}", 1),
        ];
        let other = file_written_days_ago(&roko.join("custody/other.json"), "{}", 1);
        let old_copy = file_written_days_ago(&roko.join("roko.old"), "log\n", 1);

        let found = orphan_files(&roko);
        assert_eq!(
            found
                .iter()
                .map(|orphan| (orphan.path, orphan.files, orphan.deleted))
                .collect::<Vec<_>>(),
            [
                ("state/run-ledger.jsonl", 1, true),
                ("custody/taint-graph-run-*.json", 2, true),
                ("roko.old", 1, false),
            ]
        );

        let actions = applied(&apply_retention(
            &workspace.root,
            &RetentionConfig::default(),
            false,
        ));
        assert_eq!(
            actions,
            [
                "state/run-ledger.jsonl Deleted { count: 1, bytes: 3 }",
                "custody/taint-graph-run-*.json Deleted { count: 2, bytes: 4 }",
            ]
        );
        assert!(!ledger.exists() && graphs.iter().all(|graph| !graph.exists()));
        assert!(other.exists() && old_copy.exists());
    }
}
