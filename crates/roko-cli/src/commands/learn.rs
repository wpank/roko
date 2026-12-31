//! learn command handlers.

use crate::*;
use anyhow::Context as _;
use std::collections::HashSet;

// -----------------------------------------------------------------------
// Learn: learning state + inspection
// -----------------------------------------------------------------------

#[derive(Debug, Subcommand)]
pub(crate) enum LearnCmd {
    /// Show all learning state (router, experiments, efficiency, episodes, reflexes).
    All,
    /// Show cascade router state.
    #[command(alias = "router")]
    Route,
    /// Manage prompt A/B experiments (list, create, conclude, report).
    Experiments {
        /// Subcommand: list | create | conclude | report. Defaults to list.
        #[command(subcommand)]
        cmd: Option<ExperimentsSubCmd>,
    },
    /// Show efficiency metrics.
    Efficiency {
        /// Show at most N matching rows from the start (mutually exclusive with --tail).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=10_000), conflicts_with = "tail")]
        limit: Option<u32>,
        /// Show the last N matching rows in chronological order (mutually exclusive with --limit).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=10_000))]
        tail: Option<u32>,
        /// Only include entries at or after this time: YYYY-MM-DD (midnight
        /// UTC) or an RFC 3339 time.
        #[arg(long)]
        since: Option<String>,
        /// Filter by plan ID (substring match).
        #[arg(long)]
        plan: Option<String>,
        /// Filter by task ID (substring match).
        #[arg(long)]
        task: Option<String>,
    },
    /// Show episode summary.
    Episodes {
        /// Show at most N matching rows from the start (mutually exclusive with --tail).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=10_000), conflicts_with = "tail")]
        limit: Option<u32>,
        /// Show the last N matching rows in chronological order (mutually exclusive with --limit).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=10_000))]
        tail: Option<u32>,
        /// Only include entries at or after this time: YYYY-MM-DD (midnight
        /// UTC) or an RFC 3339 time.
        #[arg(long)]
        since: Option<String>,
        /// Filter by plan ID (substring match).
        #[arg(long)]
        plan: Option<String>,
        /// Filter by task ID (substring match).
        #[arg(long)]
        task: Option<String>,
        /// Filter by pass/fail status.
        #[arg(long, value_enum)]
        status: Option<EpisodeStatus>,
    },
    /// Show T0 reflex rules (count, top five by hits, and recent demotions).
    Reflexes,
    /// Show adaptive gate threshold state.
    Gates,
    /// Show durable knowledge entry counts.
    #[command(alias = "knowledge")]
    KnowledgeStats,
    /// Show learned playbook store contents (name, trigger pattern, success/failure counts).
    Playbooks,
    /// Show per-section prompt pass-rate statistics (worst sections first).
    Sections,
    /// Show how each rung of the model ladder did over the workspace's runs
    /// (gap-3217a0): tries, verified passes, time per try and per verified
    /// pass, model-time share and cost, and whether a higher rung beats a
    /// lower one.
    Rungs {
        /// Read only the newest N runs (default: every run).
        #[arg(long)]
        runs: Option<usize>,
    },
    /// The ladder's rung probe verdicts: list them, or clear one or all so
    /// the next run probes those rungs again (gap-d2ad57).
    Probes {
        /// `list` (the default) or `clear`.
        #[command(subcommand)]
        cmd: Option<ProbesCmd>,
    },
    /// Show failure patterns, most frequent first (read-only).
    Patterns {
        /// Only the patterns ready to graduate into a lint or a verify step:
        /// seen 3 or more times across 2 or more plans, with a verified fix.
        /// Each comes with a suggested check, which a person writes
        /// (decision 4127).
        #[arg(long)]
        graduate: bool,
    },
    /// Read-only inspection of a learning subsystem (gates, routing, budget).
    Inspect {
        #[command(subcommand)]
        subsystem: InspectSubsystem,
    },
    /// Show tool usage statistics from the tool audit log.
    Tools,
    /// Trace an end-to-end feedback loop: knowledge ingested -> injected -> gate pass -> confirmation.
    FeedbackProof,
    /// Show per-role cost profiles (average cost, token budget, pass rate).
    RoleCosts,
    /// Show graduation policy state (configured policies, counters, and evaluation preview).
    Graduation,
    /// First-try verified pass rate by task tier and size, with the size
    /// limits it supports (decision 3203).
    Sizing {
        /// The first-try pass rate a size bucket must reach.
        #[arg(long, default_value_t = commands::learn_sizing::TARGET)]
        target: f64,
        /// The fewest first tries a bucket needs before it counts.
        #[arg(long, default_value_t = commands::learn_sizing::MIN_SAMPLE)]
        min_sample: usize,
    },
    /// The M2 loop census: one row per registered learning loop with its
    /// state, reason, qualifiers and evidence, and what the runs' decision
    /// rows measure of it: exposure ε, influence ι and benefit β (S03;
    /// read-only, $0).
    Loops {
        /// The census, which is what this command always prints: the flag
        /// is kept so that scripts which pass it still parse.
        #[arg(long)]
        census: bool,
        /// Trace a loop's canary, break a loop (S03 §5; backlog 5134), or
        /// clear a tripped audit.
        #[command(subcommand)]
        cmd: Option<roko_cli::commands::learn_loops::LoopsCmd>,
    },
    /// Check a run's attempt records, or report routing outcomes from them (read-only).
    Telemetry {
        #[command(subcommand)]
        cmd: commands::learn::TelemetryCmd,
    },
    /// The M3 self-model: fit it over the logs, or replay routing policies over a
    /// run-record matrix (S04; read-only, except what `replay --out` writes).
    SelfModel {
        #[command(subcommand)]
        cmd: commands::learn_self_model::SelfModelCmd,
    },
    /// Inference economics: the price snapshot's rows (S04 §4.8; read-only).
    Econ {
        #[command(subcommand)]
        cmd: commands::learn_self_model::EconCmd,
    },
    /// M1, the ultrastable controller: its saved state, or a replay over a stream
    /// (S06; read-only, except what `replay --out` writes).
    Homeostasis {
        #[command(subcommand)]
        cmd: commands::learn_homeostasis::HomeostasisCmd,
    },
    /// What the guarded stores (router, knowledge, harness) committed, rolled back and
    /// restored, newest first: versions, parents, digests, checks, decisions, mode and
    /// actor (P21; read-only).
    Commits {
        /// Only this store.
        #[arg(long, value_enum)]
        store: Option<commands::learn_commits::StoreName>,
    },
    /// Restore a guarded store to a version it keeps, with a `restored` row by `human`
    /// (P21). Refused while a plan run holds the workspace.
    Rollback {
        /// The store.
        #[arg(value_enum)]
        store: commands::learn_commits::StoreName,
        /// The version to restore.
        #[arg(long)]
        to: u64,
    },
}

/// `roko learn episodes --status`: only the episodes that passed, or failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum EpisodeStatus {
    /// The episodes that passed.
    Pass,
    /// The episodes that failed.
    Fail,
}

// -----------------------------------------------------------------------
// ExperimentsSubCmd — subcommands for `roko learn experiments`
// -----------------------------------------------------------------------

/// `roko learn probes` (gap-d2ad57).
#[derive(Debug, Subcommand)]
pub(crate) enum ProbesCmd {
    /// Each rung model's probe verdict: when it was probed, and until when it
    /// stands.
    List,
    /// Remove a model's probe verdict, or every one with `--all`, so the next
    /// run probes those rungs again.
    Clear {
        /// The model, as `roko learn probes` lists it. Its id is not
        /// `model`, the global `--model`'s, which clap would give the same
        /// value.
        #[arg(
            id = "probe_model",
            value_name = "MODEL",
            required_unless_present = "all",
            conflicts_with = "all"
        )]
        model: Option<String>,
        /// Clear every verdict.
        #[arg(long)]
        all: bool,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum ExperimentsSubCmd {
    /// List all experiments as a table (Name | Status | Variants | Observations | Best Variant | Win Rate).
    List {
        /// Show at most N experiments.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=10_000))]
        limit: Option<u32>,
    },
    /// Create a new prompt experiment.
    Create {
        /// Unique experiment identifier.
        #[arg(long)]
        name: String,
        /// Prompt section under test (e.g. "constraints").
        #[arg(long)]
        section: String,
        /// Comma-separated variant ids (e.g. "control,concise-v2").
        #[arg(long)]
        variants: String,
    },
    /// Conclude an experiment by auto-picking the best-performing variant as winner.
    Conclude {
        /// Experiment identifier to conclude.
        name: String,
    },
    /// Print a detailed statistical report for one experiment.
    Report {
        /// Experiment identifier to report on.
        name: String,
    },
}

// -----------------------------------------------------------------------
// InspectSubsystem — read-only learning inspection targets
// -----------------------------------------------------------------------

#[derive(Debug, Subcommand)]
pub(crate) enum InspectSubsystem {
    /// Inspect adaptive gate threshold state.
    Gates,
    /// Inspect cascade routing state and model statistics.
    Routing,
    /// Inspect configured budget limits and spend history.
    Budget,
}

/// Format a cost value for human display.
/// Uses the heuristic: if cost is exactly 0.0 and both token counts are 0,
/// treat the value as unknown.
fn display_cost(cost_usd: f64, input_tokens: u64, output_tokens: u64) -> String {
    if cost_usd == 0.0 && input_tokens == 0 && output_tokens == 0 {
        "unknown".to_string()
    } else {
        let cost_usd = cost_usd.max(0.0);
        format!("${cost_usd:.2}")
    }
}

/// `roko learn rungs`: how each rung did over the workspace's newest `runs`
/// runs, or every run (gap-3217a0), in the learn views' style (gap-407f38).
fn cmd_learn_rungs(workdir: &Path, runs: Option<usize>, json: bool) -> Result<i32> {
    let layout = roko_fs::RokoLayout::for_project(workdir);
    let records = roko_learn::telemetry::rung_stats::load_runs(&layout.runs_dir(), runs);
    let report = roko_learn::telemetry::rung_stats::RungReport::of_with_costs(
        &records,
        &layout.learn_dir().join("costs.jsonl"),
    );
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(EXIT_SUCCESS);
    }
    let style = roko_cli::term_style::Style::stdout();
    let lines = roko_cli::learn_view::rungs_lines(&report, style);
    println!("{}", lines.join("\n"));
    Ok(EXIT_SUCCESS)
}

/// `roko learn probes [list | clear <model> | clear --all]` (gap-d2ad57): the
/// rung probe verdicts in `.roko/learn/rung-probes.json`, so a person who
/// fixed a provider brings its rung back without editing the file. Clearing
/// a model nobody probed exits 1.
fn cmd_learn_probes(workdir: &Path, cmd: ProbesCmd, json: bool) -> Result<i32> {
    use roko_cli::dispatch::rung_probe::{clear_probes, probe_rows};

    match cmd {
        ProbesCmd::List => {
            let rows = probe_rows(workdir);
            if json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                // In roko's design system (gap-cb1a87).
                let now_ms = chrono::Utc::now().timestamp_millis();
                let style = roko_cli::term_style::Style::stdout();
                let lines = roko_cli::learn_view::probes_lines(&rows, style, now_ms);
                println!("{}", lines.join("\n"));
            }
            Ok(EXIT_SUCCESS)
        }
        ProbesCmd::Clear { model, all } => {
            let model = model.filter(|_| !all);
            let removed = clear_probes(workdir, model.as_deref())
                .context("save .roko/learn/rung-probes.json")?;
            if json {
                println!("{}", serde_json::json!({ "cleared": removed }));
            } else if removed.is_empty() {
                match &model {
                    Some(model) => println!("No probe verdict for `{model}` to clear."),
                    None => println!("No probe verdicts to clear."),
                }
            } else {
                println!(
                    "Cleared the probe verdict of {}: the next run probes {} again.",
                    removed.join(", "),
                    if removed.len() == 1 {
                        "its rung"
                    } else {
                        "their rungs"
                    }
                );
            }
            Ok(if removed.is_empty() && model.is_some() {
                EXIT_FAILURE
            } else {
                EXIT_SUCCESS
            })
        }
    }
}

/// Whether `cmd` only reads the workspace, so it may run beside the roko serve
/// that holds it (bug-808700). A rollback, `probes clear`, `loops canary`,
/// `fault` and `clear`, and `experiments create` and `conclude` write.
fn learn_only_reads(cmd: &LearnCmd) -> bool {
    !matches!(
        cmd,
        LearnCmd::Rollback { .. }
            | LearnCmd::Loops { cmd: Some(_), .. }
            | LearnCmd::Probes {
                cmd: Some(ProbesCmd::Clear { .. }),
                ..
            }
            | LearnCmd::Experiments {
                cmd: Some(ExperimentsSubCmd::Create { .. } | ExperimentsSubCmd::Conclude { .. }),
                ..
            }
    )
}

pub(crate) async fn dispatch_learn(cli: &Cli, cmd: LearnCmd) -> Result<i32> {
    let json = cli.json;
    let _lock = learn_lock(&cmd, &learn_workdir(cli, &cmd), json)?;
    run_learn(cli, cmd, json).await
}

/// The workspace `cmd` reads or writes, whose lock it takes.
fn learn_workdir(cli: &Cli, cmd: &LearnCmd) -> std::path::PathBuf {
    match cmd {
        LearnCmd::Inspect { subsystem } => inspect_workdir(cli, subsystem),
        LearnCmd::Telemetry { cmd: sub } => telemetry_workdir(cli, sub),
        LearnCmd::SelfModel { cmd: sub } => {
            commands::learn_self_model::self_model_workdir(cli, sub)
        }
        LearnCmd::Econ { cmd: sub } => commands::learn_self_model::econ_workdir(cli, sub),
        LearnCmd::Homeostasis { cmd: sub } => {
            commands::learn_homeostasis::homeostasis_workdir(cli, sub)
        }
        _ => resolve_workdir(cli),
    }
}

/// The workspace lock `cmd` runs under. The views read `.roko/learn/` under
/// the shared lock that coexists with other readers, or, as doctor does,
/// beside the roko serve that holds the workspace (bug-808700: Hermes keeps
/// serve up), saying so unless the output is JSON. A subcommand that writes
/// keeps the shared lock, which it creates where the workspace has none, and
/// is refused beside serve.
fn learn_lock(
    cmd: &LearnCmd,
    workdir: &std::path::Path,
    json: bool,
) -> Result<Option<roko_cli::workspace_lock::WorkspaceLockGuard>> {
    if !learn_only_reads(cmd) {
        return Ok(Some(
            roko_cli::workspace_lock::acquire_workspace_lock_shared_to_write(
                roko_fs::RokoLayout::for_project(workdir).root(),
            )?,
        ));
    }
    Ok(
        match roko_cli::workspace_lock::acquire_read_lock(workdir)? {
            roko_cli::workspace_lock::ReadLock::Shared(lock) => Some(lock),
            roko_cli::workspace_lock::ReadLock::BesideServe(serve) => {
                if !json {
                    eprintln!(
                        "note: roko serve (PID {}, {}) holds this workspace, so roko learn read it \
                     without the workspace lock",
                        serve.pid, serve.url
                    );
                }
                None
            }
        },
    )
}

/// One of the learning-state views `cmd_learn` prints (`all`, `router`,
/// ...), or with `--json` the same view as `cmd_learn_json` gives it, of the
/// log rows `rows` keeps.
async fn learn_view(cli: &Cli, json: bool, view: &str, rows: &LogRows) -> Result<i32> {
    let wd = resolve_workdir(cli);
    if json {
        cmd_learn_json(&wd, view, rows).await
    } else {
        cmd_learn(&wd, view, rows).await
    }
}

/// Run `cmd` under its lock.
async fn run_learn(cli: &Cli, cmd: LearnCmd, json: bool) -> Result<i32> {
    match cmd {
        LearnCmd::All => learn_view(cli, json, "all", &LogRows::default()).await,
        LearnCmd::Route => learn_view(cli, json, "router", &LogRows::default()).await,
        LearnCmd::Efficiency {
            limit,
            tail,
            since,
            plan,
            task,
        } => {
            let rows = LogRows::new(limit, tail, since.as_deref(), plan, task, None)?;
            learn_view(cli, json, "efficiency", &rows).await
        }
        LearnCmd::Episodes {
            limit,
            tail,
            since,
            plan,
            task,
            status,
        } => {
            let rows = LogRows::new(limit, tail, since.as_deref(), plan, task, status)?;
            learn_view(cli, json, "episodes", &rows).await
        }
        LearnCmd::KnowledgeStats => learn_view(cli, json, "knowledge", &LogRows::default()).await,
        LearnCmd::Experiments { cmd: sub } => {
            run_experiments(&resolve_workdir(cli), sub, json).await
        }
        LearnCmd::Reflexes => {
            let wd = resolve_workdir(cli);
            if json {
                cmd_learn_json(&wd, "reflexes", &LogRows::default()).await
            } else {
                cmd_learn_reflexes(&wd).await
            }
        }
        // inspect_gates, so the output includes per-rung EMA pass rates and
        // observation counts, not just the entry count.
        LearnCmd::Gates => inspect_gates(&resolve_workdir(cli), json),
        LearnCmd::Playbooks => cmd_learn_playbooks(&resolve_workdir(cli)).await,
        LearnCmd::Sections => cmd_learn_sections(&resolve_workdir(cli)).await,
        LearnCmd::Patterns { graduate } => {
            cmd_learn_patterns(&resolve_workdir(cli), graduate, json)
        }
        LearnCmd::Rungs { runs } => cmd_learn_rungs(&resolve_workdir(cli), runs, json),
        LearnCmd::Probes { cmd } => {
            cmd_learn_probes(&resolve_workdir(cli), cmd.unwrap_or(ProbesCmd::List), json)
        }
        LearnCmd::Tools => cmd_learn_tools(&resolve_workdir(cli), json).await,
        LearnCmd::FeedbackProof => cmd_learn_feedback_proof(&resolve_workdir(cli), json).await,
        LearnCmd::RoleCosts => cmd_learn_role_costs(&resolve_workdir(cli), json).await,
        LearnCmd::Graduation => cmd_learn_graduation(&resolve_workdir(cli), json).await,
        LearnCmd::Commits { store } => {
            commands::learn_commits::cmd_commits(&resolve_workdir(cli), store, json)
        }
        LearnCmd::Rollback { store, to } => {
            commands::learn_commits::cmd_rollback(&resolve_workdir(cli), store, to, json)
        }
        LearnCmd::Sizing { target, min_sample } => {
            let (rows, excluded) = commands::learn_sizing::load_rows(&resolve_workdir(cli));
            let report = commands::learn_sizing::sizing_report(&rows, excluded, target, min_sample);
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print!("{}", commands::learn_sizing::render_text(&report));
            }
            Ok(EXIT_SUCCESS)
        }
        LearnCmd::Loops { census: _, cmd } => run_loops(&resolve_workdir(cli), cmd, json),
        LearnCmd::Inspect { subsystem } => {
            let wd = inspect_workdir(cli, &subsystem);
            cmd_learn_inspect(&wd, &subsystem, json).await
        }
        LearnCmd::Telemetry { cmd: sub } => cmd_learn_telemetry(cli, sub, json),
        LearnCmd::SelfModel { cmd: sub } => {
            commands::learn_self_model::cmd_self_model(cli, sub, json)
        }
        LearnCmd::Econ { cmd: sub } => commands::learn_self_model::cmd_econ(cli, sub, json),
        LearnCmd::Homeostasis { cmd: sub } => {
            commands::learn_homeostasis::cmd_homeostasis(cli, sub, json)
        }
    }
}

/// `roko learn experiments`: the prompt experiments, listed when no
/// subcommand is given.
async fn run_experiments(
    wd: &std::path::Path,
    sub: Option<ExperimentsSubCmd>,
    json: bool,
) -> Result<i32> {
    match sub {
        None if json => cmd_learn_json(wd, "experiments", &LogRows::default()).await,
        None => cmd_experiments_list(wd, None).await,
        Some(ExperimentsSubCmd::List { limit }) => cmd_experiments_list(wd, limit).await,
        Some(ExperimentsSubCmd::Create {
            name,
            section,
            variants,
        }) => cmd_experiments_create(wd, &name, &section, &variants),
        Some(ExperimentsSubCmd::Conclude { name }) => cmd_experiments_conclude(wd, &name),
        Some(ExperimentsSubCmd::Report { name }) => cmd_experiments_report(wd, &name),
    }
}

/// `roko learn loops`: the loops' census, or what a loops subcommand
/// prints, with its exit code.
fn run_loops(
    wd: &std::path::Path,
    cmd: Option<roko_cli::commands::learn_loops::LoopsCmd>,
    json: bool,
) -> Result<i32> {
    if let Some(cmd) = cmd {
        let (printed, code) = roko_cli::commands::learn_loops::loops_cmd_output(wd, &cmd, json)?;
        print!("{printed}");
        return Ok(code);
    }
    print!(
        "{}",
        roko_cli::commands::learn_loops::loops_output(
            wd,
            json,
            roko_cli::term_style::Style::stdout()
        )?
    );
    Ok(EXIT_SUCCESS)
}

// ── Telemetry command ───────────────────────────────────────────────

/// `roko learn telemetry`: read-only checks and reports over the attempt
/// records in `.roko/runs/` (S01 P0-13). Neither subcommand writes a file.
#[derive(Debug, clap::Subcommand)]
pub(crate) enum TelemetryCmd {
    /// Check a run's records: schema validity, join coverage of the efficiency,
    /// cost and episode rows, duplicate settlements, seq ordering and the
    /// cost-source mix; with --srm, each randomised layer's arm split
    /// instead. Exits non-zero when a check fails.
    Check {
        /// Run to check, a directory under .roko/runs (default: the latest run).
        #[arg(long)]
        run: Option<String>,
        /// Check instead that each randomised layer's arms split as their
        /// logged propensities say (S02 SC3): no sample-ratio mismatch at
        /// alpha 0.001. Prints each layer's units, expected and realised arm
        /// shares (learned/default/all-off) and e-value.
        #[arg(long)]
        srm: bool,
        /// With `--srm`: pool these runs (comma-separated) instead of one.
        #[arg(long, value_delimiter = ',', requires = "srm", conflicts_with = "run")]
        runs: Vec<String>,
    },
    /// Report routing outcomes per decision source: settled attempts, pass
    /// rate (label 1), labels 0 and null, and how often the served model
    /// differed from the requested one.
    RouteReport {
        /// Report one run, a directory under .roko/runs (default: the latest run).
        #[arg(long, conflicts_with = "since")]
        run: Option<String>,
        /// Report every run's verdicts written at or after this date
        /// (YYYY-MM-DD, or an RFC 3339 time).
        #[arg(long)]
        since: Option<String>,
        /// List the attempt keys behind each number.
        #[arg(long)]
        explain: bool,
    },
}

/// Working directory of a `roko learn telemetry` subcommand.
fn telemetry_workdir(cli: &Cli, cmd: &TelemetryCmd) -> PathBuf {
    match cmd {
        TelemetryCmd::Check { .. } | TelemetryCmd::RouteReport { .. } => resolve_workdir(cli),
    }
}

/// `roko learn telemetry check|route-report`.
fn cmd_learn_telemetry(cli: &Cli, cmd: TelemetryCmd, json: bool) -> Result<i32> {
    let layout = roko_fs::RokoLayout::for_project(&telemetry_workdir(cli, &cmd));
    match cmd {
        TelemetryCmd::Check {
            srm: true,
            run,
            runs,
            ..
        } => telemetry_srm(&layout, run.as_deref(), &runs, json),
        TelemetryCmd::Check { run, .. } => telemetry_check(&layout, run.as_deref(), json),
        TelemetryCmd::RouteReport {
            run,
            since,
            explain,
            ..
        } => telemetry_route_report(&layout, run.as_deref(), since.as_deref(), explain, json),
    }
}

/// Every run directory under `.roko/runs` with attempt records, with the
/// time its `attempts.jsonl` last changed.
fn telemetry_runs(layout: &roko_fs::RokoLayout) -> Result<Vec<(PathBuf, std::time::SystemTime)>> {
    let runs_dir = layout.runs_dir();
    let entries = match std::fs::read_dir(&runs_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error).with_context(|| format!("read {}", runs_dir.display()));
        }
    };
    let mut runs = Vec::new();
    for entry in entries {
        let run_dir = entry
            .with_context(|| format!("read {}", runs_dir.display()))?
            .path();
        let attempts = roko_learn::telemetry::RunFile::Attempts.path_in(&run_dir);
        if let Ok(modified) = std::fs::metadata(&attempts).and_then(|meta| meta.modified()) {
            runs.push((run_dir, modified));
        }
    }
    Ok(runs)
}

/// The directory of run `run`, or of the run whose attempts changed last.
fn telemetry_run_dir(layout: &roko_fs::RokoLayout, run: Option<&str>) -> Result<PathBuf> {
    if let Some(run) = run {
        let run_dir = layout.run_dir(run);
        anyhow::ensure!(
            run_dir.is_dir(),
            "no run `{run}` under {}",
            layout.runs_dir().display()
        );
        return Ok(run_dir);
    }
    telemetry_runs(layout)?
        .into_iter()
        .max_by_key(|(_, modified)| *modified)
        .map(|(run_dir, _)| run_dir)
        .with_context(|| {
            format!(
                "no run under {} has attempt records",
                layout.runs_dir().display()
            )
        })
}

/// `roko learn telemetry check`: exits non-zero when a check fails.
fn telemetry_check(layout: &roko_fs::RokoLayout, run: Option<&str>, json: bool) -> Result<i32> {
    use roko_learn::telemetry::report::{LegacyRows, RunRecords, check};

    let records = RunRecords::load(&telemetry_run_dir(layout, run)?)?;
    let legacy = LegacyRows::load(layout, &records.run_id)?;
    let report = check(&records, &legacy);
    let failures = report.failures();
    let passed = failures.is_empty();
    if json {
        let document = serde_json::json!({
            "passed": passed,
            "failures": failures,
            "report": report,
        });
        println!("{}", serde_json::to_string_pretty(&document)?);
    } else {
        print!("{}", render_telemetry_check(&report, &failures));
    }
    Ok(if passed { EXIT_SUCCESS } else { EXIT_FAILURE })
}

/// The text form of a `check` report.
fn render_telemetry_check(
    report: &roko_learn::telemetry::report::CheckReport,
    failures: &[String],
) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    let _ = writeln!(out, "run {}", report.run_id);
    let _ = writeln!(
        out,
        "  attempts     {} opened, {} settled, {} abandoned",
        report.attempts_opened, report.attempts_settled, report.attempts_abandoned
    );
    let _ = writeln!(out, "  decisions    {}", report.decisions);
    let _ = writeln!(
        out,
        "  content      {} decision(s), {} exposure(s)",
        report.content_decisions, report.exposures
    );
    // The learning components the run's census has unwired (S01 §5.8).
    if let Some(unwired) = &report.unwired_components {
        let unwired = if unwired.is_empty() {
            "none".to_string()
        } else {
            unwired.join(", ")
        };
        let _ = writeln!(out, "  unwired      {unwired}");
    }
    for warning in &report.warnings {
        let _ = writeln!(out, "  warning      {warning}");
    }
    let sources: Vec<String> = report
        .cost_sources
        .iter()
        .map(|(source, count)| format!("{source} {count}"))
        .collect();
    let sources = if sources.is_empty() {
        "none".to_string()
    } else {
        sources.join(", ")
    };
    let _ = writeln!(out, "  cost.source  {sources}");
    for coverage in &report.coverage {
        let orphans = if coverage.orphans.is_empty() {
            String::new()
        } else {
            format!(
                ", {} row(s) with no settled attempt",
                coverage.orphans.len()
            )
        };
        let _ = writeln!(
            out,
            "  join         {:<24} {}/{} settled attempts{orphans}",
            coverage.file, coverage.joined, coverage.verdicts
        );
    }
    if failures.is_empty() {
        let _ = writeln!(out, "PASS");
    } else {
        let _ = writeln!(out, "FAIL ({})", failures.len());
        for failure in failures {
            let _ = writeln!(out, "  - {failure}");
        }
    }
    out
}

/// `roko learn telemetry check --srm` (S02 SC3): the arm split of each
/// randomised layer over one run (`--run`, else the latest) or several
/// (`--runs`). Exits non-zero on a mismatch.
fn telemetry_srm(
    layout: &roko_fs::RokoLayout,
    run: Option<&str>,
    runs: &[String],
    json: bool,
) -> Result<i32> {
    use roko_learn::telemetry::report::{RunRecords, srm_check};

    let run_dirs: Vec<PathBuf> = if runs.is_empty() {
        vec![telemetry_run_dir(layout, run)?]
    } else {
        runs.iter()
            .map(|id| telemetry_run_dir(layout, Some(id.as_str())))
            .collect::<Result<_>>()?
    };
    let records = run_dirs
        .iter()
        .map(|run_dir| RunRecords::load(run_dir))
        .collect::<Result<Vec<_>, _>>()?;
    let report = srm_check(&records);
    let failures = report.failures();
    let passed = failures.is_empty();
    if json {
        let document = serde_json::json!({
            "passed": passed,
            "failures": failures,
            "report": report,
        });
        println!("{}", serde_json::to_string_pretty(&document)?);
    } else {
        print!("{}", render_srm_check(&report, &failures));
    }
    Ok(if passed { EXIT_SUCCESS } else { EXIT_FAILURE })
}

/// The text form of a `check --srm` report: one line per layer with its
/// units, its arms' expected and realised shares (learned/default/all-off)
/// and its e-value, then one line per section the section bandit drew, with
/// its expected and realised share of draws that left it out.
fn render_srm_check(
    report: &roko_learn::telemetry::report::SrmReport,
    failures: &[String],
) -> String {
    use roko_learn::telemetry::report::SRM_MIN_UNITS;
    use std::fmt::Write as _;

    let mut out = String::new();
    let _ = writeln!(
        out,
        "srm: {} run(s), alpha {}; S02 SC3 judges a layer of at least {SRM_MIN_UNITS} units",
        report.runs.len(),
        report.alpha
    );
    if !report.excluded.is_empty() {
        let excluded: Vec<String> = report
            .excluded
            .iter()
            .map(|(condition, chains)| format!("{chains} {condition}"))
            .collect();
        let _ = writeln!(out, "  left out     {} chain(s)", excluded.join(", "));
    }
    if report.unassigned > 0 {
        let _ = writeln!(
            out,
            "  no arms      {} decision row(s) carry no arm set",
            report.unassigned
        );
    }
    if report.layers.is_empty() {
        let _ = writeln!(out, "  no decision row carries arms: nothing to check");
    } else {
        let _ = writeln!(
            out,
            "  {:<16} {:>6}  {:<17} {:<17} {:>10}  verdict",
            "layer", "n", "expected l/d/off", "realised l/d/off", "e-value"
        );
    }
    for layer in &report.layers {
        let (mut expected, mut realised) = (Vec::new(), Vec::new());
        for arm in &layer.arms {
            expected.push(format!("{:.3}", arm.expected));
            realised.push(format!("{:.3}", arm.realised));
        }
        let verdict = if layer.mismatch {
            "MISMATCH".to_string()
        } else if layer.enough_units {
            "ok".to_string()
        } else {
            format!("ok, n < {SRM_MIN_UNITS}")
        };
        let _ = writeln!(
            out,
            "  {:<16} {:>6}  {:<17} {:<17} {:>10.3e}  {verdict}",
            layer.layer,
            layer.units,
            expected.join("/"),
            realised.join("/"),
            layer.e_value
        );
    }
    // The section bandit's draws, one row per section (bug-2410e1).
    if !report.sections.is_empty() {
        let _ = writeln!(
            out,
            "  {:<16} {:>6}  {:<17} {:<17} {:>10}  verdict",
            "section", "n", "expected left out", "realised", "e-value"
        );
    }
    for section in &report.sections {
        let units = section.units.max(1) as f64;
        let verdict = if section.mismatch { "MISMATCH" } else { "ok" };
        let _ = writeln!(
            out,
            "  {:<16} {:>6}  {:<17.3} {:<17.3} {:>10.3e}  {verdict}",
            section.section,
            section.units,
            section.expected_excluded / units,
            section.excluded as f64 / units,
            section.e_value
        );
    }
    if failures.is_empty() {
        let _ = writeln!(out, "PASS");
    } else {
        let _ = writeln!(out, "FAIL ({})", failures.len());
        for failure in failures {
            let _ = writeln!(out, "  - {failure}");
        }
    }
    out
}

/// `roko learn telemetry route-report`: one run (`--run`, else the latest),
/// or every run's verdicts since a date (`--since`).
fn telemetry_route_report(
    layout: &roko_fs::RokoLayout,
    run: Option<&str>,
    since: Option<&str>,
    explain: bool,
    json: bool,
) -> Result<i32> {
    use roko_learn::telemetry::report::{RunRecords, route_report};

    let since = since.map(parse_telemetry_since).transpose()?;
    let run_dirs: Vec<PathBuf> = if run.is_none() && since.is_some() {
        telemetry_runs(layout)?
            .into_iter()
            .map(|(run_dir, _)| run_dir)
            .collect()
    } else {
        vec![telemetry_run_dir(layout, run)?]
    };
    let runs = run_dirs
        .iter()
        .map(|run_dir| RunRecords::load(run_dir))
        .collect::<Result<Vec<_>, _>>()?;
    let report = route_report(&runs, since);
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", render_route_report(&report, explain));
    }
    Ok(EXIT_SUCCESS)
}

/// `--since`: an RFC 3339 time, or a date meaning its midnight UTC.
fn parse_telemetry_since(value: &str) -> Result<chrono::DateTime<chrono::Utc>> {
    if let Ok(time) = chrono::DateTime::parse_from_rfc3339(value) {
        return Ok(time.with_timezone(&chrono::Utc));
    }
    chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|midnight| midnight.and_utc())
        .with_context(|| format!("--since {value}: expected YYYY-MM-DD or an RFC 3339 time"))
}

/// The text form of a route report (S01 §7 criterion 4): one row per
/// decision source; `--explain` lists the attempt keys behind each number.
fn render_route_report(
    report: &roko_learn::telemetry::report::RouteReport,
    explain: bool,
) -> String {
    use std::fmt::Write as _;

    let fraction = |part: usize, whole: usize| {
        if whole == 0 {
            "n/a".to_string()
        } else {
            format!("{:.2} ({part}/{whole})", part as f64 / whole as f64)
        }
    };
    let mut out = String::new();
    let _ = writeln!(
        out,
        "route report: {} run(s), {} settled attempt(s), {} with a route decision",
        report.runs.len(),
        report.attempts(),
        report.decisions
    );
    let _ = writeln!(
        out,
        "{:<12} {:>4}  {:<14} {:>7} {:>10}  {:<17} {:<17} {:<14} masked",
        "source",
        "n",
        "pass rate",
        "label 0",
        "label null",
        "served!=requested",
        "iota(pick!=dflt)",
        "eps_honest",
    );
    let none: Vec<String> = Vec::new();
    for row in &report.rows {
        let masked = row
            .masked
            .as_ref()
            .map_or_else(|| "n/a".to_string(), |keys| keys.len().to_string());
        let eps_honest = row.executed_learned.as_ref().map_or_else(
            || "n/a".to_string(),
            |keys| fraction(keys.len(), row.with_learned.len()),
        );
        let _ = writeln!(
            out,
            "{:<12} {:>4}  {:<14} {:>7} {:>10}  {:<17} {:<17} {eps_honest:<14} {masked}",
            row.source,
            row.attempts.len(),
            fraction(row.passed.len(), row.attempts.len()),
            row.failed.len(),
            row.unlabeled.len(),
            row.model_mismatch.len(),
            fraction(row.pick_not_default.len(), row.with_default.len()),
        );
        if explain {
            let ran_learned = row.executed_learned.as_ref().unwrap_or(&none);
            let masked_keys = row.masked.as_ref().unwrap_or(&none);
            for (what, keys) in [
                ("label 1", &row.passed),
                ("label 0", &row.failed),
                ("label null", &row.unlabeled),
                ("served!=requested", &row.model_mismatch),
                ("pick!=default", &row.pick_not_default),
                ("ran router's pick", ran_learned),
                ("masked", masked_keys),
            ] {
                if !keys.is_empty() {
                    let _ = writeln!(out, "    {what}: {}", keys.join(", "));
                }
            }
        }
    }
    if report.decisions == 0 && report.attempts() > 0 {
        let _ = writeln!(
            out,
            "note: no route decision records (S01 P0-8), so every attempt is under `{}` and iota is n/a",
            roko_learn::telemetry::report::UNKNOWN_SOURCE
        );
    }
    if report.rows.iter().all(|row| row.masked.is_none()) {
        let _ = writeln!(
            out,
            "note: masked and eps_honest need the router's own pick in the route decisions"
        );
    }
    out
}

// ── Inspect command ─────────────────────────────────────────────────

/// Extract workdir from an `InspectSubsystem` variant.
fn inspect_workdir(cli: &Cli, subsystem: &InspectSubsystem) -> PathBuf {
    match subsystem {
        InspectSubsystem::Gates | InspectSubsystem::Routing | InspectSubsystem::Budget => {
            resolve_workdir(cli)
        }
    }
}

/// `roko learn inspect <subsystem>` — rich, read-only inspection.
#[allow(clippy::cast_precision_loss)]
async fn cmd_learn_inspect(
    workdir: &std::path::Path,
    subsystem: &InspectSubsystem,
    json: bool,
) -> Result<i32> {
    match subsystem {
        InspectSubsystem::Gates => inspect_gates(workdir, json),
        InspectSubsystem::Routing => inspect_routing(workdir, json),
        InspectSubsystem::Budget => inspect_budget(workdir, json).await,
    }
}

// ── Inspect: gates ──────────────────────────────────────────────────

/// Typed representation for gate threshold JSON output.
#[derive(serde::Serialize)]
struct InspectGatesJson {
    path: String,
    rung_count: usize,
    rungs: serde_json::Value,
}

fn inspect_gates(workdir: &std::path::Path, json: bool) -> Result<i32> {
    let path = learn_gate_thresholds_path(workdir);

    // Audit #80: load from disk if present, then fill in defaults for all 7
    // canonical rungs so the display always shows a complete picture.
    let mut gate_thresholds = if path.exists() {
        let content = std::fs::read_to_string(&path)?;
        serde_json::from_str::<roko_cli::runner::persist::GateThresholds>(&content)
            .unwrap_or_default()
    } else {
        roko_cli::runner::persist::GateThresholds::default()
    };
    gate_thresholds.fill_default_rungs();

    let rung_count = gate_thresholds.rungs.len();
    let file_exists = path.exists();

    // Serialize the filled thresholds back to a JSON value for display.
    let rungs_json = serde_json::to_value(&gate_thresholds.rungs)?;

    if json {
        let output = InspectGatesJson {
            path: path.display().to_string(),
            rung_count,
            rungs: rungs_json,
        };
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        let reporter = roko_cli::cli_reporter::CliReporter::new(false, false);
        if file_exists {
            reporter.step("Adaptive gate thresholds", &path.display().to_string());
        } else {
            reporter.step(
                "Adaptive gate thresholds",
                "defaults — no observations yet; file will be created on first plan run",
            );
            reporter.note(&format!("  ({})", path.display()));
        }
        reporter.note(&format!(
            "  Rungs: {rung_count} (all canonical rungs shown)"
        ));
        // Sort by rung index for stable output then emit as a table.
        let mut rung_pairs: Vec<(u32, &roko_cli::runner::persist::GateThresholdStats)> =
            gate_thresholds.rungs.iter().map(|(k, v)| (*k, v)).collect();
        rung_pairs.sort_by_key(|(idx, _)| *idx);
        let rows: Vec<Vec<String>> = rung_pairs
            .iter()
            .map(|(rung_idx, stats)| {
                let display_name = roko_gate::Rung::from_index(*rung_idx)
                    .map(|r| r.label())
                    .unwrap_or("unknown");
                let obs_label = if stats.total_count == 0 {
                    "0 (default prior)".to_string()
                } else {
                    stats.total_count.to_string()
                };
                vec![
                    display_name.to_string(),
                    rung_idx.to_string(),
                    format!("{:.2}", stats.ema_pass_rate),
                    obs_label,
                ]
            })
            .collect();
        reporter.table(&["RUNG", "IDX", "EMA PASS RATE", "OBSERVATIONS"], &rows);
    }

    Ok(EXIT_SUCCESS)
}

// ── Inspect: routing ────────────────────────────────────────────────

/// Typed representation for routing JSON output.
#[derive(serde::Serialize)]
struct InspectRoutingJson {
    path: String,
    total_observations: u64,
    stage: String,
    models: Vec<LearnJsonRouterModel>,
}

fn inspect_routing(workdir: &std::path::Path, json: bool) -> Result<i32> {
    let path = learn_router_path(workdir);

    if !path.exists() {
        if json {
            let output = InspectRoutingJson {
                path: path.display().to_string(),
                total_observations: 0,
                stage: "static".to_string(),
                models: Vec::new(),
            };
            println!("{}", serde_json::to_string_pretty(&output)?);
        } else {
            print_no_data(&path);
        }
        return Ok(EXIT_SUCCESS);
    }

    let content = std::fs::read_to_string(&path)?;
    let snapshot = serde_json::from_str::<LearnCascadeRouterSnapshot>(&content).unwrap_or_default();
    let configured_slugs = roko_core::config::loader::load_config_unified(workdir)
        .ok()
        .map(|config| {
            config
                .model_slugs_for_cascade()
                .into_iter()
                .collect::<HashSet<_>>()
        })
        .unwrap_or_default();
    let model_rows = learn_router_model_rows(&snapshot, &configured_slugs);
    let total_observations = if snapshot.total_observations > 0 {
        snapshot.total_observations
    } else {
        model_rows.iter().map(|row| row.trials).sum()
    };
    let stage = cascade_stage_for_observations(total_observations).to_string();

    if json {
        let output = InspectRoutingJson {
            path: path.display().to_string(),
            total_observations,
            stage,
            models: model_rows
                .into_iter()
                .map(|row| LearnJsonRouterModel {
                    slug: row.slug,
                    trials: row.trials,
                    successes: row.successes,
                    available: row.available,
                })
                .collect(),
        };
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        println!("Cascade router state ({})", path.display());
        println!("  Observations: {total_observations}");
        println!("  Stage: {stage}");
        if model_rows.is_empty() {
            println!("  Models: none");
        } else {
            println!("  Models:");
            for row in &model_rows {
                let suffix = if row.available { "" } else { " (unavailable)" };
                println!(
                    "    {}{}: {} trials, {} successes",
                    row.slug, suffix, row.trials, row.successes
                );
            }
        }
    }

    Ok(EXIT_SUCCESS)
}

// ── Inspect: budget ─────────────────────────────────────────────────

/// Typed representation for budget JSON output.
#[derive(serde::Serialize)]
struct InspectBudgetJson {
    config: InspectBudgetConfigJson,
    efficiency: InspectBudgetEfficiencyJson,
}

#[derive(serde::Serialize)]
struct InspectBudgetConfigJson {
    max_plan_usd: f32,
    max_task_usd: f32,
    max_turn_usd: f32,
    max_task_retry_usd: f32,
    max_daily_usd: f32,
    max_session_usd: f32,
    prompt_token_budget: usize,
}

#[derive(serde::Serialize)]
struct InspectBudgetEfficiencyJson {
    path: String,
    total_events: usize,
    passed: usize,
    failed: usize,
    total_cost_usd: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_seen: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_seen: Option<String>,
}

#[allow(clippy::cast_precision_loss)]
async fn inspect_budget(workdir: &std::path::Path, json: bool) -> Result<i32> {
    // Load configured budget
    let config = roko_core::config::loader::load_config_unified(workdir)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let budget = &config.budget;

    // Parse efficiency log for spend summaries
    let eff_path = learn_efficiency_path(workdir);
    let text = tokio::fs::read_to_string(&eff_path)
        .await
        .unwrap_or_default();

    let mut total_events = 0usize;
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut total_cost = 0.0f64;
    let mut first_seen: Option<chrono::DateTime<chrono::Utc>> = None;
    let mut last_seen: Option<chrono::DateTime<chrono::Utc>> = None;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(event) =
            serde_json::from_str::<roko_learn::efficiency::AgentEfficiencyEvent>(trimmed)
        else {
            continue;
        };
        total_events += 1;
        total_cost += event.cost_usd;
        match event.gate_passed {
            Some(true) => passed += 1,
            Some(false) => failed += 1,
            None => {}
        }
        if let Some(ts) = parse_rfc3339_utc(&event.timestamp) {
            first_seen = Some(first_seen.map_or(ts, |c| c.min(ts)));
            last_seen = Some(last_seen.map_or(ts, |c| c.max(ts)));
        }
    }

    if json {
        let output = InspectBudgetJson {
            config: InspectBudgetConfigJson {
                max_plan_usd: budget.max_plan_usd,
                max_task_usd: budget.max_task_usd,
                max_turn_usd: budget.max_turn_usd,
                max_task_retry_usd: budget.max_task_retry_usd,
                max_daily_usd: budget.max_daily_usd,
                max_session_usd: budget.max_session_usd,
                prompt_token_budget: budget.prompt_token_budget,
            },
            efficiency: InspectBudgetEfficiencyJson {
                path: eff_path.display().to_string(),
                total_events,
                passed,
                failed,
                total_cost_usd: total_cost,
                first_seen: first_seen.map(|ts| ts.to_rfc3339()),
                last_seen: last_seen.map(|ts| ts.to_rfc3339()),
            },
        };
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        let fmt_limit = |v: f32| -> String {
            if v <= 0.0 {
                "unlimited".to_string()
            } else {
                format!("${v:.2}")
            }
        };
        println!("Budget configuration");
        println!("  max_plan_usd:       {}", fmt_limit(budget.max_plan_usd));
        println!("  max_task_usd:       {}", fmt_limit(budget.max_task_usd));
        println!("  max_turn_usd:       {}", fmt_limit(budget.max_turn_usd));
        println!(
            "  max_task_retry_usd: {}",
            fmt_limit(budget.max_task_retry_usd)
        );
        println!("  max_daily_usd:      {}", fmt_limit(budget.max_daily_usd));
        println!(
            "  max_session_usd:    {}",
            fmt_limit(budget.max_session_usd)
        );
        println!("  prompt_token_budget: {}", budget.prompt_token_budget);
        println!();
        println!("Spend history ({})", eff_path.display());
        println!("  Events: {total_events} ({passed} passed, {failed} failed)");
        println!("  Total cost: ${total_cost:.4}");
        println!("  Range: {}", format_range(first_seen, last_seen));
    }

    Ok(EXIT_SUCCESS)
}

/// The rows of a learn log a view covers (bug-ac770a): `roko learn
/// efficiency` and `episodes` keep the rows at or after `--since`, of a plan
/// and a task whose ids contain `--plan` and `--task`, and, for episodes,
/// those that passed or failed (`--status`); then `--limit` or `--tail`
/// keeps the first or the last N of those, and the view lists them. Every
/// figure the view gives, as text and as JSON, is of the rows it keeps. The
/// default keeps every row.
#[derive(Debug, Default)]
pub(crate) struct LogRows {
    since: Option<chrono::DateTime<chrono::Utc>>,
    plan: Option<String>,
    task: Option<String>,
    passed: Option<bool>,
    window: Option<RowWindow>,
}

/// Which of the matching rows a view keeps and lists.
#[derive(Debug, Clone, Copy)]
enum RowWindow {
    /// The first N (`--limit`).
    First(usize),
    /// The last N (`--tail`).
    Last(usize),
}

/// A row of a learn log, as [`LogRows`] filters it.
trait LogRow {
    /// When it was written; `None` when its time does not parse.
    fn at(&self) -> Option<chrono::DateTime<chrono::Utc>>;
    /// The plan it belongs to; empty when it names none.
    fn plan_id(&self) -> &str;
    /// The task it belongs to.
    fn task_id(&self) -> &str;
    /// Whether it passed; `None` when it does not say.
    fn passed(&self) -> Option<bool>;
}

impl LogRow for roko_learn::efficiency::AgentEfficiencyEvent {
    fn at(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        parse_rfc3339_utc(&self.timestamp)
    }

    fn plan_id(&self) -> &str {
        &self.plan_id
    }

    fn task_id(&self) -> &str {
        &self.task_id
    }

    fn passed(&self) -> Option<bool> {
        self.gate_passed
    }
}

impl LogRow for roko_learn::episode_logger::Episode {
    fn at(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        Some(self.timestamp)
    }

    /// The plan id a Graph run records in `extra`.
    fn plan_id(&self) -> &str {
        self.extra
            .get("plan_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
    }

    fn task_id(&self) -> &str {
        &self.task_id
    }

    fn passed(&self) -> Option<bool> {
        Some(self.success)
    }
}

impl LogRows {
    /// The rows a view keeps, from its flags.
    ///
    /// # Errors
    ///
    /// `since` is neither a date nor an RFC 3339 time.
    fn new(
        limit: Option<u32>,
        tail: Option<u32>,
        since: Option<&str>,
        plan: Option<String>,
        task: Option<String>,
        status: Option<EpisodeStatus>,
    ) -> Result<Self> {
        Ok(Self {
            since: since.map(parse_telemetry_since).transpose()?,
            plan,
            task,
            passed: status.map(|status| status == EpisodeStatus::Pass),
            window: match (limit, tail) {
                (Some(limit), _) => Some(RowWindow::First(limit as usize)),
                (None, Some(tail)) => Some(RowWindow::Last(tail as usize)),
                (None, None) => None,
            },
        })
    }

    /// Whether a flag narrows the rows: the view then says which it covers.
    fn narrows(&self) -> bool {
        self.since.is_some()
            || self.plan.is_some()
            || self.task.is_some()
            || self.passed.is_some()
            || self.window.is_some()
    }

    /// Whether the view lists each row it keeps (`--limit`, `--tail`).
    fn lists(&self) -> bool {
        self.window.is_some()
    }

    /// Whether `row` matches the filters.
    fn matches(&self, row: &impl LogRow) -> bool {
        self.since
            .is_none_or(|since| row.at().is_some_and(|at| at >= since))
            && self
                .plan
                .as_deref()
                .is_none_or(|plan| row.plan_id().contains(plan))
            && self
                .task
                .as_deref()
                .is_none_or(|task| row.task_id().contains(task))
            && self
                .passed
                .is_none_or(|passed| row.passed() == Some(passed))
    }

    /// The rows of `rows`, a log's in its order, that it keeps.
    fn select<T: LogRow>(&self, rows: Vec<T>) -> Vec<T> {
        let mut kept: Vec<T> = rows.into_iter().filter(|row| self.matches(row)).collect();
        match self.window {
            Some(RowWindow::First(count)) => kept.truncate(count),
            Some(RowWindow::Last(count)) => {
                kept.drain(..kept.len().saturating_sub(count));
            }
            None => {}
        }
        kept
    }

    /// The head of a view's part: how many rows it keeps, of how many the
    /// log has, and by what, as `3 of 220 events (plan p5, the last 3)`;
    /// `220 events` when it keeps them all.
    fn head(&self, kept: usize, total: usize, one: &str, many: &str) -> String {
        if !self.narrows() {
            return roko_cli::term_style::plural(kept, one, many);
        }
        let mut by = Vec::new();
        if let Some(plan) = &self.plan {
            by.push(format!("plan {plan}"));
        }
        if let Some(task) = &self.task {
            by.push(format!("task {task}"));
        }
        if let Some(passed) = self.passed {
            by.push(if passed { "passed" } else { "failed" }.to_string());
        }
        if let Some(since) = self.since {
            by.push(format!("since {}", when(since)));
        }
        match self.window {
            Some(RowWindow::First(count)) => by.push(format!("the first {count}")),
            Some(RowWindow::Last(count)) => by.push(format!("the last {count}")),
            None => {}
        }
        format!(
            "{kept} of {} ({})",
            roko_cli::term_style::plural(total, one, many),
            by.join(", ")
        )
    }

    /// The text view's lines for `kept`, the rows it keeps: each of them as
    /// `line` says it when it lists them, else the latest.
    fn shown<T>(&self, kept: &[T], line: impl Fn(&T) -> String) -> Vec<String> {
        if self.lists() {
            kept.iter().map(line).collect()
        } else {
            kept.last()
                .map(|row| format!("latest: {}", line(row)))
                .into_iter()
                .collect()
        }
    }

    /// The rows of `kept` that `--json` lists as `latest`: each of them when
    /// it lists them, else the latest [`JSON_LATEST_LIMIT`].
    fn listed<'a, T>(&self, kept: &'a [T]) -> &'a [T] {
        if self.lists() {
            kept
        } else {
            &kept[kept.len().saturating_sub(JSON_LATEST_LIMIT)..]
        }
    }
}

/// The earliest and the latest of `times`.
fn first_and_last(
    times: impl IntoIterator<Item = chrono::DateTime<chrono::Utc>>,
) -> (
    Option<chrono::DateTime<chrono::Utc>>,
    Option<chrono::DateTime<chrono::Utc>>,
) {
    times.into_iter().fold((None, None), |(first, last), at| {
        (
            Some(first.map_or(at, |first: chrono::DateTime<chrono::Utc>| first.min(at))),
            Some(last.map_or(at, |last: chrono::DateTime<chrono::Utc>| last.max(at))),
        )
    })
}

/// `roko learn [what]` — display learning subsystem state, of the log rows
/// `rows` keeps.
pub(crate) async fn cmd_learn(
    workdir: &std::path::Path,
    what: &str,
    rows: &LogRows,
) -> Result<i32> {
    let show_all = what == "all";
    if !show_all && !LEARN_AREAS.contains(&what) {
        anyhow::bail!(
            "unknown learning area '{what}'. Available: {}, all",
            LEARN_AREAS.join(", ")
        );
    }
    let mut sections = Vec::new();
    if show_all || what == "router" {
        sections.push(router_section(workdir));
    }
    if show_all || what == "experiments" {
        sections.push(experiments_section(workdir));
    }
    if show_all || what == "efficiency" {
        sections.push(efficiency_section(workdir, rows).await);
    }
    if show_all || what == "episodes" {
        sections.extend(episodes_sections(workdir, rows).await);
    }
    if show_all || what == "reflexes" {
        sections.push(reflexes_section(workdir));
    }
    if show_all || what == "gates" {
        sections.push(thresholds_section(workdir));
    }
    // `roko learn knowledge-stats` (bug-ea8c66).
    if show_all || what == "knowledge" {
        sections.push(knowledge_section(workdir).await);
    }
    let style = roko_cli::term_style::Style::stdout();
    println!("{}", learn_lines(what, &sections, style).join("\n"));
    Ok(EXIT_SUCCESS)
}

/// One part of `roko learn`'s view (gap-cb1a87): its label, what it says
/// (each item a line of its own), and the files it read, relative to the
/// workspace.
#[derive(Debug, Default)]
struct LearnSection {
    label: &'static str,
    items: Vec<String>,
    read: Vec<String>,
}

impl LearnSection {
    fn new(label: &'static str, read: &str) -> Self {
        Self {
            label,
            items: Vec::new(),
            read: vec![read.to_string()],
        }
    }
}

/// `roko learn [area]` in roko's design system (gap-cb1a87): the header,
/// a label for each part, and the files they read, relative, on one faint
/// closing line.
fn learn_lines(
    what: &str,
    sections: &[LearnSection],
    style: roko_cli::term_style::Style,
) -> Vec<String> {
    use roko_cli::term_style;

    // The command's own name, and what the view covers.
    let (area, context) = match what {
        "all" => (
            None,
            "what roko has learned in this workspace, from its runs",
        ),
        "router" => (Some("router"), "how roko picks a model"),
        "experiments" => (Some("experiments"), "the prompt experiments roko runs"),
        "efficiency" => (
            Some("efficiency"),
            "what each try spent and how its check ended",
        ),
        "episodes" => (
            Some("episodes"),
            "the tries roko learns from, and how often it reused a lesson",
        ),
        "reflexes" => (
            Some("reflexes"),
            "the tool calls roko answers without a model",
        ),
        "gates" => (Some("gates"), "the gate thresholds roko tunes"),
        _ => (Some("knowledge-stats"), "the lessons roko keeps"),
    };
    let title = area.map_or_else(|| "learn".to_string(), |area| format!("learn {area}"));
    let mut out = term_style::header(style, &title, &context);
    let width = sections
        .iter()
        .map(|section| section.label.chars().count())
        .max()
        .unwrap_or(0);
    for section in sections {
        out.extend(roko_cli::learn_view::section(
            style,
            section.label,
            width,
            &section.items,
        ));
    }
    let mut read: Vec<String> = Vec::new();
    for path in sections.iter().flat_map(|section| &section.read) {
        if !read.contains(path) {
            read.push(path.clone());
        }
    }
    if !read.is_empty() {
        out.push(String::new());
        out.extend(roko_cli::learn_view::read_from(style, &read));
    }
    out
}

/// When `timestamp` was, in the design system's §6.3 forms: `today 14:05`,
/// `yesterday 09:12`, `28 Oct`.
fn when(timestamp: chrono::DateTime<chrono::Utc>) -> String {
    roko_cli::status_view::ago(
        timestamp.timestamp_millis(),
        chrono::Utc::now().timestamp_millis(),
    )
}

/// A span of time in §6.3's forms: `19 Oct to 28 Oct`.
fn span(
    first: Option<chrono::DateTime<chrono::Utc>>,
    last: Option<chrono::DateTime<chrono::Utc>>,
) -> Option<String> {
    let (first, last) = (when(first?), when(last?));
    Some(if first == last {
        first
    } else {
        format!("{first} to {last}")
    })
}

/// What a try spent, in §6.3's form, or that its cost is unknown.
fn spend(cost_usd: f64, input_tokens: u64, output_tokens: u64) -> String {
    if display_cost(cost_usd, input_tokens, output_tokens) == "unknown" {
        "cost unknown".to_string()
    } else {
        roko_cli::term_style::money(cost_usd)
    }
}

/// The areas `roko learn [area]` shows one of, besides `all`.
const LEARN_AREAS: [&str; 7] = [
    "router",
    "experiments",
    "efficiency",
    "episodes",
    "reflexes",
    "gates",
    "knowledge",
];

// ── JSON output ────────────────────────────────────────────────────

#[derive(serde::Serialize)]
struct LearnJsonOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    cascade_router: Option<LearnJsonRouter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    experiments: Option<LearnJsonExperiments>,
    #[serde(skip_serializing_if = "Option::is_none")]
    efficiency: Option<LearnJsonEfficiency>,
    #[serde(skip_serializing_if = "Option::is_none")]
    episodes: Option<LearnJsonEpisodes>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reflexes: Option<LearnJsonReflexes>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gate_thresholds: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    knowledge: Option<LearnJsonKnowledge>,
}

#[derive(serde::Serialize)]
struct LearnJsonRouter {
    total_observations: u64,
    stage: String,
    models: Vec<LearnJsonRouterModel>,
}

#[derive(serde::Serialize)]
struct LearnJsonRouterModel {
    slug: String,
    trials: u64,
    successes: u64,
    available: bool,
}

#[derive(serde::Serialize)]
struct LearnJsonExperiments {
    prompt: LearnJsonExperimentGroup,
}

#[derive(serde::Serialize)]
struct LearnJsonExperimentGroup {
    running: usize,
    concluded: usize,
}

#[derive(serde::Serialize)]
struct LearnJsonEfficiency {
    total_events: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_seen: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_seen: Option<String>,
    /// The events listed, oldest first: every one kept with `--limit` or
    /// `--tail`, else the latest ten.
    latest: Vec<LearnJsonEfficiencyEntry>,
}

#[derive(serde::Serialize)]
struct LearnJsonEfficiencyEntry {
    timestamp: String,
    model: String,
    task_id: String,
    plan_id: String,
    gate_passed: bool,
    cost_usd: f64,
    input_tokens: u64,
    output_tokens: u64,
}

#[derive(serde::Serialize)]
struct LearnJsonEpisodes {
    total: usize,
    passed: usize,
    failed: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_seen: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_seen: Option<String>,
    /// The episodes listed, oldest first: every one kept with `--limit` or
    /// `--tail`, else the latest ten.
    latest: Vec<LearnJsonEpisodeEntry>,
    /// The seven compounding rates over the most recent episodes.
    compounding: roko_learn::aggregate::AutocatalyticMetrics,
    /// Hindsight corrections, already applied to the counts above.
    hindsight: LearnJsonHindsight,
}

#[derive(serde::Serialize)]
struct LearnJsonHindsight {
    /// Corrections recorded in `.roko/learn/episode-adjustments.jsonl`.
    adjustments: usize,
    /// Episodes of the log they relabeled.
    applied: usize,
    latest: Vec<roko_learn::hindsight::EpisodeAdjustment>,
}

#[derive(serde::Serialize)]
struct LearnJsonEpisodeEntry {
    timestamp: String,
    model: String,
    task_id: String,
    success: bool,
    cost_usd: f64,
    input_tokens: u64,
    output_tokens: u64,
}

#[derive(serde::Serialize)]
struct LearnJsonReflexes {
    total_rules: usize,
    max_rules: usize,
    top_rules: Vec<roko_learn::reflex_store::ReflexRule>,
    recent_demotions: Vec<roko_learn::efficiency::AgentEfficiencyEvent>,
}

#[derive(Default, serde::Serialize)]
struct LearnJsonKnowledge {
    /// Every entry in the store, retired ones included.
    total_entries: usize,
    /// Entries retrieval may return: not retired (gap-ea1576).
    live_entries: usize,
    /// Entries a person retired (bug-2ad4fa), which retrieval skips.
    retired_entries: usize,
    /// Live entries at confidence 0, which clear no retrieval score floor on
    /// keyword relevance (bug-dd5dca).
    zero_confidence_entries: usize,
    /// Live entries by validation tier.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    by_tier: std::collections::BTreeMap<String, usize>,
    /// Live entries by where they came from.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    by_source: std::collections::BTreeMap<String, usize>,
    /// Mean confidence of the live entries.
    #[serde(skip_serializing_if = "Option::is_none")]
    average_confidence: Option<f64>,
}

impl LearnJsonKnowledge {
    /// Count `entries`, the store's, with the retired ones apart.
    fn of(entries: &[roko_neuro::KnowledgeEntry]) -> Self {
        let mut counts = Self {
            total_entries: entries.len(),
            ..Self::default()
        };
        let mut confidence = 0.0;
        for entry in entries {
            if entry.deprecated {
                counts.retired_entries += 1;
                continue;
            }
            counts.live_entries += 1;
            confidence += entry.confidence;
            if entry.confidence <= 0.0 {
                counts.zero_confidence_entries += 1;
            }
            let tier = format!("{:?}", entry.tier).to_lowercase();
            *counts.by_tier.entry(tier).or_insert(0) += 1;
            if let Some(source) = entry.source.as_deref().map(str::trim)
                && !source.is_empty()
            {
                *counts.by_source.entry(source.to_string()).or_insert(0) += 1;
            }
        }
        if counts.live_entries > 0 {
            counts.average_confidence = Some(confidence / counts.live_entries as f64);
        }
        counts
    }
}

/// Maximum number of recent entries to include in JSON output.
const JSON_LATEST_LIMIT: usize = 10;

/// Number of most recent episodes the compounding metrics cover.
const COMPOUNDING_WINDOW: usize = 200;

/// The compounding rates over the most recent `COMPOUNDING_WINDOW` of
/// `episodes`, a log's in its order.
fn compounding_metrics(
    episodes: &[roko_learn::episode_logger::Episode],
) -> roko_learn::aggregate::AutocatalyticMetrics {
    roko_learn::aggregate::compute_compounding_metrics(
        &episodes[episodes.len().saturating_sub(COMPOUNDING_WINDOW)..],
    )
}

/// Human lines for the compounding rates in `roko learn episodes`, each named
/// for what it measures (gap-ea1576): the provider's prompt cache comes last,
/// apart from roko's own learning, and a repeat-failure rate with no failure
/// signature to match reads n/a.
/// What the reuse part says (gap-ea1576, gap-cb1a87): over the latest
/// episodes, how often a playbook matched and a lesson or playbook was used,
/// how often a try passed its checks and its first model passed, repeat
/// failures (n/a without failure signatures), the cost per success, and the
/// provider's prompt cache, labelled as the provider's. `of_these`: the
/// episodes are those the view's filters keep (bug-ac770a), not the log's.
fn format_compounding_metrics(
    metrics: &roko_learn::aggregate::AutocatalyticMetrics,
    of_these: bool,
) -> Vec<String> {
    let window = metrics.episode_window;
    let percent = |rate: f64| format!("{:.1}%", rate * 100.0);
    let repeats = if metrics.failure_signatures == 0 {
        "n/a (no failure signatures recorded)".to_string()
    } else {
        percent(metrics.error_dedup_rate)
    };
    let over = match (window, of_these) {
        (1, false) => "over the last episode:".to_string(),
        (_, false) => format!("over the last {window} episodes:"),
        (1, true) => "over the last of these episodes:".to_string(),
        (_, true) => format!("over the last {window} of these episodes:"),
    };
    vec![
        over,
        format!(
            "a playbook matched {} · a lesson or playbook used {}",
            percent(metrics.playbook_hit_rate),
            percent(metrics.knowledge_reuse_rate)
        ),
        format!(
            "passed its checks {} · the first model passed {}",
            percent(metrics.gate_pass_rate),
            percent(metrics.routing_accuracy)
        ),
        format!(
            "repeat failures {repeats} · {} per success",
            roko_cli::term_style::money(metrics.cost_per_success)
        ),
        format!(
            "the provider's prompt cache: {} hits (the provider's, not roko's)",
            percent(metrics.cache_hit_rate)
        ),
    ]
}

/// An episode log's episodes with the workspace's hindsight corrections
/// applied ([`roko_learn::hindsight::apply_adjustments`]).
struct AdjustedEpisodes {
    episodes: Vec<roko_learn::episode_logger::Episode>,
    /// The corrections recorded for the workspace, in write order.
    adjustments: Vec<roko_learn::hindsight::EpisodeAdjustment>,
    /// How many episodes they changed.
    applied: usize,
}

impl AdjustedEpisodes {
    /// Parse the episode log `text` of the workspace at `workdir`, skipping
    /// blank and malformed lines.
    fn parse(workdir: &std::path::Path, text: &str) -> Self {
        let mut episodes: Vec<roko_learn::episode_logger::Episode> = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        let path = roko_learn::hindsight::workspace_adjustments_path(workdir);
        let adjustments = roko_learn::hindsight::read_adjustments(&path).unwrap_or_default();
        let applied = roko_learn::hindsight::apply_adjustments(&mut episodes, &adjustments);
        Self {
            episodes,
            adjustments,
            applied,
        }
    }
}

/// Human lines for the hindsight corrections in `roko learn episodes`: none
/// when there are none, else a count and the latest three.
fn format_hindsight_lines(
    adjustments: &[roko_learn::hindsight::EpisodeAdjustment],
    applied: usize,
) -> Vec<String> {
    if adjustments.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![format!(
        "hindsight: {} correction(s), {applied} episode(s) relabeled",
        adjustments.len()
    )];
    for adjustment in adjustments.iter().rev().take(3) {
        lines.push(format!(
            "{} {:?} {}: {}",
            when(adjustment.timestamp),
            adjustment.adjustment_kind,
            adjustment.original_episode_id,
            adjustment.reason
        ));
    }
    lines
}

/// `roko learn [what] --json` — structured JSON output, of the log rows
/// `rows` keeps.
#[allow(clippy::cast_precision_loss)]
async fn cmd_learn_json(workdir: &std::path::Path, what: &str, rows: &LogRows) -> Result<i32> {
    let show_all = what == "all";

    let cascade_router = if show_all || what == "router" {
        Some(collect_router_json(workdir))
    } else {
        None
    };

    let experiments = if show_all || what == "experiments" {
        Some(collect_experiments_json(workdir))
    } else {
        None
    };

    let efficiency = if show_all || what == "efficiency" {
        Some(collect_efficiency_json(workdir, rows).await)
    } else {
        None
    };

    let episodes = if show_all || what == "episodes" {
        Some(collect_episodes_json(workdir, rows).await)
    } else {
        None
    };

    let reflexes = if show_all || what == "reflexes" {
        Some(collect_reflexes_json(workdir))
    } else {
        None
    };

    let gate_thresholds = if show_all || what == "gates" {
        collect_gate_thresholds_json(workdir)
    } else {
        None
    };

    let knowledge = if show_all || what == "knowledge" {
        Some(collect_knowledge_json(workdir).await)
    } else {
        None
    };

    if !show_all && !LEARN_AREAS.contains(&what) {
        anyhow::bail!(
            "unknown learning area '{what}'. Available: {}, all",
            LEARN_AREAS.join(", ")
        );
    }

    let output = LearnJsonOutput {
        cascade_router,
        experiments,
        efficiency,
        episodes,
        reflexes,
        gate_thresholds,
        knowledge,
    };

    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(EXIT_SUCCESS)
}

fn collect_router_json(workdir: &std::path::Path) -> LearnJsonRouter {
    let path = learn_router_path(workdir);
    let snapshot = std::fs::read_to_string(&path)
        .ok()
        .and_then(|c| serde_json::from_str::<LearnCascadeRouterSnapshot>(&c).ok())
        .unwrap_or_default();

    let configured_slugs = roko_core::config::loader::load_config_unified(workdir)
        .ok()
        .map(|config| {
            config
                .model_slugs_for_cascade()
                .into_iter()
                .collect::<HashSet<_>>()
        })
        .unwrap_or_default();

    let model_rows = learn_router_model_rows(&snapshot, &configured_slugs);
    let total_observations = if snapshot.total_observations > 0 {
        snapshot.total_observations
    } else {
        model_rows.iter().map(|row| row.trials).sum()
    };

    LearnJsonRouter {
        total_observations,
        stage: cascade_stage_for_observations(total_observations).to_string(),
        models: model_rows
            .into_iter()
            .map(|row| LearnJsonRouterModel {
                slug: row.slug,
                trials: row.trials,
                successes: row.successes,
                available: row.available,
            })
            .collect(),
    }
}

fn collect_experiments_json(workdir: &std::path::Path) -> LearnJsonExperiments {
    let prompt_path = learn_root(workdir).join("experiments.json");
    let prompt_store = ExperimentStore::load_or_new(&prompt_path);

    LearnJsonExperiments {
        prompt: LearnJsonExperimentGroup {
            running: prompt_store.running_count(),
            concluded: prompt_store.concluded_count(),
        },
    }
}

/// The efficiency log's `--json` part, of the events `rows` keeps.
async fn collect_efficiency_json(workdir: &std::path::Path, rows: &LogRows) -> LearnJsonEfficiency {
    let path = learn_efficiency_path(workdir);
    let text = tokio::fs::read_to_string(&path).await.unwrap_or_default();
    let events = rows.select(efficiency_events(&text));
    let (first_seen, last_seen) = first_and_last(events.iter().filter_map(LogRow::at));

    LearnJsonEfficiency {
        total_events: events.len(),
        first_seen: first_seen.map(|ts| ts.to_rfc3339()),
        last_seen: last_seen.map(|ts| ts.to_rfc3339()),
        latest: rows
            .listed(&events)
            .iter()
            .map(|event| LearnJsonEfficiencyEntry {
                timestamp: event.timestamp.clone(),
                model: efficiency_model_label(event).to_string(),
                task_id: event.task_id.clone(),
                plan_id: event.plan_id.clone(),
                gate_passed: event.gate_passed.unwrap_or(false),
                cost_usd: event.cost_usd,
                input_tokens: event.input_tokens,
                output_tokens: event.output_tokens,
            })
            .collect(),
    }
}

/// The episode log's `--json` part, of the episodes `rows` keeps; the
/// hindsight corrections are the log's.
async fn collect_episodes_json(workdir: &std::path::Path, rows: &LogRows) -> LearnJsonEpisodes {
    let path = roko_learn::runtime_feedback::resolve_project_episode_path(workdir);
    let text = tokio::fs::read_to_string(&path).await.unwrap_or_default();
    let AdjustedEpisodes {
        episodes,
        adjustments,
        applied,
    } = AdjustedEpisodes::parse(workdir, &text);
    let episodes = rows.select(episodes);
    let passed = episodes.iter().filter(|episode| episode.success).count();
    let (first_seen, last_seen) = first_and_last(episodes.iter().map(|episode| episode.timestamp));

    LearnJsonEpisodes {
        total: episodes.len(),
        passed,
        failed: episodes.len() - passed,
        first_seen: first_seen.map(|ts| ts.to_rfc3339()),
        last_seen: last_seen.map(|ts| ts.to_rfc3339()),
        latest: rows
            .listed(&episodes)
            .iter()
            .map(|episode| LearnJsonEpisodeEntry {
                timestamp: episode.timestamp.to_rfc3339(),
                model: episode.model.clone(),
                task_id: episode.task_id.clone(),
                success: episode.success,
                cost_usd: episode.usage.cost_usd,
                input_tokens: episode.usage.input_tokens,
                output_tokens: episode.usage.output_tokens,
            })
            .collect(),
        compounding: compounding_metrics(&episodes),
        hindsight: LearnJsonHindsight {
            adjustments: adjustments.len(),
            applied,
            latest: adjustments[adjustments.len().saturating_sub(JSON_LATEST_LIMIT)..].to_vec(),
        },
    }
}

fn collect_reflexes_json(workdir: &std::path::Path) -> LearnJsonReflexes {
    let mut rules = reflex_store_snapshot(workdir);
    let total_rules = rules.len();
    rules.truncate(REFLEX_DISPLAY_LIMIT);
    LearnJsonReflexes {
        total_rules,
        max_rules: roko_learn::reflex_store::MAX_RULES,
        top_rules: rules,
        recent_demotions: recent_reflex_demotions(workdir),
    }
}

fn collect_gate_thresholds_json(workdir: &std::path::Path) -> Option<serde_json::Value> {
    let path = learn_gate_thresholds_path(workdir);
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|c| serde_json::from_str(&c).ok())
}

async fn collect_knowledge_json(workdir: &std::path::Path) -> LearnJsonKnowledge {
    roko_neuro::KnowledgeStore::for_workdir(workdir)
        .read_all()
        .map(|entries| LearnJsonKnowledge::of(&entries))
        .unwrap_or_default()
}

/// The router's part of `roko learn` (gap-cb1a87): its observations and
/// stage, whether the model ladder starts Graph tasks, and its outcomes by
/// model.
fn router_section(workdir: &std::path::Path) -> LearnSection {
    let mut section = LearnSection::new("Routing", ".roko/learn/cascade-router.json");
    let path = learn_router_path(workdir);
    let Ok(content) = std::fs::read_to_string(&path) else {
        section
            .items
            .push("no router state yet: it learns from each try's outcome".to_string());
        return section;
    };
    let snapshot = serde_json::from_str::<LearnCascadeRouterSnapshot>(&content).unwrap_or_default();
    // Compare against the runtime wire slugs, not the config map keys.
    let configured_slugs = roko_core::config::loader::load_config_unified(workdir)
        .map_err(|e| anyhow::anyhow!("{e}"))
        .ok()
        .map(|config| {
            config
                .model_slugs_for_cascade()
                .into_iter()
                .collect::<HashSet<_>>()
        })
        .unwrap_or_default();
    let model_rows = learn_router_model_rows(&snapshot, &configured_slugs);
    let total_observations = if snapshot.total_observations > 0 {
        snapshot.total_observations
    } else {
        model_rows.iter().map(|row| row.trials).sum()
    };
    if total_observations == 0 && model_rows.is_empty() {
        section
            .items
            .push("no observations yet: it learns from each try's outcome".to_string());
        return section;
    }
    let changes = snapshot.stage_transitions.len();
    let latest = snapshot
        .stage_transitions
        .first()
        .zip(snapshot.stage_transitions.last())
        .map(|(first, last)| {
            let last_change = format!(
                "{}: {} to {} after {} observations",
                when(last.timestamp),
                last.from,
                last.to,
                last.observations
            );
            if changes == 1 {
                format!("its stage change {last_change}")
            } else {
                format!(
                    "{changes} stage changes since {}, the last {last_change}",
                    when(first.timestamp)
                )
            }
        });
    let ladder = roko_core::config::loader::load_config_unified(workdir)
        .map(|config| config.routing.ladder.enabled)
        .unwrap_or(true);
    section.items = router_detail_lines(total_observations, latest, ladder, model_rows);
    section
}

/// What the router's part says (gap-ea1576, gap-cb1a87): its observations
/// and its stage, the `latest` stage change when it recorded one, else its
/// stage and when it moves on; whether the model ladder routes Graph tasks;
/// and its outcomes by model, with the models it has none for on one line.
fn router_detail_lines(
    total_observations: u64,
    latest: Option<String>,
    ladder: bool,
    model_rows: Vec<LearnCascadeRouterModelRow>,
) -> Vec<String> {
    let mut lines = Vec::new();
    match latest {
        Some(latest) => lines.push(format!("{total_observations} observations · {latest}")),
        None => lines.push(format!(
            "{total_observations} observations · {} (it moves to confidence at 50 \
             observations and to UCB at 200)",
            cascade_stage_for_observations(total_observations)
        )),
    }
    if ladder {
        lines.push(
            "Graph tasks start on the model ladder's rung; the router's pick is recorded beside it"
                .to_string(),
        );
    }
    let label = |row: &LearnCascadeRouterModelRow| {
        let suffix = if row.available { "" } else { " (unavailable)" };
        format!("{}{suffix}", row.slug)
    };
    let (tried, untried): (Vec<_>, Vec<_>) = model_rows.into_iter().partition(|row| row.trials > 0);
    if !tried.is_empty() {
        let outcomes: u64 = tried.iter().map(|row| row.trials).sum();
        let rows: Vec<String> = tried
            .iter()
            .map(|row| {
                format!(
                    "{} {} tries, {} passed",
                    label(row),
                    row.trials,
                    row.successes
                )
            })
            .collect();
        lines.push(format!("{outcomes} outcomes: {}", rows.join(" · ")));
    }
    if !untried.is_empty() {
        let names: Vec<String> = untried.iter().map(label).collect();
        lines.push(format!("no outcomes yet: {}", names.join(", ")));
    }
    lines
}

/// The experiments' part of `roko learn` (gap-cb1a87): the prompt
/// experiments, running and concluded. They are the only experiments roko
/// runs: model experiments, which no dispatch path consulted, are gone
/// (find-2b05a1).
fn experiments_section(workdir: &std::path::Path) -> LearnSection {
    let mut section = LearnSection::new("Experiments", ".roko/learn/experiments.json");
    let prompt_store = ExperimentStore::load_or_new(&learn_root(workdir).join("experiments.json"));
    let (running, concluded) = (prompt_store.running_count(), prompt_store.concluded_count());
    section.items.push(if running > 0 || concluded > 0 {
        format!("{running} running, {concluded} concluded")
    } else {
        "none".to_string()
    });
    section
}

// ── Experiments subcommands ──────────────────────────────────────────

/// `roko learn experiments list` — tabular view of all prompt experiments.
#[allow(clippy::cast_precision_loss)]
async fn cmd_experiments_list(workdir: &std::path::Path, limit: Option<u32>) -> Result<i32> {
    let prompt_path = learn_root(workdir).join("experiments.json");
    let store = ExperimentStore::load_or_new(&prompt_path);

    let mut experiments: Vec<_> = store.iter().collect();
    // Sort by experiment_id for deterministic output.
    experiments.sort_by(|a, b| a.experiment_id.cmp(&b.experiment_id));
    if let Some(n) = limit {
        experiments.truncate(n as usize);
    }

    if experiments.is_empty() {
        println!("No experiments found at {}", prompt_path.display());
        return Ok(EXIT_SUCCESS);
    }

    // Column widths — derive from data.
    let name_w = experiments
        .iter()
        .map(|e| e.experiment_id.len())
        .max()
        .unwrap_or(4)
        .max(4);
    let section_w = experiments
        .iter()
        .map(|e| e.section_name.len())
        .max()
        .unwrap_or(7)
        .max(7);

    println!(
        "{:<name_w$}  {:<section_w$}  {:>8}  {:>12}  {:>12}  {:>8}  {:>10}",
        "Name",
        "Section",
        "Status",
        "Variants",
        "Observations",
        "Best",
        "Win Rate",
        name_w = name_w,
        section_w = section_w,
    );
    println!(
        "{:-<name_w$}  {:-<section_w$}  {:->8}  {:->12}  {:->12}  {:->8}  {:->10}",
        "",
        "",
        "",
        "",
        "",
        "",
        "",
        name_w = name_w,
        section_w = section_w,
    );

    for exp in &experiments {
        let status = match exp.status {
            roko_learn::prompt_experiment::ExperimentStatus::Running => "running",
            roko_learn::prompt_experiment::ExperimentStatus::Concluded => "concluded",
        };
        let variants_count = exp.variants.len();
        let total_obs: u64 = exp.stats.values().map(|s| s.trials).sum();
        let best_variant = exp
            .winner_id
            .as_deref()
            .or_else(|| {
                exp.stats
                    .iter()
                    .max_by(|a, b| {
                        a.1.success_rate()
                            .partial_cmp(&b.1.success_rate())
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|(id, _)| id.as_str())
            })
            .unwrap_or("-");
        let win_rate = exp
            .winner_id
            .as_deref()
            .and_then(|id| exp.stats.get(id))
            .map(|s| format!("{:.1}%", s.success_rate() * 100.0))
            .unwrap_or_else(|| "-".to_string());

        println!(
            "{:<name_w$}  {:<section_w$}  {:>8}  {:>12}  {:>12}  {:>8}  {:>10}",
            exp.experiment_id,
            exp.section_name,
            status,
            variants_count,
            total_obs,
            best_variant,
            win_rate,
            name_w = name_w,
            section_w = section_w,
        );
    }

    Ok(EXIT_SUCCESS)
}

/// `roko learn experiments create` — register a new prompt experiment.
fn cmd_experiments_create(
    workdir: &std::path::Path,
    name: &str,
    section: &str,
    variants_csv: &str,
) -> Result<i32> {
    use roko_learn::prompt_experiment::{PromptExperiment, PromptVariant};

    let variant_ids: Vec<&str> = variants_csv.split(',').map(str::trim).collect();
    if variant_ids.len() < 2 {
        anyhow::bail!("at least two comma-separated variants are required (got: {variants_csv:?})");
    }
    if variant_ids.iter().any(|id| id.is_empty()) {
        anyhow::bail!("variant ids must not be empty (got: {variants_csv:?})");
    }

    let variants: Vec<PromptVariant> = variant_ids
        .iter()
        .map(|id| PromptVariant {
            id: id.to_string(),
            name: id.to_string(),
            section_name: section.to_string(),
            content: String::new(),
            slug: None,
            active: true,
        })
        .collect();

    let experiment = PromptExperiment::new(name, section, variants);

    let prompt_path = learn_root(workdir).join("experiments.json");

    // Ensure parent directory exists.
    if let Some(parent) = prompt_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    ExperimentStore::transaction(&prompt_path, |store| {
        if store.get(name).is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("experiment '{name}' already exists"),
            ));
        }
        store.register(experiment.clone());
        Ok(())
    })
    .map_err(|e| anyhow::anyhow!("{e}"))?;

    println!(
        "Created experiment '{}' for section '{}' with variants: {}",
        name,
        section,
        variant_ids.join(", ")
    );

    Ok(EXIT_SUCCESS)
}

/// The failure for an experiment `name` that `experiments.json` at `path`
/// does not hold (exit 1, `not_found`, find-d93b6c).
fn experiment_not_found(name: &str, path: &std::path::Path) -> anyhow::Error {
    roko_cli::cli_output::CommandFailure::not_found(format!(
        "experiment '{name}' not found at {}",
        path.display()
    ))
    .with_hint("run `roko learn experiments list` to see the experiments")
    .into()
}

/// `roko learn experiments conclude` — force-conclude an experiment by picking the best variant.
fn cmd_experiments_conclude(workdir: &std::path::Path, name: &str) -> Result<i32> {
    let prompt_path = learn_root(workdir).join("experiments.json");
    if ExperimentStore::load_or_new(&prompt_path)
        .get(name)
        .is_none()
    {
        return Err(experiment_not_found(name, &prompt_path));
    }

    let winner_id = ExperimentStore::transaction(&prompt_path, |store| store.force_conclude(name))
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    println!("Concluded experiment '{name}' — winner: {winner_id}");

    Ok(EXIT_SUCCESS)
}

/// `roko learn experiments report` — detailed statistical report for one experiment.
#[allow(clippy::cast_precision_loss)]
fn cmd_experiments_report(workdir: &std::path::Path, name: &str) -> Result<i32> {
    use roko_learn::prompt_experiment::{ExperimentStatus, chi_squared_test};

    let prompt_path = learn_root(workdir).join("experiments.json");
    let store = ExperimentStore::load_or_new(&prompt_path);

    let exp = store
        .get(name)
        .ok_or_else(|| experiment_not_found(name, &prompt_path))?;

    println!("Experiment: {}", exp.experiment_id);
    println!("  Section:  {}", exp.section_name);
    println!(
        "  Status:   {:?}",
        match exp.status {
            ExperimentStatus::Running => "running",
            ExperimentStatus::Concluded => "concluded",
        }
    );
    if let Some(winner) = &exp.winner_id {
        println!("  Winner:   {winner}");
    }

    let total_trials: u64 = exp.stats.values().map(|s| s.trials).sum();
    println!("  Total observations: {total_trials}");
    println!();

    // Sort variants by success rate descending.
    let mut rows: Vec<_> = exp
        .variants
        .iter()
        .map(|v| {
            let stats = exp.stats.get(&v.id).cloned().unwrap_or_default();
            (v, stats)
        })
        .collect();
    rows.sort_by(|a, b| {
        b.1.success_rate()
            .partial_cmp(&a.1.success_rate())
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // Header
    println!(
        "  {:<20}  {:>8}  {:>9}  {:>8}  {:>18}",
        "Variant", "Trials", "Successes", "Win Rate", "95% CI (Wilson)"
    );
    println!(
        "  {:-<20}  {:->8}  {:->9}  {:->8}  {:->18}",
        "", "", "", "", ""
    );

    for (variant, stats) in &rows {
        let rate = stats.success_rate();
        let (ci_lo, ci_hi) = roko_core::stats::wilson_95(stats.successes, stats.trials);
        let winner_marker = if exp.winner_id.as_deref() == Some(&variant.id) {
            " *"
        } else {
            ""
        };
        println!(
            "  {:<20}  {:>8}  {:>9}  {:>7.1}%  [{:.3}, {:.3}]{}",
            variant.id,
            stats.trials,
            stats.successes,
            rate * 100.0,
            ci_lo,
            ci_hi,
            winner_marker,
        );
    }

    // Chi-squared test between the top two variants, if enough data.
    if rows.len() >= 2 && total_trials >= 10 {
        println!();
        let (v1, s1) = &rows[0];
        let (v2, s2) = &rows[1];
        let (chi_sq, p_value) = chi_squared_test(s1, s2);
        let effect_size = (s1.success_rate() - s2.success_rate()).abs();
        // Cohen's h for two proportions.
        let cohens_h =
            2.0 * (s1.success_rate().sqrt().asin() - s2.success_rate().sqrt().asin()).abs();
        println!("  Chi-squared test ({} vs {}):", v1.id, v2.id);
        println!("    statistic = {chi_sq:.4}");
        println!(
            "    p-value   = {p_value:.4} {}",
            if p_value < 0.05 {
                "(significant at alpha=0.05)"
            } else {
                "(not significant)"
            }
        );
        println!("    effect size (|Δ win rate|) = {effect_size:.4}");
        println!("    Cohen's h = {cohens_h:.4}");
    } else if rows.len() < 2 {
        println!();
        println!("  (only one variant — chi-squared test not applicable)");
    } else {
        println!();
        println!("  (fewer than 10 total observations — statistical test not yet reliable)");
    }

    // Archived stats, if concluded.
    if let Some(archive) = &exp.archive {
        println!();
        println!("  Concluded at: {}", archive.concluded_at.to_rfc3339());
        println!("  Archive p-value:    {:.4}", archive.p_value);
        println!("  Archive effect size: {:.4}", archive.effect_size);
    }

    Ok(EXIT_SUCCESS)
}

#[allow(clippy::cast_precision_loss)]
/// The efficiency log's part of `roko learn` (gap-cb1a87): of the events
/// `rows` keeps (bug-ac770a), how many, over what span, the latest or, with
/// `--limit` or `--tail`, each of them, and how many tie to a task.
async fn efficiency_section(workdir: &std::path::Path, rows: &LogRows) -> LearnSection {
    let mut section = LearnSection::new("Efficiency", ".roko/learn/efficiency.jsonl");
    let path = learn_efficiency_path(workdir);

    // Audit #80 Step 6: one-shot migration — rewrite pre-P0-GA-1 entries
    // that erroneously stored gate_passed=false for successful tasks.
    // Safe to call repeatedly; already-patched entries are left unchanged.
    if path.exists() {
        match roko_learn::efficiency::null_ambiguous_gate_failed_entries(&path) {
            Ok(0) => {}
            Ok(n) => tracing::info!(
                patched = n,
                "efficiency.jsonl: nulled {n} ambiguous gate_passed=false entries (audit #80)"
            ),
            Err(err) => tracing::warn!(
                error = %err,
                "efficiency.jsonl: gate_passed migration failed (non-fatal)"
            ),
        }
    }

    let text = tokio::fs::read_to_string(&path).await.unwrap_or_default();
    let events = efficiency_events(&text);
    if events.is_empty() {
        section
            .items
            .push("no events yet: each try records what it spent".to_string());
        return section;
    }
    let total = events.len();
    let events = rows.select(events);
    let mut head = rows.head(events.len(), total, "event", "events");
    let (first_seen, last_seen) = first_and_last(events.iter().filter_map(LogRow::at));
    if let Some(span) = span(first_seen, last_seen) {
        head = format!("{head}, {span}");
    }
    section.items.push(head);
    section.items.extend(rows.shown(&events, efficiency_row));
    if let Some(summary) = attempt_correlation_summary(&events) {
        section.items.push(summary);
    }
    section
}

/// The events of the efficiency log `text`, skipping blank and malformed
/// lines.
fn efficiency_events(text: &str) -> Vec<roko_learn::efficiency::AgentEfficiencyEvent> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// One efficiency event as `roko learn efficiency` says it: when, the
/// model, the plan and the task, how its check ended and what it spent.
fn efficiency_row(event: &roko_learn::efficiency::AgentEfficiencyEvent) -> String {
    let at = parse_rfc3339_utc(&event.timestamp).map_or_else(|| event.timestamp.clone(), when);
    let status = match event.gate_passed {
        Some(true) => "passed",
        Some(false) => "failed",
        None => "no check",
    };
    format!(
        "{at}, {} on {} task {}, {status}, {}",
        efficiency_model_label(event),
        non_empty_or_unknown(&event.plan_id),
        non_empty_or_unknown(&event.task_id),
        spend(event.cost_usd, event.input_tokens, event.output_tokens)
    )
}

/// The episode log's parts of `roko learn` (gap-cb1a87): of the episodes
/// `rows` keeps (bug-ac770a), how many, over what span, the latest or, with
/// `--limit` or `--tail`, each of them, then the log's hindsight
/// corrections; then how often the latest of them reused what roko learned.
async fn episodes_sections(workdir: &std::path::Path, rows: &LogRows) -> Vec<LearnSection> {
    let exact_path = learn_episodes_path(workdir);
    let path = roko_learn::runtime_feedback::resolve_project_episode_path(workdir);
    let read = if path != exact_path && path.exists() {
        path.strip_prefix(workdir)
            .unwrap_or(&path)
            .display()
            .to_string()
    } else {
        ".roko/episodes.jsonl".to_string()
    };
    let mut section = LearnSection::new("Episodes", &read);
    let text = tokio::fs::read_to_string(&path).await.unwrap_or_default();
    let AdjustedEpisodes {
        episodes,
        adjustments,
        applied,
    } = AdjustedEpisodes::parse(workdir, &text);
    if episodes.is_empty() {
        section
            .items
            .push("no episodes yet: each try is one".to_string());
        return vec![section];
    }
    let total = episodes.len();
    let episodes = rows.select(episodes);
    let mut head = rows.head(episodes.len(), total, "episode", "episodes");
    let (first_seen, last_seen) = first_and_last(episodes.iter().map(|episode| episode.timestamp));
    if let Some(span) = span(first_seen, last_seen) {
        head = format!("{head}, {span}");
    }
    section.items.push(head);
    section.items.extend(rows.shown(&episodes, episode_row));
    section
        .items
        .extend(format_hindsight_lines(&adjustments, applied));
    if episodes.is_empty() {
        return vec![section];
    }
    let reuse = LearnSection {
        label: "Reuse",
        items: format_compounding_metrics(&compounding_metrics(&episodes), rows.narrows()),
        read: Vec::new(),
    };
    vec![section, reuse]
}

/// One episode as `roko learn episodes` says it: when, the model, the task,
/// whether it passed and what it spent.
fn episode_row(episode: &roko_learn::episode_logger::Episode) -> String {
    format!(
        "{}, {} on task {}, {}, {}",
        when(episode.timestamp),
        non_empty_or_unknown(&episode.model),
        non_empty_or_unknown(&episode.task_id),
        if episode.success { "passed" } else { "failed" },
        spend(
            episode.usage.cost_usd,
            episode.usage.input_tokens,
            episode.usage.output_tokens
        )
    )
}

/// The gate thresholds' part of `roko learn` (gap-cb1a87): how many there
/// are.
fn thresholds_section(workdir: &std::path::Path) -> LearnSection {
    let mut section = LearnSection::new("Thresholds", ".roko/learn/gate-thresholds.json");
    let count = std::fs::read_to_string(learn_gate_thresholds_path(workdir))
        .map(|content| count_gate_threshold_entries(&content))
        .unwrap_or(0);
    section.items.push(if count == 0 {
        "none tuned yet".to_string()
    } else {
        format!(
            "{} tuned",
            roko_cli::term_style::plural(count, "gate threshold", "gate thresholds")
        )
    });
    section
}

/// The knowledge store's part of `roko learn` (gap-cb1a87): live and
/// retired lessons, by tier and by source, those at confidence 0, and the
/// average confidence.
async fn knowledge_section(workdir: &std::path::Path) -> LearnSection {
    let mut section = LearnSection::new("Knowledge", ".roko/neuro/knowledge.jsonl");
    let stats = match roko_neuro::KnowledgeStore::for_workdir(workdir).read_all() {
        Ok(entries) if !entries.is_empty() => LearnJsonKnowledge::of(&entries),
        Ok(_) => {
            section.items.push("no lessons yet".to_string());
            return section;
        }
        Err(error) => {
            section.items.push(format!("unreadable: {error:#}"));
            return section;
        }
    };
    let counts = |counts: &std::collections::BTreeMap<String, usize>| {
        counts
            .iter()
            .map(|(name, count)| format!("{name} {count}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    // Retired entries are no knowledge retrieval returns (gap-ea1576).
    let mut head = format!(
        "{} live, {} retired",
        stats.live_entries, stats.retired_entries
    );
    if let Some(confidence) = stats.average_confidence {
        head = format!("{head} · average confidence {confidence:.3}");
    }
    section.items.push(head);
    if !stats.by_tier.is_empty() {
        section
            .items
            .push(format!("by tier: {}", counts(&stats.by_tier)));
    }
    if !stats.by_source.is_empty() {
        section
            .items
            .push(format!("by source: {}", counts(&stats.by_source)));
    }
    if stats.zero_confidence_entries > 0 {
        section.items.push(format!(
            "at confidence 0: {} (retrieval skips them on keyword relevance)",
            stats.zero_confidence_entries
        ));
    }
    section
}

async fn cmd_learn_reflexes(workdir: &std::path::Path) -> Result<i32> {
    cmd_learn(workdir, "reflexes", &LogRows::default()).await
}

const REFLEX_DISPLAY_LIMIT: usize = 5;

/// The reflexes' part of `roko learn` (gap-cb1a87): the rules, their top
/// ones by hits, and the recent demotions.
fn reflexes_section(workdir: &std::path::Path) -> LearnSection {
    let rules = reflex_store_snapshot(workdir);
    let demotions = recent_reflex_demotions(workdir);
    let enabled = roko_core::config::loader::load_config_unified(workdir)
        .is_ok_and(|config| config.learning.t0_reflexes);
    LearnSection {
        label: "Reflexes",
        items: format_reflexes_human(&rules, &demotions, enabled),
        read: vec![".roko/learn/reflexes.jsonl".to_string()],
    }
}

fn reflex_store_snapshot(workdir: &std::path::Path) -> Vec<roko_learn::reflex_store::ReflexRule> {
    let path = learn_root(workdir).join("reflexes.jsonl");
    roko_learn::reflex_store::ReflexStore::open(path).snapshot()
}

fn recent_reflex_demotions(
    workdir: &std::path::Path,
) -> Vec<roko_learn::efficiency::AgentEfficiencyEvent> {
    let Ok(text) = std::fs::read_to_string(learn_efficiency_path(workdir)) else {
        return Vec::new();
    };
    text.lines()
        .rev()
        .filter_map(|line| serde_json::from_str(line.trim()).ok())
        .filter(|event: &roko_learn::efficiency::AgentEfficiencyEvent| {
            event.outcome == "reflex_demoted"
        })
        .take(REFLEX_DISPLAY_LIMIT)
        .collect()
}

/// What the reflexes' part says (gap-ea1576, gap-cb1a87): the rules and
/// their cap, that the path is off when `[learning] t0_reflexes` is, the top
/// rules by hits, and the recent demotions.
fn format_reflexes_human(
    rules: &[roko_learn::reflex_store::ReflexRule],
    demotions: &[roko_learn::efficiency::AgentEfficiencyEvent],
    enabled: bool,
) -> Vec<String> {
    let count = format!(
        "{} (max {})",
        roko_cli::term_style::plural(rules.len(), "rule", "rules"),
        roko_learn::reflex_store::MAX_RULES,
    );
    let mut items = Vec::new();
    if rules.is_empty() && !enabled {
        // Runs add no rule while the path is off (gap-ea1576).
        items.push(format!(
            "{count} · off: [learning] t0_reflexes is false, so runs add no rules"
        ));
    } else if rules.is_empty() {
        items.push(format!(
            "{count} · no rules yet; runs add them as tasks pass"
        ));
    } else {
        items.push(format!("{count}, the top ones by hits:"));
        for (index, rule) in rules.iter().take(REFLEX_DISPLAY_LIMIT).enumerate() {
            items.push(format!(
                "{}. {:.0}% confident, {} hits: {:?} → {} {}",
                index + 1,
                rule.confidence * 100.0,
                rule.hit_count,
                rule.condition.tool.as_deref().unwrap_or("*"),
                rule.action.tool,
                rule.action.args,
            ));
        }
    }
    if demotions.is_empty() {
        items.push("recent demotions: none".to_string());
    } else {
        items.push("recent demotions:".to_string());
        for event in demotions {
            let at =
                parse_rfc3339_utc(&event.timestamp).map_or_else(|| event.timestamp.clone(), when);
            items.push(format!(
                "{at}: plan {} task {} try {}",
                non_empty_or_unknown(&event.plan_id),
                non_empty_or_unknown(&event.task_id),
                non_empty_or_unknown(&event.attempt_id),
            ));
        }
    }
    items
}

fn learn_root(workdir: &std::path::Path) -> std::path::PathBuf {
    roko_fs::RokoLayout::for_project(workdir).learn_dir()
}

fn learn_gate_thresholds_path(workdir: &std::path::Path) -> std::path::PathBuf {
    learn_root(workdir).join("gate-thresholds.json")
}

fn learn_router_path(workdir: &std::path::Path) -> std::path::PathBuf {
    learn_root(workdir).join("cascade-router.json")
}

fn learn_efficiency_path(workdir: &std::path::Path) -> std::path::PathBuf {
    learn_root(workdir).join("efficiency.jsonl")
}

fn learn_episodes_path(workdir: &std::path::Path) -> std::path::PathBuf {
    roko_fs::RokoLayout::for_project(workdir).episodes_path()
}

fn learn_knowledge_path(workdir: &std::path::Path) -> std::path::PathBuf {
    roko_fs::RokoLayout::for_project(workdir).knowledge_path()
}

fn learn_playbooks_dir(workdir: &std::path::Path) -> std::path::PathBuf {
    learn_root(workdir).join("playbooks")
}

fn learn_section_outcomes_path(workdir: &std::path::Path) -> std::path::PathBuf {
    learn_root(workdir).join("section-outcomes.jsonl")
}

// ── P2-11: Playbooks ─────────────────────────────────────────────────

/// `roko learn playbooks` — list all learned playbooks.
async fn cmd_learn_playbooks(workdir: &std::path::Path) -> Result<i32> {
    let dir = learn_playbooks_dir(workdir);
    let store = roko_learn::playbook::PlaybookStore::new(&dir);
    let mut playbooks = store.list().await.unwrap_or_default();

    if playbooks.is_empty() {
        println!("Playbook store: empty ({})", dir.display());
        return Ok(EXIT_SUCCESS);
    }

    // Sort by success rate descending, then name ascending for determinism.
    playbooks.sort_by(|a, b| {
        let ra = a.success_rate().unwrap_or(0.0);
        let rb = b.success_rate().unwrap_or(0.0);
        rb.total_cmp(&ra).then_with(|| a.name.cmp(&b.name))
    });

    let name_w = playbooks
        .iter()
        .map(|pb| pb.name.len().min(40))
        .max()
        .unwrap_or(4)
        .max(4);
    let pattern_w = playbooks
        .iter()
        .map(|pb| pb.when_pattern.as_deref().unwrap_or("-").len().min(30))
        .max()
        .unwrap_or(7)
        .max(7);

    println!(
        "Playbook store: {} entries ({})",
        playbooks.len(),
        dir.display()
    );
    println!();
    println!(
        "{:<name_w$}  {:<pattern_w$}  {:>4}  {:>4}  {:>8}  {:>4}",
        "Name",
        "Trigger",
        "Succ",
        "Fail",
        "Rate",
        "Deps",
        name_w = name_w,
        pattern_w = pattern_w,
    );
    println!(
        "{:-<name_w$}  {:-<pattern_w$}  {:->4}  {:->4}  {:->8}  {:->4}",
        "",
        "",
        "",
        "",
        "",
        "",
        name_w = name_w,
        pattern_w = pattern_w,
    );

    for pb in &playbooks {
        let name = truncate_str(&pb.name, 40);
        let pattern = truncate_str(pb.when_pattern.as_deref().unwrap_or("-"), 30);
        let rate = pb
            .success_rate()
            .map(|r| format!("{:.0}%", r * 100.0))
            .unwrap_or_else(|| "-".to_string());
        let steps = pb.steps.len();
        println!(
            "{:<name_w$}  {:<pattern_w$}  {:>4}  {:>4}  {:>8}  {:>4}",
            name,
            pattern,
            pb.success_count,
            pb.failure_count,
            rate,
            steps,
            name_w = name_w,
            pattern_w = pattern_w,
        );
    }

    Ok(EXIT_SUCCESS)
}

// ── Failure patterns (backlog 4128) ──────────────────────────────────

/// How many failure patterns `roko learn patterns` shows, most frequent
/// first.
const PATTERNS_SHOWN: usize = 20;

/// `roko learn patterns`: the failure patterns in `learn/error-patterns.json`
/// that no fix retired, most frequent first, and the latest seen first among
/// equals. With `graduate`, only those ready to graduate into a lint or a
/// verify step (decision 4127), each with its fix and a suggested check: roko
/// proposes, and a person writes the check. Both in the learn views' style
/// (gap-407f38); `--json` is unchanged.
fn cmd_learn_patterns(workdir: &std::path::Path, graduate: bool, json: bool) -> Result<i32> {
    use roko_learn::error_pattern_store::{
        ErrorPattern, ErrorPatternStore, GRADUATION_MIN_OCCURRENCES, GRADUATION_MIN_PLANS,
    };

    let path = roko_fs::RokoLayout::for_project(workdir).error_patterns_path();
    let store = ErrorPatternStore::load(&path);
    let candidates = store.graduation_candidates(GRADUATION_MIN_OCCURRENCES, GRADUATION_MIN_PLANS);
    let style = roko_cli::term_style::Style::stdout();
    if graduate {
        if json {
            println!("{}", serde_json::to_string_pretty(&candidates)?);
        } else {
            let lines = roko_cli::learn_view::graduation_lines(
                &candidates,
                GRADUATION_MIN_OCCURRENCES,
                GRADUATION_MIN_PLANS,
                style,
            );
            println!("{}", lines.join("\n"));
        }
        return Ok(EXIT_SUCCESS);
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&store.top_patterns(50))?);
        return Ok(EXIT_SUCCESS);
    }
    let mut open: Vec<&ErrorPattern> = store
        .top_patterns(store.len())
        .into_iter()
        .filter(|pattern| !pattern.resolved)
        .collect();
    open.sort_by(|a, b| {
        b.occurrences
            .cmp(&a.occurrences)
            .then_with(|| b.last_seen_at.cmp(&a.last_seen_at))
    });
    let total = open.len();
    open.truncate(PATTERNS_SHOWN);
    let now_ms = chrono::Utc::now().timestamp_millis();
    let lines = roko_cli::learn_view::patterns_lines(&open, total, candidates.len(), style, now_ms);
    println!("{}", lines.join("\n"));
    Ok(EXIT_SUCCESS)
}

// ── P2-12: Sections ──────────────────────────────────────────────────

/// `roko learn sections` — show per-section pass rates (worst first).
async fn cmd_learn_sections(workdir: &std::path::Path) -> Result<i32> {
    let path = learn_section_outcomes_path(workdir);
    let text = tokio::fs::read_to_string(&path).await.unwrap_or_default();

    // Accumulate (passed, total, total_cost) per section name.
    let mut stats: std::collections::HashMap<String, (u64, u64, f64)> =
        std::collections::HashMap::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(record) =
            serde_json::from_str::<roko_learn::section_outcome::SectionOutcomeRecord>(trimmed)
        else {
            continue;
        };

        let entry = stats.entry(record.section_name.clone()).or_default();
        entry.1 += 1; // total trials
        if record.status == roko_learn::section_outcome::SectionOutcomeStatus::Passed {
            entry.0 += 1; // passed
        }
        // Cost is not directly on the record; skip for now.
    }

    if stats.is_empty() {
        println!("Section outcomes: no data at {}", path.display());
        return Ok(EXIT_SUCCESS);
    }

    // Sort by pass rate ascending (worst first), then name for determinism.
    let mut rows: Vec<(String, u64, u64)> = stats
        .into_iter()
        .map(|(name, (passed, total, _cost))| (name, passed, total))
        .collect();
    rows.sort_by(|(na, pa, ta), (nb, pb, tb)| {
        let ra = if *ta == 0 {
            0.0f64
        } else {
            *pa as f64 / *ta as f64
        };
        let rb = if *tb == 0 {
            0.0f64
        } else {
            *pb as f64 / *tb as f64
        };
        ra.total_cmp(&rb).then_with(|| na.cmp(nb))
    });

    let name_w = rows
        .iter()
        .map(|(n, _, _)| n.len().min(50))
        .max()
        .unwrap_or(7)
        .max(7);

    println!(
        "Section outcomes: {} sections ({})",
        rows.len(),
        path.display()
    );
    println!();
    println!(
        "{:<name_w$}  {:>6}  {:>9}",
        "Section Name",
        "Trials",
        "Pass Rate",
        name_w = name_w,
    );
    println!("{:-<name_w$}  {:->6}  {:->9}", "", "", "", name_w = name_w);
    #[allow(clippy::cast_precision_loss)]
    for (name, passed, total) in &rows {
        let rate = if *total == 0 {
            "-".to_string()
        } else {
            format!("{:.1}%", (*passed as f64 / *total as f64) * 100.0)
        };
        let display_name = truncate_str(name, 50);
        println!(
            "{:<name_w$}  {:>6}  {:>9}",
            display_name,
            total,
            rate,
            name_w = name_w,
        );
    }

    Ok(EXIT_SUCCESS)
}

// ── Tool usage statistics ──────────────────────────────────────────────

/// `roko learn tools` — show tool usage statistics from the tool audit log.
#[allow(clippy::cast_precision_loss)]
async fn cmd_learn_tools(workdir: &std::path::Path, json: bool) -> Result<i32> {
    let path = roko_fs::RokoLayout::for_project(workdir).tool_audit_path();
    if !path.exists() {
        if json {
            println!("{{\"tools\":[]}}");
        } else {
            println!("Tool audit: no data at {}", path.display());
        }
        return Ok(EXIT_SUCCESS);
    }

    let content = tokio::fs::read_to_string(&path).await.unwrap_or_default();

    // Accumulate per-tool stats from audit lines.
    let mut stats: std::collections::HashMap<String, ToolStats> = std::collections::HashMap::new();

    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<roko_fs::tool_audit::AuditLine>(line) else {
            continue;
        };
        match entry {
            roko_fs::tool_audit::AuditLine::Admit {
                call_name, ts_ms, ..
            } => {
                let tool = stats.entry(call_name).or_default();
                tool.calls += 1;
                if ts_ms > tool.last_seen_ms {
                    tool.last_seen_ms = ts_ms;
                }
            }
            roko_fs::tool_audit::AuditLine::Result {
                call_name,
                ok,
                ts_ms,
                ..
            } => {
                let tool = stats.entry(call_name).or_default();
                tool.results += 1;
                if ok {
                    tool.successes += 1;
                }
                if ts_ms > tool.last_seen_ms {
                    tool.last_seen_ms = ts_ms;
                }
            }
        }
    }

    // Sort by call count descending.
    let mut rows: Vec<_> = stats.into_iter().collect();
    rows.sort_by_key(|b| std::cmp::Reverse(b.1.calls));

    if json {
        let json_rows: Vec<serde_json::Value> = rows
            .iter()
            .map(|(name, s)| {
                let rate = if s.results > 0 {
                    s.successes as f64 / s.results as f64
                } else {
                    0.0
                };
                serde_json::json!({
                    "name": name,
                    "calls": s.calls,
                    "results": s.results,
                    "successes": s.successes,
                    "success_rate": (rate * 100.0).round() / 100.0,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({ "tools": json_rows }))?
        );
    } else {
        println!("Tool usage statistics ({})", path.display());
        println!();
        if rows.is_empty() {
            println!("  (no tool calls recorded)");
        } else {
            println!(
                "  {:<30} {:>6} {:>8} {:>8} {:>10}",
                "Tool", "Calls", "Results", "Success", "Rate"
            );
            println!("  {}", "-".repeat(66));
            for (name, s) in &rows {
                let rate = if s.results > 0 {
                    format!("{:.0}%", s.successes as f64 / s.results as f64 * 100.0)
                } else {
                    "n/a".to_string()
                };
                println!(
                    "  {:<30} {:>6} {:>8} {:>8} {:>10}",
                    truncate_str(name, 30),
                    s.calls,
                    s.results,
                    s.successes,
                    rate
                );
            }
            println!();
            let total_calls: u64 = rows.iter().map(|(_, s)| s.calls).sum();
            let total_results: u64 = rows.iter().map(|(_, s)| s.results).sum();
            let total_successes: u64 = rows.iter().map(|(_, s)| s.successes).sum();
            let overall_rate = if total_results > 0 {
                format!(
                    "{:.0}%",
                    total_successes as f64 / total_results as f64 * 100.0
                )
            } else {
                "n/a".to_string()
            };
            println!(
                "  {:<30} {:>6} {:>8} {:>8} {:>10}",
                "TOTAL", total_calls, total_results, total_successes, overall_rate
            );
        }
    }

    Ok(EXIT_SUCCESS)
}

#[derive(Default)]
struct ToolStats {
    calls: u64,
    results: u64,
    successes: u64,
    last_seen_ms: i64,
}

// ── Shared helpers ────────────────────────────────────────────────────

/// Truncate a string to at most `max_chars` characters, appending `...` when cut.
fn truncate_str(text: &str, max_chars: usize) -> String {
    let text = text.trim();
    if max_chars == 0 {
        return String::new();
    }
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        chars.into_iter().collect()
    } else {
        let truncated: String = chars[..max_chars.saturating_sub(3)].iter().collect();
        format!("{truncated}...")
    }
}

fn count_gate_threshold_entries(content: &str) -> usize {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(content) else {
        return 0;
    };

    value
        .get("rungs")
        .and_then(serde_json::Value::as_object)
        .map_or(0, |rungs| rungs.len())
}

fn print_no_data(path: &std::path::Path) {
    println!("No data at {}", path.display());
}

fn parse_rfc3339_utc(timestamp: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(timestamp)
        .ok()
        .map(|parsed| parsed.with_timezone(&chrono::Utc))
}

fn format_range(
    first_seen: Option<chrono::DateTime<chrono::Utc>>,
    last_seen: Option<chrono::DateTime<chrono::Utc>>,
) -> String {
    match (first_seen, last_seen) {
        (Some(first_seen), Some(last_seen)) => {
            format!("{} .. {}", first_seen.to_rfc3339(), last_seen.to_rfc3339())
        }
        _ => "n/a".to_string(),
    }
}

fn non_empty_or_unknown(value: &str) -> &str {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        "unknown"
    } else {
        trimmed
    }
}

fn efficiency_model_label(event: &roko_learn::efficiency::AgentEfficiencyEvent) -> &str {
    let model_used = event.model_used.trim();
    if model_used.is_empty() {
        non_empty_or_unknown(&event.model)
    } else {
        model_used
    }
}

fn attempt_correlation_summary(
    events: &[roko_learn::efficiency::AgentEfficiencyEvent],
) -> Option<String> {
    let events_with_task_id = events
        .iter()
        .filter(|event| !event.task_id.is_empty())
        .count();
    if events_with_task_id == 0 {
        return None;
    }

    let linked_gate_failures = events
        .iter()
        .filter(|event| !event.task_id.is_empty() && event.gate_passed != Some(true))
        .count();

    Some(format!(
        "{events_with_task_id} events with a task, {linked_gate_failures} gate failures linked"
    ))
}

fn cascade_stage_for_observations(observations: u64) -> &'static str {
    if observations >= 200 {
        "ucb"
    } else if observations >= 50 {
        "confidence"
    } else {
        "static"
    }
}

#[derive(Default, serde::Deserialize)]
struct LearnCascadeRouterSnapshot {
    #[serde(default)]
    model_slugs: Vec<String>,
    #[serde(default)]
    confidence_stats: std::collections::HashMap<String, LearnCascadeRouterModelStats>,
    #[serde(default)]
    total_observations: u64,
    #[serde(default)]
    stage_transitions: Vec<roko_learn::cascade::StageTransition>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
struct LearnCascadeRouterModelStats {
    #[serde(default)]
    trials: u64,
    #[serde(default)]
    successes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LearnCascadeRouterModelRow {
    slug: String,
    trials: u64,
    successes: u64,
    available: bool,
}

fn learn_router_model_rows(
    snapshot: &LearnCascadeRouterSnapshot,
    configured_slugs: &HashSet<String>,
) -> Vec<LearnCascadeRouterModelRow> {
    let mut slugs = Vec::new();
    let mut seen = HashSet::new();

    for slug in &snapshot.model_slugs {
        if seen.insert(slug.clone()) {
            slugs.push(slug.clone());
        }
    }
    for slug in snapshot.confidence_stats.keys() {
        if seen.insert(slug.clone()) {
            slugs.push(slug.clone());
        }
    }

    let mut rows = slugs
        .into_iter()
        .map(|slug| {
            let stats = snapshot.confidence_stats.get(&slug);
            let trials = stats.map_or(0, |entry| entry.trials);
            let successes = stats.map_or(0, |entry| entry.successes);
            let available = configured_slugs.contains(slug.as_str()) || successes > 0;
            LearnCascadeRouterModelRow {
                slug,
                trials,
                successes,
                available,
            }
        })
        .collect::<Vec<_>>();

    rows.sort_by(|left, right| left.slug.cmp(&right.slug));
    rows
}

// ── P2-35: End-to-end feedback loop proof query ──────────────────────

/// `roko learn feedback-proof` -- trace a closed feedback loop.
#[allow(clippy::cast_precision_loss)]
async fn cmd_learn_feedback_proof(workdir: &std::path::Path, json: bool) -> Result<i32> {
    // Read episodes for knowledge_ids_injected.
    let episodes_path = learn_episodes_path(workdir);
    let episodes_text = tokio::fs::read_to_string(&episodes_path)
        .await
        .unwrap_or_default();

    let mut injected_ids: HashSet<String> = HashSet::new();
    let mut passed_with_knowledge: Vec<(String, Vec<String>)> = Vec::new();

    for line in episodes_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(episode) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        let ids: Vec<String> = episode
            .get("knowledge_ids_injected")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        if ids.is_empty() {
            continue;
        }
        for id in &ids {
            injected_ids.insert(id.clone());
        }
        let success = episode
            .get("success")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if success {
            let task_id = episode
                .get("task_id")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string();
            passed_with_knowledge.push((task_id, ids));
        }
    }

    // Read knowledge store for confirmation counts.
    let knowledge_path = learn_knowledge_path(workdir);
    let knowledge_text = tokio::fs::read_to_string(&knowledge_path)
        .await
        .unwrap_or_default();

    let mut confirmed_ids: HashSet<String> = HashSet::new();
    for line in knowledge_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        let id = entry.get("id").and_then(|v| v.as_str()).unwrap_or_default();
        let confirmations = entry
            .get("confirmation_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        if confirmations > 0 && injected_ids.contains(id) {
            confirmed_ids.insert(id.to_string());
        }
    }

    // Build closed-loop chains.
    let mut closed_loops: Vec<serde_json::Value> = Vec::new();
    for (task_id, ids) in &passed_with_knowledge {
        for id in ids {
            if confirmed_ids.contains(id) {
                closed_loops.push(serde_json::json!({
                    "knowledge_id": id,
                    "task_id": task_id,
                    "chain": "ingested -> injected -> gate_pass -> confirmed",
                }));
            }
        }
    }

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "injected_knowledge_ids": injected_ids.len(),
                "passed_with_knowledge": passed_with_knowledge.len(),
                "confirmed_ids": confirmed_ids.len(),
                "closed_loops": closed_loops.len(),
                "loops": closed_loops,
            }))?
        );
    } else {
        println!("Feedback loop proof");
        println!(
            "  Knowledge IDs injected into prompts: {}",
            injected_ids.len()
        );
        println!(
            "  Tasks passed with knowledge: {}",
            passed_with_knowledge.len()
        );
        println!(
            "  Confirmed knowledge entries used: {}",
            confirmed_ids.len()
        );
        println!("  Closed loops found: {}", closed_loops.len());
        if closed_loops.is_empty() {
            println!();
            println!("  No closed feedback loop found yet.");
            println!("  A closed loop requires: knowledge entry ingested from an episode,");
            println!(
                "  injected into a prompt, contributed to a passing gate, and received confirmation."
            );
        } else {
            println!();
            for loop_entry in &closed_loops {
                let kid = loop_entry
                    .get("knowledge_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("?");
                let tid = loop_entry
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("?");
                println!("  * {kid} -> task {tid}: ingested -> injected -> gate_pass -> confirmed");
            }
        }
    }

    Ok(EXIT_SUCCESS)
}

// ── P2-17: Per-role cost profiles ────────────────────────────────────

/// `roko learn role-costs` -- show per-role cost profiles from efficiency events.
#[allow(clippy::cast_precision_loss)]
async fn cmd_learn_role_costs(workdir: &std::path::Path, json: bool) -> Result<i32> {
    let eff_path = learn_efficiency_path(workdir);
    let text = tokio::fs::read_to_string(&eff_path)
        .await
        .unwrap_or_default();

    let events: Vec<roko_learn::efficiency::AgentEfficiencyEvent> = text
        .lines()
        .filter_map(|line| serde_json::from_str(line.trim()).ok())
        .collect();

    if events.is_empty() {
        if json {
            println!("{{\"profiles\":[]}}");
        } else {
            println!(
                "Role cost profiles: no efficiency data at {}",
                eff_path.display()
            );
        }
        return Ok(EXIT_SUCCESS);
    }

    let profiles = roko_learn::efficiency::compute_role_profiles(&events);

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "profiles": profiles,
            }))?
        );
    } else {
        println!("Per-role cost profiles ({})", eff_path.display());
        println!();
        println!(
            "  {:<16} {:>5} {:>8} {:>10} {:>10} {:>8} {:>10} {:>8}",
            "Role", "Obs", "No Cost", "Avg Cost", "P95 Cost", "Pass%", "Cost/Pass", "Avg Wall"
        );
        println!("  {}", "-".repeat(85));
        // Cost columns cover only turns whose cost was measured; "No Cost"
        // counts the rest, and a role with no measured turn shows "unknown".
        let usd =
            |cost: Option<f64>| cost.map_or_else(|| "unknown".to_string(), |c| format!("${c:.4}"));
        for p in &profiles {
            let pass_pct = format!("{:.0}%", p.pass_rate * 100.0);
            let cost_per_pass = match p.cost_per_successful_task() {
                Some(cost) if cost.is_finite() => format!("${cost:.4}"),
                Some(_) => "inf".to_string(),
                None => "unknown".to_string(),
            };
            println!(
                "  {:<16} {:>5} {:>8} {:>10} {:>10} {:>8} {:>10} {:>8}",
                truncate_str(&p.role, 16),
                p.observations,
                p.cost_unknown,
                usd(p.avg_cost_usd),
                usd(p.p95_cost_usd),
                pass_pct,
                cost_per_pass,
                format!("{:.0}ms", p.avg_wall_time_ms),
            );
        }
    }

    Ok(EXIT_SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// bug-ea8c66: `roko learn knowledge-stats` (alias `knowledge`) shows the
    /// knowledge store's entries, by tier, as text and as JSON, where it
    /// failed as an unknown learning area. An unknown area still fails, and
    /// names `knowledge` among the areas.
    #[tokio::test]
    async fn learn_knowledge_stats_counts_the_store() {
        let temp = tempfile::tempdir().expect("tempdir");
        let neuro = temp.path().join(".roko/neuro");
        std::fs::create_dir_all(&neuro).expect("the knowledge store's directory");
        let lines: String = [
            ("kn-1", "textkit URL slugs use hyphens"),
            ("kn-2", "textkit heading anchors drop the # marks"),
        ]
        .iter()
        .map(|(id, content)| {
            let entry = serde_json::json!({
                "id": id,
                "content": content,
                "confidence": 0.8,
                "created_at": chrono::Utc::now(),
            });
            format!("{entry}\n")
        })
        .collect();
        std::fs::write(neuro.join("knowledge.jsonl"), lines).expect("the knowledge store");

        let text = cmd_learn(temp.path(), "knowledge", &LogRows::default())
            .await
            .expect("the text view");
        let json = cmd_learn_json(temp.path(), "knowledge", &LogRows::default())
            .await
            .expect("the JSON view");

        assert_eq!((text, json), (EXIT_SUCCESS, EXIT_SUCCESS));
        let knowledge = collect_knowledge_json(temp.path()).await;
        assert_eq!(knowledge.total_entries, 2);
        assert_eq!(knowledge.by_tier.values().sum::<usize>(), 2);
        let unknown = cmd_learn(temp.path(), "lessons", &LogRows::default())
            .await
            .expect_err("an unknown area");
        assert!(unknown.to_string().contains("knowledge"), "{unknown}");
    }

    /// S03 T15: `roko learn loops --census --json` parses.
    /// gap-ea1576: `roko learn all` says what each number counts. Retired
    /// knowledge is no live knowledge, and lessons at confidence 0 are
    /// counted apart. The router's two counts are named. A repeat-failure rate
    /// with no failure signature reads n/a, the provider's prompt cache is
    /// labelled as the provider's, and reflexes that are off say so.
    #[test]
    fn learn_all_says_what_it_measures() {
        let entry = |id: &str, confidence: f64, deprecated: bool| roko_neuro::KnowledgeEntry {
            id: id.to_string(),
            content: format!("lesson {id}"),
            confidence,
            deprecated,
            source: Some("runtime:gate_verdict".to_string()),
            ..roko_neuro::KnowledgeEntry::default()
        };
        let knowledge = LearnJsonKnowledge::of(&[
            entry("kn-live", 0.9, false),
            entry("kn-forgotten", 0.0, false),
            entry("kn-retired", 0.75, true),
        ]);
        assert_eq!(knowledge.total_entries, 3);
        assert_eq!(knowledge.live_entries, 2);
        assert_eq!(knowledge.retired_entries, 1);
        assert_eq!(knowledge.zero_confidence_entries, 1);
        assert_eq!(knowledge.by_source["runtime:gate_verdict"], 2);
        let average = knowledge.average_confidence.expect("an average");
        assert!((average - 0.45).abs() < 1e-9, "{average}");

        let row =
            |slug: &str, trials: u64, successes: u64, available: bool| LearnCascadeRouterModelRow {
                slug: slug.to_string(),
                trials,
                successes,
                available,
            };
        let router = router_detail_lines(
            25,
            None,
            true,
            vec![
                row("gpt-5.4-mini", 22, 21, true),
                row("gpt-5.4", 10, 9, true),
                row("claude-sonnet-4-6", 0, 0, true),
                row("glm-4.7", 0, 0, false),
            ],
        );
        assert_eq!(
            router,
            [
                "25 observations · static (it moves to confidence at 50 observations and to UCB \
                 at 200)",
                "Graph tasks start on the model ladder's rung; the router's pick is recorded beside it",
                "32 outcomes: gpt-5.4-mini 22 tries, 21 passed · gpt-5.4 10 tries, 9 passed",
                "no outcomes yet: claude-sonnet-4-6, glm-4.7 (unavailable)",
            ]
        );

        let mut failed = roko_learn::episode_logger::Episode::new("agent", "T1");
        failed
            .gate_verdicts
            .push(roko_learn::episode_logger::EpisodeGateVerdict::new(
                "verify[0:test]",
                false,
            ));
        let metrics = roko_learn::aggregate::compute_compounding_metrics(&[failed]);
        assert_eq!(metrics.failure_signatures, 0);
        let lines = format_compounding_metrics(&metrics, false);
        assert!(
            lines.iter().any(
                |line| line.starts_with("repeat failures n/a (no failure signatures recorded)")
            ),
            "{lines:#?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains("hits (the provider's, not roko's)")),
            "{lines:#?}"
        );

        let off = format_reflexes_human(&[], &[], false).join("\n");
        assert!(
            off.contains("t0_reflexes is false, so runs add no rules"),
            "{off}"
        );
        let on = format_reflexes_human(&[], &[], true).join("\n");
        assert!(on.contains("no rules yet"), "{on}");
    }

    /// gap-cb1a87: `roko learn all` reads like the rest of roko: the header
    /// with what it covers, a label for each part with its facts beside it,
    /// times as the design system's §6.3 gives them, and no absolute path:
    /// the files the parts read close the view, relative to the workspace.
    #[tokio::test]
    async fn learn_all_reads_like_roko() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path();
        let learn = root.join(".roko/learn");
        std::fs::create_dir_all(&learn).expect("the learn directory");
        std::fs::write(
            learn.join("cascade-router.json"),
            serde_json::json!({
                "model_slugs": ["gpt-5.4"],
                "confidence_stats": {"gpt-5.4": {"trials": 10, "successes": 9}},
                "total_observations": 25,
            })
            .to_string(),
        )
        .expect("the router");
        let event = |task: &str, passed: bool| {
            let mut event = roko_learn::efficiency::AgentEfficiencyEvent::default();
            event.timestamp = "2026-10-28T11:09:22.325032+00:00".to_string();
            event.task_id = task.to_string();
            event.plan_id = "p5-the-sound".to_string();
            event.model = "gpt-5.4".to_string();
            event.gate_passed = Some(passed);
            event.cost_usd = 0.1018;
            event.input_tokens = 1_000;
            event.output_tokens = 100;
            serde_json::to_string(&event).expect("an event") + "\n"
        };
        std::fs::write(
            learn.join("efficiency.jsonl"),
            event("T1", false) + &event("T1", true),
        )
        .expect("the efficiency log");
        let mut episode = roko_learn::episode_logger::Episode::new("agent", "T1");
        episode.success = true;
        episode.model = "gpt-5.4".to_string();
        std::fs::write(
            root.join(".roko/episodes.jsonl"),
            serde_json::to_string(&episode).expect("an episode") + "\n",
        )
        .expect("the episode log");

        let mut sections = vec![router_section(root), experiments_section(root)];
        sections.push(efficiency_section(root, &LogRows::default()).await);
        sections.extend(episodes_sections(root, &LogRows::default()).await);
        sections.push(reflexes_section(root));
        sections.push(thresholds_section(root));
        sections.push(knowledge_section(root).await);
        let style = roko_cli::term_style::Style::plain();
        let text = learn_lines("all", &sections, style).join("\n");

        let mut lines = text.lines();
        assert_eq!(lines.next(), Some("◆ roko  learn"), "{text}");
        assert_eq!(
            lines.next(),
            Some("  what roko has learned in this workspace, from its runs"),
            "{text}"
        );
        assert_eq!(lines.next(), Some(""), "{text}");
        for (label, says) in [
            ("Routing", "25 observations · static"),
            ("Experiments", "none"),
            ("Efficiency", "2 events, 28 Oct"),
            ("Episodes", "1 episode, just now"),
            ("Reuse", "over the last episode:"),
            ("Reflexes", "0 rules (max "),
            ("Thresholds", "none tuned yet"),
            ("Knowledge", "no lessons yet"),
        ] {
            let line = format!("  {label:<11}  {says}");
            assert!(text.contains(&line), "{line:?} in {text}");
        }
        assert!(
            text.contains("latest: 28 Oct, gpt-5.4 on p5-the-sound task T1, passed, $0.10"),
            "{text}"
        );
        assert!(!text.contains("+00:00"), "{text}");
        assert!(!text.contains(&root.display().to_string()), "{text}");
        assert!(
            text.ends_with(
                "\n\n  Read from .roko/learn/cascade-router.json, .roko/learn/experiments.json, \
                 .roko/learn/efficiency.jsonl, .roko/episodes.jsonl, \
                 .roko/learn/reflexes.jsonl, .roko/learn/gate-thresholds.json and \
                 .roko/neuro/knowledge.jsonl."
            ),
            "{text}"
        );
    }

    /// bug-808700: the learn views read beside the roko serve that holds the
    /// workspace; the subcommands that write keep the lock.
    #[test]
    fn learn_writers_keep_the_workspace_lock() {
        use clap::Parser as _;

        let reads = |args: &[&str]| {
            let cli = Cli::try_parse_from(args).expect("parse");
            let Some(Command::Learn { cmd }) = cli.command else {
                panic!("a learn command: {args:?}");
            };
            learn_only_reads(&cmd)
        };
        for args in [
            &["roko", "learn", "all"][..],
            &["roko", "learn", "loops"],
            &["roko", "learn", "probes"],
            &["roko", "learn", "probes", "list"],
            &["roko", "learn", "commits"],
            &["roko", "learn", "self-model", "fit", "--offline"],
            &["roko", "learn", "experiments", "list"],
        ] {
            assert!(reads(args), "{args:?} only reads");
        }
        for args in [
            &["roko", "learn", "probes", "clear", "--all"][..],
            &["roko", "learn", "loops", "clear", "--reason", "fixed"],
            &["roko", "learn", "rollback", "knowledge", "--to", "1"],
            &["roko", "learn", "experiments", "conclude", "exp-1"],
        ] {
            assert!(!reads(args), "{args:?} writes");
        }
    }

    #[test]
    fn learn_loops_parses() {
        use clap::Parser as _;

        let cli = Cli::try_parse_from(["roko", "learn", "loops", "--census", "--json"])
            .expect("parse learn loops");
        assert!(cli.json);
        assert!(matches!(
            cli.command,
            Some(Command::Learn {
                cmd: LearnCmd::Loops {
                    census: true,
                    cmd: None,
                },
            })
        ));
    }

    /// S01 P0-13: `roko learn telemetry check|route-report` parse, and
    /// `route-report --help` prints help.
    #[test]
    fn learn_telemetry_route_report_parses() {
        use clap::Parser as _;
        use clap::error::ErrorKind;

        let cli = Cli::try_parse_from([
            "roko",
            "learn",
            "telemetry",
            "route-report",
            "--run",
            "graph-a-1",
            "--explain",
        ])
        .expect("parse learn telemetry route-report");
        assert!(matches!(
            cli.command,
            Some(Command::Learn {
                cmd: LearnCmd::Telemetry {
                    cmd: TelemetryCmd::RouteReport {
                        run: Some(ref run),
                        since: None,
                        explain: true,
                    },
                },
            }) if run == "graph-a-1"
        ));
        let cli = Cli::try_parse_from(["roko", "learn", "telemetry", "check"])
            .expect("parse learn telemetry check");
        assert!(matches!(
            cli.command,
            Some(Command::Learn {
                cmd: LearnCmd::Telemetry {
                    cmd: TelemetryCmd::Check {
                        run: None,
                        srm: false,
                        ref runs,
                    },
                },
            }) if runs.is_empty()
        ));
        // Backlog 4130: `check --srm` pools the runs `--runs` names; `--runs`
        // needs `--srm` and conflicts with `--run`.
        let cli = Cli::try_parse_from([
            "roko",
            "learn",
            "telemetry",
            "check",
            "--srm",
            "--runs",
            "graph-a-1,graph-b-2",
        ])
        .expect("parse learn telemetry check --srm");
        assert!(matches!(
            cli.command,
            Some(Command::Learn {
                cmd: LearnCmd::Telemetry {
                    cmd: TelemetryCmd::Check {
                        run: None,
                        srm: true,
                        ref runs,
                    },
                },
            }) if *runs == ["graph-a-1", "graph-b-2"]
        ));
        let needs_srm = Cli::try_parse_from(["roko", "learn", "telemetry", "check", "--runs", "a"])
            .expect_err("--runs needs --srm");
        assert_eq!(needs_srm.kind(), ErrorKind::MissingRequiredArgument);
        let conflict = Cli::try_parse_from([
            "roko",
            "learn",
            "telemetry",
            "check",
            "--srm",
            "--run",
            "a",
            "--runs",
            "b",
        ])
        .expect_err("--run and --runs conflict");
        assert_eq!(conflict.kind(), ErrorKind::ArgumentConflict);
        let help = Cli::try_parse_from(["roko", "learn", "telemetry", "route-report", "--help"])
            .expect_err("--help prints help instead of parsing");
        assert_eq!(help.kind(), ErrorKind::DisplayHelp);
        let conflict = Cli::try_parse_from([
            "roko",
            "learn",
            "telemetry",
            "route-report",
            "--run",
            "graph-a-1",
            "--since",
            "2026-09-29",
        ])
        .expect_err("--run and --since conflict");
        assert_eq!(conflict.kind(), ErrorKind::ArgumentConflict);
        let since = parse_telemetry_since("2026-09-29").expect("a date");
        assert_eq!(since.to_rfc3339(), "2026-09-29T00:00:00+00:00");
        assert!(parse_telemetry_since("yesterday").is_err());
    }

    /// Backlog 4130: `roko learn telemetry check --srm` exits 0 when each
    /// layer splits as logged and non-zero on a skewed split, over one run
    /// or the runs `--runs` names, and prints one line per layer.
    #[test]
    fn learn_telemetry_check_srm_exits_non_zero_on_a_mismatch() {
        use roko_learn::loop_audit::arm_set::{ArmSet, NORMAL_CONDITION};
        use roko_learn::telemetry::records::DECISION_SCHEMA;
        use roko_learn::telemetry::report::{RunRecords, srm_check};
        use roko_learn::telemetry::{
            Arm, Assignment, AssignmentUnit, AttemptIdentity, AttemptKey, ContentDecisionPoint,
            ContentDecisionRecord, RunFile, Stamped, TelemetryRecord,
        };

        let dir = tempfile::tempdir().unwrap();
        let layout = roko_fs::RokoLayout::for_project(dir.path());
        // A run of 300 chains, each with one knowledge row whose draw at
        // h = 0.5 is the default arm for the first `defaults` chains.
        let write_run = |run_id: &str, defaults: usize| {
            let mut lines = String::new();
            for index in 0..300 {
                let key = AttemptKey::new(run_id, "srm", format!("T{index}"), 1);
                let (arm, u) = if index < defaults {
                    (Arm::Default, 0.25)
                } else {
                    (Arm::Learned, 0.75)
                };
                let draw = Assignment {
                    unit: AssignmentUnit::Chain,
                    layer: "knowledge".to_string(),
                    salt_id: "knowledge@2026-10-03".to_string(),
                    u,
                    h: 0.5,
                    g: 0.0,
                    arm,
                    propensity: 0.5,
                };
                let record = ContentDecisionRecord {
                    identity: AttemptIdentity::new(&key),
                    decision_point: ContentDecisionPoint::Knowledge,
                    policy: "keyword_overlap_top3".to_string(),
                    candidates: Vec::new(),
                    chosen: Vec::new(),
                    chosen_propensity: Some(1.0),
                    source: None,
                    state: None,
                    thresholds_digest: None,
                    arm_set: Some(ArmSet {
                        chain_key: key.chain_key(),
                        arms: [("knowledge".to_string(), draw)].into(),
                        condition_id: NORMAL_CONDITION.to_string(),
                    }),
                    section_draws: Vec::new(),
                    proposals: None,
                    audit: Default::default(),
                };
                let line = Stamped {
                    schema_version: DECISION_SCHEMA.to_string(),
                    record_id: record.record_id(),
                    seq: index as u64 + 1,
                    ts: "2026-10-03T09:00:00Z".to_string(),
                    record,
                };
                lines.push_str(&serde_json::to_string(&line).unwrap());
                lines.push('\n');
            }
            let run_dir = layout.run_dir(run_id);
            std::fs::create_dir_all(&run_dir).unwrap();
            std::fs::write(RunFile::Decisions.path_in(&run_dir), lines).unwrap();
        };
        write_run("srm-even-a", 150);
        write_run("srm-even-b", 150);
        write_run("srm-skewed", 90);

        let check = |run: Option<&str>, runs: &[&str]| {
            let runs: Vec<String> = runs.iter().map(|id| id.to_string()).collect();
            telemetry_srm(&layout, run, &runs, false)
        };
        assert_eq!(check(Some("srm-even-a"), &[]).unwrap(), EXIT_SUCCESS);
        assert_eq!(check(Some("srm-skewed"), &[]).unwrap(), EXIT_FAILURE);
        assert!(check(None, &["srm-even-a", "no-such-run"]).is_err());
        let pooled = ["srm-even-a".to_string(), "srm-even-b".to_string()];
        let exit = telemetry_srm(&layout, None, &pooled, true).unwrap();
        assert_eq!(exit, EXIT_SUCCESS);

        // 210 of the skewed run's 300 chains took the learned arm.
        let skewed = RunRecords::load(&layout.run_dir("srm-skewed")).unwrap();
        let report = srm_check(&[skewed]);
        let text = render_srm_check(&report, &report.failures());
        let shares = "0.500/0.500/0.000 0.700/0.300/0.000";
        assert!(text.contains(shares), "{text}");
        assert!(text.contains("MISMATCH"), "{text}");
        assert!(text.contains("FAIL (1)"), "{text}");
    }

    #[test]
    fn display_cost_uses_unknown_for_zero_usage() {
        assert_eq!(display_cost(0.0, 0, 0), "unknown");
    }

    #[test]
    fn display_cost_shows_zero_for_reported_free_usage() {
        assert_eq!(display_cost(0.0, 1, 0), "$0.00");
        assert_eq!(display_cost(0.0, 0, 1), "$0.00");
    }

    #[test]
    fn display_cost_shows_formatted_value() {
        assert_eq!(display_cost(1.42, 0, 0), "$1.42");
    }

    #[test]
    fn attempt_correlation_summary_counts_only_attempted_events() {
        let mut success = roko_learn::efficiency::AgentEfficiencyEvent::default();
        success.task_id = "task-1".into();
        success.gate_passed = Some(true);

        let mut failure = roko_learn::efficiency::AgentEfficiencyEvent::default();
        failure.task_id = "task-2".into();
        failure.gate_passed = Some(false);

        let mut unlabeled = roko_learn::efficiency::AgentEfficiencyEvent::default();
        unlabeled.gate_passed = None;

        let events = vec![success, failure, unlabeled];
        let summary = attempt_correlation_summary(&events);

        assert_eq!(
            summary.as_deref(),
            Some("2 events with a task, 1 gate failures linked")
        );
    }

    #[test]
    fn attempt_correlation_summary_skips_empty_attempt_ids() {
        let mut unlabeled = roko_learn::efficiency::AgentEfficiencyEvent::default();
        unlabeled.gate_passed = None;

        assert!(attempt_correlation_summary(&[unlabeled]).is_none());
    }

    #[test]
    fn learn_episodes_path_targets_root_log() {
        let workdir = std::path::Path::new("/tmp/workdir");
        assert_eq!(
            learn_episodes_path(workdir),
            workdir.join(".roko").join("episodes.jsonl")
        );
    }

    #[tokio::test]
    async fn learn_episodes_json_reports_compounding_metrics() {
        let dir = tempfile::tempdir().unwrap();
        let log = learn_episodes_path(dir.path());
        std::fs::create_dir_all(log.parent().unwrap()).unwrap();
        // The first four episodes fall out of the window. Within it, every
        // fourth episode used a playbook and was given knowledge; the rest
        // say `knowledge_used: false`, as Graph episodes do.
        let mut lines = String::new();
        for index in 0..COMPOUNDING_WINDOW + 4 {
            let mut episode =
                roko_learn::episode_logger::Episode::new("agent", format!("task-{index}"));
            episode.success = true;
            let used = index < 4 || index % 4 == 0;
            episode
                .extra
                .insert("knowledge_used".into(), serde_json::Value::Bool(used));
            if used {
                episode
                    .extra
                    .insert("playbook_id".into(), serde_json::json!("pb-1"));
            }
            lines.push_str(&serde_json::to_string(&episode).unwrap());
            lines.push('\n');
        }
        std::fs::write(&log, lines).unwrap();

        let episodes = collect_episodes_json(dir.path(), &LogRows::default()).await;
        assert_eq!(episodes.total, COMPOUNDING_WINDOW + 4);
        assert_eq!(episodes.compounding.episode_window, COMPOUNDING_WINDOW);
        assert_eq!(episodes.compounding.playbook_hit_rate, 0.25);
        assert_eq!(episodes.compounding.knowledge_reuse_rate, 0.25);

        let json = serde_json::to_value(&episodes).unwrap();
        assert_eq!(json["compounding"]["playbook_hit_rate"], 0.25);
        assert!(json["compounding"]["cost_per_success"].is_number());
        let human = format_compounding_metrics(&episodes.compounding, false);
        assert_eq!(
            human[1],
            "a playbook matched 25.0% · a lesson or playbook used 25.0%"
        );
    }

    /// gap-5be28d: a success that a later verify failure was blamed on
    /// counts as a failure, and the correction is reported.
    #[tokio::test]
    async fn learn_episodes_json_applies_hindsight_adjustments() {
        let dir = tempfile::tempdir().unwrap();
        let log = learn_episodes_path(dir.path());
        std::fs::create_dir_all(log.parent().unwrap()).unwrap();
        let mut blamed = roko_learn::episode_logger::Episode::new("agent", "T1");
        blamed.success = true;
        let mut kept = roko_learn::episode_logger::Episode::new("agent", "T3");
        kept.success = true;
        let lines = [&blamed, &kept]
            .iter()
            .map(|episode| serde_json::to_string(episode).unwrap() + "\n")
            .collect::<String>();
        std::fs::write(&log, lines).unwrap();
        let regression = roko_learn::hindsight::EpisodeAdjustment {
            original_episode_id: blamed.id.clone(),
            adjustment_kind: roko_learn::hindsight::AdjustmentKind::Regression,
            old_value: serde_json::json!(true),
            new_value: serde_json::json!(false),
            reason: "later gate failure in episode ep-2 was attributed to this task's files".into(),
            timestamp: chrono::Utc::now(),
        };
        let path = roko_learn::hindsight::workspace_adjustments_path(dir.path());
        roko_learn::hindsight::append_new_adjustments(&path, &[regression]).unwrap();

        let episodes = collect_episodes_json(dir.path(), &LogRows::default()).await;
        assert_eq!(episodes.total, 2);
        assert_eq!((episodes.passed, episodes.failed), (1, 1));
        assert_eq!(episodes.hindsight.adjustments, 1);
        assert_eq!(episodes.hindsight.applied, 1);
        assert_eq!(episodes.hindsight.latest[0].original_episode_id, blamed.id);

        let adjustments = roko_learn::hindsight::read_adjustments(&path).unwrap();
        let human = format_hindsight_lines(&adjustments, 1);
        assert_eq!(
            human[0],
            "hindsight: 1 correction(s), 1 episode(s) relabeled"
        );
        assert!(human[1].contains("Regression"), "{human:?}");
    }

    #[test]
    fn count_gate_threshold_entries_uses_rungs_map() {
        let content = r#"{"rungs":{"1":{"ema_pass_rate":0.5},"2":{"ema_pass_rate":0.75}}}"#;
        assert_eq!(count_gate_threshold_entries(content), 2);
    }

    #[test]
    fn learn_router_model_rows_mark_configured_and_successful_models_available() {
        let snapshot = LearnCascadeRouterSnapshot {
            model_slugs: vec!["configured".into(), "history".into()],
            confidence_stats: std::collections::HashMap::from([
                (
                    "configured".into(),
                    LearnCascadeRouterModelStats {
                        trials: 10,
                        successes: 0,
                    },
                ),
                (
                    "history".into(),
                    LearnCascadeRouterModelStats {
                        trials: 4,
                        successes: 2,
                    },
                ),
                (
                    "legacy".into(),
                    LearnCascadeRouterModelStats {
                        trials: 3,
                        successes: 0,
                    },
                ),
            ]),
            total_observations: 17,
            stage_transitions: Vec::new(),
        };
        let configured = ["configured".to_string()]
            .into_iter()
            .collect::<HashSet<_>>();

        let rows = learn_router_model_rows(&snapshot, &configured);
        let availability = rows
            .iter()
            .map(|row| (row.slug.as_str(), row.available))
            .collect::<std::collections::HashMap<_, _>>();

        assert_eq!(rows.len(), 3);
        assert!(availability["configured"]);
        assert!(availability["history"]);
        assert!(!availability["legacy"]);
    }

    // ── Inspect tests ──────────────────────────────────────────────

    #[test]
    fn inspect_gates_handles_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let workdir = dir.path();
        // No gate-thresholds.json exists; should succeed with "no data" message.
        let result = inspect_gates(workdir, false);
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), EXIT_SUCCESS);
    }

    #[test]
    fn inspect_gates_json_handles_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let workdir = dir.path();
        let result = inspect_gates(workdir, true);
        assert!(result.is_ok());
    }

    #[test]
    fn inspect_gates_parses_threshold_file() {
        let dir = tempfile::tempdir().unwrap();
        let workdir = dir.path();
        let learn_dir = workdir.join(".roko").join("learn");
        std::fs::create_dir_all(&learn_dir).unwrap();
        std::fs::write(
            learn_dir.join("gate-thresholds.json"),
            r#"{"rungs":{"1":{"ema_pass_rate":0.85,"observation_count":12},"2":{"ema_pass_rate":0.70,"observation_count":5}}}"#,
        )
        .unwrap();

        let result = inspect_gates(workdir, false);
        assert!(result.is_ok());
    }

    #[test]
    fn inspect_gates_json_produces_valid_json() {
        let dir = tempfile::tempdir().unwrap();
        let workdir = dir.path();
        let learn_dir = workdir.join(".roko").join("learn");
        std::fs::create_dir_all(&learn_dir).unwrap();
        std::fs::write(
            learn_dir.join("gate-thresholds.json"),
            r#"{"rungs":{"1":{"ema_pass_rate":0.5}}}"#,
        )
        .unwrap();

        let result = inspect_gates(workdir, true);
        assert!(result.is_ok());
    }

    #[test]
    fn inspect_routing_handles_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let result = inspect_routing(dir.path(), false);
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn inspect_budget_handles_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let workdir = dir.path();
        // Create minimal roko.toml so config loads.
        std::fs::write(workdir.join("roko.toml"), "schema_version = 2\n").unwrap();
        let result = inspect_budget(workdir, false).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn inspect_budget_json_reports_configured_limits() {
        let dir = tempfile::tempdir().unwrap();
        let workdir = dir.path();
        std::fs::write(
            workdir.join("roko.toml"),
            "schema_version = 2\n[budget]\nmax_plan_usd = 25.0\nmax_turn_usd = 2.5\n",
        )
        .unwrap();
        let result = inspect_budget(workdir, true).await;
        assert!(result.is_ok());
    }

    #[test]
    fn inspect_gates_json_struct_serializes() {
        let output = InspectGatesJson {
            path: "/tmp/test".into(),
            rung_count: 2,
            rungs: serde_json::json!({"1": {"ema_pass_rate": 0.5}}),
        };
        let json = serde_json::to_string(&output).unwrap();
        assert!(json.contains("\"rung_count\":2"));
    }

    #[test]
    fn inspect_routing_json_struct_serializes() {
        let output = InspectRoutingJson {
            path: "/tmp/test".into(),
            total_observations: 100,
            stage: "confidence".into(),
            models: vec![],
        };
        let json = serde_json::to_string(&output).unwrap();
        assert!(json.contains("\"total_observations\":100"));
        assert!(json.contains("\"stage\":\"confidence\""));
    }

    #[test]
    fn inspect_budget_json_struct_serializes() {
        let output = InspectBudgetJson {
            config: InspectBudgetConfigJson {
                max_plan_usd: 25.0,
                max_task_usd: 0.0,
                max_turn_usd: 2.5,
                max_task_retry_usd: 0.0,
                max_daily_usd: 0.0,
                max_session_usd: 0.0,
                prompt_token_budget: 10_000,
            },
            efficiency: InspectBudgetEfficiencyJson {
                path: "/tmp/test".into(),
                total_events: 42,
                passed: 30,
                failed: 12,
                total_cost_usd: 3.14,
                first_seen: None,
                last_seen: None,
            },
        };
        let json = serde_json::to_string(&output).unwrap();
        assert!(json.contains("\"max_plan_usd\":25.0"));
        assert!(json.contains("\"total_events\":42"));
        assert!(json.contains("\"passed\":30"));
    }
}

// ── Graduation command (#334) ───────────────────────────────────────

/// JSON output for `roko learn graduation --json`.
#[derive(serde::Serialize)]
struct GraduationJson {
    policy_count: usize,
    always_topics: Vec<String>,
    never_topics: Vec<String>,
    sample_topics: Vec<GraduationSampleEntry>,
}

#[derive(serde::Serialize)]
struct GraduationSampleEntry {
    topic: String,
    sample_every: usize,
}

/// `roko learn graduation` -- show configured graduation policies and
/// their evaluation semantics.
async fn cmd_learn_graduation(workdir: &std::path::Path, json: bool) -> Result<i32> {
    let config: roko_core::config::schema::RokoConfig =
        roko_core::config::loader::load_config_unified(workdir).unwrap_or_default();

    let grad_config = &config.graduation;
    let policies = &grad_config.policies;

    if json {
        let mut always_topics = Vec::new();
        let mut never_topics = Vec::new();
        let mut sample_topics = Vec::new();

        for policy in policies {
            let topic_desc = format!("{:?}", policy.watch);
            if policy.never {
                never_topics.push(topic_desc);
            } else if policy.always {
                always_topics.push(topic_desc);
            } else {
                sample_topics.push(GraduationSampleEntry {
                    topic: topic_desc,
                    sample_every: policy.sample_every,
                });
            }
        }

        let output = GraduationJson {
            policy_count: policies.len(),
            always_topics,
            never_topics,
            sample_topics,
        };
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        println!("Graduation policies ({} configured)", policies.len());
        println!();

        if policies.is_empty() {
            println!("  No graduation policies configured.");
            println!("  All Pulses will remain ephemeral (default: do not graduate).");
        } else {
            println!("  Precedence: never > always > sample_every > default (skip)");
            println!();

            for (i, policy) in policies.iter().enumerate() {
                let mode = if policy.never {
                    "NEVER"
                } else if policy.always {
                    "ALWAYS"
                } else {
                    "SAMPLE"
                };

                let sample_note = if !policy.always && !policy.never && policy.sample_every > 1 {
                    format!(" (every {})", policy.sample_every)
                } else {
                    String::new()
                };

                println!(
                    "  [{}] {:<8} {:?}{}",
                    i + 1,
                    mode,
                    policy.watch,
                    sample_note,
                );
            }
        }
    }

    Ok(EXIT_SUCCESS)
}
