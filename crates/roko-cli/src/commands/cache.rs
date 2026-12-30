//! Workspace-local target, evidence and log cache lifecycle, and `.roko/`'s
//! retention table (`roko_fs::retention`), which `roko serve` applies on its
//! own and `roko cache prune --apply` applies where no serve runs.

use crate::{Cli, EXIT_FAILURE, EXIT_SUCCESS, resolve_workdir};
use anyhow::{Context as _, Result};
use clap::Subcommand;
use roko_fs::retention::{ActionKind, RetentionAction};
use roko_fs::{CacheCleanupPolicy, CacheCleanupReport, cleanup_workspace_caches};
use std::path::Path;
use std::time::Duration;

/// Workspace-local build and evidence cache lifecycle.
#[derive(Debug, Subcommand)]
pub(crate) enum CacheCmd {
    /// Report cache pressure, protected/eligible entries and what `.roko/`'s
    /// retention has due, without deleting.
    Status,
    /// Plan a safe prune, `.roko/`'s retention included; pass --apply to
    /// perform it.
    Prune {
        /// Perform deletion. Without this flag the command is read-only.
        #[arg(long)]
        apply: bool,
        /// Combined target budget across linked worktrees.
        #[arg(long, default_value_t = 96)]
        target_budget_gb: u64,
        /// Terminal run-evidence budget.
        #[arg(long, default_value_t = 2048)]
        evidence_budget_mb: u64,
        /// Minimum age of incremental partitions selected under pressure.
        #[arg(long, default_value_t = 6)]
        min_age_hours: u64,
        /// Maximum age of terminal evidence. Log archives and run histories
        /// keep what the retention table and `[retention]` say.
        #[arg(long, default_value_t = 14)]
        max_evidence_age_days: u64,
        /// Number of newest terminal evidence runs always retained.
        #[arg(long, default_value_t = 10)]
        keep_runs: usize,
    },
}

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

pub(crate) async fn cmd_cache(cli: &Cli, cmd: CacheCmd) -> Result<i32> {
    let (workdir, mut policy, apply) = match cmd {
        CacheCmd::Status => (resolve_workdir(cli), CacheCleanupPolicy::default(), false),
        CacheCmd::Prune {
            apply,
            target_budget_gb,
            evidence_budget_mb,
            min_age_hours,
            max_evidence_age_days,
            keep_runs,
        } => {
            let policy = CacheCleanupPolicy {
                target_budget_bytes: target_budget_gb.saturating_mul(GIB),
                evidence_budget_bytes: evidence_budget_mb.saturating_mul(MIB),
                min_incremental_age: Duration::from_secs(min_age_hours.saturating_mul(3600)),
                max_evidence_age: Duration::from_secs(max_evidence_age_days.saturating_mul(86_400)),
                preserve_evidence_runs: keep_runs,
                ..CacheCleanupPolicy::default()
            };
            (resolve_workdir(cli), policy, apply)
        }
    };
    // The windows the workspace set: a config that does not read stops the
    // command rather than let the defaults delete what it keeps longer.
    policy.retention = roko_core::config::loader::load_config_unified(&workdir)
        .with_context(|| {
            format!(
                "read {}'s config for its [retention] settings",
                workdir.display()
            )
        })?
        .retention;

    let report = cleanup_workspace_caches(&workdir, policy, apply)
        .await
        .with_context(|| format!("inspect caches under {}", workdir.display()))?;
    if cli.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_report(&workdir, &report);
    }
    Ok(if apply && report.failed_count > 0 {
        EXIT_FAILURE
    } else {
        EXIT_SUCCESS
    })
}

fn print_report(workdir: &Path, report: &CacheCleanupReport) {
    println!("cache lifecycle: {}", workdir.display());
    println!("  target artifacts: {}", human_bytes(report.target_bytes));
    println!("  run evidence:     {}", human_bytes(report.evidence_bytes));
    println!(
        "  log archives:     {}",
        human_bytes(report.log_archive_bytes)
    );
    println!("  eligible:         {}", human_bytes(report.eligible_bytes));
    if report.candidates.is_empty() {
        println!("  candidates:       none");
    } else {
        println!("  candidates:");
        for candidate in report.candidates.iter().take(50) {
            println!(
                "    {:>8}  risk={:?}  {}  {}",
                human_bytes(candidate.size_bytes),
                candidate.cold_build_risk,
                candidate.path.display(),
                candidate.reason
            );
        }
        if report.candidates.len() > 50 {
            println!("    ... {} more", report.candidates.len() - 50);
        }
    }
    print_retention(&report.retention);
    if report.dry_run {
        println!("dry run: nothing deleted; use `roko cache prune --apply` to apply this plan");
    } else {
        println!(
            "reclaimed: {} across {} entries ({} skipped/failed)",
            human_bytes(report.reclaimed_bytes),
            report.removed_count,
            report.failed_count
        );
    }
    if !report.protected.is_empty() {
        println!("protected entries: {}", report.protected.len());
    }
}

/// The retention table's actions, one line each: due in a dry run, done in
/// an apply.
fn print_retention(actions: &[RetentionAction]) {
    if actions.is_empty() {
        println!("  retention:        nothing due");
        return;
    }
    println!("  retention:");
    for action in actions {
        match &action.action {
            ActionKind::Rotated => println!("    rotate   {}", action.artifact),
            ActionKind::Deleted { count, bytes } => println!(
                "    delete   {}: {count} file{}, {}",
                action.artifact,
                if *count == 1 { "" } else { "s" },
                human_bytes(*bytes)
            ),
            ActionKind::Archived { archive_path } => println!(
                "    archive  {} to {}",
                action.artifact,
                archive_path.display()
            ),
        }
    }
}

fn human_bytes(bytes: u64) -> String {
    if bytes >= GIB {
        format!("{:.1} GiB", bytes as f64 / GIB as f64)
    } else if bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}
