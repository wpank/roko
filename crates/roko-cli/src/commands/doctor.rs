//! `roko doctor`: diagnose the workspace's setup, or one area of it (`disk`,
//! `network`, `clean`).

use crate::*;

/// `roko doctor`'s options, as clap parses them.
#[derive(Debug, clap::Args)]
pub(crate) struct DoctorArgs {
    /// Limit diagnostics to one area (`disk` or `network`).
    #[arg(value_enum)]
    pub(crate) subject: Option<DoctorSubject>,
    /// roko-serve base URL or explicit health endpoint to probe.
    #[arg(long)]
    pub(crate) serve_url: Option<String>,
    /// With `disk`: remove the leftover attempt checkouts of plans whose
    /// checkpoint succeeded, failed or was cancelled, once untouched for
    /// 7 days, unless they have changes. Their branches are kept.
    #[arg(long)]
    pub(crate) fix: bool,
}

pub(crate) async fn cmd_doctor(cli: &Cli, args: DoctorArgs) -> Result<i32> {
    let DoctorArgs {
        subject,
        serve_url,
        fix,
    } = args;
    if fix && !matches!(subject, Some(DoctorSubject::Disk)) {
        anyhow::bail!("--fix applies only to `roko doctor disk`");
    }
    let workdir = resolve_workdir(cli);
    // `doctor clean` removes orphaned files and `doctor disk --fix` leftover
    // attempt checkouts (exclusive); all other doctor variants are read-only
    // and use a shared lock so they can coexist with an active plan runner.
    // A running roko serve holds the workspace exclusively for its life: the
    // read-only variants then read beside it without the lock, and say so
    // (bug-1f5406).
    let roko_dir = roko_fs::RokoLayout::for_project(&workdir)
        .root()
        .to_path_buf();
    let mut beside_serve = None;
    let _lock = if matches!(subject, Some(DoctorSubject::Clean)) || fix {
        Some(roko_cli::workspace_lock::acquire_workspace_lock(&roko_dir)?)
    } else {
        match roko_cli::workspace_lock::acquire_read_lock(&workdir)? {
            roko_cli::workspace_lock::ReadLock::Shared(lock) => Some(lock),
            roko_cli::workspace_lock::ReadLock::BesideServe(serve) => {
                beside_serve = Some(serve);
                None
            }
        }
    };
    if let Some(serve) = &beside_serve
        && !cli.json
        && matches!(subject, Some(DoctorSubject::Disk | DoctorSubject::Network))
    {
        println!(
            "note: roko serve (PID {}, {}) holds this workspace, so doctor read it without the \
             workspace lock",
            serve.pid, serve.url
        );
    }
    if matches!(subject, Some(DoctorSubject::Clean)) {
        let removed = roko_cli::doctor::clean_orphaned_files(&workdir);
        if cli.json {
            println!(
                "{}",
                serde_json::json!({
                    "cleaned": removed.len(),
                    "files": removed.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
                })
            );
        } else {
            if removed.is_empty() {
                println!("No orphaned files found.");
            } else {
                println!("Cleaned {} orphaned file(s):", removed.len());
                for path in &removed {
                    println!("  removed: {}", path.display());
                }
            }
        }
        return Ok(0);
    }
    if matches!(subject, Some(DoctorSubject::Disk)) {
        // `--fix` holds the runner lock too, so no plan run is live while it
        // removes checkouts, and none can start (gap-f67a72).
        let leftovers = if fix {
            let _runner = roko_cli::workspace_lock::acquire_runner_lock(
                roko_fs::RokoLayout::for_project(&workdir).root(),
            )?;
            Some(roko_cli::doctor::fix_leftover_checkouts(&workdir).await)
        } else {
            None
        };
        let report = roko_cli::doctor::run_disk_doctor(&workdir, cli.config.as_deref()).await;
        if cli.json {
            let mut json = serde_json::to_value(&report)?;
            if let Some(leftovers) = &leftovers {
                json["leftover_checkouts"] = serde_json::to_value(leftovers)?;
            }
            println!("{}", serde_json::to_string_pretty(&json)?);
        } else {
            if let Some(leftovers) = &leftovers {
                print!("{}", roko_cli::doctor::render_leftover_checkouts(leftovers));
            }
            print!("{}", report.render_human());
        }
        return Ok(report.exit_code());
    }
    if matches!(subject, Some(DoctorSubject::Network)) {
        let report = roko_cli::doctor::run_network_doctor(roko_cli::doctor::NetworkDoctorOptions {
            workdir,
            config_override: cli.config.clone(),
            probe_timeout: roko_cli::doctor::DEFAULT_NETWORK_PROBE_TIMEOUT,
        })
        .await;
        if cli.json {
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            print!("{}", report.render_human());
        }
        return Ok(report.exit_code());
    }

    let report = roko_cli::doctor::run_doctor(&roko_cli::doctor::DoctorOptions {
        workdir,
        config_override: cli.config.clone(),
        serve_url,
        credentials: roko_cli::doctor::CredentialProbe::Environment,
        beside_serve,
    })
    .await?;

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        let reporter = roko_cli::cli_reporter::CliReporter::from_flags(false, false);
        // Print detailed check output via the existing renderer, then emit a
        // structured summary line using CliReporter so the overall health
        // status is visually consistent with other commands.
        print!("{}", report.render_human());
        let summary = &report.summary;
        let summary_msg = format!(
            "{} ok · {} warn · {} fail · {} skipped",
            summary.ok, summary.warn, summary.fail, summary.skipped
        );
        if report.healthy {
            reporter.success(&summary_msg);
        } else {
            reporter.error(&summary_msg);
        }
    }

    Ok(report.exit_code())
}
