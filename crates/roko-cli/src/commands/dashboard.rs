//! dashboard command handlers.

use crate::*;
use roko_cli::term_style;
use roko_fs::RokoLayout;

/// `roko dashboard`'s options, as clap parses them.
#[derive(Debug, clap::Args)]
pub(crate) struct DashboardArgs {
    /// Specific dashboard page slug to render.
    #[arg(long)]
    pub(crate) page: Option<String>,
    /// List all available page slugs.
    #[arg(long)]
    pub(crate) list_pages: bool,
    /// Force text-mode output instead of the interactive terminal UI.
    #[arg(long)]
    pub(crate) text: bool,
    /// Render all TUI tabs headlessly to text files in the given directory and exit.
    #[arg(long)]
    pub(crate) snapshot: Option<PathBuf>,
    /// Use high-contrast color scheme for accessibility (WCAG 2.1 AA).
    #[arg(long)]
    pub(crate) high_contrast: bool,
    /// Disable animations for reduced-motion accessibility.
    #[arg(long)]
    pub(crate) reduced_motion: bool,
}

/// Run `roko dashboard`: the accessibility flags become the
/// `ROKO_HIGH_CONTRAST` and `ROKO_REDUCED_MOTION` the TUI reads, then the
/// headless snapshot of every tab (`--snapshot`) or the dashboard itself.
/// Its pages are drawn for a person, so it refuses `--json`; `roko status
/// --json` and `roko show --json` give the same state as data.
pub(crate) async fn dispatch_dashboard(cli: &Cli, args: DashboardArgs) -> Result<i32> {
    if cli.json {
        return Err(roko_cli::cli_output::CommandFailure::json_unsupported("dashboard").into());
    }
    #[allow(unsafe_code)]
    if args.high_contrast {
        unsafe { std::env::set_var("ROKO_HIGH_CONTRAST", "1") };
    }
    #[allow(unsafe_code)]
    if args.reduced_motion {
        unsafe { std::env::set_var("ROKO_REDUCED_MOTION", "1") };
    }
    if let Some(snapshot_dir) = args.snapshot {
        return cmd_dashboard_snapshot(cli, &snapshot_dir).await;
    }
    cmd_dashboard(cli, args.page, args.list_pages, args.text, None).await
}

pub(crate) async fn cmd_dashboard(
    cli: &Cli,
    page: Option<String>,
    list_pages: bool,
    text: bool,
    state_hub: Option<roko_cli::state_hub::SharedStateHub>,
) -> Result<i32> {
    let workdir = resolve_workdir(cli);
    prepare_runtime_hooks(&workdir, cli.quiet);

    // Skip the shared lock when a server owns the workspace (it is the only
    // writer and operates atomically); otherwise take the shared lock as usual.
    let _lock = roko_cli::serve_client::read_lock_unless_served(&workdir)?;

    let initial_page = page.as_deref().map(|page| {
        parse_dashboard_page(page).ok_or_else(|| {
            anyhow!(
                "unknown dashboard page `{page}`; available pages: {}",
                dashboard_page_slugs().join(", ")
            )
        })
    });
    let initial_page = initial_page.transpose()?;

    if !text && !list_pages && std::io::stdout().is_terminal() {
        let hub = dashboard_hub(&workdir, state_hub).await;

        // Use the Mori-style interactive TUI with 60fps event loop.
        let mut app = if let Some(hub) = &hub {
            App::new_connected_with_page(&workdir, initial_page, hub)
        } else {
            App::new_with_page(&workdir, initial_page)
        };
        // --no-mouse disables terminal mouse capture (#368).
        if std::env::var("ROKO_NO_MOUSE").is_ok() {
            app = app.without_mouse_capture();
        }
        let tui_result = tokio::task::spawn_blocking(move || app.run())
            .await
            .context("dashboard TUI worker failed")?;
        if tui_result.is_ok() {
            return Ok(EXIT_SUCCESS);
        }
    }

    let output = render_dashboard_text(cli, Some(workdir), page, list_pages).await?;
    print!("{output}");
    Ok(EXIT_SUCCESS)
}

/// The hub the dashboard TUI follows: the caller's (e.g. from `roko plan run`
/// in the same process), else a mirror of the hub that `roko serve`, or a
/// `roko plan run` in another terminal, serves on `.roko/runtime/hub.sock`
/// (gap-6533bf). `None` leaves the TUI polling files.
async fn dashboard_hub(
    workdir: &Path,
    state_hub: Option<roko_cli::state_hub::SharedStateHub>,
) -> Option<roko_cli::state_hub::SharedStateHub> {
    match state_hub {
        Some(hub) => Some(hub),
        None => roko_cli::state_hub_ipc::try_connect_hub_ipc(workdir).await,
    }
}

pub(crate) async fn cmd_dashboard_snapshot(cli: &Cli, snapshot_dir: &Path) -> Result<i32> {
    let workdir = resolve_workdir(cli);
    prepare_runtime_hooks(&workdir, cli.quiet);

    let width: u16 = 240;
    let height: u16 = 60;

    let result = roko_cli::tui::snapshot::capture_snapshots(
        &workdir,
        &roko_cli::tui::snapshot::SnapshotConfig {
            width,
            height,
            output_dir: snapshot_dir.to_path_buf(),
            tabs: None,
            label: Some("dashboard --snapshot".to_string()),
            ansi: false,
        },
    )?;

    println!(
        "Snapshot: {} tabs written to {}",
        result.tabs_captured,
        snapshot_dir.display()
    );
    println!("Manifest: {}", result.manifest_path.display());
    Ok(EXIT_SUCCESS)
}

pub(crate) async fn render_dashboard_text(
    cli: &Cli,
    workdir: Option<PathBuf>,
    page: Option<String>,
    list_pages: bool,
) -> Result<String> {
    let workdir = workdir.unwrap_or_else(|| resolve_workdir(cli));
    prepare_runtime_hooks(&workdir, cli.quiet);

    let dashboard = DashboardScaffold::new_in(&workdir);
    if list_pages {
        let mut out = String::new();
        for page in dashboard.pages() {
            let _ = writeln!(out, "{:<16} {}", page.id.slug(), page.title);
        }
        return Ok(out);
    }

    let snapshot = CommandDashboardSnapshot::load(&workdir).await?;

    if let Some(page) = page {
        let Some(page_id) = parse_dashboard_page(&page) else {
            anyhow::bail!(
                "unknown dashboard page `{page}`; available pages: {}",
                dashboard_page_slugs().join(", ")
            );
        };
        Ok(match page_id {
            PageId::Health | PageId::Trends => snapshot
                .render_page_text(page_id)
                .unwrap_or_else(|| dashboard.render_active_page_text()),
            _ => {
                let mut dashboard = dashboard;
                let _ = dashboard.set_active_page(page_id);
                dashboard.render_active_page_text()
            }
        })
    } else {
        Ok(dashboard.render_overview_text())
    }
}

pub(crate) fn render_data_page(title: &str, slug: &str, intent: &str, lines: &[String]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{title} ({slug})");
    let _ = writeln!(out, "group: efficiency");
    let _ = writeln!(out, "intent: {intent}");
    let _ = writeln!(
        out,
        "focus: {}",
        lines.first().map_or("n/a", String::as_str)
    );
    let _ = writeln!(out, "widgets ({}):", lines.len());
    for (idx, line) in lines.iter().enumerate() {
        let _ = writeln!(out, "- {}: {}", idx + 1, line);
    }
    out
}

pub(crate) async fn load_cfactor_history(path: PathBuf) -> Vec<CFactor> {
    let Ok(text) = tokio::fs::read_to_string(&path).await else {
        return Vec::new();
    };

    text.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<CFactor>(line).ok())
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CommandDashboardSnapshot {
    episodes: Vec<Episode>,
    /// One record per settled attempt in the newest runs' attempt ledgers
    /// (backlog 2126).
    task_metrics: Vec<TaskMetric>,
    headlines: Headlines,
    cfactor_history: Vec<CFactor>,
    cfactor: Option<CFactor>,
}

impl CommandDashboardSnapshot {
    async fn load(workdir: &Path) -> Result<Self> {
        let layout = RokoLayout::for_project(workdir);
        let episodes = EpisodeLogger::read_all_lossy(layout.episodes_path()).await?;
        let task_metrics = roko_cli::tui::dashboard::attempt_ledger_metrics(workdir);
        let cfactor_history = load_cfactor_history(
            roko_fs::RokoLayout::for_project(&workdir)
                .learn_dir()
                .join("c-factor.jsonl"),
        )
        .await;
        let cfactor = cfactor_history.last().cloned();
        let headlines = compute_headlines(&task_metrics);
        Ok(Self {
            episodes,
            task_metrics,
            headlines,
            cfactor_history,
            cfactor,
        })
    }

    fn render_page_text(&self, page: PageId) -> Option<String> {
        match page {
            PageId::Health => Some(self.render_health_page_text()),
            PageId::Trends => Some(self.render_trends_page_text()),
            _ => None,
        }
    }

    fn render_health_page_text(&self) -> String {
        let summary = self.health_summary();
        let cfactor = self.cfactor.as_ref().cloned().unwrap_or_default();
        let trend = cfactor_trend_arrow(&self.cfactor_history, Duration::from_hours(168));
        render_data_page(
            "Health",
            PageId::Health.slug(),
            "Top-line health gauges derived from the latest snapshot.",
            &[
                format!(
                    "focus: current C-Factor {:.2} {}, {} episodes",
                    cfactor.overall, trend, summary.episode_count
                ),
                format!("episodes: {}", summary.episode_count),
                format!(
                    "success rate: {}",
                    term_style::percent(summary.success_rate)
                ),
                format!(
                    "avg cost / episode: {}",
                    term_style::money(summary.avg_cost_per_episode)
                ),
                format!(
                    "avg wall time: {}",
                    term_style::duration_ms(summary.avg_wall_time_ms)
                ),
                format!(
                    "cache hit rate: {}",
                    term_style::percent(summary.cache_hit_rate)
                ),
                format!("haiku share: {}", term_style::percent(summary.haiku_share)),
                format!("current c-factor: {:.2} {}", cfactor.overall, trend),
                format!(
                    "gate pass rate: {}",
                    term_style::percent(cfactor.components.gate_pass_rate)
                ),
                format!(
                    "cost efficiency: {}",
                    term_style::percent(cfactor.components.cost_efficiency)
                ),
                format!("speed: {}", term_style::percent(cfactor.components.speed)),
                format!(
                    "information flow rate: {}",
                    term_style::percent(cfactor.components.information_flow_rate)
                ),
                format!(
                    "first-try rate: {}",
                    term_style::percent(cfactor.components.first_try_rate)
                ),
                format!(
                    "knowledge growth: {}",
                    term_style::percent(cfactor.components.knowledge_growth)
                ),
                format!(
                    "knowledge integration rate: {}",
                    term_style::percent(cfactor.components.knowledge_integration_rate)
                ),
                format!(
                    "convergence velocity: {}",
                    term_style::percent(cfactor.components.convergence_velocity)
                ),
                format!(
                    "turn-taking equality: {}",
                    term_style::percent(cfactor.components.turn_taking_equality)
                ),
                format!(
                    "social sensitivity: {}",
                    term_style::percent(cfactor.components.social_perceptiveness)
                ),
            ],
        )
    }

    fn render_trends_page_text(&self) -> String {
        let summary = self.health_summary();
        let headlines = self.headlines;
        render_data_page(
            "Trends",
            PageId::Trends.slug(),
            "Time-series learning signals from the current snapshot.",
            &[
                format!(
                    "focus: {} attempts across {} plans, {} first-attempt pass rate",
                    headlines.n_records,
                    headlines.n_plans,
                    term_style::percent(headlines.first_attempt_pass_rate)
                ),
                format!(
                    "first-attempt pass rate: {}",
                    term_style::percent(headlines.first_attempt_pass_rate)
                ),
                format!(
                    "avg iterations per plan: {:.2}",
                    headlines.avg_iterations_per_plan
                ),
                format!(
                    "avg cost per plan: {}",
                    term_style::money(headlines.avg_cost_per_plan)
                ),
                format!(
                    "avg input tokens per spawn: {:.0}",
                    headlines.avg_input_tokens_per_spawn
                ),
                format!("haiku share: {}", term_style::percent(summary.haiku_share)),
                format!(
                    "cache hit rate: {}",
                    term_style::percent(summary.cache_hit_rate)
                ),
            ],
        )
    }

    #[allow(clippy::cast_precision_loss)]
    fn health_summary(&self) -> DashboardHealthSummary {
        let episode_count = self.episodes.len();
        let success_count = self
            .episodes
            .iter()
            .filter(|episode| episode.success)
            .count();
        let total_cost = self
            .episodes
            .iter()
            .map(|episode| episode.usage.cost_usd)
            .sum::<f64>();
        let total_wall_ms = self
            .episodes
            .iter()
            .map(|episode| episode.usage.wall_ms)
            .sum::<u64>();
        let total_input_tokens = self
            .episodes
            .iter()
            .map(|episode| episode.usage.input_tokens)
            .sum::<u64>();
        let total_cache_read_tokens = self
            .episodes
            .iter()
            .map(|episode| episode.usage.cache_read_tokens)
            .sum::<u64>();
        let avg_cost_per_episode = if episode_count == 0 {
            0.0
        } else {
            total_cost / episode_count as f64
        };
        let avg_wall_time_ms = if episode_count == 0 {
            0.0
        } else {
            total_wall_ms as f64 / episode_count as f64
        };
        let cache_hit_rate = if total_input_tokens == 0 {
            0.0
        } else {
            total_cache_read_tokens as f64 / total_input_tokens as f64
        };
        let haiku_share = if self.task_metrics.is_empty() {
            0.0
        } else {
            self.task_metrics
                .iter()
                .filter(|metric| metric.model.to_ascii_lowercase().contains("haiku"))
                .count() as f64
                / self.task_metrics.len() as f64
        };

        DashboardHealthSummary {
            episode_count,
            success_rate: if episode_count == 0 {
                0.0
            } else {
                success_count as f64 / episode_count as f64
            },
            avg_cost_per_episode,
            avg_wall_time_ms,
            cache_hit_rate,
            haiku_share,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DashboardHealthSummary {
    episode_count: usize,
    success_rate: f64,
    avg_cost_per_episode: f64,
    avg_wall_time_ms: f64,
    cache_hit_rate: f64,
    haiku_share: f64,
}

#[cfg(test)]
pub(crate) async fn dashboard_output(
    cli: &Cli,
    workdir: Option<PathBuf>,
    page: Option<String>,
    list_pages: bool,
) -> Result<String> {
    render_dashboard_text(cli, workdir, page, list_pages).await
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use roko_cli::state_hub_ipc::start_hub_ipc_server;

    /// gap-6533bf: with no `roko serve` in the workspace, a dashboard follows
    /// the hub that a `roko plan run` in another terminal serves, and polls
    /// files while nothing serves one.
    #[tokio::test]
    async fn dashboard_follows_the_hub_a_standalone_run_serves() {
        // Under /tmp, so the socket path stays short.
        let workdir = tempfile::Builder::new()
            .prefix("dashboard_hub_")
            .tempdir_in("/tmp")
            .expect("tempdir");
        assert!(dashboard_hub(workdir.path(), None).await.is_none());

        let hub = roko_cli::state_hub::shared_state_hub();
        hub.publish(roko_core::DashboardEvent::PlanStarted {
            plan_id: "p1".into(),
            tasks_total: 1,
        });
        let shutdown = tokio_util::sync::CancellationToken::new();
        let server = start_hub_ipc_server(hub, workdir.path(), shutdown.clone()).expect("bind");

        let mirror = dashboard_hub(workdir.path(), None)
            .await
            .expect("the dashboard follows the served hub");
        assert!(mirror.current_snapshot().plans.contains_key("p1"));

        shutdown.cancel();
        server.await.expect("hub server task");
    }

    /// backlog 2126: the headline numbers come from the attempt ledger plan
    /// runs write. One run of three verdicts, two of them passed, shows 3
    /// attempts and a 67% first-attempt pass rate.
    #[tokio::test]
    async fn dashboard_headlines_come_from_attempt_verdicts() {
        use roko_learn::telemetry::{
            AttemptIdentity, AttemptKey, AttemptOutcome, AttemptVerdictRecord, TelemetryWriter,
            TelemetryWriterConfig,
        };

        let workdir = tempfile::tempdir().expect("tempdir");
        let run_dir = RokoLayout::for_project(workdir.path()).run_dir("run-1");
        let writer = TelemetryWriter::spawn(&run_dir, TelemetryWriterConfig::default())
            .expect("spawn the attempt writer");
        for (task, outcome) in [
            ("T1", AttemptOutcome::Passed),
            ("T2", AttemptOutcome::GateFailed),
            ("T3", AttemptOutcome::Passed),
        ] {
            let key = AttemptKey::new("run-1", "plan-a", task, 1);
            let identity = AttemptIdentity::new(&key);
            let mut verdict = AttemptVerdictRecord::settle(identity, outcome, true);
            verdict.cost.billed_usd = Some(0.25);
            assert!(writer.submit(verdict));
        }
        assert_eq!(writer.close().written, 3);

        let snapshot = CommandDashboardSnapshot::load(workdir.path())
            .await
            .expect("load the dashboard snapshot");

        assert_eq!(snapshot.headlines.n_records, 3);
        let trends = snapshot.render_trends_page_text();
        for line in [
            "focus: 3 attempts across 1 plans, 66.7% first-attempt pass rate",
            "first-attempt pass rate: 66.7%",
            "avg cost per plan: $0.75",
        ] {
            assert!(trends.contains(line), "{line}: {trends}");
        }
    }
}
