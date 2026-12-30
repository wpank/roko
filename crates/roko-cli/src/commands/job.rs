//! `roko job`: the workspace's marketplace jobs in `.roko/jobs/`, and the
//! roko serve job routes. One function per subcommand.

use crate::*;
use roko_cli::cli_output::CommandFailure;

#[derive(Debug, Subcommand)]
pub(crate) enum JobCmd {
    /// List all marketplace jobs.
    List {
        /// Filter by status (open, assigned, in_progress, submitted, completed, failed, cancelled).
        #[arg(long)]
        status: Option<String>,
    },
    /// Create a new marketplace job.
    Create(JobCreateArgs),
    /// Match a proposed job against registered agents via roko-serve.
    Match(JobMatchArgs),
    /// Show details for a specific job.
    Show {
        /// Job ID.
        id: String,
    },
    /// Execute a job (locally or via roko-serve).
    Execute {
        /// Job ID.
        id: String,
        /// roko-serve base URL. If set, POST to /api/jobs/{id}/execute.
        #[arg(long)]
        serve_url: Option<String>,
    },
    /// Cancel a job.
    Cancel {
        /// Job ID.
        id: String,
    },
    /// Recover an interrupted in_progress job.
    ///
    /// If the job has a durable submission, it completes. Otherwise it
    /// transitions back to open for re-execution.
    Recover {
        /// Job ID.
        id: String,
    },
}

/// `roko job create`'s arguments.
#[derive(Debug, clap::Args)]
pub(crate) struct JobCreateArgs {
    /// Job title.
    title: String,
    /// Job type: research, coding_task, chain_monitor, chain_analysis, review, documentation, testing.
    #[arg(long, default_value = "research")]
    r#type: String,
    /// Job description.
    #[arg(long, default_value = "")]
    description: String,
    /// Priority: low, medium, high, critical.
    #[arg(long, default_value = "medium")]
    priority: String,
    /// Auto-execute the job when the runner picks it up.
    #[arg(long)]
    auto_execute: bool,
    /// Associated plan ID.
    #[arg(long)]
    plan_id: Option<String>,
    /// Tag (repeatable, e.g. --tag rust --tag cli).
    #[arg(long)]
    tag: Vec<String>,
    /// Reward string, e.g. "2500 KORAI".
    #[arg(long)]
    reward: Option<String>,
    /// Identity of the poster.
    #[arg(long)]
    posted_by: Option<String>,
}

/// `roko job match`'s arguments.
#[derive(Debug, clap::Args)]
pub(crate) struct JobMatchArgs {
    /// Job title.
    title: String,
    /// roko-serve base URL.
    #[arg(long, default_value = "http://localhost:6677")]
    serve_url: String,
    /// Job description.
    #[arg(long, default_value = "")]
    description: String,
    /// Primary implementation language, also treated as a required skill.
    #[arg(long)]
    language: Option<String>,
    /// Minimum agent tier: Unverified, Verified, Trusted, Expert, Pioneer.
    #[arg(long)]
    min_tier: Option<String>,
    /// Reward string, e.g. "2500 KORAI".
    #[arg(long, default_value = "")]
    reward: String,
    /// Required skills, comma-separated.
    #[arg(long, value_delimiter = ',')]
    skills: Vec<String>,
}

pub(crate) async fn cmd_job(cli: &Cli, cmd: JobCmd) -> Result<i32> {
    match cmd {
        JobCmd::List { status } => job_list(cli, status.as_deref()).await,
        JobCmd::Create(args) => job_create(cli, args).await,
        JobCmd::Match(args) => job_match(cli, args).await,
        JobCmd::Show { id } => job_show(cli, &id).await,
        JobCmd::Execute { id, serve_url } => match serve_url {
            Some(url) => job_execute_via_serve(cli, &id, &url).await,
            None => job_execute_locally(cli, &id).await,
        },
        JobCmd::Cancel { id } => job_cancel(cli, &id).await,
        JobCmd::Recover { id } => job_recover(cli, &id).await,
    }
}

/// Where the workspace's jobs live: `.roko/jobs/`.
fn jobs_dir(workdir: &Path) -> PathBuf {
    roko_fs::RokoLayout::for_project(workdir).jobs_dir()
}

/// `error` as a job command reports it: a job the person named that is not
/// there is the answer (exit 1, `not_found`, find-d93b6c); any other job
/// error stays an error.
fn job_error(error: roko_core::JobError) -> anyhow::Error {
    match error {
        roko_core::JobError::NotFound(id) => {
            CommandFailure::not_found(format!("job '{id}' not found"))
                .with_hint("run `roko job list` to see the jobs")
                .into()
        }
        error => anyhow::anyhow!("{error}"),
    }
}

/// The headers that authenticate a request to roko serve: the API key the
/// CLI resolves for the workspace's `[serve.auth]`, when there is one.
fn serve_auth_headers(workdir: &Path) -> reqwest::header::HeaderMap {
    let auth_cfg = load_resolved_config(workdir)
        .map(|r| r.config.serve.auth)
        .unwrap_or_default();
    match auth::resolve_api_key(&auth_cfg, None) {
        Some(resolved) => resolved.headers(),
        None => reqwest::header::HeaderMap::new(),
    }
}

/// `roko job list`: every job, or those with `status`. A malformed job file
/// is reported and fails the command (backlog #328).
async fn job_list(cli: &Cli, status: Option<&str>) -> Result<i32> {
    let wd = resolve_workdir(cli);
    let store = roko_core::FileJobStore::new(jobs_dir(&wd));

    let filter = roko_core::JobFilter {
        state: status.and_then(roko_core::JobStatus::parse),
        ..Default::default()
    };

    let (jobs, malformed) = store
        .list_with_diagnostics(&filter)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    // Report malformed files (visible in both JSON and human modes).
    for bad in &malformed {
        eprintln!(
            "warning: malformed job file {}: {}",
            bad.path.display(),
            bad.error
        );
    }

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&jobs)?);
    } else if jobs.is_empty() {
        println!("No jobs found.");
    } else {
        for job in &jobs {
            let effective_status = job.effective_status();
            let icon = match effective_status {
                "open" | "pending" => "\u{25cb}",
                "assigned" => "\u{25d4}",
                "in_progress" | "active" | "running" => "\u{25b6}",
                "submitted" => "\u{25d1}",
                "completed" | "done" => "\u{2713}",
                "failed" | "cancelled" => "\u{2717}",
                _ => "\u{00b7}",
            };
            println!(
                "{icon} [{:>12}] {:>10}  {}  {}",
                job.job_type,
                effective_status,
                &job.id[..job.id.len().min(8)],
                job.title
            );
        }
        println!("\n{} job(s)", jobs.len());
    }

    if malformed.is_empty() {
        Ok(EXIT_SUCCESS)
    } else {
        Ok(EXIT_FAILURE)
    }
}

/// `roko job create`: a new open job in `.roko/jobs/`.
async fn job_create(cli: &Cli, args: JobCreateArgs) -> Result<i32> {
    let wd = resolve_workdir(cli);
    let store = roko_core::FileJobStore::new(jobs_dir(&wd));

    let req = roko_core::CreateJobRequest {
        title: args.title.trim().to_string(),
        description: args.description.trim().to_string(),
        job_type: args.r#type.trim().to_string(),
        priority: args.priority.trim().to_string(),
        auto_execute: args.auto_execute,
        tags: args.tag,
        reward: args.reward.unwrap_or_default(),
        posted_by: args.posted_by.unwrap_or_default(),
        ..Default::default()
    };

    if req.title.is_empty() {
        anyhow::bail!("job title must not be blank");
    }

    let mut job = store
        .create(&req)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    // plan_id is not part of CreateJobRequest: it is set and saved after.
    if let Some(plan_id) = args.plan_id.filter(|plan_id| !plan_id.is_empty()) {
        job.plan_id = plan_id;
        store.save(&job).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    }

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&job)?);
    } else {
        println!("Created job: {}", job.id);
        println!("  title:    {}", job.title);
        println!("  type:     {}", job.job_type);
        println!("  priority: {}", job.priority);
        println!("  auto_execute: {}", job.auto_execute);
        if !job.tags.is_empty() {
            println!("  tags:     {}", job.tags.join(", "));
        }
        if !job.reward.is_empty() {
            println!("  reward:   {}", job.reward);
        }
    }
    Ok(EXIT_SUCCESS)
}

/// `roko job match`: the agents roko serve's `POST /api/jobs/match` finds
/// for a proposed job, one row each.
async fn job_match(cli: &Cli, args: JobMatchArgs) -> Result<i32> {
    let wd = resolve_workdir(cli);
    let body = serde_json::json!({
        "title": args.title,
        "description": args.description,
        "language": args.language,
        "minTier": args.min_tier,
        "reward": args.reward,
        "skills": args.skills,
    });
    let resp = reqwest::Client::new()
        .post(format!(
            "{}/api/jobs/match",
            args.serve_url.trim_end_matches('/')
        ))
        .headers(serve_auth_headers(&wd))
        .json(&body)
        .send()
        .await?;
    let status = resp.status();
    let payload: serde_json::Value = resp.json().await.unwrap_or_default();
    if !status.is_success() {
        anyhow::bail!(
            "failed to match job: {} {}",
            status,
            serde_json::to_string_pretty(&payload).unwrap_or_default()
        );
    }

    if cli.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_default()
        );
        return Ok(EXIT_SUCCESS);
    }

    let candidates = payload
        .get("candidates")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    if candidates.is_empty() {
        println!("No matching agents found.");
        return Ok(EXIT_SUCCESS);
    }

    println!(
        "Matched {} candidate(s), total_fee={}, eta_hours={}",
        candidates.len(),
        payload
            .get("totalFee")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(""),
        payload
            .get("etaHours")
            .and_then(serde_json::Value::as_f64)
            .map(|v| format!("{v:.1}"))
            .unwrap_or_else(|| "?".to_string())
    );
    println!(
        "{:<24} {:<11} {:>5} {:>9} {:>9} {:>14}",
        "agent", "tier", "rep", "inflight", "jobs", "bid"
    );
    for candidate in candidates {
        let text = |key: &str| {
            candidate
                .get(key)
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let count = |key: &str| {
            candidate
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
        };
        println!(
            "{:<24} {:<11} {:>5} {:>4}/{:<4} {:>9} {:>14}",
            text("agentId"),
            text("tier"),
            count("reputation"),
            count("inflightJobs"),
            count("maxConcurrentJobs"),
            count("pastJobs"),
            text("bidShare")
        );
    }
    Ok(EXIT_SUCCESS)
}

/// `roko job show`: one job, found by its id or an id prefix. A job whose
/// legacy `state` disagrees with its `status` is reported.
async fn job_show(cli: &Cli, id: &str) -> Result<i32> {
    let wd = resolve_workdir(cli);
    let store = roko_core::FileJobStore::new(jobs_dir(&wd));

    let resolved_id = store.resolve_by_prefix(id).await.map_err(job_error)?;
    let job = store.get(&resolved_id).await.map_err(job_error)?;

    if let Some(diag) = roko_core::FileJobStore::migration_diagnostic(&job)
        && diag.disagreement
    {
        eprintln!(
            "warning: job '{}' has disagreeing state='{}' vs status='{}'; canonical status wins",
            diag.job_id, diag.legacy_state, diag.canonical_status,
        );
    }

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&job)?);
        return Ok(EXIT_SUCCESS);
    }

    let effective_status = job.effective_status();
    println!("id:           {}", job.id);
    println!("title:        {}", job.title);
    println!("type:         {}", job.job_type);
    println!("status:       {effective_status}");
    println!("priority:     {}", job.priority);
    println!("posted_by:    {}", job.posted_by);
    println!("assigned_to:  {}", job.assigned_to);
    println!("auto_execute: {}", job.auto_execute);
    println!("plan_id:      {}", job.plan_id);
    println!("created_at:   {}", job.created_at);
    println!("updated_at:   {}", job.updated_at);
    if !job.tags.is_empty() {
        println!("tags:         {}", job.tags.join(", "));
    }
    if !job.description.is_empty() {
        println!("\n--- description ---\n{}", job.description);
    }
    if let Some(ref sub) = job.submission {
        println!(
            "\n--- submission ---\n{}",
            serde_json::to_string_pretty(sub).unwrap_or_default()
        );
    }
    if let Some(ref eval) = job.evaluation {
        println!(
            "\n--- evaluation ---\n{}",
            serde_json::to_string_pretty(eval).unwrap_or_default()
        );
    }
    Ok(EXIT_SUCCESS)
}

/// `roko job execute --serve-url`: roko serve's `POST
/// /api/jobs/{id}/execute` starts the job.
async fn job_execute_via_serve(cli: &Cli, id: &str, url: &str) -> Result<i32> {
    let wd = resolve_workdir(cli);
    let resp = reqwest::Client::new()
        .post(format!("{url}/api/jobs/{id}/execute"))
        .headers(serve_auth_headers(&wd))
        .send()
        .await?;
    let status = resp.status();
    let body: serde_json::Value = resp.json().await.unwrap_or_default();
    if !status.is_success() {
        anyhow::bail!(
            "failed to execute job '{id}': {} {}",
            status,
            serde_json::to_string_pretty(&body).unwrap_or_default()
        );
    }
    if cli.json {
        let receipt = serde_json::json!({
            "job_id": id,
            "prior_status": "open",
            "new_status": "executing",
            "mode": roko_core::JobExecutionMode::Serve.to_string(),
            "run_id": body.get("run_id").and_then(|v| v.as_str()).unwrap_or(""),
            "acknowledged": false,
        });
        println!("{}", serde_json::to_string_pretty(&receipt)?);
    } else {
        println!("Job '{id}' execution started via serve.");
    }
    Ok(EXIT_SUCCESS)
}

/// `roko job execute`: run the job here, through the same inline run as
/// `roko run` (`run_once_inline`), under the job's execution lease: a job
/// leased elsewhere is left alone (a refusal, exit 1), one cancelled while it
/// runs ends cancelled, and its outcome completes or fails it.
async fn job_execute_locally(cli: &Cli, id: &str) -> Result<i32> {
    let mode = roko_core::JobExecutionMode::Local;
    let wd = resolve_workdir(cli);
    let svc = roko_core::JobExecutionService::new(jobs_dir(&wd));

    // Start: acquires lease, transitions open -> in_progress.
    let (job, receipt) = match svc.start(id, mode).await {
        Ok(pair) => pair,
        Err(roko_core::JobError::LeaseHeld { id: held_id }) => {
            return Err(CommandFailure::new(format!(
                "job '{held_id}' already has an active execution lease"
            ))
            .with_hint(format!(
                "another executor runs it; `roko job show {held_id}` follows its status"
            ))
            .with_code("lease_held")
            .with_details(serde_json::json!({ "job_id": held_id }))
            .into());
        }
        Err(e) => return Err(job_error(e)),
    };

    if !cli.json {
        println!(
            "Executing job '{}' locally (run={})...",
            receipt.job_id, receipt.run_id
        );
    }

    let prompt = match job.job_type.as_str() {
        "research" => format!(
            "Research the following topic and produce a detailed report with citations:\n\n{}",
            job.description
        ),
        "coding_task" | "coding" if !job.plan_id.is_empty() => {
            format!("Execute plan '{}' in the current workspace", job.plan_id)
        }
        _ => job.description.clone(),
    };

    // A cancellation while the job runs fires this receiver, and the job
    // ends cancelled.
    let cancel_rx = svc.take_cancel_receiver(&receipt.job_id);
    let config = resolve_config_for_workdir(cli, &wd)?;
    let result = if let Some(mut rx) = cancel_rx {
        tokio::select! {
            biased;
            _ = &mut rx => {
                let cancel_receipt = svc
                    .cancel(&receipt.job_id, mode)
                    .await
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&cancel_receipt)?);
                } else {
                    println!("Job '{}' cancelled during execution.", receipt.job_id);
                }
                return Ok(EXIT_SUCCESS);
            }
            res = roko_cli::run_inline::run_once_inline(&wd, &config, &prompt, None) => res,
        }
    } else {
        roko_cli::run_inline::run_once_inline(&wd, &config, &prompt, None).await
    };

    match result {
        Ok(report) => {
            let submission = serde_json::json!({
                "result_summary": if report.overall_success() { "success" } else { "completed with failures" },
                "completed_at": chrono::Utc::now().to_rfc3339(),
            });
            let complete_receipt = svc
                .complete(&receipt.job_id, mode, submission)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&complete_receipt)?);
            } else {
                println!("Job '{}' completed successfully.", receipt.job_id);
            }
            Ok(EXIT_SUCCESS)
        }
        // The run could not finish: the job is marked failed, and its
        // receipt goes into the failure's details.
        Err(e) => {
            let fail_receipt = svc
                .fail(&receipt.job_id, mode, &e.to_string())
                .await
                .map_err(|je| anyhow::anyhow!("{je}"))?;
            Err(
                CommandFailure::system(format!("job '{}' failed: {e:#}", receipt.job_id))
                    .with_code("job_failed")
                    .with_details(serde_json::to_value(&fail_receipt)?)
                    .into(),
            )
        }
    }
}

/// `roko job cancel`: cancel a job that is not running. An active job
/// needs its executor's acknowledgement (#371), so it is refused, exit 1.
async fn job_cancel(cli: &Cli, id: &str) -> Result<i32> {
    let wd = resolve_workdir(cli);
    let store = roko_core::FileJobStore::new(jobs_dir(&wd));

    match store.cancel_inactive(id).await {
        Ok(job) => {
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&job)?);
            } else {
                println!("Job '{}' cancelled.", job.id);
            }
            Ok(EXIT_SUCCESS)
        }
        Err(roko_core::JobError::ActiveCancellationDenied {
            id: held_id,
            status,
        }) => Err(CommandFailure::new(format!(
            "job '{held_id}' is {status} and cannot be cancelled while active: active \
             cancellation requires executor acknowledgement (#371)"
        ))
        .with_code("active_cancellation_requires_executor_ack")
        .with_details(serde_json::json!({ "job_id": held_id, "status": status }))
        .into()),
        Err(e) => Err(job_error(e)),
    }
}

/// `roko job recover`: an interrupted in-progress job completes when it has
/// a durable submission, else goes back to open.
async fn job_recover(cli: &Cli, id: &str) -> Result<i32> {
    let wd = resolve_workdir(cli);
    let svc = roko_core::JobExecutionService::new(jobs_dir(&wd));

    let receipt = svc
        .recover(id, roko_core::JobExecutionMode::Local)
        .await
        .map_err(job_error)?;

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&receipt)?);
    } else {
        println!(
            "Job '{}' recovered ({} -> {}).",
            receipt.job_id, receipt.prior_status, receipt.new_status
        );
    }
    Ok(EXIT_SUCCESS)
}
